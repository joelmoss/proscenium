package main

/*
#include <stdlib.h>

struct Result {
	int success;
	char* response;
	char* contentHash;
	};
struct ResolveResult {
	int success;
	char* urlPath;
	char* absPath;
};
struct CompileResult {
	int success;
	char* messages;
};
*/
import "C"

import (
	"runtime"
	"runtime/metrics"
	"sync"
	"time"
	"unsafe"

	"joelmoss/proscenium/internal/builder"
	"joelmoss/proscenium/internal/resolver"
	"joelmoss/proscenium/internal/types"
)

// How long the library must go unused before it gives back its idle threads. Starting them again
// slows the next build, so this is long enough that steady traffic keeps them.
const threadReleaseDelay = 30 * time.Second

// After the first release, how long until the next tries again, and how long a collection's mark
// workers get to go idle before a release ends threads.
const (
	releaseRetryDelay = 5 * time.Second
	releaseSettle     = 50 * time.Millisecond
)

var (
	callsMu      sync.Mutex
	callsRunning int
	releaseTimer *time.Timer
	// Whether the timer is armed for a retry, which ends threads without collecting again.
	retryingRelease bool
	// When the timer is next due. A release that fired before then was waiting on callsMu while a
	// call re-armed the timer, and leaves the work to that timer.
	releaseDue time.Time
)

func callStarted() {
	callsMu.Lock()
	defer callsMu.Unlock()

	callsRunning++
}

func callFinished() {
	callsMu.Lock()
	defer callsMu.Unlock()

	callsRunning--
	if callsRunning > 0 {
		return
	}

	retryingRelease = false
	releaseDue = time.Now().Add(threadReleaseDelay)

	if releaseTimer == nil {
		releaseTimer = time.AfterFunc(threadReleaseDelay, releaseIdleThreads)
	} else {
		releaseTimer.Reset(threadReleaseDelay)
	}
}

// Go never ends a thread it has started, so each process that has used this library keeps about
// GOMAXPROCS idle threads for life, which on a large box exhausts a container's task limit across
// Puma's workers (#182). The one way to end a thread is documented on runtime.LockOSThread: a
// goroutine that exits while locked takes its thread with it.
//
// One at a time, each finishing before the next starts: each ends one thread, and an idle one
// picks up the work. Locking them all at once made Go start threads to hold the rest, and a thread
// Go cannot start is fatal: at the task limit this killed the worker it was there to protect.
//
// Collects first. The last build leaves the heap near the next collection's trigger, so the
// release's own goroutines could start one partway through, and its mark workers (a quarter of
// GOMAXPROCS) took threads the pass had just freed, or that it could not end while they ran. About
// one release in four was left well above the floor that way (16 threads went to 12, where the
// floor is 5), and test/idle_threads_test.rb failed on CI's macOS runners for it. A collection
// leaves the next trigger far off, and releaseSettle lets its workers go idle.
//
// Even then a pass can leave a few threads it cannot end at that moment, and passing over them
// again at once frees none, though a pass seconds later does. So a release that freed any thread
// tries again releaseRetryDelay later, without collecting, until one frees none: at the floor a
// pass ends a thread and Go starts another, so the count holds. Before Go 1.26 there is no live
// thread count to compare, and the first pass is all there is.
//
// Holds callsMu throughout, so a call arriving now waits for the collection and the few
// milliseconds the pass takes rather than running alongside them.
//
// shortcut: Go's forced collection every two minutes brings back a few threads with no call to
// release them (measured +7 at GOMAXPROCS 48, then stable), re-arm the timer if that ever matters.
func releaseIdleThreads() {
	callsMu.Lock()
	defer callsMu.Unlock()

	if callsRunning > 0 || time.Now().Before(releaseDue) {
		return
	}

	if !retryingRelease {
		runtime.GC()
		time.Sleep(releaseSettle)
	}

	before := liveThreads()
	threads, _ := runtime.ThreadCreateProfile(nil)

	for range threads {
		exited := make(chan struct{})

		go func() {
			defer close(exited)

			runtime.LockOSThread()
		}()

		<-exited
	}

	retryingRelease = liveThreads() < before
	if retryingRelease {
		releaseDue = time.Now().Add(releaseRetryDelay)
		releaseTimer.Reset(releaseRetryDelay)
	}
}

