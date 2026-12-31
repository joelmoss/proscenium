//! Run via benchmarks/flyrail/trials/javascript/css.mjs. Never time the counting allocator.
use flyrail_js::css_trial;
use std::{hint::black_box, io::Read, time::Instant};

#[cfg(feature = "profile")]
mod allocations {
    use flyrail_js::css_trial::PARSED_BYTES;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    struct Counting;
    #[global_allocator]
    static ALLOCATOR: Counting = Counting;
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static BYTES: AtomicUsize = AtomicUsize::new(0);

    // SAFETY: forward every pointer, size and layout unchanged to System. Counting never allocates.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            CALLS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size(), Relaxed);
            unsafe { System.alloc(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            CALLS.fetch_add(1, Relaxed);
            BYTES.fetch_add(size, Relaxed);
            unsafe { System.realloc(ptr, layout, size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }
    pub fn take() -> [usize; 3] {
        [
            CALLS.swap(0, Relaxed),
            BYTES.swap(0, Relaxed),
            PARSED_BYTES.swap(0, Relaxed),
        ]
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap();
    let maps = args.next().unwrap() == "maps";
    let count: usize = args.next().unwrap().parse().unwrap();
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).unwrap();
    let transform = css_trial::transform(&path, &text, maps);
    for _ in 0..3 {
        black_box(transform());
    }
    #[cfg(feature = "profile")]
    allocations::take();
    let (css, map, js) = transform();
    #[cfg(feature = "profile")]
    let profile = allocations::take();
    #[cfg(not(feature = "profile"))]
    let profile: Option<[usize; 3]> = None;
    let start = Instant::now();
    for _ in 0..count {
        black_box(transform());
    }
    let ns = start.elapsed().as_nanos();
    let start = Instant::now();
    for _ in 0..count {
        black_box(css_trial::tokenize(&text));
    }
    let token_ns = start.elapsed().as_nanos();
    println!(
        "{}",
        serde_json::json!({"css":css, "map":map, "js":js, "ns":ns, "token_ns":token_ns, "profile":profile})
    );
}
