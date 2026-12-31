//! NetBox as a source of hosts. Read only: nothing but `GET` is ever sent.
//!
//! Creating a [`Client`] opens no connection; only [`Client::fetch_inventory`]
//! (or [`Source::fetch`]) does. What comes back goes through the same
//! [`sync::State::review`] as any shared list, and the accepted state is what
//! is shown and used without a network.
//!
//! The server is not trusted: sizes, counts and time are bounded, redirects
//! and the URLs in an answer are never followed, and no error repeats anything
//! the server sent.

mod group;
mod http;
mod matching;

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use sync::{Access, Host, List, MAX_HOSTS, Source};
use zeroize::Zeroizing;

pub use group::{Grouping, group};
pub use matching::{Known, Match, Matched, match_hosts};

/// Records asked per page; a server may give fewer.
const PAGE: usize = 250;
const MAX_PAGES: usize = 2_000;
/// The most devices, virtual machines or sites, with or without address.
pub const MAX_RECORDS: usize = 50_000;
/// All answers of one fetch together.
const MAX_TOTAL_BYTES: usize = 128 * 1024 * 1024;
const MAX_TOKEN: usize = 512;
const MAX_TAGS: usize = 32;
const TIMEOUT: Duration = Duration::from_secs(300);

/// Never holds anything the server sent, nor the token.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Not an `https://host[:port][/path]` address.
    Address,
    /// Empty, too long or with characters a token cannot have.
    Token,
    /// The extra CA certificate could not be read.
    Certificate,
    /// The certificate or the TLS connection was refused.
    Tls(String),
    Unreachable(std::io::ErrorKind),
    Timeout,
    /// The token is wrong, expired or may not read this.
    Denied,
    /// The server answered with a redirect, which is not followed.
    Redirect,
    /// Another HTTP status than 200.
    Status(u16),
    TooLarge,
    /// Not the answer of a NetBox API.
    Protocol,
    /// The records changed while reading them; try again.
    Changed,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Address => f.write_str("the NetBox address must be https://host[:port][/path]"),
            Error::Token => f.write_str("this is not an API token"),
            Error::Certificate => f.write_str("the CA certificate cannot be read"),
            Error::Tls(why) => write!(f, "secure connection refused: {why}"),
            Error::Unreachable(kind) => write!(f, "NetBox cannot be reached: {kind}"),
            Error::Timeout => f.write_str("NetBox did not answer in time"),
            Error::Denied => f.write_str("NetBox refused the token (wrong, expired or no rights)"),
            Error::Redirect => f.write_str("NetBox redirects; enter the address it redirects to"),
            Error::Status(code) => write!(f, "NetBox answered with HTTP status {code}"),
            Error::TooLarge => f.write_str("the answer of NetBox is too large"),
            Error::Protocol => f.write_str("this does not answer like a NetBox API"),
            Error::Changed => f.write_str("NetBox changed while reading; try again"),
        }
    }
}

impl std::error::Error for Error {}

