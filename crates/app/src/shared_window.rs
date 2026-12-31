//! A shared host list in a file or a git repository: fetch it on request, look at what differs from
//! what was accepted, and decide. Nothing is read without a click, and nothing
//! is taken over without a decision. The list is read on a thread of its own.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
#[cfg(feature = "git")]
use std::thread::JoinHandle;

use egui::{TextEdit, Ui, Window};
use sync::{Change, Error, FileSource, Source, State};

use tokio::sync::oneshot;

use crate::confirm::Removal;
use crate::file_picker::{Chooser, Want};
use crate::gate::secret_field;
use crate::lang::{Texts, fill};
use crate::prefs::Language;
use crate::remote_list;
use crate::resolve::Environment;
use crate::review::{Review, Verdict, host_items, warn_profiles};
use crate::storage::{Data, SharedList};
use zeroize::Zeroize;

/// What all lists may take in the vault, so that it stays openable.
const MAX_STORED: usize = 24 * 1024 * 1024;

struct Looking {
    path: String,
    password: Option<String>,
    state: State,
    changes: Vec<Change>,
    review: Review,
}

#[derive(Default)]
enum Stage {
    #[default]
    Choosing,
    Fetching(Job),
    Looking(Box<Looking>),
}

/// A list being read. Dropped, by closing the window, locking or wiping, a
/// fetch from a server is stopped, and one from a repository is also waited
/// for: after that nothing of it runs, holds keys or writes. A file cannot be
/// stopped.
struct Job {
    result: Receiver<Result<Fetched, Failure>>,
    /// Dropped with the job, which ends a fetch over SFTP.
    _stop: oneshot::Sender<()>,
    /// The same for a web server.
    web: netbox::Stop,
    #[cfg(feature = "git")]
    cancel: sync::Cancel,
    #[cfg(feature = "git")]
    repository: Option<JoinHandle<()>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.web.stop();
        #[cfg(feature = "git")]
        {
            self.cancel.cancel();
            if let Some(thread) = self.repository.take() {
                let _ = thread.join();
            }
        }
    }
}

struct Fetched {
    path: String,
    password: Option<String>,
    state: State,
    changes: Vec<Change>,
}

enum Failure {
    /// Of the source.
    List(Error),
    /// What the vault holds about it.
    State,
    /// A list on a server could not be reached.
    Remote(String),
    /// The address of a repository in a build without git.
    #[cfg(not(feature = "git"))]
    NoGit,
    /// The SSH connection to a repository.
    #[cfg(feature = "git")]
    Connection(String),
}

#[derive(Default)]
pub struct SharedWindow {
    choose: Chooser,
    pub open: bool,
    path: String,
    /// For a list on a web server, and the address it was typed for: it is
    /// never sent to another.
    password: String,
    password_for: String,
    /// The folder in the host list, and the address it belongs to.
    group_name: String,
    group_for: String,
    removal: Removal<()>,
    stage: Stage,
    /// Whether the last fetch used the SSH configuration.
    #[cfg(feature = "git")]
    config_used: bool,
    /// What happened last, and whether it went wrong.
    message: Option<(String, bool)>,
    /// For the messages of a connection to a repository.
    pub language: Language,
    /// The user's surroundings and choice about the SSH configuration.
    pub surroundings: Option<Environment>,
    /// Where temporary files of a repository may go.
    pub scratch: Option<PathBuf>,
    /// The program git starts in place of ssh, when not the running one; for
    /// tests.
    pub program: Option<PathBuf>,
}

