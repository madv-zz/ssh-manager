//! Any bytes as a vault file. Only the layout: the FIPS module cannot be built
//! with fuzzer instrumentation.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[allow(dead_code)]
#[path = "../../crates/vault/src/format.rs"]
mod format;

fuzz_target!(|bytes: &[u8]| {
    if let Ok(file) = format::parse(bytes) {
        // What was read can be written again, unchanged.
        assert_eq!(format::header(&file.slots), file.header);
    }
});
