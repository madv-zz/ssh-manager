//! The client against a made-up server.

mod server;

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;

use des::Des;
use des::cipher::{Block, BlockCipherDecrypt, KeyInit};
use server::{NAME, clipboard, pixels, rect, take, update, welcome};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use vnc::{Auth, Error, Event, Options, Reader, Rect, Writer, keys, open};

const RED: [u8; 3] = [200, 10, 20];
const BLUE: [u8; 3] = [1, 2, 250];

/// A client logged in to a screen of the given size, and the server's end.
async fn connected(
    width: u16,
    height: u16,
) -> (Reader<DuplexStream>, Writer<DuplexStream>, DuplexStream) {
    let (near, mut far) = duplex(1 << 16);
    let options = Options::default();
    let (client, setup) = tokio::join!(open(near, &options), welcome(&mut far, width, height));
    let (reader, writer) = client.expect("open");
    assert_eq!(setup[..4], [0, 0, 0, 0], "pixel format");
    assert_eq!(setup[20..24], [2, 0, 0, 3], "encodings");
    let mut first = vec![3, 0, 0, 0, 0, 0];
    first.extend(width.to_be_bytes());
    first.extend(height.to_be_bytes());
    assert_eq!(setup[36..], first, "a whole screen is asked first");
    (reader, writer, far)
}

/// The colour of each pixel, row after row; also checks that all are opaque.
fn colours(reader: &Reader<DuplexStream>) -> Vec<[u8; 3]> {
    reader
        .screen()
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            assert_eq!(p[3], 0xff, "opaque");
            [p[0], p[1], p[2]]
        })
        .collect()
}

fn full(at: [u16; 4], colour: [u8; 3]) -> Vec<u8> {
    let mut message = update(1);
    rect(&mut message, at, 0);
    message.extend(pixels(usize::from(at[2]) * usize::from(at[3]), colour));
    message
}

#[tokio::test]
async fn the_screen_is_shown() {
    let (mut reader, _writer, mut server) = connected(4, 3).await;
    assert_eq!(reader.name(), NAME);
    assert_eq!((reader.screen().width(), reader.screen().height()), (4, 3));

    server
        .write_all(&full([1, 1, 2, 2], RED))
        .await
        .expect("send");
    let event = reader.next().await.expect("update");
    let area = Rect {
        x: 1,
        y: 1,
        width: 2,
        height: 2,
    };
    assert_eq!(
        event,
        Event::Updated {
            rects: vec![area],
            resized: false
        }
    );
    let (o, x) = ([0; 3], RED);
    assert_eq!(colours(&reader), [o, o, o, o, o, x, x, o, o, x, x, o]);
}

/// Down and up over an overlap: the order of the rows matters.
#[tokio::test]
async fn a_part_can_be_copied_even_onto_itself() {
    let (r, b) = (RED, BLUE);
    for (from, to, expected) in [(0u16, 1u16, [r, r, b, r]), (1, 0, [b, r, b, b])] {
        let (mut reader, _writer, mut server) = connected(1, 4).await;
        let mut message = update(2);
        rect(&mut message, [0, 0, 1, 4], 0);
        for colour in [r, b, r, b] {
            message.extend(pixels(1, colour));
        }
        rect(&mut message, [0, to, 1, 3], 1);
        message.extend([0u16.to_be_bytes(), from.to_be_bytes()].concat());
        server.write_all(&message).await.expect("send");
        reader.next().await.expect("update");
        assert_eq!(colours(&reader), expected);
    }
}

#[tokio::test]
async fn the_screen_can_change_size() {
    let (mut reader, mut writer, mut server) = connected(2, 2).await;
    let mut message = update(1);
    rect(&mut message, [0, 0, 3, 1], -223);
    server.write_all(&message).await.expect("send");
    assert_eq!(
        reader.next().await.expect("update"),
        Event::Updated {
            rects: vec![],
            resized: true
        }
    );
    assert_eq!((reader.screen().width(), reader.screen().height()), (3, 1));
    assert_eq!(reader.screen().rgba().len(), 12);
    writer.request_update(true).await.expect("request");
    assert_eq!(take(&mut server).await, [3, 1, 0, 0, 0, 0, 0, 3, 0, 1]);
}

