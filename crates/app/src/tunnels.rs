//! The session side of tunnels and X11 forwarding.
//!
//! The forwards of the SSH configuration are only listed; each one starts when
//! the window asks for it. A list from elsewhere cannot add any. Tunnels and
//! X11 forwarding end with the session that holds them.

use std::sync::Arc;
use std::time::Duration;

use hostlist::ssh_config::Settings;
use ssh::forward::{Forward, SpecError, Status, Tunnel};
use ssh::x11::{Forwarding, Local};
use ssh::{Connection, ShellReader, ShellWriter};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

/// How often the state of running tunnels is passed on.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// What a new session is asked to do about X11.
#[derive(Debug)]
pub enum X11 {
    Off,
    /// The local X server, if one was found.
    On(Option<Local>),
}

impl X11 {
    /// Off unless asked for; the local server is then the one of `DISPLAY`.
    pub fn asked(on: bool) -> Self {
        if on {
            Self::On(Local::from_environment())
        } else {
            Self::Off
        }
    }
}

/// What became of X11 forwarding in this session.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum X11State {
    #[default]
    Off,
    On,
    /// The server does not allow it.
    Refused,
    /// There is no X server here to show anything on.
    NoServer,
}

/// One forward line of the configuration.
#[derive(Clone, Debug)]
pub struct Configured {
    /// As written, without control characters.
    pub line: String,
    pub forward: Result<Forward, SpecError>,
}

/// The forwards the configuration has for this host.
pub fn configured(settings: &Settings) -> Vec<Configured> {
    type Parse = fn(&str) -> Result<Forward, SpecError>;
    let kinds: [(&str, &[String], Parse); 3] = [
        (
            "LocalForward",
            &settings.local_forwards,
            Forward::parse_local,
        ),
        (
            "RemoteForward",
            &settings.remote_forwards,
            Forward::parse_remote,
        ),
        (
            "DynamicForward",
            &settings.dynamic_forwards,
            Forward::parse_dynamic,
        ),
    ];
    let mut all = Vec::new();
    for (keyword, values, parse) in kinds {
        for value in values {
            let plain: String = value.chars().filter(|c| !c.is_control()).collect();
            all.push(Configured {
                line: format!("{keyword} {plain}"),
                forward: parse(value),
            });
        }
    }
    all
}

/// Where one forward stands.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Running {
    #[default]
    Idle,
    /// Starting or stopping.
    Busy,
    Active {
        port: u16,
        status: Status,
    },
    /// The server does not allow it.
    Refused,
    TimedOut,
    Failed(String),
}

#[derive(Debug)]
pub enum Command {
    Start {
        index: usize,
        /// The user was warned that others may get in, and said yes.
        exposed_ok: bool,
    },
    Stop(usize),
}

/// The window's end of the tunnels of one session.
pub struct Link {
    pub forwards: Vec<Configured>,
    pub x11: X11State,
    pub commands: mpsc::UnboundedSender<Command>,
    pub states: watch::Receiver<Vec<Running>>,
}

/// Open the shell, with X11 forwarding when asked for.
pub(crate) async fn shell(
    connection: &Connection,
    columns: u32,
    rows: u32,
    x11: X11,
) -> Result<(ShellReader, ShellWriter, Option<Forwarding>, X11State), ssh::Error> {
    // Without a server that listens, forwarding would only seem to work.
    let x11 = match x11 {
        X11::On(Some(local)) if !local.display.listens().await => X11::On(None),
        other => other,
    };
    if let X11::On(Some(local)) = x11 {
        let (reader, writer, forwarding) = connection.shell_with_x11(columns, rows, local).await?;
        let state = match forwarding {
            Some(_) => X11State::On,
            None => X11State::Refused,
        };
        return Ok((reader, writer, forwarding, state));
    }
    let state = match x11 {
        X11::Off => X11State::Off,
        X11::On(_) => X11State::NoServer,
    };
    let (reader, writer) = connection.shell(columns, rows).await?;
    Ok((reader, writer, None, state))
}

type Started = (usize, Result<Tunnel, ssh::Error>);

/// The tunnels of one session. Dropping it stops them.
pub(crate) struct Service {
    forwards: Vec<Configured>,
    commands: Option<mpsc::UnboundedReceiver<Command>>,
    states: watch::Sender<Vec<Running>>,
    tunnels: Vec<Option<Tunnel>>,
    starting: JoinSet<Started>,
    stopping: JoinSet<usize>,
}

