/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! BLITZ: large pictures are kept as the file they came in, and decoded again when they are drawn.
//!
//! [`RasterImage::bytes`](crate::RasterImage) of such a picture holds no pixels. It is only a token
//! that finds the [`Picture`] here. Token and picture live in the same process, so this does not
//! work with Servo's multiprocess mode.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};

/// Pictures with fewer bytes of pixels are always kept decoded.
const SMALLEST: usize = 1024 * 1024;
/// How many bytes of pixels stay decoded for pictures that are not being drawn, all pages together.
const KEEP_READY: usize = 64 * 1024 * 1024;
/// What the token holds. It only has to be something, its address is what counts.
const TOKEN: [u8; 8] = [0; 8];

/// A picture that can be decoded again at any time.
pub struct Picture {
    file: Vec<u8>,
    /// How many bytes the pixels take.
    pub len: usize,
    /// Shown while the picture is being decoded.
    pub average: [u8; 4],
    pixels: Mutex<Option<Arc<Vec<u8>>>>,
    drawn: AtomicBool,
}

#[derive(Default)]
struct Pictures {
    /// By the address of the token. The `Weak` keeps that address from being used again.
    by_token: HashMap<usize, (Weak<Vec<u8>>, Arc<Picture>)>,
    /// The pictures with pixels, the one used longest ago first.
    ready: VecDeque<Weak<Picture>>,
}

