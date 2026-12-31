//! The application: one window with one terminal.

/// The VNC client. Left out of a basic build.
#[cfg(feature = "vnc")]
pub use vnc;

/// The Remote Desktop client behind the Remote Desktop tabs.
#[cfg(feature = "rdp")]
pub use rdp;
pub mod aliases;
pub mod aliases_window;
mod backlog;
mod bars;
pub mod cli;
mod confirm;
pub mod console_session;
pub mod date;
#[cfg(feature = "rdp")]
pub mod desktop;
#[cfg(feature = "rdp")]
mod desktop_keys;
#[cfg(feature = "rdp")]
mod desktop_link;
pub mod detach;
pub mod exception_offer;
pub mod file_picker;
pub mod files;
pub mod files_window;
pub mod gate;
#[cfg(feature = "git")]
pub mod git_source;
pub mod host_edit;
pub mod host_keys;
mod icons;
pub mod import_window;
pub mod imported;
pub mod input;
pub mod keys_window;
pub mod lang;
pub mod line_panel;
pub mod logging;
pub mod mouse;
pub mod multi;
pub mod netbox_select;
pub mod netbox_select_ui;
pub mod netbox_source;
pub mod netbox_tree;
pub mod netbox_window;
pub mod panes;
pub mod prefs;
pub mod profiles;
pub mod profiles_window;
pub mod putty_local;
mod quickbar;
pub mod remote;
mod remote_list;
pub mod resolve;
pub mod review;
pub mod screen_lock;
pub mod session;
pub mod shared_commands;
pub mod shared_window;
pub mod sidebar;
pub mod snippets;
pub mod storage;
pub mod tunnel_window;
pub mod tunnels;
pub mod updates;
mod view;
pub mod vnc_address;
#[cfg(feature = "vnc")]
pub mod vnc_session;
#[cfg(feature = "vnc")]
pub mod vnc_window;
pub mod window;
pub mod wipe;
pub mod wipe_window;
pub mod wizard;
pub mod workspace;
