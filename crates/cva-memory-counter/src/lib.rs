//! Measuring how much memory something takes, for tests.
//!
//! A test that uses this makes [`Counter`] its allocator:
//!
//! ```
//! use cva_memory_counter::{Counter, most_memory};
//!
//! #[global_allocator]
//! static COUNTER: Counter = Counter;
//!
//! let (sum, bytes) = most_memory(|| vec![1u8; 1_000].iter().map(|&n| u32::from(n)).sum::<u32>());
//! assert_eq!((sum, bytes), (1_000, 1_000));
//! ```

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering},
};

static IN_USE: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

/// The system's allocator, but it counts the memory in use.
#[derive(Clone, Copy, Debug)]
pub struct Counter;

// SAFETY: this is the allocator of the system. Counting does not allocate.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let in_use = IN_USE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        MOST.fetch_max(in_use, Ordering::Relaxed);
        // SAFETY: the caller promises what this needs.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller promises what this needs.
        unsafe { System.dealloc(memory, layout) }
    }
}

/// Does some work, and gives the most memory that it took at any time, in bytes, besides what was
/// in use before.
///
/// This counts the whole program, so nothing else may run at the same time: there can be only one
/// test in a file that uses this. Without [`Counter`] as the allocator, it is always 0.
pub fn most_memory<T>(work: impl FnOnce() -> T) -> (T, usize) {
    let before = IN_USE.load(Ordering::Relaxed);
    MOST.store(before, Ordering::Relaxed);
    let result = work();
    (result, MOST.load(Ordering::Relaxed) - before)
}