// The live threads the Go runtime owns: unlike runtime.ThreadCreateProfile, which counts every
// thread ever started, this falls as threads end.
func liveThreads() int {
	sample := []metrics.Sample{{Name: "/sched/threads/total:threads"}}
	metrics.Read(sample)

	if sample[0].Value.Kind() != metrics.KindUint64 {
		return 0
	}

	return int(sample[0].Value.Uint64())
}

// Parses the given config JSON into a fresh, independent *types.ConfigT - no caching, no shared
// state. Each call gets its own copy, so concurrent build_to_string/resolve/compile calls (Ruby
// releases the GVL for these - see builder.rb's `blocking: true`) share no configuration and need
// no lock for it. Measured at ~38us for a realistic 60-gem config, a few percent of a single
// build - paid independently per concurrent call, not serialised, so it doesn't cost real
// parallelism.
//
// Config is not the only shared thing, though: the i18n and svg plugins each memoise per app root
// (internal/plugin/i18n.go, svg.go) and carry their own mutex for it. Anything else added here
// that outlives a single call needs the same treatment - keyed by root, because one process
// builds several apps.
func parseConfig(configJson *C.char) (*types.ConfigT, error) {
	return types.NewConfig([]byte(C.GoString(configJson)))
}

// Does nothing, and is kept for that. It is the one export that needs no Rails app and no
// arguments, so bin/verify-installed-gem and test/packaging_test.rb call it to prove the library
// loads and the Go runtime starts, and benchmarks/bridge.rb times it as the bare cost of an FFI
// call. It once reset a global config, which no longer exists: every call parses its own.
//
//export reset_config
func reset_config() {}

// The number of live threads the Go runtime owns, for test/idle_threads_test.rb: a count of the
// whole process also holds Ruby's threads, which vary by Ruby version and machine.
//
// No callStarted/callFinished pair, unlike the exports that do real work: callFinished re-arms
// the release timer, so a caller polling this would put off releaseIdleThreads for good.
//
//export go_threads
func go_threads() C.int {
	return C.int(liveThreads())
}

// Free a C string previously returned to the Ruby FFI caller via build_to_string, resolve, or
// compile. The Go runtime cannot see or collect memory allocated with C.CString - callers must
// free it explicitly once they're done reading it.
//
//export free_cstr
func free_cstr(ptr *C.char) {
	C.free(unsafe.Pointer(ptr))
}

// Build the given `path` using the `config`.
//
// - path - The path to build relative to `root`.
// - config
//
//export build_to_string
func build_to_string(filePath *C.char, configJson *C.char) C.struct_Result {
	callStarted()
	defer callFinished()

	cfg, err := parseConfig(configJson)
	if err != nil {
		// Ruby parses the response as an esbuild message, so the config error has to be one too.
		return C.struct_Result{C.int(0), C.CString(builder.BuildErrorJSON("Invalid config - " + err.Error())), C.CString("")}
	}

	success, result, contentHash := builder.BuildToString(C.GoString(filePath), cfg)

	if success {
		return C.struct_Result{C.int(1), C.CString(result), C.CString(contentHash)}
	}

	return C.struct_Result{C.int(0), C.CString(result), C.CString("")}
}

// Resolve the given `path` relative to the `root`.
//
// - path - The path to build relative to `root`.
// - config
//
//export resolve
func resolve(filePath *C.char, configJson *C.char) C.struct_ResolveResult {
	callStarted()
	defer callFinished()

	cfg, err := parseConfig(configJson)
	if err != nil {
		return C.struct_ResolveResult{C.int(0), C.CString(err.Error()), C.CString("")}
	}

	urlPath, absPath, err := resolver.Resolve(C.GoString(filePath), "", cfg)
	if err != nil {
		return C.struct_ResolveResult{C.int(0), C.CString(string(err.Error())), C.CString("")}
	}

	return C.struct_ResolveResult{C.int(1), C.CString(urlPath), C.CString(absPath)}
}

// Compile assets using the given `config`.
//
// - config
//
//export compile
func compile(configJson *C.char) C.struct_CompileResult {
	callStarted()
	defer callFinished()

	cfg, err := parseConfig(configJson)
	if err != nil {
		// Ruby parses the response as esbuild's messages, so the config error has to be one too.
		// This used to hand back "", which threw the reason away.
		return C.struct_CompileResult{C.int(0), C.CString(builder.CompileErrorJSON("Invalid config", err.Error()))}
	}

	success, messages := builder.Compile(cfg)

	if success {
		return C.struct_CompileResult{C.int(1), C.CString(messages)}
	}

	return C.struct_CompileResult{C.int(0), C.CString(messages)}
}

func main() {}