#[tokio::test]
async fn keys_and_mouse_reach_the_server() {
    let (_reader, mut writer, mut server) = connected(100, 50).await;
    writer.key(keys::RETURN, true).await.expect("key");
    assert_eq!(take(&mut server).await, [4, 1, 0, 0, 0, 0, 0xff, 0x0d]);
    let euro = keys::from_char('€').expect("euro");
    writer.key(euro, false).await.expect("key");
    assert_eq!(take(&mut server).await, [4, 0, 0, 0, 1, 0, 0x20, 0xac]);
    writer
        .pointer(10, 20, keys::BUTTON_LEFT | keys::BUTTON_RIGHT)
        .await
        .expect("pointer");
    assert_eq!(take(&mut server).await, [5, 5, 0, 10, 0, 20]);
    writer
        .pointer(5000, 5000, keys::WHEEL_DOWN)
        .await
        .expect("pointer");
    assert_eq!(take(&mut server).await, [5, 16, 0, 99, 0, 49]);
}

#[test]
fn characters_and_function_keys_have_their_keysym() {
    assert_eq!(keys::from_char('a'), Some(0x61));
    assert_eq!(keys::from_char('é'), Some(0xe9));
    assert_eq!(keys::from_char('\n'), Some(keys::RETURN));
    assert_eq!(keys::from_char('\u{3}'), None);
    assert_eq!(keys::from_char('\u{85}'), None);
    assert_eq!(keys::function(1), Some(0xffbe));
    assert_eq!(keys::function(12), Some(0xffc9));
    assert_eq!(keys::function(0), None);
    assert_eq!(keys::function(36), None);
}

#[tokio::test]
async fn the_clipboard_goes_both_ways() {
    let (mut reader, mut writer, mut server) = connected(1, 1).await;
    // Latin-1 from the server, with control characters that do not belong.
    server
        .write_all(&clipboard(b"caf\xe9\r\n\ttwo\x1b\x00\x9b"))
        .await
        .expect("send");
    assert_eq!(
        reader.next().await.expect("clipboard"),
        Event::Clipboard("café\n\ttwo".to_owned())
    );

    writer.set_clipboard("né\r\nx").await.expect("set");
    assert_eq!(take(&mut server).await, *b"\x06\0\0\0\0\0\0\x04n\xe9\nx");
    assert_eq!(
        writer.set_clipboard("€").await,
        Err(Error::ClipboardText),
        "not changed into something else"
    );
    let long = "a".repeat(vnc::MAX_CLIPBOARD + 1);
    assert_eq!(writer.set_clipboard(&long).await, Err(Error::TooLarge));
}

#[tokio::test]
async fn a_long_clipboard_is_dropped_and_an_endless_one_refused() {
    let (mut reader, _writer, mut server) = connected(1, 1).await;
    let mut message = clipboard(&vec![b'a'; vnc::MAX_CLIPBOARD + 1]);
    message.push(2);
    let (sent, events) = tokio::join!(server.write_all(&message), async {
        [reader.next().await, reader.next().await]
    });
    sent.expect("send");
    assert_eq!(events, [Ok(Event::ClipboardTooLarge), Ok(Event::Bell)]);

    server
        .write_all(&[3, 0, 0, 0, 0xff, 0xff, 0xff, 0xff])
        .await
        .expect("send");
    assert_eq!(reader.next().await, Err(Error::TooLarge));
}

#[tokio::test]
async fn colour_map_entries_are_read_past() {
    let (mut reader, _writer, mut server) = connected(1, 1).await;
    server
        .write_all(&[1, 0, 0, 0, 0, 1, 9, 9, 9, 9, 9, 9, 2])
        .await
        .expect("send");
    assert_eq!(reader.next().await, Ok(Event::Bell));
}

