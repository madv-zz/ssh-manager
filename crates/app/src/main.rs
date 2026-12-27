use std::process::ExitCode;

use egui_software_backend::{SoftwareBackend, SoftwareBackendAppConfiguration};
use ssh_manager::cli::{self, Command};
use ssh_manager::resolve::Environment;
use ssh_manager::session::Session;
use ssh_manager::sidebar;
use ssh_manager::window::View;
use ssh_manager::workspace::{Tab, Workspace, marked_production};

struct App(Workspace);

impl egui_software_backend::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut SoftwareBackend) {
        self.0.ui(ui);
    }
}

/// What to show when the window opens.
#[derive(Clone)]
enum Start {
    Nothing,
    File(String, Vec<u8>),
    Connect(cli::Target),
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
    let start = match command {
        Command::Version => {
            println!("ssh-manager {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Command::Open => Start::Nothing,
        Command::Show(file) => match std::fs::read(&file) {
            Ok(bytes) => Start::File(file.display().to_string(), bytes),
            Err(error) => {
                eprintln!("cannot read {}: {error}", file.display());
                return ExitCode::FAILURE;
            }
        },
        Command::Connect(target) => Start::Connect(target),
    };
    run(start)
}

fn run(start: Start) -> ExitCode {
    let config = SoftwareBackendAppConfiguration::new()
        .inner_size(Some(egui::vec2(1100.0, 640.0)))
        .title(Some("ssh-manager".to_owned()));
    let result = egui_software_backend::run_app_with_software_backend(config, move |context| {
        context.set_visuals(egui::Visuals::dark());
        let environment = Environment::of_this_user();
        let (wake, surroundings) = (context.clone(), environment.clone());
        let mut workspace = Workspace::new(Box::new(move |target| {
            let wake = wake.clone();
            Session::start(target.clone(), surroundings.clone(), (80, 24), move || {
                wake.request_repaint();
            })
        }));
        workspace.sidebar.hosts = sidebar::from_ssh_config(&environment);
        match start.clone() {
            Start::Nothing => {}
            Start::File(title, bytes) => {
                let mut view = View::default();
                view.terminal.feed(&bytes);
                workspace.add(Tab {
                    title,
                    target: None,
                    production: false,
                    view,
                });
            }
            Start::Connect(target) => {
                let production = marked_production(&environment, &target);
                workspace.open(target, production);
            }
        }
        App(workspace)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cannot open a window: {error}");
            ExitCode::FAILURE
        }
    }
}
