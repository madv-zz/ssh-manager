//! Against a small fake NetBox in this process, over TLS with certificates made
//! here.

mod fake;

use std::io::Write;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use fake::{Fake, body, ok, token};
use netbox::{Client, Error, Grouping, Known, Match, Skip, group, match_hosts};
use sync::{Kind, Source, State, Warning};

fn record(id: u32, name: &str, address: Option<&str>) -> String {
    let ip = address.map_or("null".to_owned(), |a| format!(r#"{{"address":"{a}"}}"#));
    format!(
        r#"{{"id":{id},"name":"{name}","primary_ip":{ip},"site":{{"id":1,"name":"Harbour"}},
            "role":{{"name":"Switch"}},"tags":[{{"name":"core"}},{{"name":"lab"}}],"other":[1,2],
            "device_type":{{"manufacturer":{{"name":"Huawei"}}}}}}"#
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
    assert_eq!(router.site_group.as_deref(), Some("Cabinet"));
    assert_eq!(router.manufacturer.as_deref(), Some("Huawei"));
    assert_eq!(
        inventory.list.get("netbox:vm:1").unwrap().manufacturer,
        None
    );
    // The device without an address still counts for its site.
    let panel = ("Harbour".to_owned(), "panel".to_owned());
    assert!(inventory.device_sites.contains(&panel));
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

#[test]
fn a_file_is_fetched_with_the_password() {
    let fake = Fake::start(|path, _, out| match path {
        "/dav/hosts.toml" => ok(out, "200 OK", "content"),
        _ => ok(out, "404 Not Found", ""),
    });
    let address = format!("{}/dav/hosts.toml", fake.address);
    let password = token();
    let get = |user| {
        netbox::get_file_trusting(
            &address,
            user,
            &password,
            fake.ca.as_bytes(),
            &netbox::Stop::default(),
        )
    };
    assert_eq!(get(Some("ann")).unwrap(), b"content");
    assert_eq!(get(None).unwrap(), b"content");
    {
        let requests = fake.requests.lock().unwrap();
        assert!(requests[0].contains("\r\nAuthorization: Basic "));
        assert!(!requests[1].contains("Authorization"));
    }
    // A certificate of an unknown authority is refused.
    let refused = netbox::get_file(&address, Some("ann"), &password, &netbox::Stop::default());
    assert!(matches!(refused, Err(Error::Tls(_))), "{refused:?}");
}