static PICTURES: LazyLock<Mutex<Pictures>> = LazyLock::new(Mutex::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pictures {
    fn drop_unused(&mut self) {
        self.by_token
            .retain(|_, (token, _)| token.strong_count() > 0);
        self.ready.retain(|picture| picture.strong_count() > 0);
    }

    /// Put `picture` last in line and drop pixels from the front until the rest fits.
    fn used(&mut self, picture: &Arc<Picture>) {
        let this = Arc::downgrade(picture);
        self.ready
            .retain(|other| other.strong_count() > 0 && !other.ptr_eq(&this));
        self.ready.push_back(this);
        let mut total: usize = self
            .ready
            .iter()
            .filter_map(Weak::upgrade)
            .map(|picture| picture.len)
            .sum();
        while total > KEEP_READY && self.ready.len() > 1 {
            if let Some(oldest) = self.ready.pop_front().and_then(|picture| picture.upgrade()) {
                total -= oldest.len;
                *lock(&oldest.pixels) = None;
            }
        }
    }
}

impl Picture {
    /// The pixels, if they are there now.
    pub fn ready(self: &Arc<Self>) -> Option<Arc<Vec<u8>>> {
        self.drawn.store(true, Ordering::Relaxed);
        let mut pictures = lock(&PICTURES);
        let pixels = lock(&self.pixels).clone()?;
        pictures.used(self);
        Some(pixels)
    }

    /// The pixels, decoded now if need be.
    pub fn pixels(self: &Arc<Self>) -> Arc<Vec<u8>> {
        if let Some(pixels) = self.ready() {
            return pixels;
        }
        let pixels = crate::decode(&self.file)
            .map(|image| image.bytes)
            .filter(|pixels| pixels.len() == self.len)
            .unwrap_or_else(|| Arc::new(vec![0; self.len]));
        let mut pictures = lock(&PICTURES);
        *lock(&self.pixels) = Some(pixels.clone());
        pictures.used(self);
        pixels
    }

    /// Decode on another thread, then call `done` there.
    pub fn decode_in_background(self: &Arc<Self>, done: impl FnOnce(Arc<Vec<u8>>) + Send + 'static) {
        type Job = Box<dyn FnOnce() + Send>;
        static JOBS: LazyLock<Mutex<Sender<Job>>> = LazyLock::new(|| {
            let (sender, receiver) = channel::<Job>();
            let receiver: Arc<Mutex<Receiver<Job>>> = Arc::new(Mutex::new(receiver));
            for _ in 0..2 {
                let receiver = receiver.clone();
                let thread = std::thread::Builder::new().name("PictureDecoder".into());
                let _ = thread.spawn(move || {
                    loop {
                        let job = lock(&receiver).recv();
                        let Ok(job) = job else { return };
                        job();
                    }
                });
            }
            Mutex::new(sender)
        });
        let picture = self.clone();
        let _ = lock(&JOBS).send(Box::new(move || done(picture.pixels())));
    }
}

/// Keep `pixels` as the picture in `file`, if that saves enough. Gives the token to use instead.
pub(crate) fn keep(file: &[u8], pixels: &Arc<Vec<u8>>) -> Option<Arc<Vec<u8>>> {
    if pixels.len() <= SMALLEST || file.len() > pixels.len() / 2 {
        return None;
    }
    let mut sum = [0_u64; 4];
    // One pixel in 64 is plenty for an average.
    for pixel in pixels.chunks_exact(4).step_by(64) {
        for (sum, value) in sum.iter_mut().zip(pixel) {
            *sum += u64::from(*value);
        }
    }
    let count = pixels.len().div_ceil(4 * 64) as u64;
    let picture = Arc::new(Picture {
        file: file.to_vec(),
        len: pixels.len(),
        average: sum.map(|sum| (sum / count) as u8),
        pixels: Mutex::new(Some(pixels.clone())),
        drawn: AtomicBool::new(false),
    });
    let token = Arc::new(TOKEN.to_vec());
    let mut pictures = lock(&PICTURES);
    pictures.drop_unused();
    pictures.by_token.insert(
        Arc::as_ptr(&token) as usize,
        (Arc::downgrade(&token), picture.clone()),
    );
    pictures.used(&picture);
    Some(token)
}

/// The picture `bytes` is the token of, if it is one.
pub fn picture_for(bytes: &Arc<Vec<u8>>) -> Option<Arc<Picture>> {
    if bytes.len() != TOKEN.len() {
        return None;
    }
    let pictures = lock(&PICTURES);
    let (_, picture) = pictures.by_token.get(&(Arc::as_ptr(bytes) as usize))?;
    Some(picture.clone())
}

/// Forget the pictures of closed pages, and drop the pixels of pictures that were never drawn.
pub fn release_unused_pictures() {
    let mut pictures = lock(&PICTURES);
    pictures.drop_unused();
    pictures.ready.retain(|picture| {
        let Some(picture) = picture.upgrade() else {
            return false;
        };
        let drawn = picture.drawn.load(Ordering::Relaxed);
        if !drawn {
            *lock(&picture.pixels) = None;
        }
        drawn
    });
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::{CorsStatus, load_from_memory};

    #[test]
    fn large_pictures_are_decoded_again_when_needed() {
        let picture = image::RgbImage::from_fn(1200, 1000, |x, y| {
            image::Rgb([(x / 100) as u8 * 20, (y / 100) as u8 * 20, 7])
        });
        let mut file = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut file, image::ImageFormat::Png)
            .unwrap();
        let expected = image::DynamicImage::ImageRgb8(picture).into_rgba8().into_vec();

        let load = || load_from_memory(file.get_ref(), CorsStatus::Safe).unwrap();
        let first = load();
        assert_eq!(first.bytes.len(), TOKEN.len());
        let kept = picture_for(&first.bytes).expect("a large picture has a token");
        assert_eq!((kept.len, kept.average[2..].to_vec()), (4_800_000, vec![7, 255]));
        assert_eq!(*kept.ready().unwrap(), expected);

        // Enough others push it out. It comes back the same.
        let others: Vec<_> = (0..20).map(|_| load()).collect();
        assert!(kept.ready().is_none());
        assert_eq!(first.as_snapshot().as_raw_bytes(), expected);
        assert!(kept.ready().is_some());

        let (sender, receiver) = channel();
        picture_for(&others[0].bytes)
            .unwrap()
            .decode_in_background(move |pixels| sender.send(pixels).unwrap());
        assert_eq!(*receiver.recv().unwrap(), expected);

        // Not drawn yet, so its pixels go.
        let last = picture_for(&others[19].bytes).unwrap();
        release_unused_pictures();
        assert!(lock(&last.pixels).is_none());
        assert!(lock(&kept.pixels).is_some());

        // A closed page leaves nothing behind.
        let gone = Arc::downgrade(&kept);
        drop((first, kept));
        release_unused_pictures();
        assert!(gone.upgrade().is_none());
    }
}
