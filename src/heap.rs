//! The heap of the compiler's own data: what every `Box`, `Vec` and `String` in it comes from.
//!
//! A build makes tens of millions of small blocks, on every processor, and frees nearly all of them
//! soon after. The heap of Windows has one lock for all of them, and took a third of a build's time.
//!
//! Here each thread has a heap of its own. A heap is made of pages of 64 KiB, each cut into blocks of
//! one size, so a block needs nothing written beside it, and its page is found from its address. A
//! page left with no block in use serves any size again: what is held stays close to the most that was
//! ever in use at once. A block freed by another thread goes back to the heap it came from. A thread
//! that ends leaves its heap to the next that begins.
//!
//! Blocks over 8 KiB come from Windows, one by one. Empty pages are kept until the process ends, or
//! says it has nothing to do for now (`rest`).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, UnsafeCell};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Mutex, MutexGuard};

use crate::memory;

/// The least Windows reserves and what it aligns that to: a page is asked for, and may be given back,
/// alone, and its start is any of its blocks' addresses rounded down.
const PAGE: usize = 1 << 16;
/// The largest block a page is cut into. At least seven fit in a page.
const MOST: usize = 8 << 10;
const ALIGN: usize = 16;
const CLASSES: usize = class(MOST).0 + 1;
/// The empty pages a heap keeps for itself before the others may have them.
const KEPT: usize = 16;
/// As many threads as have a heap each. Any more share the first heap.
const HEAPS: usize = 256;

/// The class of a block of `size` bytes and the room a block of that class has: a step of 16 bytes
/// up to 128, then eight steps to each doubling, so that an eighth is lost at the most.
#[inline]
const fn class(size: usize) -> (usize, usize) {
    if size <= 128 {
        let steps = if size == 0 { 1 } else { size.div_ceil(16) };
        return (steps - 1, steps * 16);
    }
    let doubling = (size - 1).ilog2() as usize;
    let step = (size - 1 - (1 << doubling)) >> (doubling - 3);
    (8 + (doubling - 7) * 8 + step, (1 << doubling) + ((step + 1) << (doubling - 3)))
}

/// A free block: its first bytes say where the next one is.
struct Block {
    next: *mut Block,
}

/// The start of a page, before its blocks. Only `heap` is read by a thread that has another heap, and
/// it does not change while the page has a block in use.
#[repr(C, align(64))]
struct Page {
    /// The blocks given back.
    free: *mut Block,
    /// The first block never given out, up to `end`.
    fresh: usize,
    end: usize,
    room: usize,
    class: usize,
    /// How many blocks are in use.
    used: usize,
    heap: usize,
    /// Whether it is among its heap's pages that have a block to give, and its neighbours there.
    /// An empty page uses `next` alone.
    open: bool,
    next: *mut Page,
    prev: *mut Page,
}

/// The page a block of ours is in.
#[inline]
fn page_of(block: *mut u8) -> *mut Page {
    block.map_addr(|a| a & !(PAGE - 1)).cast()
}

/// One thread's heap, touched by no other.
struct Heap {
    /// For each class, the pages that have a block to give.
    open: [*mut Page; CLASSES],
    empty: *mut Page,
    empties: usize,
}

/// A place for a heap: whether a thread has it, and the blocks other threads have given back to it.
#[repr(align(128))]
struct Slot {
    taken: AtomicBool,
    returned: AtomicPtr<Block>,
    heap: UnsafeCell<Heap>,
}

// SAFETY: `heap` is used only by the thread that has set `taken` (`claim`), or, for the first slot,
// by the thread that holds `SHARED`.
unsafe impl Sync for Slot {}

static SLOTS: [Slot; HEAPS] = [const {
    Slot {
        taken: AtomicBool::new(false),
        returned: AtomicPtr::new(null_mut()),
        heap: UnsafeCell::new(Heap { open: [null_mut(); CLASSES], empty: null_mut(), empties: 0 }),
    }
}; HEAPS];

// The two locks allocate nothing: on Windows a `Mutex` is one word, and waiting for it is a call.

/// Held to use the first heap, which is that of threads with none of their own.
static SHARED: Mutex<()> = Mutex::new(());

/// The empty pages no heap has: the first of a list.
struct Spare(*mut Page);

// SAFETY: the pages in it are in no heap, so whoever holds the lock on it is alone with them.
unsafe impl Send for Spare {}

static SPARE: Mutex<Spare> = Mutex::new(Spare(null_mut()));

