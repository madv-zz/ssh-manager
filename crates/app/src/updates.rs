//! "Updates": look for a newer release, read one from a folder, and the
//! reminder for an old version. The rules are in `crates/update`.
//!
//! Nothing goes over the network before a click, and nothing is installed
//! before a second one that names the version. Reading, downloading and
//! writing happen on a thread of their own.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use egui::{Context, Panel, Ui, Window};
use update::{Error, Folder, Https, Offer, Platform, PublicKey, Running, Source, Version};

use crate::date;
use crate::file_picker::{Chooser, Want};
use crate::lang::{Texts, fill};

/// The highest version ever offered, kept readable in the data directory: it
/// is needed without the vault too. Whoever can change it can change the
/// program beside it.
pub(crate) const SEEN: &str = "update-seen.toml";
pub(crate) const SEEN_NEW: &str = "update-seen.new";
pub(crate) const SEEN_KEY: &str = "highest_seen = ";
/// Locked while the above is written and while files are installed, so that two
/// windows cannot put an older release over a newer one.
pub(crate) const LOCK: &str = "update.lock";

type Files = Box<dyn Source + Send>;

/// Makes the source of the "Check for updates" button; only called after a
/// click.
pub type Online = Arc<dyn Fn() -> Result<Files, Error> + Send + Sync>;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Failure {
    Update(Error),
    NoKey,
    /// The highest version offered cannot be read or kept.
    Memory(Option<io::ErrorKind>),
    /// Another window holds the lock.
    Busy,
    /// Wiped meanwhile, or the thread ended without an answer.
    Stopped,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Update(error)
    }
}

enum Step {
    Idle,
    Checking(Receiver<Result<(Offer, Files), Failure>>),
    Found(Offer, Files),
    Installing(Version, Receiver<Result<(), Failure>>),
    Installed(Version),
    Failed(Failure),
}

pub struct Updates {
    choose: Chooser,
    pub open: bool,
    /// `None`: every update is refused.
    pub key: Option<PublicKey>,
    /// The version that runs.
    pub version: Version,
    pub platform: Option<Platform>,
    /// When it was released; `None` for a build of one's own.
    pub released: Option<u64>,
    pub online: Online,
    /// The data directory.
    pub data: Option<PathBuf>,
    /// The program file that runs.
    pub program: Option<PathBuf>,
    /// The folder or file as typed.
    pub folder: String,
    dismissed: bool,
    step: Step,
    /// Set by [`Updates::stop`]; held while a thread writes.
    stopped: Arc<Mutex<bool>>,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            choose: Chooser::default(),
            open: false,
            key: PublicKey::built_in(),
            // A release has a version of this form; anything else is offered
            // nothing.
            version: Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version(u32::MAX, 0, 0)),
            platform: Platform::current(),
            released: update::built_at(),
            online: Arc::new(|| Ok(Box::new(Https::official()?))),
            data: None,
            program: None,
            folder: String::new(),
            dismissed: false,
            step: Step::Idle,
            stopped: Arc::default(),
        }
    }
}

/// On exit a thread that is writing is waited for, and no other one starts to.
impl Drop for Updates {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the file says; a file that is there but cannot be understood stops the
/// check, or an older release could be offered again.
fn highest_seen(data: &Path) -> Result<Option<Version>, Failure> {
    let text = match fs::read_to_string(data.join(SEEN)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Failure::Memory(Some(error.kind()))),
    };
    text.strip_prefix(SEEN_KEY)
        .and_then(|rest| rest.strip_prefix('"')?.strip_suffix("\"\n"))
        .and_then(Version::parse)
        .map(Some)
        .ok_or(Failure::Memory(None))
}

/// Held until the file is dropped. Not waited for: the window must be able to
/// stop its threads.
///
/// Without the data directory and without the program, "wipe all" ran: nothing
/// is made again.
fn lock(data: &Path, program: Option<&Path>) -> Result<File, Failure> {
    let open = || {
        if !data.exists() && program.is_some_and(|program| !program.exists()) {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        fs::create_dir_all(data)?;
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        options.open(data.join(LOCK))
    };
    let file = open().map_err(|error: io::Error| Failure::Memory(Some(error.kind())))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Failure::Busy),
        Err(TryLockError::Error(error)) => Err(Failure::Memory(Some(error.kind()))),
    }
}

/// Keep `version` as the highest offered; refused when a higher one was offered
/// meanwhile. Only with the lock held.
fn remember(data: &Path, version: Version) -> Result<(), Failure> {
    match highest_seen(data)? {
        Some(seen) if seen > version => return Err(Error::Rollback(version).into()),
        Some(seen) if seen == version => return Ok(()),
        _ => {}
    }
    let write = || {
        let new = data.join(SEEN_NEW);
        // Never through a link that was put there.
        match fs::remove_file(&new) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = OpenOptions::new().write(true).create_new(true).open(&new)?;
        file.write_all(format!("{SEEN_KEY}\"{version}\"\n").as_bytes())?;
        file.sync_all()?;
        fs::rename(new, data.join(SEEN))
    };
    write().map_err(|error: io::Error| Failure::Memory(Some(error.kind())))
}

