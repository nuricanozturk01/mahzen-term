//! The memory allocator on macOS: the system's, except for very large buffers.
//!
//! Every frame of the software renderer is a new buffer of the size of the window (tens of megabytes), and the system's
//! allocator keeps several of them after they are freed. Here they are mapped and unmapped directly, so that a frame that
//! is gone takes no memory.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr;

/// Buffers from this size on are mapped directly.
const LARGE: usize = 4 * 1024 * 1024;
/// Mappings start at a page; anything that asks for more than the smallest page size goes to the system's allocator.
const PAGE: usize = 4096;

struct DirectLarge;

#[global_allocator]
static ALLOCATOR: DirectLarge = DirectLarge;

/// Depends on the layout alone, so a block is always freed the way it was made.
fn is_large(layout: Layout) -> bool {
    layout.size() >= LARGE && layout.align() <= PAGE
}

#[allow(unsafe_code)]
fn map(size: usize) -> *mut u8 {
    // SAFETY: a new private anonymous mapping at an address the system picks touches no existing memory.
    let p = unsafe {
        libc::mmap(
            ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
            -1,
            0,
        )
    };
    if p == libc::MAP_FAILED {
        ptr::null_mut()
    } else {
        p.cast()
    }
}

// SAFETY: every block comes either from `System` or from a mapping of its own, and `is_large` sends it back to where it
// came from. Mappings are page aligned, zeroed and at least as long as asked for; failure is a null pointer. Nothing here
// unwinds or allocates.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for DirectLarge {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if is_large(layout) {
            map(layout.size())
        } else {
            // SAFETY: the caller's promises about `layout` are passed on.
            unsafe { System.alloc(layout) }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if is_large(layout) {
            map(layout.size())
        } else {
            // SAFETY: as in `alloc`.
            unsafe { System.alloc_zeroed(layout) }
        }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        if is_large(layout) {
            // SAFETY: `p` is the start of a mapping of this size made by `map`, and the caller no longer uses it.
            unsafe { libc::munmap(p.cast(), layout.size()) };
        } else {
            // SAFETY: a block that is not large came from `System` with this layout.
            unsafe { System.dealloc(p, layout) };
        }
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller guarantees that `new_size` is valid for this alignment.
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        if !is_large(layout) && !is_large(new) {
            // SAFETY: both the old and the new block belong to `System`.
            return unsafe { System.realloc(p, layout, new_size) };
        }
        // SAFETY: the new block is separate from the old one, and both hold at least the bytes that are copied.
        unsafe {
            let q = self.alloc(new);
            if !q.is_null() {
                ptr::copy_nonoverlapping(p, q, layout.size().min(new_size));
                self.dealloc(p, layout);
            }
            q
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_keep_their_bytes_while_they_cross_the_limit() {
        let mut v: Vec<u8> = Vec::new();
        for i in 0..(LARGE * 3) {
            v.push((i % 251) as u8);
        }
        v.truncate(LARGE / 2);
        v.shrink_to_fit();
        assert!(v.iter().enumerate().all(|(i, &b)| b == (i % 251) as u8));
        assert!(vec![0u32; LARGE].iter().all(|&x| x == 0));
    }

    #[test]
    fn only_large_blocks_of_ordinary_alignment_are_mapped() {
        let large = |size, align| is_large(Layout::from_size_align(size, align).unwrap());
        assert!(large(LARGE, 16) && !large(LARGE - 1, 16));
        assert!(!large(LARGE, PAGE * 4));
    }
}