/// A thread that has not asked for a block yet, and one that has no heap of its own: it is ending, or
/// came when none was left.
const NEW: usize = usize::MAX;
const NONE: usize = usize::MAX - 1;

/// Hands this thread's heap, when the thread ends, to the next that begins.
struct Leave;

impl Drop for Leave {
    fn drop(&mut self) {
        let mine = MINE.replace(NONE);
        if mine < HEAPS {
            // What this thread did to the heap is seen by the one that takes it.
            SLOTS[mine].taken.store(false, Ordering::Release);
        }
    }
}

thread_local! {
    /// The number of this thread's heap.
    static MINE: Cell<usize> = const { Cell::new(NEW) };
    /// Apart from `MINE`, which is then read with no check of whether it is still there. An allocator
    /// may have one that is dropped (`GlobalAlloc`, "Re-entrance").
    static LEAVE: Leave = const { Leave };
}

/// A heap for this thread: the first nobody has, so that the ones already grown are used again.
#[cold]
fn claim() -> usize {
    let mine = if LEAVE.try_with(|_| ()).is_ok() {
        (1..HEAPS).find(|&i| !SLOTS[i].taken.swap(true, Ordering::Acquire)).unwrap_or(NONE)
    } else {
        NONE
    };
    MINE.set(mine);
    mine
}

/// `work` with this thread's heap and its number.
#[inline]
fn with_heap<R>(work: impl FnOnce(usize, &mut Heap) -> R) -> R {
    let mut mine = MINE.get();
    if mine == NEW {
        mine = claim();
    }
    if mine < HEAPS {
        // SAFETY: this thread took the slot, and `work` never comes back here: nothing below allocates.
        return work(mine, unsafe { &mut *SLOTS[mine].heap.get() });
    }
    let _held = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the lock is held.
    work(0, unsafe { &mut *SLOTS[0].heap.get() })
}

impl Heap {
    /// Put `page` first among those of its class with a block to give.
    ///
    /// # Safety
    /// `page` is this heap's and is not among them.
    unsafe fn open(&mut self, page: *mut Page) {
        unsafe {
            let first = &mut self.open[(*page).class];
            (*page).next = *first;
            (*page).prev = null_mut();
            (*page).open = true;
            if !first.is_null() {
                (**first).prev = page;
            }
            *first = page;
        }
    }

    /// Take `page` from among those with a block to give.
    ///
    /// # Safety
    /// `page` is this heap's and is among them.
    unsafe fn close(&mut self, page: *mut Page) {
        unsafe {
            let (next, prev) = ((*page).next, (*page).prev);
            if !next.is_null() {
                (*next).prev = prev;
            }
            if prev.is_null() {
                self.open[(*page).class] = next;
            } else {
                (*prev).next = next;
            }
            (*page).open = false;
        }
    }

    /// Room for a block of a class, or null.
    #[inline]
    fn give(&mut self, me: usize, class: usize, room: usize) -> *mut u8 {
        // SAFETY: a page among the open ones is this heap's and has a block to give: one given back, or
        // one never given out, which lies whole before the page's end.
        unsafe {
            if self.open[class].is_null() && !self.more(me, class, room) {
                return null_mut();
            }
            let page = self.open[class];
            let block = (*page).free;
            let given = if block.is_null() {
                let fresh = (*page).fresh;
                (*page).fresh += room;
                page.with_addr(fresh).cast()
            } else {
                (*page).free = (*block).next;
                block.cast()
            };
            (*page).used += 1;
            if (*page).free.is_null() && (*page).fresh + room > (*page).end {
                self.close(page);
            }
            given
        }
    }

    /// Have `block` back.
    ///
    /// # Safety
    /// `block` came from this heap and nothing uses it.
    #[inline]
    unsafe fn take_back(&mut self, block: *mut Block) {
        unsafe {
            let page = page_of(block.cast());
            debug_assert!((*page).used > 0 && ((*page).end - block.addr()).is_multiple_of((*page).room) && block.addr() < (*page).fresh, "no block of this heap");
            (*block).next = (*page).free;
            (*page).free = block;
            (*page).used -= 1;
            if !(*page).open {
                self.open(page);
            }
            if (*page).used == 0 {
                self.emptied(page);
            }
        }
    }

