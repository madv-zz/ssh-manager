//! Against a small fake NetBox in this process, over TLS with certificates made
//! here.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use netbox::{Client, Error, Grouping, Known, Match, Skip, group, match_hosts};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sync::{Kind, Source, State, Warning};

const DEVICES: &str = "/api/dcim/devices/";
const MACHINES: &str = "/api/virtualization/virtual-machines/";
const SITES: &str = "/api/dcim/sites/";

/// Made at run time: there is no token in this file.
fn token() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    format!("{:040x}", now.as_nanos())
}

/// One DER value.
fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let content = parts.concat();
    let mut out = vec![tag];
    match content.len() {
        n @ 0..0x80 => out.push(n as u8),
        n @ 0x80..0x100 => out.extend([0x81, n as u8]),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend(content);
    out
}

/// A P-256 certificate, for a CA or for a server at 127.0.0.1.
fn certificate(key: &EcdsaKeyPair, name: &str, signer: &EcdsaKeyPair, ca: bool) -> Vec<u8> {
    let seq = |parts: &[&[u8]]| der(0x30, parts);
    let oid = |bytes: &[u8]| der(0x06, &[bytes]);
    let named = |name: &str| {
        let common = seq(&[&oid(&[0x55, 4, 3]), &der(0x0c, &[name.as_bytes()])]);
        seq(&[&der(0x31, &[&common])])
    };
    // ecdsa-with-SHA256
    let algorithm = seq(&[&oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2])]);
    let public = seq(&[
        &seq(&[
            &oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1]),
            &oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7]),
        ]),
        &der(0x03, &[&[0], key.public_key().as_ref()]),
    ]);
    let extension = if ca {
        // Basic constraints: critical, is a CA.
        seq(&[
            &oid(&[0x55, 0x1d, 19]),
            &der(0x01, &[&[0xff]]),
            &der(0x04, &[&seq(&[&der(0x01, &[&[0xff]])])]),
        ])
    } else {
        // Subject alternative name: the IP address.
        let names = seq(&[&der(0x87, &[&[127, 0, 0, 1]])]);
        seq(&[&oid(&[0x55, 0x1d, 17]), &der(0x04, &[&names])])
    };
    let body = seq(&[
        &der(0xa0, &[&der(0x02, &[&[2]])]),
        &der(0x02, &[&[if ca { 1 } else { 2 }]]),
        &algorithm,
        &named("test CA"),
        &seq(&[
            &der(0x17, &[b"200101000000Z"]),
            &der(0x18, &[b"20990101000000Z"]),
        ]),
        &named(name),
        &public,
        &der(0xa3, &[&seq(&[&extension])]),
    ]);
    let signature = signer.sign(&SystemRandom::new(), &body).unwrap();
    seq(&[&body, &algorithm, &der(0x03, &[&[0], signature.as_ref()])])
}

fn pem(certificate: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for block in certificate.chunks(3) {
        let n = (0..3).fold(0_usize, |n, i| {
            n << 8 | usize::from(*block.get(i).unwrap_or(&0))
        });
        for i in 0..4 {
            let used = i <= block.len();
            text.push(if used {
                ALPHABET[n >> (18 - 6 * i) & 63] as char
            } else {
                '='
            });
        }
    }
    format!("-----BEGIN CERTIFICATE-----\n{text}\n-----END CERTIFICATE-----\n")
}

type Handler = dyn Fn(&str, usize, &mut dyn Write) + Send + Sync;