/// Why a device or virtual machine is not in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// No primary IP address.
    NoAddress,
    /// The primary IP address is not one.
    BadAddress,
    /// No name, or one that may not be shown.
    BadName,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Object {
    Device,
    VirtualMachine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Skipped {
    pub object: Object,
    /// The id in NetBox.
    pub id: u64,
    pub why: Skip,
}

/// The result of one complete fetch.
#[derive(Debug)]
pub struct Inventory {
    pub list: List,
    pub skipped: Vec<Skipped>,
    /// Site and name of every device that has both, with or without address.
    pub device_sites: Vec<(String, String)>,
    /// Records seen, with and without address.
    pub devices: usize,
    pub virtual_machines: usize,
}

/// Ends what is being fetched: the connection is closed within a moment. All
/// clones are one.
#[derive(Clone, Debug, Default)]
pub struct Stop(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn stopped(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

pub struct Client {
    url: http::Url,
    /// The value of the `Authorization` header.
    authorization: Zeroizing<String>,
    ca: Vec<rustls::pki_types::CertificateDer<'static>>,
    timeout: Duration,
    stop: Stop,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// `address` as in the browser, `token` an API token (read only is enough).
    /// No connection is made.
    pub fn new(address: &str, token: &str) -> Result<Self, Error> {
        let url = http::Url::parse(address).ok_or(Error::Address)?;
        if token.is_empty()
            || token.len() > MAX_TOKEN
            || !token.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(Error::Token);
        }
        // NetBox 4.5 added a second kind of token, sent as a bearer token.
        let scheme = if token.starts_with("nbt_") {
            "Bearer"
        } else {
            "Token"
        };
        // Room for both at once: growing would leave copies behind.
        let mut authorization =
            Zeroizing::new(String::with_capacity(scheme.len() + 1 + token.len()));
        authorization.push_str(scheme);
        authorization.push(' ');
        authorization.push_str(token);
        Ok(Self {
            url,
            authorization,
            ca: Vec::new(),
            timeout: TIMEOUT,
            stop: Stop::default(),
        })
    }

    /// Also trust the CA certificates in this PEM text.
    pub fn with_ca(mut self, pem: &[u8]) -> Result<Self, Error> {
        use rustls::pki_types::{CertificateDer, pem::PemObject};
        let found: Result<Vec<_>, _> = CertificateDer::pem_slice_iter(pem).collect();
        let found = found.map_err(|_| Error::Certificate)?;
        if found.is_empty() {
            return Err(Error::Certificate);
        }
        self.ca.extend(found);
        Ok(self)
    }

    /// The most time one fetch may take, all pages together.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Give up as soon as `stop` is used.
    pub fn stopped_by(mut self, stop: Stop) -> Self {
        self.stop = stop;
        self
    }

    /// Read all devices and virtual machines. All or nothing: a partial list
    /// would look like removed hosts.
    pub fn fetch_inventory(&self) -> Result<Inventory, Error> {
        let mut session = Session {
            client: self,
            tls: http::config(&self.ca)?,
            deadline: Instant::now()
                .checked_add(self.timeout)
                .ok_or(Error::Timeout)?,
            bytes: 0,
        };
        let devices: Vec<Record> = session.all("/api/dcim/devices/", "&exclude=config_context")?;
        let machines: Vec<Record> = session.all(
            "/api/virtualization/virtual-machines/",
            "&exclude=config_context",
        )?;
        // Only a site knows its region.
        let needs_sites = devices.iter().chain(&machines).any(|r| r.site.is_some());
        let sites: Vec<Site> = if needs_sites {
            session.all("/api/dcim/sites/", "")?
        } else {
            Vec::new()
        };
        let sites: BTreeMap<u64, Place> = sites
            .into_iter()
            .map(|site| {
                let place = Place {
                    region: site.region.and_then(|r| label(r.name)),
                    group: site.group.and_then(|g| label(g.name)),
                };
                (site.id, place)
            })
            .collect();
        let device_sites = devices
            .iter()
            .filter_map(|r| {
                let site = label(r.site.as_ref()?.name.clone())?;
                Some((site, label(r.name.clone()?)?))
            })
            .collect();

        let mut hosts = Vec::new();
        let mut skipped = Vec::new();
        let counts = (devices.len(), machines.len());
        let records = devices
            .into_iter()
            .map(|r| (Object::Device, r))
            .chain(machines.into_iter().map(|r| (Object::VirtualMachine, r)));
        for (object, record) in records {
            let id = record.id;
            match host(object, record, &sites) {
                Ok(host) => hosts.push(host),
                Err(why) => skipped.push(Skipped { object, id, why }),
            }
            if hosts.len() > MAX_HOSTS {
                return Err(Error::TooLarge);
            }
        }
        Ok(Inventory {
            list: List::new(Access::Everyone, hosts).map_err(|_| Error::Protocol)?,
            skipped,
            device_sites,
            devices: counts.0,
            virtual_machines: counts.1,
        })
    }
}

impl Source for Client {
    /// As [`Client::fetch_inventory`], without what was skipped. The cause of
    /// an error is the [`Error`] inside [`sync::Error::Io`].
    fn fetch(&self) -> Result<List, sync::Error> {
        self.fetch_inventory()
            .map(|inventory| inventory.list)
            .map_err(|error| sync::Error::Io(std::io::Error::other(error)))
    }
}

struct Session<'a> {
    client: &'a Client,
    tls: std::sync::Arc<rustls::ClientConfig>,
    deadline: Instant,
    bytes: usize,
}

impl Session<'_> {
    /// All pages of one list. The `next` URL of an answer only says whether
    /// there is more; the request is always built here, so that the token
    /// cannot be sent anywhere else.
    fn all<T: DeserializeOwned + Identified>(
        &mut self,
        path: &str,
        query: &str,
    ) -> Result<Vec<T>, Error> {
        let mut found: Vec<T> = Vec::new();
        let mut ids = BTreeSet::new();
        let mut total = None;
        for _ in 0..MAX_PAGES {
            let target = format!("{path}?limit={PAGE}&offset={}{query}", found.len());
            let body = http::get(
                &self.client.url,
                &target,
                &self.client.authorization,
                &self.tls,
                self.deadline,
                &self.client.stop,
            )?;
            self.bytes += body.len();
            if self.bytes > MAX_TOTAL_BYTES {
                return Err(Error::TooLarge);
            }
            let page: Page<T> = serde_json::from_slice(&body).map_err(|_| Error::Protocol)?;
            if page.count > MAX_RECORDS {
                return Err(Error::TooLarge);
            }
            if total.replace(page.count).is_some_and(|t| t != page.count) {
                return Err(Error::Changed);
            }
            let empty = page.results.is_empty();
            for record in page.results {
                if !ids.insert(record.id()) {
                    return Err(Error::Changed);
                }
                found.push(record);
            }
            if found.len() > page.count {
                return Err(Error::Changed);
            }
            if page.next.is_none() {
                return if found.len() == page.count {
                    Ok(found)
                } else {
                    Err(Error::Changed)
                };
            }
            if empty {
                return Err(Error::Protocol);
            }
        }
        Err(Error::TooLarge)
    }
}

