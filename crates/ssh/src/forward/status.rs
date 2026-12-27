//! What a running tunnel is doing.

use russh::ChannelOpenFailure;
use tokio::sync::watch;

use crate::Error;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum State {
    /// Listening, here or on the server.
    #[default]
    Active,
    /// The SSH connection ended, so the tunnel did too.
    ConnectionLost,
    Stopped,
}

/// Why one connection through a tunnel was not made. No text from the server
/// is kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    /// The server does not allow forwarding there.
    Forbidden,
    /// Nothing answered at the destination.
    Unreachable,
    Timeout,
    /// More connections than the tunnel carries.
    Full,
    /// The program that connected to the SOCKS proxy asked for something it
    /// does not offer, or nothing in time.
    BadRequest,
    Other,
}

impl From<&Error> for Failure {
    fn from(error: &Error) -> Self {
        match error {
            Error::Timeout => Self::Timeout,
            Error::Protocol(russh::Error::ChannelOpenFailure(reason)) => match reason {
                ChannelOpenFailure::AdministrativelyProhibited => Self::Forbidden,
                ChannelOpenFailure::ConnectFailed => Self::Unreachable,
                _ => Self::Other,
            },
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Status {
    pub state: State,
    /// Connections going through it now.
    pub open: usize,
    /// Connections accepted since the start.
    pub total: u64,
    /// How many of those could not be made, and why the last one.
    pub failed: u64,
    pub last_failure: Option<Failure>,
}

/// The tunnel's side of its status.
pub(super) struct Report(watch::Sender<Status>);

impl Report {
    pub(super) fn new() -> (Self, watch::Receiver<Status>) {
        let (sender, receiver) = watch::channel(Status::default());
        (Self(sender), receiver)
    }

    pub(super) fn accepted(&self, open: usize) {
        self.0.send_modify(|status| {
            status.total += 1;
            status.open = open;
        });
    }

    /// A connection ended, well or not.
    pub(super) fn ended(&self, open: usize, failure: Option<Failure>) {
        self.0.send_modify(|status| {
            status.open = open;
            if let Some(failure) = failure {
                status.failed += 1;
                status.last_failure = Some(failure);
            }
        });
    }

    pub(super) fn over(&self, state: State) {
        self.0.send_modify(|status| {
            status.state = state;
            status.open = 0;
        });
    }
}
