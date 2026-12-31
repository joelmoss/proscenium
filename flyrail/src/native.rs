//! In-process trial. The caller supplies a trusted config and logical asset name, never a raw URL.
use crate::linker::rails::{Snapshot, split};
use std::ffi::{CStr, c_char};
use std::path::Path;

#[repr(C)]
pub struct Output {
    data: *mut u8,
    length: usize,
    failed: bool,
}

fn guard<T>(
    call: impl FnOnce() -> Result<T, Box<dyn std::error::Error>> + std::panic::UnwindSafe,
) -> Result<T, String> {
    match std::panic::catch_unwind(call) {
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(_) => Err("Flyrail compiler panicked".to_string()),
    }
}

// The caller owns the snapshot. Only a failed open writes to the error slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_open(config: *const c_char, error: *mut Output) -> *mut Snapshot {
    match guard(|| {
        let input = unsafe { CStr::from_ptr(config) };
        if input.to_bytes().starts_with(b"{") {
            Snapshot::from_json(input.to_bytes(), Path::new("."))
        } else {
            Snapshot::load(Path::new(input.to_str()?))
        }
    }) {
        Ok(snapshot) => Box::into_raw(Box::new(snapshot)),
        Err(message) => {
            unsafe { error.write(output(message, true)) };
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_close(snapshot: *mut Snapshot) {
    unsafe { drop(Box::from_raw(snapshot)) }
}

// Ruby keeps the snapshot and NUL-terminated UTF-8 input alive for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_module(snapshot: &Snapshot, entry: *const c_char) -> Output {
    match guard(|| {
        let entry = unsafe { CStr::from_ptr(entry) }.to_str()?;
        split::module(snapshot, entry)
    }) {
        Ok(code) => output(code, false),
        Err(message) => output(message, true),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_import_map(snapshot: &Snapshot, roots: *const c_char) -> Output {
    match guard(|| {
        let roots = unsafe { CStr::from_ptr(roots) }.to_bytes();
        split::import_map(snapshot, serde_json::from_slice(roots)?)
    }) {
        Ok(json) => output(json, false),
        Err(message) => output(message, true),
    }
}

// For a test runner outside the browser: JSON of the code and where each import leads. The entry
// is a canonical logical path. `map` appends an inline source map to authored modules.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_test_module(
    snapshot: &Snapshot,
    entry: *const c_char,
    map: bool,
) -> Output {
    match guard(|| {
        let entry = unsafe { CStr::from_ptr(entry) }.to_str()?;
        split::bun::module(snapshot, entry, map)
    }) {
        Ok(json) => output(json, false),
        Err(message) => output(message, true),
    }
}

// The caller supplies 64 bytes for the hex digest. Zero is a miss, one is a body-only
// validator, and two means the digest also identifies a source map.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_cached_tag(
    snapshot: &Snapshot,
    entry: *const c_char,
    stylesheet: bool,
    digest: *mut u8,
) -> u8 {
    let result = guard(|| {
        let entry = unsafe { CStr::from_ptr(entry) }.to_str()?;
        Ok(split::cached_tag(snapshot, entry, stylesheet))
    });
    let Ok(Some((tag, mapped))) = result else {
        return 0;
    };
    if let Ok(bytes) = <&[u8; 64]>::try_from(tag.as_bytes()) {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), digest, 64) };
        return 1 + u8::from(mapped);
    }
    0
}

// The caller supplies 65 zeroed bytes for the revision and, only on a debug request, a map
// output slot. A module with no authored source leaves its revision empty.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_asset(
    snapshot: &Snapshot,
    entry: *const c_char,
    stylesheet: bool,
    revision: *mut u8,
    map: *mut Output,
) -> Output {
    match guard(|| {
        let entry = unsafe { CStr::from_ptr(entry) }.to_str()?;
        split::asset(snapshot, entry, stylesheet, !map.is_null())
    }) {
        Ok((code, digest, json)) => {
            if !map.is_null() {
                unsafe { map.write(output(json.unwrap_or_default(), false)) };
            }
            if digest.len() == 64 {
                unsafe { std::ptr::copy_nonoverlapping(digest.as_ptr(), revision, 64) };
            }
            output(code, false)
        }
        Err(message) => output(message, true),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_stylesheet(snapshot: &Snapshot, entry: *const c_char) -> Output {
    match guard(|| split::stylesheet(snapshot, unsafe { CStr::from_ptr(entry) }.to_str()?)) {
        Ok(css) => output(css, false),
        Err(message) => output(message, true),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_resolve(snapshot: &Snapshot, request: *const c_char) -> Output {
    match guard(|| snapshot.resolve(unsafe { CStr::from_ptr(request) }.to_str()?)) {
        Ok(paths) => output(paths, false),
        Err(message) => output(message, true),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_check(snapshot: &Snapshot, entries: *const c_char) -> Output {
    match guard(|| {
        let entries: Vec<String> =
            serde_json::from_slice(unsafe { CStr::from_ptr(entries) }.to_bytes())?;
        let report = split::check::scan(snapshot, entries.into_iter())?;
        Ok(serde_json::to_string(&report)?)
    }) {
        Ok(code) => output(code, false),
        Err(message) => output(message, true),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_group(snapshot: &Snapshot, entries: *const c_char) -> Output {
    match guard(|| {
        let entries = serde_json::from_slice(unsafe { CStr::from_ptr(entries) }.to_bytes())?;
        let files = split::group::compile(snapshot, entries)?;
        Ok(serde_json::to_string(&files)?)
    }) {
        Ok(code) => output(code, false),
        Err(message) => output(message, true),
    }
}

fn output(message: String, failed: bool) -> Output {
    let bytes = message.into_bytes().into_boxed_slice();
    let length = bytes.len();
    Output {
        data: Box::into_raw(bytes).cast(),
        length,
        failed,
    }
}

// Exactly one call per Output, including diagnostics and zero-length buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flyrail_free(output: Output) {
    let data = std::ptr::slice_from_raw_parts_mut(output.data, output.length);
    unsafe { drop(Box::from_raw(data)) }
}