/// The folder of the running program, when that has the name an update
/// replaces; otherwise another file would be written and this one kept.
fn install_directory(program: Option<&Path>, platform: Platform) -> Option<&Path> {
    let program = program?;
    let name = program.file_name()?.to_str()?;
    let same = if cfg!(windows) {
        name.eq_ignore_ascii_case(platform.program())
    } else {
        name == platform.program()
    };
    program.parent().filter(|_| same)
}

impl Updates {
    /// Whether a thread is at work.
    pub fn busy(&self) -> bool {
        matches!(self.step, Step::Checking(_) | Step::Installing(..))
    }

    /// No thread writes anything after this; waits for one that is writing.
    /// Called before everything is wiped.
    pub fn stop(&mut self) {
        *self.stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.stopped = Arc::default();
        self.step = Step::Idle;
    }

    /// Read the list of a release and compare it, on a thread.
    fn check(&mut self, context: Context, make: Online) {
        let (Some(key), Some(platform)) = (self.key, self.platform) else {
            let failure = match self.key {
                None => Failure::NoKey,
                Some(_) => Failure::Update(Error::Unsupported),
            };
            self.step = Step::Failed(failure);
            return;
        };
        let Some(data) = self.data.clone() else {
            self.step = Step::Failed(Failure::Memory(None));
            return;
        };
        let (version, stopped) = (self.version, self.stopped.clone());
        let program = self.program.clone();
        let (answer, receiver) = channel();
        std::thread::spawn(move || {
            let result = (|| {
                let running = Running {
                    version,
                    platform,
                    highest_seen: highest_seen(&data)?,
                };
                let source = make()?;
                let offer = update::check(source.as_ref(), key, running)?;
                let stopped = stopped.lock().unwrap_or_else(PoisonError::into_inner);
                if *stopped {
                    return Err(Failure::Stopped);
                }
                // Before it is shown: also when it is not installed.
                let _lock = lock(&data, program.as_deref())?;
                remember(&data, offer.version)?;
                Ok((offer, source))
            })();
            let _ = answer.send(result);
            context.request_repaint();
        });
        self.step = Step::Checking(receiver);
    }

    /// Download the offer that was shown and put it in place, on a thread.
    fn install(&mut self, context: Context) {
        let Some(directory) = self
            .platform
            .and_then(|platform| install_directory(self.program.as_deref(), platform))
            .map(Path::to_owned)
        else {
            return;
        };
        let Step::Found(offer, source) = std::mem::replace(&mut self.step, Step::Idle) else {
            return;
        };
        let Some(data) = self.data.clone() else {
            self.step = Step::Failed(Failure::Memory(None));
            return;
        };
        let version = offer.version;
        let stopped = self.stopped.clone();
        let program = self.program.clone();
        let (answer, receiver) = channel();
        std::thread::spawn(move || {
            let result = (|| {
                let update = offer.download(source.as_ref())?;
                let stopped = stopped.lock().unwrap_or_else(PoisonError::into_inner);
                if *stopped {
                    return Err(Failure::Stopped);
                }
                let _lock = lock(&data, program.as_deref())?;
                // Another window may have been offered a newer one since.
                remember(&data, version)?;
                update.install(&directory)?;
                Ok(())
            })();
            let _ = answer.send(result);
            context.request_repaint();
        });
        self.step = Step::Installing(version, receiver);
    }

