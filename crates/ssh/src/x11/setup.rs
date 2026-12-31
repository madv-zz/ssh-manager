//! The first packet of an X11 connection, which carries the authorisation.
//!
//! Only the one form that can carry our own cookie is accepted, so every
//! length is known in advance and nothing the server sends sizes a buffer.

use zeroize::Zeroizing;

pub(super) const PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";
pub(super) const COOKIE: usize = 16;
/// The protocol name with its padding to a multiple of four.
const NAME: usize = 20;
const HEADER: usize = 12;
/// The length of the only setup packet that is accepted from the server.
pub(super) const LENGTH: usize = HEADER + NAME + COOKIE;

/// A setup packet that asks for our kind of authorisation.
pub(super) struct Setup {
    /// Byte order and protocol version, passed on as they came.
    start: [u8; 6],
    pub(super) cookie: [u8; COOKIE],
}

impl Setup {
    /// Whether the first twelve bytes announce a packet worth reading on.
    pub(super) fn announces(header: &[u8]) -> bool {
        let Some(
            &[
                order,
                _,
                major0,
                major1,
                _,
                _,
                name0,
                name1,
                data0,
                data1,
                _,
                _,
            ],
        ) = header.first_chunk::<HEADER>()
        else {
            return false;
        };
        let read: fn([u8; 2]) -> u16 = match order {
            b'B' => u16::from_be_bytes,
            b'l' => u16::from_le_bytes,
            _ => return false,
        };
        read([major0, major1]) == 11
            && usize::from(read([name0, name1])) == PROTOCOL.len()
            && usize::from(read([data0, data1])) == COOKIE
    }

    pub(super) fn parse(packet: &[u8; LENGTH]) -> Option<Self> {
        if !Self::announces(packet)
            || &packet[HEADER..HEADER + PROTOCOL.len()] != PROTOCOL.as_bytes()
        {
            return None;
        }
        let mut start = [0; 6];
        start.copy_from_slice(&packet[..6]);
        let mut cookie = [0; COOKIE];
        cookie.copy_from_slice(&packet[HEADER + NAME..]);
        Some(Self { start, cookie })
    }

    /// The same request for the local server, with its cookie, or without
    /// authorisation when there is none.
    pub(super) fn with(&self, cookie: Option<&[u8; COOKIE]>) -> Zeroizing<Vec<u8>> {
        // Sized at once, so that no copy of the cookie is left behind.
        let mut out = Zeroizing::new(Vec::with_capacity(LENGTH));
        out.extend_from_slice(&self.start);
        let number = |n: usize| {
            let n = u16::try_from(n).unwrap_or(0);
            if self.start[0] == b'B' {
                n.to_be_bytes()
            } else {
                n.to_le_bytes()
            }
        };
        let (name, data) = cookie.map_or((0, 0), |_| (PROTOCOL.len(), COOKIE));
        out.extend_from_slice(&number(name));
        out.extend_from_slice(&number(data));
        out.extend_from_slice(&[0; 2]);
        if let Some(cookie) = cookie {
            out.extend_from_slice(PROTOCOL.as_bytes());
            out.resize(HEADER + NAME, 0);
            out.extend_from_slice(cookie);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(order: u8, cookie: u8) -> [u8; LENGTH] {
        let mut out = [0; LENGTH];
        let number = |n: u16| {
            if order == b'B' {
                n.to_be_bytes()
            } else {
                n.to_le_bytes()
            }
        };
        out[0] = order;
        out[2..4].copy_from_slice(&number(11));
        out[6..8].copy_from_slice(&number(18));
        out[8..10].copy_from_slice(&number(16));
        out[12..30].copy_from_slice(PROTOCOL.as_bytes());
        out[32..].fill(cookie);
        out
    }

    #[test]
    fn replaces_the_cookie_in_both_byte_orders() {
        for order in *b"Bl" {
            let parsed = Setup::parse(&packet(order, 7)).expect("accepted");
            assert_eq!(parsed.cookie, [7; 16]);
            assert_eq!(*parsed.with(Some(&[9; 16])), packet(order, 9));
            let mut none = packet(order, 0)[..12].to_vec();
            none[6..10].fill(0);
            assert_eq!(*parsed.with(None), none);
        }
    }

    #[test]
    fn refuses_anything_else() {
        // Byte order, version, name length, data length, name.
        for (at, value) in [
            (0, b'x'),
            (2, 10),
            (3, 1),
            (6, 17),
            (7, 1),
            (8, 0),
            (9, 1),
            (12, b'X'),
        ] {
            let mut wrong = packet(b'l', 7);
            wrong[at] = value;
            assert!(Setup::parse(&wrong).is_none(), "byte {at}");
        }
        assert!(!Setup::announces(&packet(b'l', 7)[..11]));
        assert!(!Setup::announces(&[]));
    }
}
