//! Where the memory goes. Test only: the end-to-end test reads it through `/replay/stats`,
//! and no deployed build has this module.
//!
//! Two readings that check each other. `Counting` wraps the allocator and counts every byte
//! the Worker holds and the most it held, so a tick's peak is measured, not estimated.
//! `Tracker::memory` walks the tracker and sums what each part of an aircraft takes, from
//! the sizes of the types on this target and the capacity of every buffer.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use serde::Serialize;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static HIGH: AtomicUsize = AtomicUsize::new(0);
static BLOCKS: AtomicUsize = AtomicUsize::new(0);

/// The system allocator, counting the bytes asked of it. The allocator's own header on
/// each block is not in the count: `Heap::blocks` says how many blocks there are.
pub struct Counting;

fn grew(by: usize) {
    let live = LIVE.fetch_add(by, Relaxed) + by;
    PEAK.fetch_max(live, Relaxed);
    HIGH.fetch_max(live, Relaxed);
}

// SAFETY: every call goes to `System` with the layout it was given, and the counters are
// only read.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grew(layout.size());
            BLOCKS.fetch_add(1, Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
        BLOCKS.fetch_sub(1, Relaxed);
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grew(layout.size());
            BLOCKS.fetch_add(1, Relaxed);
        }
        p
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, new_size) };
        if !q.is_null() {
            if new_size >= layout.size() {
                grew(new_size - layout.size());
            } else {
                LIVE.fetch_sub(layout.size() - new_size, Relaxed);
            }
        }
        q
    }
}

/// What the allocator holds now.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Heap {
    /// Bytes in live blocks.
    pub live_bytes: usize,
    /// The most `live_bytes` has been since `reset_peak`.
    pub peak_bytes: usize,
    /// The most `live_bytes` has been since the start.
    pub high_bytes: usize,
    /// Live blocks. Each costs the allocator a header besides, 4 to 8 bytes in dlmalloc on
    /// wasm32.
    pub blocks: usize,
}

pub fn heap() -> Heap {
    Heap {
        live_bytes: LIVE.load(Relaxed),
        peak_bytes: PEAK.load(Relaxed),
        high_bytes: HIGH.load(Relaxed),
        blocks: BLOCKS.load(Relaxed),
    }
}

/// Starts a new peak at what is held now.
pub fn reset_peak() {
    PEAK.store(LIVE.load(Relaxed), Relaxed);
}

/// The bytes a `HashMap` with room for `capacity` entries of `entry` bytes allocates: a
/// power of two of buckets at most 7/8 full, and a control byte for each.
pub fn table_bytes(capacity: usize, entry: usize) -> usize {
    if capacity == 0 {
        return 0;
    }
    let buckets = (capacity * 8).div_ceil(7).next_power_of_two();
    buckets * (entry + 1)
}

/// The sizes of the types an aircraft is made of, on the target this runs on.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Sizes {
    pub craft: usize,
    pub fix: usize,
    pub decision: usize,
    pub telemetry: usize,
    pub motion: usize,
    pub segment: usize,
    pub point: usize,
    pub names: usize,
    pub flight: usize,
}

/// What the tracker holds, in bytes, part by part. The parts do not overlap and
/// `accounted` is their sum. Block headers are not in it.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Parts {
    /// The aircraft themselves, without the three parts below that live inside or beside them.
    pub crafts: usize,
    /// Room the table of aircraft holds for aircraft it does not have.
    pub craft_table_slack: usize,
    /// The newest fix of each feed.
    pub source_fixes: usize,
    /// The served fix and what was decided about it.
    pub decisions: usize,
    /// What a callsign, registration, type or category too long to sit in the aircraft
    /// holds on the heap.
    pub names: usize,
    /// The points of the open segments.
    pub track_points: usize,
    /// Room the open segments hold for points they do not have.
    pub track_slack: usize,
    /// The flight legs, with their names.
    pub legs: usize,
    /// Room the tables of legs hold for legs they do not have.
    pub leg_slack: usize,
    /// The learned routes, and the room their table holds for routes it does not have.
    pub routes: usize,
    /// When each feed last polled each cell, and the views.
    pub aim: usize,
    pub accounted: usize,
}

impl Parts {
    pub fn sum(mut self) -> Parts {
        self.accounted = self.crafts
            + self.craft_table_slack
            + self.source_fixes
            + self.decisions
            + self.names
            + self.track_points
            + self.track_slack
            + self.legs
            + self.leg_slack
            + self.routes
            + self.aim;
        self
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Memory {
    pub aircraft: usize,
    /// Aircraft with an open segment, and the points those hold.
    pub tracks: usize,
    pub track_points: usize,
    pub legs: usize,
    /// Learned routes held.
    pub routes: usize,
    pub sizes: Sizes,
    pub bytes: Parts,
}