struct Fake {
    address: String,
    ca: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    /// The handler gets the path, the offset and where to write the answer.
    fn start(handler: impl Fn(&str, usize, &mut dyn Write) + Send + Sync + 'static) -> Self {
        let ca_key = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).unwrap();
        let ca = certificate(&ca_key, "test CA", &ca_key, true);
        let key = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).unwrap();
        let leaf = certificate(&key, "server", &ca_key, false);
        let provider = Arc::new(rustls::crypto::default_fips_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(leaf)],
                PrivateKeyDer::from(PrivatePkcs8KeyDer::from(
                    key.to_pkcs8v1().unwrap().as_ref().to_vec(),
                )),
            )
            .unwrap();
        let config = Arc::new(config);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("https://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let handler: Arc<Handler> = Arc::new(handler);
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { continue };
                let mut tls = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
                let mut stream = rustls::Stream::new(&mut tls, &mut socket);
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    match stream.read(&mut byte) {
                        Ok(1) => request.push(byte[0]),
                        _ => break,
                    }
                }
                if !request.ends_with(b"\r\n\r\n") {
                    continue;
                }
                let request = String::from_utf8(request).unwrap();
                let target = request.split(' ').nth(1).unwrap().to_owned();
                seen.lock().unwrap().push(request);
                let (path, query) = target.split_once('?').unwrap();
                let offset = query
                    .split('&')
                    .find_map(|p| p.strip_prefix("offset="))
                    .unwrap()
                    .parse()
                    .unwrap();
                handler(path, offset, &mut stream);
                tls.send_close_notify();
                let _ = tls.complete_io(&mut socket);
            }
        });
        Self {
            address,
            ca: pem(&ca),
            requests,
        }
    }

    /// Serve these records, `size` per page.
    fn netbox(devices: Vec<String>, machines: Vec<String>, size: usize) -> Self {
        let sites = vec![
            r#"{"id":1,"region":{"name":"North"}}"#.to_owned(),
            r#"{"id":2,"region":null}"#.to_owned(),
        ];
        Self::start(move |path, offset, out| {
            let all = match path {
                DEVICES => &devices,
                MACHINES => &machines,
                SITES => &sites,
                _ => return ok(out, "404 Not Found", ""),
            };
            let page: Vec<_> = all.iter().skip(offset).take(size).cloned().collect();
            let next = offset + page.len() < all.len();
            ok(out, "200 OK", &body(all.len(), next, &page));
        })
    }

    fn client(&self, token: &str) -> Client {
        Client::new(&self.address, token)
            .unwrap()
            .with_ca(self.ca.as_bytes())
            .unwrap()
    }
}

fn ok(out: &mut dyn Write, status: &str, body: &str) {
    let _ = write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

/// A `next` pointing elsewhere: it must never matter where.
fn body(count: usize, next: bool, results: &[String]) -> String {
    let next = if next {
        r#""http://elsewhere.example.org/steal""#
    } else {
        "null"
    };
    format!(
        r#"{{"count":{count},"next":{next},"previous":null,"results":[{}]}}"#,
        results.join(",")
    )
}

fn record(id: u32, name: &str, address: Option<&str>) -> String {
    let ip = address.map_or("null".to_owned(), |a| format!(r#"{{"address":"{a}"}}"#));
    format!(
        r#"{{"id":{id},"name":"{name}","primary_ip":{ip},"site":{{"id":1,"name":"Harbour"}},
            "role":{{"name":"Switch"}},"tags":[{{"name":"core"}},{{"name":"lab"}}],"other":[1,2]}}"#
    )
}

fn three() -> Fake {
    Fake::netbox(
        vec![
            record(1, "sw1", Some("192.0.2.1/24")),
            record(2, "panel", None),
            record(3, "rt1.example.com", Some("2001:db8::0001/64")),
        ],
        vec![
            r#"{"id":1,"name":"vm1","primary_ip":{"address":"198.51.100.7/32"},"site":null,"role":null,"tags":[]}"#
                .to_owned(),
        ],
        1,
    )
}

#[test]
fn reads_every_page_and_only_from_the_given_server() {
    let fake = three();
    let secret = token();
    let inventory = fake.client(&secret).fetch_inventory().unwrap();
    assert_eq!((inventory.devices, inventory.virtual_machines), (3, 1));
    let hosts: Vec<_> = inventory.list.hosts().collect();
    assert_eq!(hosts.len(), 3);
    let router = inventory.list.get("netbox:device:3").unwrap();
    assert_eq!(router.address, "2001:db8::1");
    assert_eq!(router.region.as_deref(), Some("North"));
    assert_eq!(router.site.as_deref(), Some("Harbour"));
    assert_eq!(router.role.as_deref(), Some("Switch"));
    assert_eq!(router.tags, ["core", "lab"]);
    assert_eq!(inventory.list.get("netbox:vm:1").unwrap().name, "vm1");
    assert_eq!(inventory.skipped.len(), 1);
    assert_eq!(
        (inventory.skipped[0].id, inventory.skipped[0].why),
        (2, Skip::NoAddress)
    );

    let requests = fake.requests.lock().unwrap();
    // Three pages of devices, one of machines, two of sites.
    assert_eq!(requests.len(), 6);
    for request in requests.iter() {
        assert!(request.starts_with("GET /api/"));
        assert!(request.contains(&format!("\r\nAuthorization: Token {secret}\r\n")));
    }
}

#[test]
fn a_newer_token_is_sent_as_bearer() {
    let fake = Fake::netbox(Vec::new(), Vec::new(), 10);
    let secret = format!("nbt_{}", token());
    fake.client(&secret).fetch_inventory().unwrap();
    let requests = fake.requests.lock().unwrap();
    assert!(requests[0].contains(&format!("\r\nAuthorization: Bearer {secret}\r\n")));
    // Without records with a site, the sites are not asked.
    assert_eq!(requests.len(), 2);
}

#[test]
fn unusable_records_are_skipped_or_cleaned() {
    let fake = Fake::netbox(
        vec![
            record(1, "evil\\u202ename", Some("192.0.2.1/24")),
            record(2, "bad", Some("-oProxyCommand=x/24")),
            r#"{"id":3,"name":null,"primary_ip":null,"site":null,"role":null}"#.to_owned(),
            r#"{"id":4,"name":"ok","primary_ip":{"address":"192.0.2.4"},"site":{"id":9,"name":"a\u0007"},
                "device_role":{"name":"Old"},"tags":[{"name":""}]}"#
                .to_owned(),
        ],
        Vec::new(),
        10,
    );
    let inventory = fake.client(&token()).fetch_inventory().unwrap();
    let why: Vec<_> = inventory.skipped.iter().map(|s| s.why).collect();
    assert_eq!(why, [Skip::BadName, Skip::BadAddress, Skip::BadName]);
    let host = inventory.list.get("netbox:device:4").unwrap();
    assert_eq!(
        (host.site.as_deref(), host.role.as_deref()),
        (None, Some("Old"))
    );
    assert!(host.tags.is_empty());
}