/// Each of these ends the connection with an error, without a panic.
#[tokio::test]
async fn nonsense_from_the_server_is_refused() {
    let outside = full([1, 0, 2, 1], RED);
    let mut copy_from_outside = update(1);
    rect(&mut copy_from_outside, [0, 0, 1, 1], 1);
    copy_from_outside.extend([0, 9, 0, 9]);
    let mut huge = update(1);
    rect(&mut huge, [0, 0, u16::MAX, u16::MAX], -223);
    let mut unasked = update(1);
    rect(&mut unasked, [0, 0, 1, 1], 16);
    let mut cut = full([0, 0, 2, 1], RED);
    cut.pop();
    for message in [outside, copy_from_outside, huge, unasked, cut, vec![99]] {
        let (mut reader, _writer, mut server) = connected(2, 1).await;
        server.write_all(&message).await.expect("send");
        drop(server);
        reader.next().await.expect_err("refused");
        assert_eq!(
            reader.next().await,
            Err(Error::Protocol("a message was broken off"))
        );
    }
}

/// The same screen over and over in one update does not go on for ever.
#[tokio::test]
async fn an_update_has_an_end() {
    let (mut reader, _writer, mut server) = connected(1, 1).await;
    let mut message = update(u16::MAX);
    for _ in 0..5 {
        rect(&mut message, [0, 0, 4096, 4096], -223);
    }
    server.write_all(&message).await.expect("send");
    assert_eq!(reader.next().await, Err(Error::TooLarge));
}

#[tokio::test]
async fn a_server_that_stalls_is_given_up() {
    let options = Options {
        timeout: Duration::from_millis(200),
        ..Options::default()
    };
    // Nothing at all while logging in.
    let (near, _far) = duplex(64);
    assert_eq!(open(near, &options).await.err(), Some(Error::Timeout));

    // Half a message later on. A still screen is waited for.
    let (near, mut far) = duplex(1024);
    let (client, _) = tokio::join!(open(near, &options), welcome(&mut far, 1, 1));
    let (mut reader, _writer) = client.expect("open");
    tokio::time::timeout(Duration::from_millis(600), reader.next())
        .await
        .expect_err("still waiting");
    far.write_all(&[0, 0]).await.expect("send");
    assert_eq!(reader.next().await, Err(Error::Timeout));
}

/// What the server does up to the choice of how to log in, and the result of
/// opening against it.
async fn refused(script: &[u8], options: Options) -> Error {
    let (near, mut far) = duplex(1 << 16);
    far.write_all(script).await.expect("send");
    open(near, &options).await.err().expect("refused")
}

#[tokio::test]
async fn logging_in_is_refused_when_it_should_be() {
    let cases: [(&[u8], Error); 7] = [
        (b"SSH-2.0-nope", Error::Protocol("no RFB greeting")),
        (b"RFB 002.000\n", Error::Protocol("no RFB greeting")),
        // Only a password is offered.
        (b"RFB 003.008\n\x01\x02", Error::PasswordNotAllowed),
        (b"RFB 003.003\n\0\0\0\x02", Error::PasswordNotAllowed),
        (b"RFB 003.008\n\x01\x13", Error::UnsupportedSecurity),
        (
            b"RFB 003.008\n\x00\0\0\0\x08too\x1bmany",
            Error::Refused("toomany".to_owned()),
        ),
        (
            b"RFB 003.008\n\x01\x01\0\0\0\x01\0\0\0\x02no",
            Error::Refused("no".to_owned()),
        ),
    ];
    for (script, expected) in cases {
        assert_eq!(refused(script, Options::default()).await, expected);
    }

    let mut huge = b"RFB 003.008\n\x01\x01\0\0\0\0\xff\xff\xff\xff".to_vec();
    huge.extend([0; 16]);
    huge.extend([0; 4]);
    assert_eq!(refused(&huge, Options::default()).await, Error::TooLarge);
}

