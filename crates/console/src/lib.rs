//! Sessions that are not SSH: serial consoles and telnet.
//!
//! Both are split in a reading and a writing half, like the SSH shell, and
//! both must be opened inside a tokio runtime.

pub mod serial;
pub mod telnet;
