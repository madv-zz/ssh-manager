//! A log that was damaged or made by someone else is read to some end, never
//! a crash. The FIPS module cannot be built for the fuzzer, so this changes a
//! real log in many ways instead.

mod common;

use std::fs;

use common::{Dir, key};
use sessionlog::{Reader, Writer};

/// The same changes every run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % limit.max(1) as u64).expect("small")
    }
}

#[test]
fn any_change_to_a_log_is_read_without_a_crash() {
    let dir = Dir::new("mutated");
    let key = key();
    let mut writer = Writer::create(&dir.0, &key, "router-a.example", 1000).expect("create");
    for piece in [&b"first"[..], &[0; 300], b"last"] {
        writer.write(1001, piece).expect("write");
    }
    let path = writer.path().to_owned();
    writer.finish(1002).expect("finish");
    let whole = fs::read(&path).expect("read");

    let changed = dir.0.join("changed");
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for _ in 0..3000 {
        let mut bytes = whole.clone();
        for _ in 0..=random.below(4) {
            let at = random.below(bytes.len());
            match random.below(4) {
                0 => bytes[at] ^= 1 << random.below(8),
                1 => bytes.truncate(at.max(1)),
                // A length that claims everything or nothing.
                2 => {
                    let end = (at + 4).min(bytes.len());
                    bytes[at..end].fill(if random.below(2) == 0 { 0 } else { 0xff });
                }
                _ => bytes.extend_from_within(at..),
            }
        }
        fs::write(&changed, &bytes).expect("write");
        if let Ok(mut reader) = Reader::open(&changed, &key) {
            while let Ok(Some(_)) = reader.next_output() {}
        }
    }
}