#[test]
fn a_password_is_not_printed() {
    let password = random_text();
    let options = Options {
        auth: Auth::DesPassword(password.clone().into()),
        ..Options::default()
    };
    let printed = format!("{options:?}");
    assert!(printed.contains("DesPassword(..)"));
    assert!(!printed.contains(&password));
}

/// Older servers: 3.3 decides itself and says nothing after "no password".
#[tokio::test]
async fn version_3_3_works() {
    let (near, mut far) = duplex(1024);
    let options = Options::default();
    let (client, ()) = tokio::join!(open(near, &options), async {
        far.write_all(b"RFB 003.003\n").await.expect("send");
        assert_eq!(&take::<12>(&mut far).await, b"RFB 003.003\n");
        far.write_all(&[0, 0, 0, 1]).await.expect("send");
        server::init(&mut far, 1, 1).await;
    });
    client.expect("open");
}

/// Made at run time: no password is written in the repository.
fn random_text() -> String {
    format!("{:016x}", RandomState::new().build_hasher().finish())
}

/// The server's side of the password scheme: the response deciphered with the
/// key has to be the challenge again.
#[tokio::test]
async fn a_password_is_answered_when_chosen() {
    for accept in [true, false] {
        let password = random_text();
        let mut challenge = [0; 16];
        let text = random_text();
        challenge.copy_from_slice(&text.as_bytes()[..16]);
        let key: [u8; 8] = std::array::from_fn(|i| {
            (0..8).fold(0, |out, bit| {
                out | ((password.as_bytes()[i] >> bit) & 1) << (7 - bit)
            })
        });
        let options = Options {
            auth: Auth::DesPassword(password.clone().into()),
            ..Options::default()
        };
        let (near, mut far) = duplex(1024);
        let server = async {
            far.write_all(b"RFB 003.008\n").await.expect("send");
            take::<12>(&mut far).await;
            far.write_all(&[1, 2]).await.expect("send");
            assert_eq!(take::<1>(&mut far).await, [2]);
            far.write_all(&challenge).await.expect("send");
            let mut response = take::<16>(&mut far).await;
            let cipher = Des::new((&key).into());
            for part in response.as_chunks_mut::<8>().0 {
                cipher.decrypt_block(<&mut Block<Des>>::try_from(&mut part[..]).expect("block"));
            }
            assert_eq!(response, challenge);
            if accept {
                far.write_all(&[0; 4]).await.expect("send");
                server::init(&mut far, 1, 1).await;
            } else {
                far.write_all(b"\0\0\0\x01\0\0\0\x05wrong")
                    .await
                    .expect("send");
            }
        };
        let (client, ()) = tokio::join!(open(near, &options), server);
        match client {
            Ok(_) => assert!(accept),
            Err(error) => assert_eq!(error, Error::Refused("wrong".to_owned())),
        }
    }
}

/// Offered both ways, the password is left unused.
#[tokio::test]
async fn no_password_is_preferred() {
    let options = Options {
        auth: Auth::DesPassword(random_text().into()),
        ..Options::default()
    };
    let (near, mut far) = duplex(1024);
    let (client, ()) = tokio::join!(open(near, &options), async {
        far.write_all(b"RFB 003.008\n").await.expect("send");
        take::<12>(&mut far).await;
        far.write_all(&[2, 2, 1]).await.expect("send");
        assert_eq!(take::<1>(&mut far).await, [1]);
        far.write_all(&[0; 4]).await.expect("send");
        server::init(&mut far, 1, 1).await;
    });
    client.expect("open");
}

#[tokio::test]
async fn closing_ends_the_stream() {
    let (_reader, writer, mut server) = connected(1, 1).await;
    writer.close().await.expect("close");
    assert_eq!(server.read(&mut [0; 1]).await.expect("read"), 0);
}
