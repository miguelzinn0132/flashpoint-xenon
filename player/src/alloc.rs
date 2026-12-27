//! The allocator: the main thread has pages of its own for small blocks, each with blocks of one size.
//!
//! The standard one takes a lock for every block, and its barriers are slow on the console. Nearly all of the blocks are
//! small and the main thread's, thousands a frame, and Ruffle's collector frees them by the ten thousand. A page that's
//! empty goes back, so what they took is there for large blocks again.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, UnsafeCell};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering::*};

#[link(wasm_import_module = "fx")]
unsafe extern "C" {
    fn release(at: *mut u8, bytes: usize) -> usize;
    fn retake(at: *mut u8, bytes: usize) -> u32;
    /// 1: the memory doesn't grow, for any thread, till 0.
    fn hold_growth(held: u32);
}

/// Parcels: free memory a game left, held as blocks so nothing writes in them, their pages given back to the console.
/// The game's memory only grows, so without this a game after a large one has but what that one left for textures
/// (Zombotron after Bloons TD 5, 80 MB of the console's 512). Where a block can't be had, they come back, one by one.
struct Parcel {
    at: AtomicUsize,
    bytes: AtomicUsize,
    released: AtomicUsize,
}
const PARCELS: usize = 512;
static PARCEL: [Parcel; PARCELS] =
    [const { Parcel { at: AtomicUsize::new(0), bytes: AtomicUsize::new(0), released: AtomicUsize::new(0) } }; PARCELS];
static PARCELS_HELD: AtomicUsize = AtomicUsize::new(0);
static PARKING: AtomicBool = AtomicBool::new(false);
static PARKED: AtomicUsize = AtomicUsize::new(0);

