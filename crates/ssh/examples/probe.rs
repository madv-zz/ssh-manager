//! Log in once, run one command, print its output. For checking real equipment.
//!
//! `probe [--legacy] HOST PORT USER KNOWN_HOSTS KEY|- COMMAND`
//!
//! The host key must already be in `KNOWN_HOSTS`; the file is only read. With
//! `-` instead of a key file, a password is read from standard input, so it
//! never appears in the process list. The input is not hidden: pipe it in.

use std::io::BufRead;
use std::process::ExitCode;

use ssh::keys::load_secret_key;
use ssh::known_hosts::{Recorded, Verdict};
use ssh::{Connection, Error, HostCheck, Policy};

const USAGE: &str = "usage: probe [--legacy] HOST PORT USER KNOWN_HOSTS KEY|- COMMAND";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let policy = if args.first().is_some_and(|a| a == "--legacy") {
        args.remove(0);
        Policy::Legacy
    } else {
        Policy::Strict
    };
    let [host, port, user, known_hosts, key, command] = args.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let Ok(port) = port.parse::<u16>() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match probe(policy, host, port, user, known_hosts, key, command).await {
        Ok(output) => {
            print!("{}", String::from_utf8_lossy(&output));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("failed: {error:?}");
            ExitCode::FAILURE
        }
    }
}

async fn probe(
    policy: Policy,
    host: &str,
    port: u16,
    user: &str,
    known_hosts: &str,
    key: &str,
    command: &str,
) -> Result<Vec<u8>, Error> {
    let text = std::fs::read_to_string(known_hosts).unwrap_or_default();
    let recorded = Recorded::find(&text, host, port);
    let prefer = recorded.algorithms();
    let check = HostCheck::new(move |key| recorded.judge(key) == Verdict::Trusted);
    let mut connection = Connection::open(host, port, policy, check.prefer(prefer)).await?;
    if key == "-" {
        let mut password = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut password)
            .map_err(|error| Error::Protocol(russh::Error::from(error)))?;
        connection
            .login_with_password(user, password.trim_end_matches(['\r', '\n']))
            .await?;
    } else {
        let key = load_secret_key(key, None).map_err(|_| Error::AuthRefused)?;
        connection.login_with_key(user, key).await?;
    }
    let output = connection.run(command).await?;
    connection.close().await?;
    Ok(output)
}
