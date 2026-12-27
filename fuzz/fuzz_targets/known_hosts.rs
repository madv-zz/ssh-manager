#![no_main]

use libfuzzer_sys::fuzz_target;

#[allow(dead_code, reason = "not every part of the module is used here")]
#[path = "../../crates/ssh/src/known_hosts.rs"]
mod known_hosts;

use known_hosts::Recorded;

fuzz_target!(|text: &str| {
    let recorded = Recorded::find(text, "host.example.com", 2222);
    let _ = recorded.algorithms();
});