fn lock() {
    while PARKING.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
        std::hint::spin_loop();
    }
}
fn unlock() {
    PARKING.store(false, Release);
}
fn parcel_layout(bytes: usize) -> Layout {
    // Aligned to 8, no more: past that the standard allocator's realloc makes a new block and copies (Rust's
    // realloc_fallback), which for a parcel would read pages given back. dlmalloc's own shrinks one where it is.
    // SAFETY: as in whole_page.
    unsafe { Layout::from_size_align_unchecked(bytes, 8) }
}
/// The memory given back.
pub fn parked() -> usize {
    PARKED.load(Relaxed)
}
/// The largest parcel; each size after is half the one before, down to the smallest.
const LARGEST: usize = 256 << 20;
const SMALLEST: usize = 256 << 10;
/// Holds free memory as parcels and gives their pages back, but none that the game's memory would grow for. A large
/// free stretch is one parcel, or a few side by side, so that a large block can be had from it again (`unpark_span`).
pub fn park() {
    lock();
    // Trying for a size there's no stretch for mustn't grow the memory.
    unsafe { hold_growth(1) };
    let mut held = PARCELS_HELD.load(Relaxed);
    let mut bytes = LARGEST;
    while bytes >= SMALLEST {
        while held < PARCELS {
            let before = std::arch::wasm32::memory_size::<0>();
            let p = unsafe { System.alloc(parcel_layout(bytes)) };
            if p.is_null() {
                break;
            }
            if std::arch::wasm32::memory_size::<0>() != before {
                unsafe { System.dealloc(p, parcel_layout(bytes)) };
                break;
            }
            let released = unsafe { release(p, bytes) };
            let c = &PARCEL[held];
            c.at.store(p as usize, Relaxed);
            c.bytes.store(bytes, Relaxed);
            c.released.store(released, Relaxed);
            PARKED.fetch_add(released, Relaxed);
            held += 1;
        }
        bytes /= 2;
    }
    PARCELS_HELD.store(held, Relaxed);
    unsafe { hold_growth(0) };
    unlock();
}
/// Forgets parcel `n`, keeping the others' order.
fn forget(n: usize) {
    let held = PARCELS_HELD.load(Relaxed);
    for k in n..held - 1 {
        let (to, from) = (&PARCEL[k], &PARCEL[k + 1]);
        to.at.store(from.at.load(Relaxed), Relaxed);
        to.bytes.store(from.bytes.load(Relaxed), Relaxed);
        to.released.store(from.released.load(Relaxed), Relaxed);
    }
    PARCELS_HELD.store(held - 1, Relaxed);
}
/// What's between two blocks side by side: the standard allocator's own data on the second.
const BETWEEN: usize = 64;
/// More than a block asks for, for its alignment and the allocator's own data.
const SLACK: usize = 128 << 10;
/// Parcels back for one block of `need` bytes, as one free stretch: the end of one parcel and all of those just after
/// it, side by side, the fewest bytes that make it. False if no parcels make one, or the console hasn't room for them.
/// Infiltrating the Airship and Sierra 7 failed for some 38 MB each, after other games, with parcels of 16 MB.
fn unpark_span(need: usize) -> bool {
    let held = PARCELS_HELD.load(Relaxed);
    let at = |n: usize| PARCEL[n].at.load(Relaxed);
    let bytes = |n: usize| PARCEL[n].bytes.load(Relaxed);
    // The parcels by address, sorted where they are: nothing here may take memory.
    let mut order = [0u16; PARCELS];
    for n in 0..held {
        let mut k = n;
        while k > 0 && at(order[k - 1] as usize) > at(n) {
            order[k] = order[k - 1];
            k -= 1;
        }
        order[k] = n as u16;
    }
    // The best: (bytes taken back, first's place in `order`, last's place, bytes of the first's end).
    let mut best: Option<(usize, usize, usize, usize)> = None;
    let want = need + SLACK;
    for last in 0..held {
        let (mut whole, mut first) = (0, last);
        loop {
            let b = bytes(order[first] as usize);
            let rest = want - whole;
            let cost = if b >= rest + 2 * PAGE { whole + rest } else if b >= rest { whole + b } else { usize::MAX };
            if cost != usize::MAX {
                if best.is_none_or(|(c, ..)| cost < c) {
                    best = Some((cost, first, last, rest.min(b)));
                }
                break;
            }
            whole += b;
            // The next to the left must end where this one starts.
            if first == 0 {
                break;
            }
            let left = order[first - 1] as usize;
            if at(order[first] as usize) - (at(left) + bytes(left)) > BETWEEN {
                break;
            }
            first -= 1;
        }
    }
    let Some((_, first, last, end)) = best else { return false };
    // Its pages back: the first's end, then the others whole. If the console hasn't room, those taken go back again.
    let head = order[first] as usize;
    let partial = end + 2 * PAGE <= bytes(head);
    let cut = if partial { (at(head) + bytes(head) - end).next_multiple_of(PAGE) - PAGE } else { at(head) };
    let ranges = |k: usize| -> (usize, usize) {
        let n = order[k] as usize;
        // From the page before the cut, as the allocator writes the free end's own data just before it.
        if k == first && partial { (cut - PAGE, at(n) + bytes(n) - (cut - PAGE)) } else { (at(n), bytes(n)) }
    };
    for k in first..=last {
        let (p, b) = ranges(k);
        if unsafe { retake(p as *mut u8, b) } == 0 {
            for j in first..k {
                let (p, b) = ranges(j);
                unsafe { release(p as *mut u8, b) };
            }
            return false;
        }
    }
    // Then to the allocator, which joins them: the first made shorter where it is, or freed, and the others freed.
    let mut gone = [0u16; PARCELS];
    let mut count = 0;
    for k in first..=last {
        let n = order[k] as usize;
        let (p, b, released) = (at(n) as *mut u8, bytes(n), PARCEL[n].released.load(Relaxed));
        if k == first && partial {
            let keep = cut - at(n);
            let q = unsafe { System.realloc(p, parcel_layout(b), keep) };
            assert!(q == p, "a parcel moved as it shrank");
            let back = released.min(b - keep + PAGE);
            PARKED.fetch_sub(back, Relaxed);
            PARCEL[n].released.store(released - back, Relaxed);
            PARCEL[n].bytes.store(keep, Relaxed);
        } else {
            PARKED.fetch_sub(released, Relaxed);
            unsafe { System.dealloc(p, parcel_layout(b)) };
            gone[count] = n as u16;
            count += 1;
        }
    }
    // Forgotten from the highest place down, so the places of those still to go stay as they were.
    gone[..count].sort_unstable_by(|a, b| b.cmp(a));
    for &n in &gone[..count] {
        forget(n as usize);
    }
    true
}
/// What of a parcel comes back when there's no room for all of it.
const PIECE: usize = 1 << 20;
/// One parcel back to the allocator, or its last `PIECE` if the console hasn't room for all of it: false if there's
/// none, or no room even for that. Taking back only whole ones, Bloons TD 5 after Dino Run failed for 68 bytes, with
/// only 16 MB parcels left and 30 MB free, which the host keeps 24 of.
fn unpark_last() -> bool {
    let held = PARCELS_HELD.load(Relaxed);
    let mut done = false;
    if held > 0 {
        let c = &PARCEL[held - 1];
        let (p, bytes) = (c.at.load(Relaxed) as *mut u8, c.bytes.load(Relaxed));
        if unsafe { retake(p, bytes) } != 0 {
            PARKED.fetch_sub(c.released.load(Relaxed), Relaxed);
            PARCELS_HELD.store(held - 1, Relaxed);
            unsafe { System.dealloc(p, parcel_layout(bytes)) };
            done = true;
        } else if bytes > 2 * PIECE
            && let end = p as usize + bytes
            // The cut, on a page's start: the host takes back whole pages within what it's given. The page before
            // comes back too, as dlmalloc writes the free end's own data just before the cut.
            && let cut = (end - PIECE).next_multiple_of(1 << 16)
            && unsafe { retake((cut - (1 << 16)) as *mut u8, end - (cut - (1 << 16))) } != 0
        {
            // A block made smaller stays where it is (dlmalloc's realloc); its end goes to the free blocks. It isn't
            // copied, which would read pages given back.
            let q = unsafe { System.realloc(p, parcel_layout(bytes), cut - p as usize) };
            assert!(q == p, "a parcel moved as it shrank");
            let released = c.released.load(Relaxed);
            let back = released.min(end - (cut - (1 << 16)));
            PARKED.fetch_sub(back, Relaxed);
            c.released.store(released - back, Relaxed);
            c.bytes.store(cut - p as usize, Relaxed);
            done = true;
        }
    }
    done
}
/// Parcels back for a block of `need` bytes: a large one gets a stretch of its size (the last parcel wouldn't do, and
/// its pages would be taken for nothing), a small one the last parcel or its end.
fn unpark(need: usize) -> bool {
    lock();
    let done = if need > PIECE { unpark_span(need) } else { unpark_last() };
    unlock();
    done
}
/// What `get` gives, with parcels back for a block of `need` bytes till it gives something or there are none.
#[inline]
fn with_parcels(need: usize, mut get: impl FnMut() -> *mut u8) -> *mut u8 {
    let mut p = get();
    while p.is_null() && PARCELS_HELD.load(Relaxed) > 0 && unpark(need) {
        p = get();
    }
    p
}

