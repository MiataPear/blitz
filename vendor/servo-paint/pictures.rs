/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! BLITZ: gives WebRender the pixels of large pictures only when it draws them.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use embedder_traits::EventLoopWaker;
use paint_api::WebRenderExternalImageHandlers;
use pixels::Picture;
use rustc_hash::{FxHashMap, FxHashSet};
use webrender::Transaction;
use webrender_api::units::TexelRect;
use webrender_api::{
    DirtyRect, ExternalImage, ExternalImageData, ExternalImageHandler, ExternalImageId, ExternalImageSource, ExternalImageType, ImageData, ImageDescriptor,
    ImageKey,
};

/// Servo counts its own external images up from 1, so this bit is never set in them.
const PICTURE: u64 = 1 << 63;

struct Entry {
    key: ImageKey,
    descriptor: ImageDescriptor,
    picture: Arc<Picture>,
}

/// The large pictures of one painter.
pub(crate) struct LargePictures {
    entries: FxHashMap<u64, Entry>,
    ids: FxHashMap<ImageKey, u64>,
    next_id: u64,
    decoding: FxHashSet<u64>,
    /// Decoded for WebRender, which has not taken them yet.
    arrived: FxHashMap<u64, Arc<Vec<u8>>>,
    /// Those of `arrived` that WebRender has taken since the last frame.
    taken: Vec<u64>,
    /// The last one WebRender read. Very large pictures are read in tiles, one after the other, so
    /// it stays until WebRender asks for another one or the frame is done.
    reading: Option<(u64, Arc<Vec<u8>>)>,
    sender: Sender<(u64, Arc<Vec<u8>>)>,
    receiver: Receiver<(u64, Arc<Vec<u8>>)>,
    waker: Box<dyn EventLoopWaker>,
}

impl LargePictures {
    pub(crate) fn new(waker: Box<dyn EventLoopWaker>) -> Self {
        let (sender, receiver) = channel();
        Self {
            entries: FxHashMap::default(),
            ids: FxHashMap::default(),
            next_id: PICTURE,
            decoding: FxHashSet::default(),
            arrived: FxHashMap::default(),
            taken: Vec::new(),
            reading: None,
            sender,
            receiver,
            waker,
        }
    }

    pub(crate) fn add(
        &mut self,
        key: ImageKey,
        descriptor: ImageDescriptor,
        picture: Arc<Picture>,
    ) -> ImageData {
        let id = self.next_id;
        self.next_id += 1;
        self.ids.insert(key, id);
        self.entries.insert(
            id,
            Entry {
                key,
                descriptor,
                picture,
            },
        );
        image_data(id)
    }

    pub(crate) fn remove(&mut self, key: ImageKey) {
        if let Some(id) = self.ids.remove(&key) {
            self.entries.remove(&id);
            self.arrived.remove(&id);
        }
    }

    /// Tell WebRender which pictures are decoded now. Says whether there were any.
    pub(crate) fn update(&mut self, transaction: &mut Transaction) -> bool {
        let mut any = false;
        while let Ok((id, pixels)) = self.receiver.try_recv() {
            self.decoding.remove(&id);
            if let Some(entry) = self.entries.get(&id) {
                transaction.update_image(
                    entry.key,
                    entry.descriptor,
                    image_data(id),
                    &DirtyRect::All,
                );
                self.arrived.insert(id, pixels);
                any = true;
            }
        }
        any
    }

    /// WebRender has copied what it asked for.
    pub(crate) fn frame_done(&mut self) {
        for id in self.taken.drain(..) {
            self.arrived.remove(&id);
        }
        self.reading = None;
    }

    /// Let go of pictures that were decoded but scrolled away before they were drawn.
    pub(crate) fn release(&mut self) {
        self.arrived.clear();
    }

    fn read(&mut self, id: u64) -> Option<Arc<Vec<u8>>> {
        if let Some((last, pixels)) = &self.reading &&
            *last == id
        {
            return Some(pixels.clone());
        }
        let pixels = self.pixels(id)?;
        self.reading = Some((id, pixels.clone()));
        Some(pixels)
    }

    /// The pixels, or the picture's average color while they are being decoded.
    fn pixels(&mut self, id: u64) -> Option<Arc<Vec<u8>>> {
        let picture = &self.entries.get(&id)?.picture;
        if let Some(pixels) = self.arrived.get(&id) {
            self.taken.push(id);
            return Some(pixels.clone());
        }
        if let Some(pixels) = picture.ready() {
            return Some(pixels);
        }
        if self.decoding.insert(id) {
            let sender = self.sender.clone();
            let waker = self.waker.clone_box();
            picture.decode_in_background(move |pixels| {
                if sender.send((id, pixels)).is_ok() {
                    waker.wake();
                }
            });
        }
        Some(Arc::new(picture.average.repeat(picture.len / 4)))
    }
}

fn image_data(id: u64) -> ImageData {
    ImageData::External(ExternalImageData {
        id: ExternalImageId(id),
        channel_index: 0,
        image_type: ExternalImageType::Buffer,
        normalized_uvs: false,
    })
}

/// Answers for large pictures and leaves every other external image to Servo.
pub(crate) struct PictureHandler {
    pictures: Rc<RefCell<LargePictures>>,
    others: Box<WebRenderExternalImageHandlers>,
    current: Option<Arc<Vec<u8>>>,
}

impl PictureHandler {
    pub(crate) fn new(
        pictures: Rc<RefCell<LargePictures>>,
        others: Box<WebRenderExternalImageHandlers>,
    ) -> Self {
        Self {
            pictures,
            others,
            current: None,
        }
    }
}

impl ExternalImageHandler for PictureHandler {
    fn lock(&mut self, id: ExternalImageId, channel: u8, composited: bool) -> ExternalImage<'_> {
        if id.0 & PICTURE == 0 {
            return self.others.lock(id, channel, composited);
        }
        self.current = self.pictures.borrow_mut().read(id.0);
        let source = match &self.current {
            Some(pixels) => ExternalImageSource::RawData(pixels),
            None => ExternalImageSource::Invalid,
        };
        ExternalImage {
            uv: TexelRect::new(0.0, 0.0, 1.0, 1.0),
            source,
        }
    }

    fn unlock(&mut self, id: ExternalImageId, channel: u8) {
        if id.0 & PICTURE == 0 {
            self.others.unlock(id, channel);
        } else {
            self.current = None;
        }
    }
}