trait Identified {
    fn id(&self) -> u64;
}

#[derive(Deserialize)]
struct Page<T> {
    count: usize,
    next: Option<serde::de::IgnoredAny>,
    results: Vec<T>,
}

/// The fields used of a device or a virtual machine.
#[derive(Deserialize)]
struct Record {
    id: u64,
    name: Option<String>,
    primary_ip: Option<Address>,
    site: Option<Reference>,
    role: Option<Named>,
    /// What older versions of NetBox call the role of a device.
    device_role: Option<Named>,
    #[serde(default)]
    tags: Vec<Named>,
    /// Devices only.
    device_type: Option<DeviceType>,
}

#[derive(Deserialize)]
struct DeviceType {
    manufacturer: Option<Named>,
}

impl Identified for Record {
    fn id(&self) -> u64 {
        self.id
    }
}

#[derive(Deserialize)]
struct Address {
    address: String,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Reference {
    id: u64,
    name: String,
}

#[derive(Deserialize)]
struct Site {
    id: u64,
    region: Option<Named>,
    group: Option<Named>,
}

/// What only a site knows.
struct Place {
    region: Option<String>,
    group: Option<String>,
}

impl Identified for Site {
    fn id(&self) -> u64 {
        self.id
    }
}

/// An attribute that may not be shown is left out; the host stays.
fn label(value: String) -> Option<String> {
    sync::is_label(&value).then_some(value)
}

fn host(object: Object, record: Record, sites: &BTreeMap<u64, Place>) -> Result<Host, Skip> {
    let name = record.name.and_then(label).ok_or(Skip::BadName)?;
    let primary = record.primary_ip.ok_or(Skip::NoAddress)?.address;
    let address: IpAddr = primary
        .split_once('/')
        .map_or(primary.as_str(), |(address, _)| address)
        .parse()
        .map_err(|_| Skip::BadAddress)?;
    let tags: BTreeSet<String> = record
        .tags
        .into_iter()
        .filter_map(|t| label(t.name))
        .collect();
    let kind = match object {
        Object::Device => "device",
        Object::VirtualMachine => "vm",
    };
    let place = record.site.as_ref().and_then(|s| sites.get(&s.id));
    Ok(Host {
        // By the number in NetBox: a renamed device stays the same host.
        id: format!("netbox:{kind}:{}", record.id),
        name,
        address: address.to_string(),
        port: 22,
        region: place.and_then(|p| p.region.clone()),
        site_group: place.and_then(|p| p.group.clone()),
        manufacturer: record
            .device_type
            .filter(|_| object == Object::Device)
            .and_then(|t| label(t.manufacturer?.name)),
        site: record.site.and_then(|s| label(s.name)),
        role: record
            .role
            .or(record.device_role)
            .and_then(|r| label(r.name)),
        tags: tags.into_iter().take(MAX_TAGS).collect(),
        ..Host::default()
    })
}

/// Read one file over HTTPS (WebDAV serves files with a plain `GET`), with
/// Basic authentication when a user is given. Certificates are checked as for
/// NetBox; redirects are not followed.
pub fn get_file(
    address: &str,
    user: Option<&str>,
    password: &str,
    stop: &Stop,
) -> Result<Vec<u8>, Error> {
    get_file_trusting(address, user, password, &[], stop)
}

/// As [`get_file`], and also trust the CA certificates in this PEM text.
pub fn get_file_trusting(
    address: &str,
    user: Option<&str>,
    password: &str,
    ca: &[u8],
    stop: &Stop,
) -> Result<Vec<u8>, Error> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let extra = CertificateDer::pem_slice_iter(ca)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Error::Certificate)?;
    let (url, path) = http::file(address).ok_or(Error::Address)?;
    let authorization = match user {
        Some(user) => {
            if user.contains(':') || user.len() + password.len() > MAX_TOKEN {
                return Err(Error::Token);
            }
            let pair = zeroize::Zeroizing::new(format!("{user}:{password}"));
            basic(pair.as_bytes())
        }
        None => zeroize::Zeroizing::new(String::new()),
    };
    let deadline = Instant::now().checked_add(TIMEOUT).ok_or(Error::Timeout)?;
    http::get(
        &url,
        &path,
        &authorization,
        &http::config(&extra)?,
        deadline,
        stop,
    )
}