impl Drop for SharedWindow {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

/// Whether this names a repository rather than a file.
pub fn is_repository(path: &str) -> bool {
    path.starts_with("ssh://")
        || path
            .split_once('@')
            .is_some_and(|(user, rest)| !user.contains(['/', '\\']) && rest.contains(':'))
}

/// What a fetch from a repository needs: keys and known host keys, from the
/// vault. Passwords stay there.
#[cfg_attr(not(feature = "git"), allow(dead_code, reason = "only git reads it"))]
struct Repository {
    environment: Environment,
    scratch: PathBuf,
    program: Option<PathBuf>,
    #[cfg(feature = "git")]
    cancel: sync::Cancel,
}

#[cfg(feature = "git")]
fn from_repository(address: &str, repository: &Repository) -> Result<sync::List, Failure> {
    use crate::git_source::{self, Failure as Git};
    let program = match &repository.program {
        Some(program) => program.clone(),
        None => git_source::runnable(
            std::env::current_exe().map_err(|error| Failure::List(error.into()))?,
        ),
    };
    git_source::fetch(
        address,
        &repository.environment,
        &program,
        &repository.scratch,
        &repository.cancel,
    )
    .map_err(|failure| match failure {
        Git::Git(error) => Failure::List(error),
        Git::Connection(why) => Failure::Connection(why),
    })
}

#[cfg(not(feature = "git"))]
fn from_repository(_: &str, _: &Repository) -> Result<sync::List, Failure> {
    Err(Failure::NoGit)
}

fn fetch(
    path: String,
    password: String,
    stored: Option<String>,
    repository: &Repository,
    stop: oneshot::Receiver<()>,
    web: &netbox::Stop,
) -> Result<Fetched, Failure> {
    let mut state = match stored {
        Some(text) => State::from_toml(&text).map_err(|_| Failure::State)?,
        None => State::default(),
    };
    let list = if remote_list::is_remote(&path) {
        let list = if path.starts_with("sftp://") {
            remote_list::over_sftp(&path, &repository.environment, stop)
        } else {
            remote_list::over_https(&path, &password, web)
        };
        list.map_err(|failure| match failure {
            remote_list::Failure::List(error) => Failure::List(error),
            remote_list::Failure::Connection(why) => Failure::Remote(why),
        })?
    } else if is_repository(&path) {
        from_repository(&path, repository)?
    } else {
        FileSource::new(&PathBuf::from(&path))
            .fetch()
            .map_err(Failure::List)?
    };
    let changes = state.review(&list);
    Ok(Fetched {
        path,
        password: Some(password).filter(|p| !p.is_empty()),
        state,
        changes,
    })
}

impl SharedWindow {
    /// The file or folder of the list.
    pub fn set_path(&mut self, path: &str) {
        path.clone_into(&mut self.path);
    }

    /// Whether a list is still being read.
    pub fn fetching(&self) -> bool {
        matches!(self.stage, Stage::Fetching(_))
    }

    /// Returns true when the vault content changed.
    pub fn show(&mut self, ui: &Ui, data: &mut Data, texts: &Texts) -> bool {
        if self.path.is_empty()
            && let Some(list) = data.shared.last()
        {
            self.path.clone_from(&list.path);
        }
        let mut changed = self.receive(data, texts);
        let mut open = self.open;
        crate::detach::show(
            ui,
            "shared",
            texts.shared_title,
            [780.0, 560.0],
            Window::new(texts.shared_title)
                .collapsible(false)
                .default_width(740.0),
            Some(&mut open),
            |ui| changed |= self.contents(ui, data, texts),
        );
        self.open = open;
        if !open {
            self.stage = Stage::Choosing;
            self.message = None;
        }
        changed
    }