const STEP: usize = 16;
const CLASSES: usize = 32;
const PAGE: usize = 1 << 16;
/// What it has of that: the standard one's own data about the next block goes just after it, and then that can be the
/// next page. With all of it they'd be apart by another page's size.
const WHOLE: usize = PAGE - 16;
/// How many empty pages are kept for later.
const SPARE: usize = 16;

/// What a page starts with. Its blocks come after that; a free one's first bytes are the next one's address.
#[repr(C, align(16))]
struct Page {
    free: *mut u8,
    /// How many blocks are in use, how many ever were, and how many there are.
    used: u32,
    begun: u32,
    most: u32,
    class: u32,
    /// Whether it's in the list of its class: of those with a free block.
    listed: bool,
    next: *mut Page,
    previous: *mut Page,
}
const START: usize = size_of::<Page>();

struct Heap {
    open: [*mut Page; CLASSES],
    spare: [*mut Page; SPARE],
    spares: usize,
}
struct Main(UnsafeCell<Heap>);
// SAFETY: only the thread that has `KEEPS` uses it, and there's but one.
unsafe impl Sync for Main {}
static HEAP: Main = Main(UnsafeCell::new(Heap { open: [ptr::null_mut(); CLASSES], spare: [ptr::null_mut(); SPARE], spares: 0 }));

