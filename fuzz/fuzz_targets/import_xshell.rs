//! Any bytes as an Xshell session file, with any path.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (&str, &[u8])| {
    let (path, data) = input;
    let _ = import::xshell::xsh(path, data);
    let mut session = b"[CONNECTION]\n".to_vec();
    session.extend_from_slice(data);
    let _ = import::xshell::xsh(path, &session);
});
