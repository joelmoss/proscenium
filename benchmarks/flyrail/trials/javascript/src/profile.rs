//! Only the profiling binary uses these clocks. One process builds one entry.
//! Durations are elapsed nanoseconds, not CPU time. A Rayon barrier separates batches.
use serde::Serialize;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use std::time::Instant;

pub struct Clock(Instant);

impl Clock {
    pub fn new() -> Self {
        Self(Instant::now())
    }

    fn lap(&mut self) -> u64 {
        let now = Instant::now();
        let ns = now.duration_since(self.0).as_nanos() as u64;
        self.0 = now;
        ns
    }

    pub fn record(&mut self, counter: &AtomicU64) {
        counter.fetch_add(self.lap(), Relaxed);
    }
}

macro_rules! counters {
    ($($name:ident),*) => { $(pub static $name: AtomicU64 = AtomicU64::new(0);)* };
}

counters!(
    CANONICALIZE,
    OPEN,
    READ,
    PARSE,
    RESOLVE,
    LOCAL_PRUNE,
    LOCAL_NAMES,
    MODULE_PRINT
);
counters!(
    DISCOVER,
    GRAPH,
    TRACE,
    PRUNE,
    MODULE_NAMES,
    EMIT,
    MAP,
    MAP_JSON,
    WRITE,
    TOTAL
);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Frontier {
    modules: usize,
    wall: u64,
    canonicalize: u64,
    open: u64,
    read: u64,
    parse: u64,
    resolve: u64,
    local_prune: u64,
    local_names: u64,
    module_print: u64,
}

static BATCHES: Mutex<Vec<Frontier>> = Mutex::new(Vec::new());

pub fn frontier(clock: &mut Clock, modules: usize) {
    // All workers have returned. Reset only here, never while a file is still in flight.
    let wall = clock.lap();
    BATCHES.lock().unwrap().push(Frontier {
        modules,
        wall,
        canonicalize: CANONICALIZE.swap(0, Relaxed),
        open: OPEN.swap(0, Relaxed),
        read: READ.swap(0, Relaxed),
        parse: PARSE.swap(0, Relaxed),
        resolve: RESOLVE.swap(0, Relaxed),
        local_prune: LOCAL_PRUNE.swap(0, Relaxed),
        local_names: LOCAL_NAMES.swap(0, Relaxed),
        module_print: MODULE_PRINT.swap(0, Relaxed),
    });
}

pub fn report() {
    let batches = BATCHES.lock().unwrap();
    let map = MAP.load(Relaxed);
    let report = serde_json::json!({
        "workers": rayon::current_num_threads(),
        "totalNs": TOTAL.load(Relaxed),
        "frontiersNs": *batches,
        "wallNs": {
            "parallel": batches.iter().map(|b| b.wall).sum::<u64>(),
            "discover": DISCOVER.load(Relaxed),
            "graph": GRAPH.load(Relaxed),
            "trace": TRACE.load(Relaxed),
            "prune": PRUNE.load(Relaxed),
            "moduleNames": MODULE_NAMES.load(Relaxed),
            "bundlePrint": EMIT.load(Relaxed),
            "map": map,
            "mapJson": MAP_JSON.load(Relaxed),
            "write": WRITE.load(Relaxed),
        }
    });
    println!("{report}");
}