impl Service {
    /// The link is `None` when there is nothing to show.
    pub(crate) fn new(forwards: Vec<Configured>, x11: X11State) -> (Self, Option<Link>) {
        let (commands, received) = mpsc::unbounded_channel();
        let (states, followed) = watch::channel(vec![Running::Idle; forwards.len()]);
        let shown = !forwards.is_empty() || x11 != X11State::Off;
        let link = shown.then(|| Link {
            forwards: forwards.clone(),
            x11,
            commands,
            states: followed,
        });
        let service = Self {
            tunnels: forwards.iter().map(|_| None).collect(),
            forwards,
            commands: Some(received),
            states,
            starting: JoinSet::new(),
            stopping: JoinSet::new(),
        };
        (service, link)
    }

    /// Carry out what the window asks. Never returns.
    pub(crate) async fn serve(
        &mut self,
        connection: &Arc<Connection>,
        wake: &(dyn Fn() + Send + Sync),
    ) {
        let mut look = tokio::time::interval(LOOK_EVERY);
        loop {
            let changed = tokio::select! {
                command = next(&mut self.commands) => match command {
                    Some(command) => self.obey(command, connection),
                    None => {
                        self.commands = None;
                        false
                    }
                },
                Some(Ok((index, started))) = self.starting.join_next() => {
                    self.started(index, started)
                }
                Some(Ok(index)) = self.stopping.join_next() => self.set(index, Running::Idle),
                _ = look.tick() => self.look(),
            };
            if changed {
                wake();
            }
        }
    }

    fn obey(&mut self, command: Command, connection: &Arc<Connection>) -> bool {
        match command {
            Command::Start { index, exposed_ok } => {
                let Some(Ok(forward)) = self.forwards.get(index).map(|f| &f.forward) else {
                    return false;
                };
                let busy = self.states.borrow()[index] == Running::Busy;
                if busy || self.tunnels[index].is_some() || (forward.exposed() && !exposed_ok) {
                    return false;
                }
                let (forward, connection) = (forward.clone(), connection.clone());
                self.starting
                    .spawn(async move { (index, forward.start(connection).await) });
                self.set(index, Running::Busy)
            }
            Command::Stop(index) => {
                let Some(tunnel) = self.tunnels.get_mut(index).and_then(Option::take) else {
                    return false;
                };
                self.stopping.spawn(async move {
                    tunnel.stop().await;
                    index
                });
                self.set(index, Running::Busy)
            }
        }
    }

    fn started(&mut self, index: usize, started: Result<Tunnel, ssh::Error>) -> bool {
        match started {
            Ok(tunnel) => {
                let now = active(&tunnel);
                self.tunnels[index] = Some(tunnel);
                self.set(index, now)
            }
            // A server that says no to listening gives nothing more to show.
            Err(ssh::Error::Protocol(_))
                if matches!(self.forwards[index].forward, Ok(Forward::Remote { .. })) =>
            {
                self.set(index, Running::Refused)
            }
            // Such as a port that is already in use here.
            Err(ssh::Error::Protocol(error)) => self.set(index, Running::Failed(error.to_string())),
            Err(_) => self.set(index, Running::TimedOut),
        }
    }

    fn set(&self, index: usize, running: Running) -> bool {
        self.states.send_if_modified(|states| {
            let changed = states[index] != running;
            states[index] = running;
            changed
        })
    }

    fn look(&self) -> bool {
        let mut changed = false;
        for (index, tunnel) in self.tunnels.iter().enumerate() {
            if let Some(tunnel) = tunnel {
                changed |= self.set(index, active(tunnel));
            }
        }
        changed
    }

    /// Stop everything and wait until the listeners are gone.
    pub(crate) async fn finish(mut self) {
        self.starting.shutdown().await;
        for tunnel in self.tunnels.drain(..).flatten() {
            self.stopping.spawn(async move {
                tunnel.stop().await;
                0
            });
        }
        while self.stopping.join_next().await.is_some() {}
    }
}

fn active(tunnel: &Tunnel) -> Running {
    Running::Active {
        port: tunnel.port(),
        status: tunnel.status(),
    }
}

async fn next(commands: &mut Option<mpsc::UnboundedReceiver<Command>>) -> Option<Command> {
    match commands {
        Some(commands) => commands.recv().await,
        None => std::future::pending().await,
    }
}
