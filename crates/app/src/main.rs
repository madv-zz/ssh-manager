use std::process::ExitCode;

const USAGE: &str = "usage: ssh-manager [--version]";

fn run(args: &[String]) -> Result<String, String> {
    match args {
        [flag] if flag == "--version" => Ok(format!("ssh-manager {}", env!("CARGO_PKG_VERSION"))),
        [] => Ok("ssh-manager is a pre-release without a user interface yet.".to_owned()),
        _ => Err(USAGE.to_owned()),
    }
}

fn main() -> ExitCode {
    if vault::require_fips().is_err() {
        eprintln!("the FIPS cryptographic module is not active; refusing to start");
        return ExitCode::FAILURE;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(2)
        }
    }
}
