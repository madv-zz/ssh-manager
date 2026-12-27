//! Any text as an SSH configuration file.
#![no_main]

use inventory::ssh_config::{Config, Context};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|text: &str| {
    // Included files are read from disk; keep the fuzzer to this one file.
    if text.to_ascii_lowercase().contains("include") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("fuzz-config-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("config");
    if std::fs::write(&file, text).is_err() {
        return;
    }
    let config = Config {
        file,
        context: Context {
            home: dir,
            local_user: "me".to_owned(),
        },
        exec: &|_| Some(true),
    };
    let _ = config.lookup("host.example.com", None, None);
    let _ = config.hosts();
});
