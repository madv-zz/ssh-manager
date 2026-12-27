//! Any bytes as a shared list and as the stored state.
#![no_main]

use libfuzzer_sys::fuzz_target;
use sync::{List, State};

fn list(data: &[u8]) {
    let Ok(list) = List::from_toml(data) else {
        return;
    };
    // What was read can be written (unless escaping makes it too large) and
    // reads back the same.
    if let Ok(text) = list.to_toml() {
        assert_eq!(List::from_toml(text.as_bytes()).expect("reads back"), list);
    }
    let mut state = State::default();
    let changes = state.review(&list);
    state.accept_all(changes).expect("own changes");
    let kept = state.to_toml().expect("state");
    assert_eq!(State::from_toml(&kept).expect("reads back"), state);
}

fuzz_target!(|data: &[u8]| {
    list(data);
    // Random bytes seldom form a header; also read them as further fields of a host, and more hosts.
    let mut hosts =
        b"version = 1\n[[host]]\nid = 'a'\nname = 'a'\naddress = 'a.example.com'\n".to_vec();
    hosts.extend_from_slice(data);
    list(&hosts);
    if let Some(mut state) = std::str::from_utf8(data)
        .ok()
        .and_then(|text| State::from_toml(text).ok())
    {
        let changes = state.review(&List::default());
        state.accept_all(changes).expect("own changes");
    }
});
