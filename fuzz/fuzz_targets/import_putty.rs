//! Any bytes as a `PuTTY` registry export or session file.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = import::putty::reg(data);
    // Without its first line the fuzzer rarely gets past the start.
    let mut export = b"REGEDIT4\n".to_vec();
    export.extend_from_slice(data);
    let _ = import::putty::reg(&export);
    let _ = import::putty::session_file("a%20b%", data);
});