    /// `page` has no block in use: let it serve any size, unless it is the only one open for its own,
    /// which would then be asked for again at once.
    ///
    /// # Safety
    /// `page` is this heap's, is open and has no block in use.
    #[cold]
    unsafe fn emptied(&mut self, page: *mut Page) {
        unsafe {
            if (*page).next.is_null() && (*page).prev.is_null() {
                return;
            }
            self.close(page);
            if self.empties < KEPT {
                (*page).next = self.empty;
                self.empty = page;
                self.empties += 1;
            } else {
                let mut spare = spare();
                (*page).next = spare.0;
                spare.0 = page;
            }
        }
    }

    /// Have back what other threads freed.
    ///
    /// # Safety
    /// This is the heap in slot `me`.
    unsafe fn collect(&mut self, me: usize) {
        unsafe {
            let mut block = SLOTS[me].returned.swap(null_mut(), Ordering::Acquire);
            while !block.is_null() {
                let next = (*block).next;
                self.take_back(block);
                block = next;
            }
        }
    }

    /// Let every page with no block in use go to the ones no heap has.
    ///
    /// # Safety
    /// This is the heap in slot `me`.
    unsafe fn rest(&mut self, me: usize) {
        unsafe {
            self.collect(me);
            for class in 0..CLASSES {
                // An empty page is open only where it is the one for its size (`emptied`).
                let page = self.open[class];
                if !page.is_null() && (*page).used == 0 {
                    self.close(page);
                    (*page).next = self.empty;
                    self.empty = page;
                }
            }
            let mut spare = spare();
            while !self.empty.is_null() {
                let page = self.empty;
                self.empty = (*page).next;
                (*page).next = spare.0;
                spare.0 = page;
            }
            self.empties = 0;
        }
    }

    /// See that a page is open for `class`: by having back what other threads freed, or with an empty
    /// page, this heap's own before another. False when no memory can be had.
    ///
    /// # Safety
    /// This is the heap in slot `me`.
    #[cold]
    unsafe fn more(&mut self, me: usize, class: usize, room: usize) -> bool {
        unsafe {
            self.collect(me);
            if !self.open[class].is_null() {
                return true;
            }
            let mut page = self.empty;
            if page.is_null() {
                page = spare_page();
                if page.is_null() {
                    return false;
                }
            } else {
                self.empty = (*page).next;
                self.empties -= 1;
            }
            let end = page.addr() + PAGE;
            // The blocks lie against the page's end, so that where one starts can be checked.
            let fresh = end - (PAGE - size_of::<Page>()) / room * room;
            page.write(Page { free: null_mut(), fresh, end, room, class, used: 0, heap: me, open: false, next: null_mut(), prev: null_mut() });
            self.open(page);
            true
        }
    }
}

/// A page nobody has, its contents anything, or null.
fn spare_page() -> *mut Page {
    {
        let mut spare = spare();
        let page = spare.0;
        if !page.is_null() {
            // SAFETY: a page in the list is nobody's, and was a page before.
            spare.0 = unsafe { (*page).next };
            return page;
        }
    }
    memory::pages(PAGE).cast()
}

fn spare() -> MutexGuard<'static, Spare> {
    SPARE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Give Windows back the pages with no block in use, but those of other threads now running. For a
/// process with nothing to do for a while: getting them again takes longer than keeping them.
pub(crate) fn rest() {
    let mine = MINE.get();
    for (i, slot) in SLOTS.iter().enumerate() {
        if i == mine {
            // SAFETY: it is this thread's heap, with its own number.
            with_heap(|me, heap| unsafe { heap.rest(me) });
        } else if i == 0 {
            let _held = SHARED.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: the lock is held.
            unsafe { (*slot.heap.get()).rest(0) };
        } else if !slot.taken.swap(true, Ordering::Acquire) {
            // SAFETY: this thread took the slot just now.
            unsafe { (*slot.heap.get()).rest(i) };
            slot.taken.store(false, Ordering::Release);
        }
    }
    let mut page = std::mem::replace(&mut spare().0, null_mut());
    while !page.is_null() {
        // SAFETY: the page is in no heap and no longer in the list, and was asked for as one.
        unsafe {
            let next = (*page).next;
            memory::free_pages(page.cast(), PAGE);
            page = next;
        }
    }
}

/// Give `block` back to the heap it came from, which is not this thread's.
///
/// # Safety
/// `block` came from the heap in slot `heap` and nothing uses it.
#[cold]
unsafe fn give_back(heap: usize, block: *mut Block) {
    let returned = &SLOTS[heap].returned;
    let mut first = returned.load(Ordering::Relaxed);
    loop {
        unsafe { (*block).next = first };
        // Whoever has them back sees what was written to the block.
        match returned.compare_exchange_weak(first, block, Ordering::Release, Ordering::Relaxed) {
            Ok(_) => return,
            Err(now) => first = now,
        }
    }
}