    fn receive(&mut self, data: &mut Data, texts: &Texts) -> bool {
        let Stage::Fetching(job) = &self.stage else {
            return false;
        };
        let fetched = match job.result.try_recv() {
            Err(TryRecvError::Empty) => return false,
            // The thread ended without an answer.
            Err(TryRecvError::Disconnected) => {
                Err(Failure::List(Error::Io(std::io::ErrorKind::Other.into())))
            }
            Ok(fetched) => fetched,
        };
        self.stage = Stage::Choosing;
        match fetched {
            Err(failure) => {
                let message = failed(&failure, texts);
                // The connection may have needed what the configuration says.
                #[cfg(feature = "git")]
                let message = match failure {
                    Failure::Connection(_) if !self.config_used => {
                        format!("{message} {}", texts.shared_no_config)
                    }
                    _ => message,
                };
                self.message = Some((message, true));
                false
            }
            Ok(Fetched {
                path,
                password,
                state,
                changes,
            }) => {
                // Rejections of values that are gone were forgotten.
                let mut changed = false;
                if let Some(list) = data.shared.iter_mut().find(|l| l.path == path)
                    && let Ok(text) = state.to_toml()
                    && list.state != text
                {
                    list.state = text;
                    changed = true;
                }
                let review = review(&changes, data, texts);
                self.stage = Stage::Looking(Box::new(Looking {
                    path,
                    password,
                    state,
                    changes,
                    review,
                }));
                changed
            }
        }
    }

