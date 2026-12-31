//! Any bytes as `PuTTY` host keys, from a `.reg` file or the `sshhostkeys` file.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = import::hostkeys::reg(data);
    let _ = import::hostkeys::file(data);
});
