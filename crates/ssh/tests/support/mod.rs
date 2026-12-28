//! A throwaway OpenSSH server on the loopback interface, run as this user.
#![allow(dead_code, reason = "not every test file uses every helper")]

use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use ssh::keys::{PrivateKey, PublicKey, load_secret_key};

pub struct Server {
    pub dir: PathBuf,
    pub port: u16,
    _process: Running,
}

/// Kills and reaps the server however a test ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Server {
    /// Start a server. `options` are extra `sshd_config` lines; `host_key` is
    /// the `ssh-keygen` type and size of its host key.
    pub fn start(options: &str, host_key: (&str, u32)) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ssh-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        keygen(&dir.join("host"), host_key.0, host_key.1);
        fs::write(dir.join("authorized_keys"), "").expect("authorized_keys");
        // A second host key, served only when `options` names it.
        keygen(&dir.join("host2"), "ecdsa", 256);
        let options = options.replace("{dir}", &dir.display().to_string());

        // Another test can take the port between choosing and binding it.
        for _ in 0..5 {
            if let Some(server) = Self::launch(&dir, &options) {
                return server;
            }
        }
        panic!("sshd found no free port");
    }

    /// `None` when the chosen port was taken in the meantime.
    fn launch(dir: &Path, options: &str) -> Option<Self> {
        let port = free_port();
        let base = dir.display();
        // IPv4 only: a forward would otherwise listen on both loopback
        // addresses and be content with one, which can leave its port on
        // 127.0.0.1 to the server of another test.
        fs::write(
            dir.join("sshd_config"),
            format!(
                "Port {port}\nAddressFamily inet\nListenAddress 127.0.0.1\nHostKey {base}/host\n\
                 AuthorizedKeysFile {base}/authorized_keys\nPidFile {base}/pid\n\
                 StrictModes no\nUsePAM no\nPasswordAuthentication no\n\
                 LogLevel DEBUG2\n{options}\n"
            ),
        )
        .expect("config");
        let child = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(dir.join("sshd_config"))
            .stdout(Stdio::null())
            .stderr(fs::File::create(dir.join("log")).expect("log"))
            .spawn()
            .expect("start sshd (install openssh-server)");
        let process = Running(child);

        let started = Instant::now();
        // Watch the log rather than connecting, so the log holds only the test.
        loop {
            let log = fs::read_to_string(dir.join("log")).unwrap_or_default();
            if log.contains("Address already in use") {
                return None;
            }
            if log.contains("Server listening on") {
                let dir = dir.to_path_buf();
                return Some(Self {
                    dir,
                    port,
                    _process: process,
                });
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "sshd did not start:\n{log}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Create a user key and allow it to log in.
    pub fn user_key(&self, kind: &str, size: u32) -> PrivateKey {
        let path = self.dir.join(format!("user-{kind}-{size}"));
        keygen(&path, kind, size);
        let mut allowed = fs::read_to_string(self.dir.join("authorized_keys")).expect("read");
        allowed += &fs::read_to_string(path.with_extension("pub")).expect("public key");
        fs::write(self.dir.join("authorized_keys"), allowed).expect("write");
        load_secret_key(&path, None).expect("load key")
    }

    pub fn host_public_key(&self) -> PublicKey {
        let line = fs::read_to_string(self.dir.join("host.pub")).expect("host key");
        PublicKey::from_openssh(&line).expect("parse host key")
    }

    /// A check that trusts exactly this server's host key.
    pub fn trust(&self) -> ssh::HostCheck {
        let expected = self.host_public_key();
        ssh::HostCheck::new(move |key| key.key_data() == expected.key_data())
    }

    pub fn log(&self) -> String {
        fs::read_to_string(self.dir.join("log")).unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn user() -> String {
    let out = Command::new("id").arg("-un").output().expect("id");
    String::from_utf8(out.stdout)
        .expect("utf-8")
        .trim()
        .to_owned()
}

pub fn can_connect(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("free port")
        .port()
}

fn keygen(path: &Path, kind: &str, size: u32) {
    let mut command = Command::new("ssh-keygen");
    command.args(["-q", "-N", "", "-C", "test", "-t", kind, "-f"]);
    command.arg(path);
    if size > 0 {
        command.args(["-b", &size.to_string()]);
    }
    assert!(command.status().expect("ssh-keygen").success(), "keygen");
}
