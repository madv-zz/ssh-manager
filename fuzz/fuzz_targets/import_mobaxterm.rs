//! Any bytes as a `MobaXterm` session file.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = import::mobaxterm::mxtsessions(data);
    let mut bookmarks = b"[Bookmarks]\nname=#1#".to_vec();
    bookmarks.extend_from_slice(data);
    let _ = import::mobaxterm::mxtsessions(&bookmarks);
});
