/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! BLITZ: lets layout tell the painter that a page shows animations that come to an end, such as
//! something that fades in. It is here because both crates use this one.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long the painter may take to get to a page after its layout.
const RECENT: Duration = Duration::from_secs(1);

static LAST_SEEN: Mutex<Option<Instant>> = Mutex::new(None);

/// Layout is about to send a page in which an animation that ends is running or about to.
pub fn note_ending_animation() {
    *LAST_SEEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
}

/// Whether a page that was just sent has such an animation.
pub fn has_ending_animation() -> bool {
    LAST_SEEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some_and(|at| at.elapsed() < RECENT)
}