/// Whether a block is ours to give, not one asked of Windows on its own.
#[inline]
fn is_small(layout: Layout) -> bool {
    layout.size() <= MOST && layout.align() <= ALIGN
}

struct Heaps;

#[global_allocator]
static HEAPS_OF_ALL: Heaps = Heaps;

// SAFETY: a block given has room for its size, aligned to 16 or as asked, and is no part of another:
// a page's blocks are apart, and one given out is in no list until it is freed. Nothing here panics
// in a release build, and nothing allocates through this.
unsafe impl GlobalAlloc for Heaps {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !is_small(layout) {
            return memory::large(layout, || unsafe { System.alloc(layout) });
        }
        let (class, room) = class(layout.size());
        with_heap(|me, heap| heap.give(me, class, room))
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if !is_small(layout) {
            // New memory from Windows is zero already.
            return memory::large(layout, || unsafe { System.alloc_zeroed(layout) });
        }
        let block = unsafe { self.alloc(layout) };
        if !block.is_null() {
            unsafe { block.write_bytes(0, layout.size()) };
        }
        block
    }

    #[inline]
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if !is_small(layout) {
            unsafe { System.dealloc(block, layout) };
            return memory::gave_back(layout.size());
        }
        // SAFETY: the block is in use, so its page is a page and stays its heap's.
        let heap = unsafe { (*page_of(block)).heap };
        if MINE.get() == heap {
            // SAFETY: the block's heap is this thread's own.
            unsafe { (*SLOTS[heap].heap.get()).take_back(block.cast()) };
        } else {
            unsafe { give_back(heap, block.cast()) };
        }
    }

    #[inline]
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller sees to it that `size`, rounded up to the alignment, does not overflow.
        let new = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        match (is_small(layout), is_small(new)) {
            (true, true) if class(layout.size()).0 == class(size).0 => return block,
            (false, false) => {
                let moved = memory::large(new, || unsafe { System.realloc(block, layout, size) });
                if !moved.is_null() {
                    memory::gave_back(layout.size());
                }
                return moved;
            }
            _ => {}
        }
        unsafe {
            let moved = self.alloc(new);
            if !moved.is_null() {
                std::ptr::copy_nonoverlapping(block, moved, layout.size().min(size));
                self.dealloc(block, layout);
            }
            moved
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_has_room_and_little_more() {
        let mut last = (0, 16);
        for size in 0..=MOST {
            let (c, room) = class(size);
            assert!(room >= size && room.is_multiple_of(ALIGN));
            assert!(size <= 128 || room - size < size / 8 + 1, "{size} bytes are given {room}");
            assert!((c, room) == last || (c == last.0 + 1 && room > last.1), "classes go up one by one");
            last = (c, room);
        }
        assert_eq!(last, (CLASSES - 1, MOST));
        assert!((PAGE - size_of::<Page>()) / MOST >= 7);
    }

    /// Blocks made, grown and freed at random by threads that hand them to one another: each still
    /// holds what was put in it, so no two were ever the same memory.
    #[test]
    fn blocks_are_apart_whoever_frees_them() {
        type Held = Vec<(Vec<u8>, u8)>;
        let right = |held: &Held| held.iter().all(|(bytes, tag)| bytes.iter().all(|b| b == tag));
        // More threads in turn than at once, so that heaps pass from one to the next.
        for round in 0..12u64 {
            let (give, take) = std::sync::mpsc::channel::<Held>();
            let take = Mutex::new(take);
            std::thread::scope(|scope| {
                for t in 0..8 {
                    let (give, take) = (give.clone(), &take);
                    scope.spawn(move || {
                        let mut random = round * 1000 + t;
                        let mut held = Held::new();
                        for step in 0..12_000 {
                            random = random.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                            let size = (random >> 40) as usize % if step % 9 == 0 { 3 * MOST } else { 300 };
                            let tag = (random >> 33) as u8;
                            let at = size % held.len().max(1);
                            match (random >> 60) % 4 {
                                0 => held.push((vec![tag; size], tag)),
                                1 => {
                                    let mut zeroed = vec![0u8; size];
                                    assert!(zeroed.iter().all(|&b| b == 0));
                                    zeroed.fill(tag);
                                    held.push((zeroed, tag));
                                }
                                2 if !held.is_empty() => {
                                    let (bytes, tag) = &mut held[at];
                                    let to = if size.is_multiple_of(2) { bytes.len() + size } else { bytes.len() / 2 };
                                    bytes.resize(to, *tag);
                                    bytes.shrink_to_fit();
                                }
                                _ if !held.is_empty() => assert!(right(&vec![held.swap_remove(at)])),
                                _ => {}
                            }
                            if step % 1000 == 999 {
                                assert!(right(&held));
                                let _ = give.send(std::mem::take(&mut held));
                                if let Ok(others) = take.lock().unwrap().try_recv() {
                                    held = others;
                                }
                            }
                        }
                    });
                }
            });
            drop(give);
            assert!(take.into_inner().unwrap().iter().all(|held| right(&held)));
        }
    }

    /// One thread makes and another frees, a hundred times over: the memory is used again. In a process of
    /// its own: the pages no heap has are everyone's, and the tests beside this one would change them for
    /// others (BUG 729).
    #[test]
    fn what_another_thread_frees_is_used_again() {
        const ALONE: &str = "STRATA_TEST_HEAP_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let test = "heap::tests::what_another_thread_frees_is_used_again";
            let run = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", test]).env(ALONE, "1").output().unwrap();
            let said = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        let mut pages = std::collections::HashSet::new();
        for _ in 0..100 {
            let made: Vec<Box<[u8; 5000]>> = (0..200).map(|_| Box::new([1; 5000])).collect();
            pages.extend(made.iter().map(|b| page_of(b.as_ptr().cast_mut()).addr()));
            std::thread::spawn(move || drop(made)).join().unwrap();
        }
        // 200 blocks of 5,120 bytes are 17 pages. Ones freed are had back when a page runs out.
        assert!(pages.len() <= 3 * 17 + KEPT, "{} pages", pages.len());
    }

    /// Freed here, and by a thread that has ended, most of it goes back to Windows; what is still held stays.
    #[test]
    fn a_rest_gives_back_what_is_free() {
        const BLOCKS: usize = 1 << 16;
        let _alone = memory::tests::MUCH.lock().unwrap_or_else(|e| e.into_inner());
        let made = || -> Vec<Box<[u8; 4096]>> { (0..BLOCKS).map(|i| Box::new([i as u8; 4096])).collect() };
        let (here, there) = (made(), std::thread::spawn(made).join().unwrap());
        let held: Vec<_> = here.iter().step_by(1000).cloned().collect();
        let before = memory::taken();
        drop((here, there));
        rest();
        // The tests beside this one take and give back far less than half of these 512 MB.
        assert!(memory::taken() + (BLOCKS * 4096) as u64 <= before, "{} MB, then {} MB", before >> 20, memory::taken() >> 20);
        assert!(held.iter().zip((0..BLOCKS).step_by(1000)).all(|(block, i)| block.iter().all(|&b| b == i as u8)));
        assert!(made().iter().enumerate().all(|(i, block)| block[4095] == i as u8));
    }

    #[test]
    fn an_alignment_past_ours_is_met() {
        for align in [32, 64, 4096, 1 << 17] {
            let layout = Layout::from_size_align(100, align).unwrap();
            // SAFETY: the layout is not empty, and each block is grown and freed with the one it has.
            unsafe {
                let block = std::alloc::alloc(layout);
                block.write_bytes(7, 100);
                let grown = std::alloc::realloc(block, layout, 3 * MOST);
                assert!(grown.addr().is_multiple_of(align) && (0..100).all(|i| *grown.add(i) == 7));
                std::alloc::dealloc(grown, Layout::from_size_align(3 * MOST, align).unwrap());
            }
        }
    }

    /// More threads at once than there are heaps: the rest share one.
    #[test]
    fn threads_past_the_last_heap_share_one() {
        let all = std::sync::Barrier::new(HEAPS + 20);
        std::thread::scope(|scope| {
            for t in 0..HEAPS + 20 {
                let all = &all;
                std::thread::Builder::new()
                    .stack_size(1 << 16)
                    .spawn_scoped(scope, move || {
                        let mine: Vec<String> = (0..200).map(|i| format!("{t} {i}")).collect();
                        all.wait();
                        let more: Vec<String> = (0..200).map(|i| format!("{t} {i}")).collect();
                        assert_eq!(mine, more);
                    })
                    .unwrap();
            }
        });
    }
}