#[test]
fn an_expired_token_is_said_without_repeating_anything() {
    let secret = token();
    let echo = secret.clone();
    // A server that sends the token back.
    let fake = Fake::start(move |_, _, out| ok(out, "403 Forbidden", &echo));
    let client = fake.client(&secret);
    let error = client.fetch_inventory().unwrap_err();
    assert_eq!(error, Error::Denied);
    let through_source = client.fetch().unwrap_err();
    for text in [
        error.to_string(),
        format!("{error:?}"),
        through_source.to_string(),
        format!("{through_source:?}"),
        format!("{client:?}"),
    ] {
        assert!(!text.contains(&secret), "{text}");
    }
    let echo = secret.clone();
    let fake = Fake::start(move |_, _, out| ok(out, "200 OK", &format!(r#"{{"count":"{echo}"}}"#)));
    let error = fake.client(&secret).fetch().unwrap_err();
    assert!(!format!("{error} {error:?}").contains(&secret));
}

fn fails(handler: impl Fn(&str, usize, &mut dyn Write) + Send + Sync + 'static) -> Error {
    Fake::start(handler)
        .client(&token())
        .fetch_inventory()
        .unwrap_err()
}

#[test]
fn hostile_answers() {
    assert_eq!(
        fails(|_, _, out| ok(out, "302 Found\r\nLocation: https://example.org/", "")),
        Error::Redirect
    );
    assert_eq!(
        fails(|_, _, out| ok(out, "200 OK", "<html>")),
        Error::Protocol
    );
    assert_eq!(
        fails(|_, _, out| ok(out, "200 OK", &"[".repeat(100_000))),
        Error::Protocol
    );
    // More to come, but nothing in the page.
    assert_eq!(
        fails(|_, _, out| ok(out, "200 OK", &body(5, true, &[]))),
        Error::Protocol
    );
    // The same record again and again.
    assert_eq!(
        fails(|_, _, out| {
            ok(out, "200 OK", &body(5, true, &[record(1, "a", None)]));
        }),
        Error::Changed
    );
    // Fewer records than announced: hosts would seem removed.
    assert_eq!(
        fails(|_, _, out| {
            ok(out, "200 OK", &body(5, false, &[record(1, "a", None)]));
        }),
        Error::Changed
    );
    assert_eq!(
        fails(|_, _, out| ok(out, "200 OK", &body(netbox::MAX_RECORDS + 1, true, &[]))),
        Error::TooLarge
    );
    assert_eq!(
        fails(|_, _, out| {
            let _ = write!(out, "HTTP/1.1 200 OK\r\n\r\n");
            let block = [b' '; 64 * 1024];
            while out.write_all(&block).is_ok() {}
        }),
        Error::TooLarge
    );
}

#[test]
fn a_trickling_server_runs_into_the_deadline() {
    let fake = Fake::start(|_, _, out| {
        let _ = write!(out, "HTTP/1.1 200 OK\r\n\r\n");
        for _ in 0..100 {
            if out.write_all(b" ").and_then(|()| out.flush()).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let started = Instant::now();
    let result = fake
        .client(&token())
        .with_timeout(Duration::from_secs(1))
        .fetch_inventory();
    assert_eq!(result.unwrap_err(), Error::Timeout);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn an_unknown_certificate_is_refused_before_the_token_is_sent() {
    let fake = three();
    let client = Client::new(&fake.address, &token()).unwrap();
    assert!(matches!(client.fetch_inventory(), Err(Error::Tls(_))));
    // Trusting another CA is not enough either.
    let other = Fake::netbox(Vec::new(), Vec::new(), 10);
    let client = client.with_ca(other.ca.as_bytes()).unwrap();
    assert!(matches!(client.fetch_inventory(), Err(Error::Tls(_))));
    assert!(fake.requests.lock().unwrap().is_empty());
}

#[test]
fn a_certificate_for_another_name_is_refused() {
    let fake = three();
    // The certificate is for 127.0.0.1 only.
    let address = fake.address.replace("127.0.0.1", "localhost");
    let client = Client::new(&address, &token())
        .unwrap()
        .with_ca(fake.ca.as_bytes())
        .unwrap();
    let error = client.fetch_inventory().unwrap_err();
    // Where localhost is ::1 first, nothing listens there and 127.0.0.1 follows.
    assert!(matches!(error, Error::Tls(_)), "{error:?}");
}

#[test]
fn creating_a_client_connects_to_nothing() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = format!("https://{}", listener.local_addr().unwrap());
    let client = Client::new(&address, &token()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(listener.accept().is_err());
    drop(client);

    assert!(matches!(
        Client::new("http://127.0.0.1", &token()),
        Err(Error::Address)
    ));
    for bad in ["", "a b", "a\r\nX: y"] {
        assert!(matches!(Client::new(&address, bad), Err(Error::Token)));
    }
    let client = Client::new(&address, &token()).unwrap();
    assert!(matches!(
        client.with_ca(b"nothing"),
        Err(Error::Certificate)
    ));
}

#[test]
fn the_accepted_list_works_offline() {
    let fake = three();
    let mut state = State::default();
    let changes = state.review(&fake.client(&token()).fetch().unwrap());
    assert!(changes.iter().all(|c| c.kind() == Kind::New));
    assert!(state.accept_all(changes).unwrap().is_empty());
    let stored = state.to_toml().unwrap();
    assert!(!stored.contains(&token()[..20]));

    // Nothing listens any more.
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let offline = Client::new(&format!("https://{closed}"), &token()).unwrap();
    assert!(matches!(offline.fetch(), Err(sync::Error::Io(_))));

    let loaded = State::from_toml(&stored).unwrap();
    assert_eq!(loaded, state);
    assert_eq!(loaded.hosts().count(), 3);
    assert_eq!(group(loaded.hosts(), Grouping::Region).len(), 2);

    // Later the device moved: it is the same host, with a warning.
    let moved = Fake::netbox(
        vec![record(1, "sw1", Some("203.0.113.9/24"))],
        Vec::new(),
        10,
    );
    let mut state = loaded;
    let changes = state.review(&moved.client(&token()).fetch().unwrap());
    let changed = changes
        .iter()
        .find(|c| c.id() == "netbox:device:1")
        .unwrap();
    assert_eq!(changed.warnings, [Warning::Address]);
    assert_eq!(
        changes.iter().filter(|c| c.kind() == Kind::Removed).count(),
        2
    );
}

#[test]
fn groups() {
    let inventory = three().client(&token()).fetch_inventory().unwrap();
    let names = |by| -> Vec<(Option<&str>, Vec<&str>)> {
        group(inventory.list.hosts(), by)
            .into_iter()
            .map(|(key, hosts)| (key, hosts.iter().map(|h| h.name.as_str()).collect()))
            .collect()
    };
    let both = vec!["rt1.example.com", "sw1"];
    let rest = (None, vec!["vm1"]);
    assert_eq!(
        names(Grouping::Site),
        [rest.clone(), (Some("Harbour"), both.clone())]
    );
    assert_eq!(
        names(Grouping::Region),
        [rest.clone(), (Some("North"), both.clone())]
    );
    assert_eq!(
        names(Grouping::Role),
        [rest.clone(), (Some("Switch"), both.clone())]
    );
    assert_eq!(
        names(Grouping::Tag),
        [rest, (Some("core"), both.clone()), (Some("lab"), both)]
    );
}

#[test]
fn matches_existing_hosts() {
    let inventory = three().client(&token()).fetch_inventory().unwrap();
    let known = |key, name, address| Known { key, name, address };
    let known = [
        known("a", "SW1.example.com", "192.0.2.1"),
        known("b", "core", "2001:0db8:0:0::1"),
        known("c", "rt1.example.org", "203.0.113.1"),
        known("d", "other", "vm1.example.com"),
        known("e", "sw1", "203.0.113.2"),
        known("f", "nothing", "203.0.113.3"),
    ];
    let found: Vec<_> = match_hosts(inventory.list.hosts(), &known)
        .into_iter()
        .map(|m| (m.id, m.key, m.how))
        .collect();
    assert_eq!(
        found,
        [
            ("netbox:device:1", "a", Match::AddressAndName),
            ("netbox:device:1", "e", Match::Name),
            // The same label in another domain ("c") is not the same name.
            ("netbox:device:3", "b", Match::Address),
            ("netbox:vm:1", "d", Match::Name),
        ]
    );
}
