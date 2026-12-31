/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! BLITZ: large blocks come straight from macOS and go straight back when they are freed.
//!
//! The system's `malloc` keeps large freed blocks for a while in case they are needed again. They
//! still count as memory in use, and a page full of pictures leaves hundreds of megabytes of them.
//! `malloc_zone_pressure_relief` does not give them back.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr;

/// Blocks from this size on are mapped on their own.
const LARGE: usize = 1024 * 1024;
/// The smallest page size there is. Mappings always start at one.
const PAGE: usize = 4096;
/// `VM_MAKE_TAG(VM_MEMORY_APPLICATION_SPECIFIC_1)`, so that `footprint` and `vmmap` list these
/// blocks on their own, as "app-specific tag 1".
const TAG: i32 = 240 << 24;

pub struct Allocator;

fn is_large(layout: Layout) -> bool {
    layout.size() >= LARGE && layout.align() <= PAGE
}

fn map(size: usize) -> *mut u8 {
    // SAFETY: a new private mapping touches no memory that is in use.
    let block = unsafe {
        libc::mmap(
            ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
            TAG,
            0,
        )
    };
    if block == libc::MAP_FAILED {
        ptr::null_mut()
    } else {
        block.cast()
    }
}

// SAFETY: whether a block is mapped depends only on its layout, which callers must pass again to
// free or resize it. So each block goes back to where it came from.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if is_large(layout) {
            map(layout.size())
        } else {
            // SAFETY: the caller keeps to the rules of `GlobalAlloc`.
            unsafe { System.alloc(layout) }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if is_large(layout) {
            // New mappings are zero.
            map(layout.size())
        } else {
            // SAFETY: as above.
            unsafe { System.alloc_zeroed(layout) }
        }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if is_large(layout) {
            // SAFETY: `block` was mapped with this size and is not used any more. The kernel rounds
            // the size up to whole pages, as it did before.
            unsafe { libc::munmap(block.cast(), layout.size()) };
        } else {
            // SAFETY: as above.
            unsafe { System.dealloc(block, layout) }
        }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller made sure that `new_size` is valid for this alignment.
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        if !is_large(layout) && !is_large(new_layout) {
            // SAFETY: as above.
            return unsafe { System.realloc(block, layout, new_size) };
        }
        // SAFETY: both blocks are valid for the smaller of the two sizes, and do not overlap. The
        // old one is only freed once it was copied.
        unsafe {
            let new_block = self.alloc(new_layout);
            if !new_block.is_null() {
                ptr::copy_nonoverlapping(block, new_block, layout.size().min(new_size));
                self.dealloc(block, layout);
            }
            new_block
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn blocks_keep_their_content_across_the_limit() {
        let sizes = [10, LARGE - 1, LARGE, 3 * LARGE + 5, LARGE + 1, 100, 2 * LARGE, 7];
        for align in [1, 16, PAGE, 4 * PAGE] {
            let mut layout = Layout::from_size_align(sizes[0], align).unwrap();
            // SAFETY: every block is written and read inside its size, and freed once.
            unsafe {
                let mut block = Allocator.alloc_zeroed(layout);
                assert_eq!(*block.add(layout.size() - 1), 0);
                for size in sizes {
                    let kept = layout.size().min(size);
                    block.write_bytes(size as u8, layout.size());
                    let old = size as u8;
                    block = Allocator.realloc(block, layout, size);
                    layout = Layout::from_size_align(size, align).unwrap();
                    assert!(!block.is_null() && block as usize % align == 0);
                    assert_eq!((*block, *block.add(kept - 1)), (old, old));
                }
                Allocator.dealloc(block, layout);
                let zeroed = Layout::from_size_align(5 * LARGE, align).unwrap();
                let block = Allocator.alloc_zeroed(zeroed);
                assert_eq!((*block, *block.add(5 * LARGE - 1)), (0, 0));
                Allocator.dealloc(block, zeroed);
            }
        }
    }
}
