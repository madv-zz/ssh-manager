//! A fetch that nobody waits for any more lets go of its connection.

use std::io::Read;
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

fn connected_at() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

#[test]
fn a_stopped_fetch_closes_its_connection() {
    // A server that takes the connection and then says nothing.
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let address = format!("https://{}/list", listener.local_addr().expect("address"));
    let (seen, connected) = mpsc::channel();
    let (gone, closed) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().expect("accept");
        seen.send(()).expect("report");
        let mut sink = [0; 4096];
        while peer.read(&mut sink).is_ok_and(|n| n > 0) {}
        let _ = gone.send(());
    });
    // Made for this run: none in the repository.
    let password = format!("{}-{}", std::process::id(), connected_at());
    let stop = netbox::Stop::default();
    let held = stop.clone();
    let (answer, result) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = answer.send(netbox::get_file(&address, Some("ann"), &password, &held));
    });
    connected
        .recv_timeout(Duration::from_secs(20))
        .expect("connected");
    assert!(result.try_recv().is_err(), "nothing ended it yet");
    stop.stop();
    // Far within the minute a request may take.
    let outcome = result
        .recv_timeout(Duration::from_secs(5))
        .expect("the fetch ends");
    assert!(outcome.is_err());
    closed
        .recv_timeout(Duration::from_secs(5))
        .expect("the connection closes");
}
