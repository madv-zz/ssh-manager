use std::io::IsTerminal;
mod host;

use std::process::ExitCode;

use ssh_manager::cli::{self, Command};
use ssh_manager::prefs::Prefs;
use ssh_manager::resolve::Environment;
use ssh_manager::screen_lock;
use ssh_manager::session::Session;
use ssh_manager::sidebar;
use ssh_manager::storage::{self, Appearance};
use ssh_manager::tunnels::X11;
use ssh_manager::window::View;
use ssh_manager::wipe::{self, Places};
use ssh_manager::workspace::{Tab, Workspace, tag_of};

/// Threads that draw the window. More did not draw sooner than four, and took
/// more processor time and memory (docs/measurements.md).
const DRAWING_THREADS: usize = 4;

/// What to show when the window opens.
#[derive(Clone)]
enum Start {
    Nothing,
    File(String, Vec<u8>),
    Connect(cli::Target),
}

/// `--destroy`: refused when the input is not a terminal, so that a pipe or an
/// ordinary script cannot confirm it.
fn destroy() -> ExitCode {
    let input = std::io::stdin();
    let Some(data) = storage::data_directory() else {
        eprintln!("cannot find the program; nothing was removed");
        return ExitCode::FAILURE;
    };
    let mut prefs = Prefs {
        language: Environment::of_this_user().language,
        ..Prefs::default()
    };
    Appearance::read(&data).apply(&mut prefs);
    if !input.is_terminal() {
        eprintln!("{}", prefs.texts().wipe_needs_terminal);
        return ExitCode::FAILURE;
    }
    let places = Places {
        data,
        program: std::env::current_exe().ok(),
    };
    let out = &mut std::io::stdout();
    match wipe::command_line(&places, &mut input.lock(), out, prefs.texts()) {
        Ok(true) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn main() -> ExitCode {
    // git starts this program in place of ssh; see `git_source`.
    #[cfg(feature = "git")]
    if let Some(done) = ssh_manager::git_source::relay() {
        return done;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = cli::parse(&args) else {
        eprintln!("{}", cli::USAGE);
        return ExitCode::from(2);
    };
    // Before the check below: wiping needs no cryptography and must not wait
    // for it.
    if command == Command::Destroy {
        return destroy();
    }
    if vault::require_fips().is_err() {
        eprintln!("the FIPS cryptographic module is not active; refusing to start");
        return ExitCode::FAILURE;
    }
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
        Command::Destroy => return destroy(),
    };
    run(start)
}

fn run(start: Start) -> ExitCode {
    let size = egui::vec2(1100.0, 640.0);
    let processors = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    // Without this the renderer starts a thread for every processor.
    if let Err(error) = rayon::ThreadPoolBuilder::new()
        .num_threads(processors.min(DRAWING_THREADS))
        .build_global()
    {
        eprintln!("cannot start the drawing threads: {error}");
        return ExitCode::FAILURE;
    }
    let result = host::run("ssh-manager", size, move |context| {
        let mut environment = Environment::of_this_user();
        let (wake, surroundings) = (context.clone(), environment.clone());
        let mut workspace = Workspace::new(Box::new(move |target, extras| {
            let wake = wake.clone();
            let surroundings = Environment {
                language: extras.language,
                known_hosts: extras.known_hosts,
                keys: extras.keys,
                passwords: extras.passwords,
                exceptions: extras.exceptions,
                vnc_exceptions: extras.vnc_exceptions,
                profiles: extras.profiles,
                shown: extras.shown,
                read_ssh_config: extras.read_ssh_config,
                ..surroundings.clone()
            };
            let x11 = X11::asked(extras.x11);
            Session::start_with_x11(target.clone(), surroundings, (80, 24), x11, move || {
                wake.request_repaint();
            })
        }));
        workspace.prefs.language = environment.language;
        let wake = context.clone();
        workspace.screen_lock = Some(screen_lock::system(move || wake.request_repaint()));
        // Until the choice can be stored it is asked at every start.
        workspace.ask_profile = true;
        // Without a data directory nothing is kept.
        if let Some(directory) = storage::data_directory() {
            workspace.use_data(directory);
            workspace.wipe.program = std::env::current_exe().ok();
            workspace
                .updates
                .program
                .clone_from(&workspace.wipe.program);
        }
        workspace.start_setup();
        environment.read_ssh_config = workspace.prefs.ssh_config;
        workspace.sidebar.hosts = sidebar::from_ssh_config(&environment);
        workspace.sidebar.environment = Some(environment.clone());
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
                let tag = tag_of(&environment, &target);
                workspace.open(target, &tag);
            }
        }
        Box::new(move |ui: &mut egui::Ui| workspace.ui(ui)) as host::Draw
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cannot open a window: {error}");
            ExitCode::FAILURE
        }
    }
}