    fn start(&mut self, ui: &Ui, data: &Data) {
        let path = self.path.trim().to_owned();
        let stored = data
            .shared
            .iter()
            .find(|list| list.path == path)
            .map(|list| list.state.clone());
        let password = if path.starts_with("https://") && self.password_for == path {
            self.password.clone()
        } else {
            String::new()
        };
        let surroundings = self
            .surroundings
            .clone()
            .unwrap_or_else(Environment::of_this_user);
        #[cfg(feature = "git")]
        {
            self.config_used = surroundings.read_ssh_config;
        }
        let repository = Repository {
            environment: Environment {
                language: self.language,
                known_hosts: data.known_hosts.clone(),
                keys: data.keys.clone(),
                exceptions: data.exceptions.clone(),
                ..surroundings
            },
            scratch: self.scratch.clone().unwrap_or_else(std::env::temp_dir),
            program: self.program.clone(),
            #[cfg(feature = "git")]
            cancel: sync::Cancel::default(),
        };
        #[cfg(feature = "git")]
        let cancel = repository.cancel.clone();
        #[cfg(feature = "git")]
        let stoppable = is_repository(&path);
        let (answer, result) = channel();
        let context = ui.ctx().clone();
        let (stop, stopped) = oneshot::channel();
        let web = netbox::Stop::default();
        let web_stop = web.clone();
        let started = std::thread::Builder::new()
            .name("shared-list".to_owned())
            .spawn(move || {
                // Nobody listens any more when the window was closed.
                let _ = answer.send(fetch(
                    path,
                    password,
                    stored,
                    &repository,
                    stopped,
                    &web_stop,
                ));
                context.request_repaint();
            });
        self.message = None;
        self.stage = match started {
            #[cfg_attr(
                not(feature = "git"),
                allow(unused_variables, reason = "only git is waited for")
            )]
            Ok(thread) => Stage::Fetching(Job {
                result,
                _stop: stop,
                web,
                #[cfg(feature = "git")]
                cancel,
                #[cfg(feature = "git")]
                repository: stoppable.then_some(thread),
            }),
            Err(error) => {
                self.message = Some((error.to_string(), true));
                Stage::Choosing
            }
        };
    }

    /// Only a web server asks for one; it is kept in the vault with the list.
    fn password_field(&mut self, ui: &mut Ui, data: &Data, texts: &Texts) {
        let path = self.path.trim();
        if !path.starts_with("https://") {
            return;
        }
        if self.password_for != path {
            path.clone_into(&mut self.password_for);
            let stored = data.shared.iter().find(|list| list.path == path);
            let kept = stored.and_then(|l| l.password.as_deref());
            self.password = kept.cloned().unwrap_or_default();
        }
        ui.horizontal(|ui| {
            let label = ui.label(texts.shared_password);
            secret_field(ui, TextEdit::singleline(&mut self.password)).labelled_by(label.id);
        });
    }

    fn contents(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
        ui.label(texts.shared_explain);
        let busy = self.fetching();
        ui.horizontal(|ui| {
            self.choose
                .field(ui, texts.shared_path, &mut self.path, Want::Either, texts);
            let ready = !busy && !self.path.trim().is_empty();
            if ui
                .add_enabled(ready, egui::Button::new(texts.shared_fetch))
                .clicked()
            {
                self.start(ui, data);
            }
        });
        self.password_field(ui, data, texts);
        let mut changed = self.folder_field(ui, data, texts);
        if !data.shared.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for list in &data.shared {
                    let chosen = list.path == self.path.trim();
                    if ui.selectable_label(chosen, &list.path).clicked() {
                        self.path.clone_from(&list.path);
                        self.stage = Stage::Choosing;
                    }
                }
            });
        }
        changed |= self.forget(ui, data, texts);
        if let Some((message, wrong)) = &self.message {
            if *wrong {
                ui.colored_label(ui.visuals().error_fg_color, message);
            } else {
                ui.label(message);
            }
        }
        let mut verdicts = None;
        match &mut self.stage {
            Stage::Choosing => {}
            Stage::Fetching(_) => {
                ui.label(texts.shared_fetching);
            }
            Stage::Looking(looking) => {
                let count = looking.state.hosts().count().to_string();
                ui.label(fill(texts.shared_accepted, &[&count]));
                verdicts = looking.review.show(ui, texts);
            }
        }
        if let Some(verdicts) = verdicts {
            changed |= self.apply(data, &verdicts, texts);
        }
        changed
    }

    /// Where the hosts of this list stand; kept as soon as it is typed for a
    /// list that is already there.
    fn folder_field(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
        let path = self.path.trim();
        let stored = data.shared.iter_mut().find(|list| list.path == path);
        if self.group_for != path {
            path.clone_into(&mut self.group_for);
            self.group_name = stored
                .as_ref()
                .map(|l| l.folder.clone())
                .unwrap_or_default();
        }
        ui.horizontal(|ui| {
            let label = ui.label(texts.netbox_folder);
            ui.text_edit_singleline(&mut self.group_name)
                .labelled_by(label.id);
        });
        match stored {
            Some(list) if list.folder != self.group_name.trim() => {
                self.group_name.trim().clone_into(&mut list.folder);
                true
            }
            _ => false,
        }
    }

    /// Remove the list on screen, after the question.
    fn forget(&mut self, ui: &mut Ui, data: &mut Data, texts: &Texts) -> bool {
        let path = self.path.trim();
        if data.shared.iter().any(|list| list.path == path)
            && !self.fetching()
            && ui.button(texts.shared_forget).clicked()
        {
            self.removal.ask((), self.path.trim());
        }
        let Some(((), name)) = self.removal.confirm(ui, texts) else {
            return false;
        };
        data.shared.retain(|list| list.path != name);
        data.note("shared list forgotten");
        self.path.clear();
        self.password.clear();
        self.password_for.clear();
        self.stage = Stage::Choosing;
        self.message = None;
        true
    }

    /// Take the decisions over into the vault.
    fn apply(&mut self, data: &mut Data, verdicts: &[Verdict], texts: &Texts) -> bool {
        let Stage::Looking(looking) = &mut self.stage else {
            return false;
        };
        let mut state = looking.state.clone();
        let (mut accepted, mut rejected, mut failures) = (0, 0, 0);
        let mut decided = vec![false; looking.changes.len()];
        for verdict in verdicts {
            let Some(change) = looking.changes.get(verdict.index) else {
                continue;
            };
            let done = if verdict.accept {
                state.accept(change).map(|()| accepted += 1)
            } else {
                state.reject(change).map(|()| rejected += 1)
            };
            match done {
                Ok(()) => decided[verdict.index] = true,
                Err(_) => failures += 1,
            }
        }
        let Ok(text) = state.to_toml() else {
            self.message = Some((texts.shared_too_large.to_owned(), true));
            return false;
        };
        let others: usize = data
            .shared
            .iter()
            .filter(|list| list.path != looking.path)
            .map(|list| list.state.len())
            .sum();
        if others + text.len() > MAX_STORED {
            self.message = Some((texts.shared_full.to_owned(), true));
            return false;
        }
        let list = SharedList {
            path: looking.path.clone(),
            folder: if self.group_for == looking.path {
                self.group_name.trim().to_owned()
            } else {
                data.shared
                    .iter()
                    .find(|l| l.path == looking.path)
                    .map(|l| l.folder.clone())
                    .unwrap_or_default()
            },
            password: looking.password.clone().map(Into::into),
            state: text,
        };
        data.shared.retain(|l| l.path != list.path);
        // The last one is offered next time.
        data.shared.push(list);
        data.note(format!(
            "shared list: {accepted} changes accepted, {rejected} rejected"
        ));
        looking.state = state;
        let mut at = 0;
        looking.changes.retain(|_| {
            at += 1;
            !decided[at - 1]
        });
        looking.review = review(&looking.changes, data, texts);
        let mut message = fill(
            texts.shared_applied,
            &[&accepted.to_string(), &rejected.to_string()],
        );
        if failures > 0 {
            message.push(' ');
            message.push_str(&fill(texts.shared_not_applied, &[&failures.to_string()]));
        }
        self.message = Some((message, failures > 0));
        true
    }
}

