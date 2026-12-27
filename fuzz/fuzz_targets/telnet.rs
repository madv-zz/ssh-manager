#![no_main]
//! Whatever a telnet server sends, however it is cut up: no panic, bounded
//! output and the same result.

use console::telnet::Parser;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: (usize, &[u8])| {
    let (cut, bytes) = input;
    let cut = cut % (bytes.len() + 1);
    let (mut data, mut reply) = (Vec::new(), Vec::new());
    Parser::new(255, 24).receive(bytes, &mut data, &mut reply);
    assert!(data.len() <= bytes.len());
    assert!(reply.len() <= bytes.len() * 8 + 32);

    let mut parser = Parser::new(255, 24);
    let (mut pieces, mut answers) = (Vec::new(), Vec::new());
    parser.receive(&bytes[..cut], &mut pieces, &mut answers);
    parser.receive(&bytes[cut..], &mut pieces, &mut answers);
    assert_eq!((pieces, answers), (data, reply));
    parser.resize(u32::MAX, 0, &mut Vec::new());
    assert!(parser.encode(bytes).len() <= bytes.len() * 2);
});