/// `Basic` and the base64 of `user:password` (RFC 7617).
fn basic(pair: &[u8]) -> zeroize::Zeroizing<String> {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    // Room for all of it: growing would leave copies behind.
    let mut text = zeroize::Zeroizing::new(String::with_capacity(6 + pair.len().div_ceil(3) * 4));
    text.push_str("Basic ");
    for chunk in pair.chunks(3) {
        let mut three = [0; 3];
        three[..chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes([0, three[0], three[1], three[2]]);
        for place in 0..4 {
            if place <= chunk.len() {
                let digit = (bits >> (18 - 6 * place)) & 63;
                text.push(char::from(DIGITS[digit as usize]));
            } else {
                text.push('=');
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_authentication_is_base64() {
        assert_eq!(
            basic(b"Aladdin:open sesame").as_str(),
            "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(basic(b"a:b").as_str(), "Basic YTpi");
        assert_eq!(basic(b"ab:c").as_str(), "Basic YWI6Yw==");
    }

    #[test]
    fn a_file_address_is_https_with_a_path() {
        assert!(http::file("https://files.example.com/dav/team%20a/hosts.toml").is_some());
        for wrong in [
            "http://x/a",
            "https://x",
            "https://x/",
            "https://u@x/a",
            "https://x/a b",
        ] {
            assert!(http::file(wrong).is_none(), "{wrong}");
        }
    }
}