/// The changes to decide on, with what the user's profiles make of them.
fn review(changes: &[Change], data: &Data, texts: &Texts) -> Review {
    let mut items = host_items(changes, texts);
    warn_profiles(&mut items, changes, &data.profiles, texts);
    Review::new(items, texts)
}

fn failed(failure: &Failure, texts: &Texts) -> String {
    let error = match failure {
        Failure::List(error) => error,
        Failure::State => return texts.shared_state.to_owned(),
        Failure::Remote(why) => return fill(texts.shared_err_remote, &[why]),
        #[cfg(not(feature = "git"))]
        Failure::NoGit => return texts.shared_git_not_built.to_owned(),
        #[cfg(feature = "git")]
        Failure::Connection(why) => return why.clone(),
    };
    match error {
        Error::Io(error) => fill(texts.shared_unreadable, &[&error.to_string()]),
        Error::TooLarge => texts.shared_too_large.to_owned(),
        Error::Syntax(line) => {
            let line = line.map_or_else(|| "?".to_owned(), |l| l.to_string());
            fill(texts.shared_syntax, &[&line])
        }
        Error::Newer => texts.shared_newer.to_owned(),
        Error::NoGit => texts.shared_git_missing.to_owned(),
        Error::Git(said) => fill(texts.shared_git_failed, &[said]),
        // The rest is about publishing, which is not done here.
        other => fill(texts.shared_invalid, &[&other.to_string()]),
    }
}

#[cfg(test)]
mod tests {
    use super::is_repository;

    #[test]
    fn repositories_and_files_are_told_apart() {
        for repository in [
            "ssh://git@example.com/lists",
            "git@example.com:team/lists.git",
        ] {
            assert!(is_repository(repository), "{repository}");
        }
        for file in [
            "/srv/share/hosts.toml",
            "hosts.toml",
            r"C:\lists\hosts.toml",
            r"\\server\share\me@work:1",
            "/mnt/me@server:/lists",
        ] {
            assert!(!is_repository(file), "{file}");
        }
    }
}

#[cfg(all(test, feature = "git"))]
mod waiting {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::Job;

    /// What the thread still does after the cancel is done once the drop
    /// returns, however long it takes.
    #[test]
    fn dropping_a_fetch_waits_until_it_ended() {
        let cancel = sync::Cancel::default();
        let seen = cancel.clone();
        let ended = Arc::new(AtomicBool::new(false));
        let end = Arc::clone(&ended);
        let thread = std::thread::spawn(move || {
            while !seen.cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(300));
            end.store(true, Ordering::SeqCst);
        });
        let (_, result) = channel();
        drop(Job {
            _stop: tokio::sync::oneshot::channel().0,
            web: netbox::Stop::default(),
            result,
            cancel,
            repository: Some(thread),
        });
        assert!(ended.load(Ordering::SeqCst));
    }
}
