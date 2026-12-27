use std::process::ExitCode;

use egui_software_backend::{SoftwareBackend, SoftwareBackendAppConfiguration};
use ssh_manager::cli::{self, Command};
use ssh_manager::session::Session;
use ssh_manager::window::View;

struct App(View);

impl egui_software_backend::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut SoftwareBackend) {
        self.0.ui(ui);
    }
}

fn main() -> ExitCode {
    if vault::require_fips().is_err() {
        eprintln!("the FIPS cryptographic module is not active; refusing to start");
        return ExitCode::FAILURE;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = cli::parse(&args) else {
        eprintln!("{}", cli::USAGE);
        return ExitCode::from(2);
    };
    let mut view = View::default();
    let target = match command {
        Command::Version => {
            println!("ssh-manager {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Command::Open => None,
        Command::Show(file) => match std::fs::read(&file) {
            Ok(bytes) => {
                view.terminal.feed(&bytes);
                None
            }
            Err(error) => {
                eprintln!("cannot read {}: {error}", file.display());
                return ExitCode::FAILURE;
            }
        },
        Command::Connect(target) => Some(target),
    };
    run(view, target)
}

fn run(view: View, target: Option<cli::Target>) -> ExitCode {
    let config = SoftwareBackendAppConfiguration::new()
        .inner_size(Some(egui::vec2(900.0, 560.0)))
        .title(Some("ssh-manager".to_owned()));
    let mut start = Some(view);
    let result = egui_software_backend::run_app_with_software_backend(config, move |context| {
        context.set_visuals(egui::Visuals::dark());
        let mut view = start.take().unwrap_or_default();
        if let Some(target) = target.clone() {
            let wake = context.clone();
            view.session = Some(Session::start(target, known_hosts(), (80, 24), move || {
                wake.request_repaint()
            }));
        }
        App(view)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cannot open a window: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The user's own list of known servers. Only read, never written.
fn known_hosts() -> String {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(home)
        .map(|home| std::path::Path::new(&home).join(".ssh").join("known_hosts"))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default()
}