/// Each page's address, at its number's place. Where another's is already, a page can't be used.
static PAGES: [AtomicUsize; 8192] = [const { AtomicUsize::new(0) }; 8192];
/// Blocks of those pages that other threads freed.
static ELSEWHERE: AtomicPtr<u8> = AtomicPtr::new(ptr::null_mut());

thread_local!(static KEEPS: Cell<bool> = const { Cell::new(false) });
/// From now on this thread has pages. It must be the only one that ever calls this.
pub fn keep_blocks() {
    KEEPS.set(true);
}

fn place(page: usize) -> &'static AtomicUsize {
    &PAGES[page / PAGE % PAGES.len()]
}
/// The page that a block is of, if it's in one.
#[inline]
fn page_of(p: *mut u8) -> Option<*mut Page> {
    let page = p.addr() & !(PAGE - 1);
    (place(page).load(Relaxed) == page).then(|| p.map_addr(|_| page).cast())
}

impl Heap {
    /// # Safety
    /// As for `Main`; the page is one of its own.
    unsafe fn list(&mut self, page: *mut Page) {
        unsafe {
            // After the first, which is in the cache.
            let first = &mut self.open[(*page).class as usize];
            (*page).listed = true;
            if first.is_null() {
                (*page).next = ptr::null_mut();
                (*page).previous = ptr::null_mut();
                *first = page;
            } else {
                (*page).next = (**first).next;
                (*page).previous = *first;
                if !(**first).next.is_null() {
                    (*(**first).next).previous = page;
                }
                (**first).next = page;
            }
        }
    }
    unsafe fn unlist(&mut self, page: *mut Page) {
        unsafe {
            (*page).listed = false;
            if (*page).previous.is_null() {
                self.open[(*page).class as usize] = (*page).next;
            } else {
                (*(*page).previous).next = (*page).next;
            }
            if !(*page).next.is_null() {
                (*(*page).next).previous = (*page).previous;
            }
        }
    }
    /// A page with room for a class that has none.
    #[cold]
    unsafe fn open(&mut self, class: usize) -> *mut Page {
        unsafe {
            let mut p = ELSEWHERE.swap(ptr::null_mut(), Acquire);
            while !p.is_null() {
                let next = p.cast::<*mut u8>().read();
                self.free(p, page_of(p).expect("it's in a page"));
                p = next;
            }
            if !self.open[class].is_null() {
                return self.open[class];
            }
            let page: *mut Page = if self.spares > 0 {
                self.spares -= 1;
                self.spare[self.spares]
            } else {
                let page = System.alloc(whole_page());
                if page.is_null() || place(page.addr()).load(Relaxed) != 0 {
                    if !page.is_null() {
                        System.dealloc(page, whole_page());
                    }
                    return ptr::null_mut();
                }
                place(page.addr()).store(page.addr(), Release);
                page.cast()
            };
            let most = (WHOLE - START) / ((class + 1) * STEP);
            page.write(Page {
                free: ptr::null_mut(),
                used: 0,
                begun: 0,
                most: most as u32,
                class: class as u32,
                listed: false,
                next: ptr::null_mut(),
                previous: ptr::null_mut(),
            });
            self.list(page);
            page
        }
    }
    #[inline]
    unsafe fn alloc(&mut self, class: usize) -> *mut u8 {
        unsafe {
            let mut page = self.open[class];
            if page.is_null() {
                page = self.open(class);
                if page.is_null() {
                    return ptr::null_mut();
                }
            }
            let page = &mut *page;
            let mut p = page.free;
            if p.is_null() {
                p = ptr::from_mut(page).cast::<u8>().add(START + page.begun as usize * (class + 1) * STEP);
                page.begun += 1;
            } else {
                page.free = p.cast::<*mut u8>().read();
            }
            page.used += 1;
            if page.used == page.most {
                self.unlist(page);
            }
            p
        }
    }
    #[inline]
    unsafe fn free(&mut self, p: *mut u8, page: *mut Page) {
        unsafe {
            p.cast::<*mut u8>().write((*page).free);
            (*page).free = p;
            (*page).used -= 1;
            if !(*page).listed {
                self.list(page);
            } else if (*page).used == 0 && self.open[(*page).class as usize] != page {
                self.close(page);
            }
        }
    }
    #[cold]
    unsafe fn close(&mut self, page: *mut Page) {
        unsafe {
            self.unlist(page);
            if self.spares < SPARE {
                self.spare[self.spares] = page;
                self.spares += 1;
            } else {
                place(page.addr()).store(0, Relaxed);
                System.dealloc(page.cast(), whole_page());
            }
        }
    }
}

