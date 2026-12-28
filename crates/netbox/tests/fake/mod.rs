//! A small fake NetBox over TLS, with certificates made at run time. Shared by
//! the tests of this crate and of the window.

// Not every test uses all of it.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use netbox::Client;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

pub const DEVICES: &str = "/api/dcim/devices/";
pub const MACHINES: &str = "/api/virtualization/virtual-machines/";
pub const SITES: &str = "/api/dcim/sites/";

/// Made at run time: there is no token in this file.
pub fn token() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    format!("{:040x}", now.as_nanos())
}

/// One DER value.
pub fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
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
pub fn certificate(key: &EcdsaKeyPair, name: &str, signer: &EcdsaKeyPair, ca: bool) -> Vec<u8> {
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

pub fn pem(certificate: &[u8]) -> String {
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

pub struct Fake {
    pub address: String,
    pub ca: String,
    pub requests: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    /// The handler gets the path, the offset and where to write the answer.
    pub fn start(handler: impl Fn(&str, usize, &mut dyn Write) + Send + Sync + 'static) -> Self {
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
    pub fn netbox(devices: Vec<String>, machines: Vec<String>, size: usize) -> Self {
        let sites = vec![
            r#"{"id":1,"region":{"name":"North"},"group":{"name":"Cabinet"}}"#.to_owned(),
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

    pub fn client(&self, token: &str) -> Client {
        Client::new(&self.address, token)
            .unwrap()
            .with_ca(self.ca.as_bytes())
            .unwrap()
    }
}

pub fn ok(out: &mut dyn Write, status: &str, body: &str) {
    let _ = write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

/// A `next` pointing elsewhere: it must never matter where.
pub fn body(count: usize, next: bool, results: &[String]) -> String {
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