    fn receive(&mut self) {
        match &self.step {
            Step::Checking(answer) => match answer.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.step = Step::Failed(Failure::Stopped),
                Ok(Ok((offer, source))) => self.step = Step::Found(offer, source),
                Ok(Err(failure)) => self.step = Step::Failed(failure),
            },
            Step::Installing(version, answer) => match answer.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.step = Step::Failed(Failure::Stopped),
                Ok(Ok(())) => self.step = Step::Installed(*version),
                Ok(Err(failure)) => self.step = Step::Failed(failure),
            },
            _ => {}
        }
    }

    /// The reminder for an old version; needs no network.
    pub fn reminder(&mut self, ui: &mut Ui, texts: &Texts) {
        let due = self
            .released
            .is_some_and(|released| update::reminder_due(released, SystemTime::now()));
        if !due || self.dismissed || matches!(self.step, Step::Installed(_)) {
            return;
        }
        Panel::top("update_age").show_inside(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(texts.update_old);
                if ui.button(texts.updates).clicked() {
                    self.open = true;
                }
                if ui.button(texts.update_later).clicked() {
                    self.dismissed = true;
                }
            });
        });
    }

    pub fn show(&mut self, ui: &Ui, texts: &Texts) {
        // Also while closed, so that an answer is not left waiting.
        self.receive();
        if !self.open {
            return;
        }
        let mut open = true;
        crate::detach::show(
            ui,
            "updates",
            texts.update_title,
            [760.0, 440.0],
            Window::new(texts.update_title)
                .collapsible(false)
                .default_width(740.0),
            Some(&mut open),
            |ui| self.contents(ui, texts),
        );
        self.open = open;
    }

    fn contents(&mut self, ui: &mut Ui, texts: &Texts) {
        ui.label(texts.update_explain);
        let version = self.version.to_string();
        ui.label(match self.released {
            Some(released) => fill(
                texts.update_running_from,
                &[&version, &date::date(released)],
            ),
            None => fill(texts.update_running, &[&version]),
        });
        if self.key.is_none() {
            ui.colored_label(ui.visuals().warn_fg_color, texts.update_no_key);
        }
        let ready = self.key.is_some() && !self.busy() && !matches!(self.step, Step::Installed(_));
        ui.separator();
        if ui
            .add_enabled(ready, egui::Button::new(texts.update_check))
            .clicked()
        {
            self.check(ui.ctx().clone(), self.online.clone());
        }
        ui.horizontal(|ui| {
            self.choose.field(
                ui,
                texts.update_folder,
                &mut self.folder,
                Want::Either,
                texts,
            );
        });
        let given = ready && !self.folder.trim().is_empty();
        if ui
            .add_enabled(given, egui::Button::new(texts.update_read))
            .clicked()
        {
            let path = PathBuf::from(self.folder.trim());
            let make: Online = Arc::new(move || {
                // Any file of the release stands for its folder.
                let folder = match path.parent() {
                    Some(parent) if path.is_file() => parent,
                    _ => &path,
                };
                Ok(Box::new(Folder(folder.to_owned())))
            });
            self.check(ui.ctx().clone(), make);
        }
        ui.separator();
        let mut install = false;
        match &self.step {
            Step::Idle => {}
            Step::Checking(_) => {
                ui.label(texts.update_checking);
            }
            Step::Found(offer, _) => {
                let version = offer.version.to_string();
                ui.label(fill(
                    texts.update_found,
                    &[&version, &date::date(offer.released)],
                ));
                let place = self
                    .platform
                    .and_then(|platform| install_directory(self.program.as_deref(), platform));
                match place {
                    Some(directory) => {
                        ui.label(fill(
                            texts.update_replaces,
                            &[&directory.display().to_string()],
                        ));
                        install = ui.button(fill(texts.update_install, &[&version])).clicked();
                    }
                    None => {
                        let name = self.platform.map_or("", Platform::program);
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            fill(texts.update_renamed, &[name]),
                        );
                    }
                }
            }
            Step::Installing(version, _) => {
                ui.label(fill(texts.update_installing, &[&version.to_string()]));
            }
            Step::Installed(version) => {
                ui.label(fill(texts.update_installed, &[&version.to_string()]));
            }
            Step::Failed(failure) => {
                let color = ui.visuals().error_fg_color;
                ui.colored_label(color, describe(failure, self.version, texts));
            }
        }
        if install {
            self.install(ui.ctx().clone());
        }
    }
}

fn describe(failure: &Failure, running: Version, texts: &Texts) -> String {
    let error = match failure {
        Failure::NoKey => return texts.update_no_key.to_owned(),
        Failure::Memory(None) => return texts.update_memory_damaged.to_owned(),
        Failure::Memory(Some(kind)) => return fill(texts.update_memory, &[&kind.to_string()]),
        Failure::Busy => return texts.update_busy.to_owned(),
        Failure::Stopped => return texts.update_stopped.to_owned(),
        Failure::Update(error) => error,
    };
    match error {
        Error::Unsupported => texts.update_err_unsupported.to_owned(),
        Error::Signature | Error::Key => texts.update_err_signature.to_owned(),
        Error::Malformed => texts.update_err_malformed.to_owned(),
        Error::TooLarge => texts.update_err_large.to_owned(),
        Error::NotNewer(v) if *v == running => fill(texts.update_current, &[&v.to_string()]),
        Error::NotNewer(v) => fill(texts.update_err_older, &[&v.to_string()]),
        Error::Rollback(v) => fill(texts.update_err_rollback, &[&v.to_string()]),
        Error::Mismatch => texts.update_err_mismatch.to_owned(),
        Error::NotRestored(names) => fill(texts.update_err_restore, &[&names.join(", ")]),
        Error::Tls(why) => fill(texts.update_err_tls, &[why]),
        Error::Unreachable(kind) => fill(texts.update_err_unreachable, &[&kind.to_string()]),
        Error::Timeout => texts.update_err_timeout.to_owned(),
        Error::Redirect => texts.update_err_redirect.to_owned(),
        Error::Status(code) => fill(texts.update_err_status, &[&code.to_string()]),
        Error::Protocol => texts.update_err_protocol.to_owned(),
        Error::File(kind) => fill(texts.update_err_file, &[&kind.to_string()]),
    }
}

#[cfg(test)]
mod lock_tests {
    use super::lock;

    #[test]
    fn after_wipe_all_nothing_is_made_again() {
        let root = std::env::temp_dir().join(format!("ssh-manager-lock-{}", std::process::id()));
        let data = root.join("data");
        let gone = root.join("ssh-manager");
        assert!(lock(&data, Some(&gone)).is_err());
        assert!(!root.exists());
        // With the program still there the directory is made as before.
        let there = std::env::current_exe().expect("this program");
        assert!(lock(&data, Some(&there)).is_ok());
        std::fs::remove_dir_all(&root).expect("remove");
    }
}