pub struct Blocks;

/// A small block's class. Those are always allocated at their class's size, as any thread may free them.
#[inline]
fn class(l: Layout) -> Option<usize> {
    (l.size() <= STEP * CLASSES && l.size() > 0 && l.align() <= 8).then(|| (l.size() - 1) / STEP)
}
#[inline]
fn whole(class: usize) -> Layout {
    // SAFETY: the alignment is a power of two, and the size far from the limit.
    unsafe { Layout::from_size_align_unchecked((class + 1) * STEP, 8) }
}
fn whole_page() -> Layout {
    // SAFETY: as above.
    unsafe { Layout::from_size_align_unchecked(WHOLE, PAGE) }
}

// SAFETY: blocks are the system's, or parts of its pages that nothing else has, and of at least the size asked for.
unsafe impl GlobalAlloc for Blocks {
    #[inline]
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let Some(n) = class(l) else { return with_parcels(l.size(), || unsafe { System.alloc(l) }) };
        if KEEPS.get() {
            let p = unsafe { (*HEAP.0.get()).alloc(n) };
            if !p.is_null() {
                return p;
            }
        }
        with_parcels(WHOLE, || unsafe { System.alloc(whole(n)) })
    }
    #[inline]
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        let Some(n) = class(l) else { return unsafe { System.dealloc(p, l) } };
        let Some(page) = page_of(p) else { return unsafe { System.dealloc(p, whole(n)) } };
        if KEEPS.get() {
            return unsafe { (*HEAP.0.get()).free(p, page) };
        }
        let mut next = ELSEWHERE.load(Relaxed);
        loop {
            unsafe { p.cast::<*mut u8>().write(next) };
            match ELSEWHERE.compare_exchange_weak(next, p, Release, Relaxed) {
                Ok(_) => return,
                Err(now) => next = now,
            }
        }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if class(l).is_none() {
            return with_parcels(l.size(), || unsafe { System.alloc_zeroed(l) });
        }
        let p = unsafe { self.alloc(l) };
        if !p.is_null() {
            unsafe { p.write_bytes(0, l.size()) };
        }
        p
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller promises a valid size for the alignment.
        let to = unsafe { Layout::from_size_align_unchecked(size, l.align()) };
        match (class(l), class(to)) {
            (None, None) => with_parcels(size, || unsafe { System.realloc(p, l, size) }),
            (Some(a), Some(b)) if a == b => p,
            _ => {
                let new = unsafe { self.alloc(to) };
                if !new.is_null() {
                    unsafe { p.copy_to_nonoverlapping(new, l.size().min(size)) };
                    unsafe { self.dealloc(p, l) };
                }
                new
            }
        }
    }
}
