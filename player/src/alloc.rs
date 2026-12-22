//! The allocator: the main thread has pages of its own for small blocks, each with blocks of one size.
//!
//! The standard one takes a lock for every block, and its barriers are slow on the console. Nearly all of the blocks are
//! small and the main thread's, thousands a frame, and Ruffle's collector frees them by the ten thousand. A page that's
//! empty goes back, so what they took is there for large blocks again.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, UnsafeCell};
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering::*};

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
        let Some(n) = class(l) else { return unsafe { System.alloc(l) } };
        if KEEPS.get() {
            let p = unsafe { (*HEAP.0.get()).alloc(n) };
            if !p.is_null() {
                return p;
            }
        }
        unsafe { System.alloc(whole(n)) }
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
            return unsafe { System.alloc_zeroed(l) };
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
            (None, None) => unsafe { System.realloc(p, l, size) },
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
