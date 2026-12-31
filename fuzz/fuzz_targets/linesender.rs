//! Lines sent one by one while the device answers with any bytes.
#![no_main]

use std::time::{Duration, Instant};

use libfuzzer_sys::fuzz_target;
use linesender::{LineSender, Pace, Vendor};

fuzz_target!(|input: (u8, &str, Vec<&[u8]>)| {
    let (which, block, answers) = input;
    let vendors = [
        Vendor::Huawei,
        Vendor::H3c,
        Vendor::Cisco,
        Vendor::Juniper,
        Vendor::Other,
    ];
    let pace = if which & 0x80 == 0 {
        Pace::Prompt {
            timeout: Duration::from_secs(1),
        }
    } else {
        Pace::Delay(Duration::from_millis(1))
    };
    let mut now = Instant::now();
    let mut sender = LineSender::new(block, vendors[usize::from(which) % 5], pace, now);
    for answer in answers {
        let _ = sender.tick(now);
        sender.output(answer);
        now += Duration::from_millis(500);
        let _ = sender.deadline();
    }
});
