use std::cell::RefCell;

use hostlist::ssh_config::{Config, Context};

fn config_file(name: &str, text: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let home = std::env::temp_dir().join(format!("rules-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join(".ssh")).expect("dirs");
    let file = home.join(".ssh/config");
    std::fs::write(&file, text).expect("write");
    (home, file)
}

/// 1C.7: without approval nothing from the file is run.
#[test]
fn match_exec_needs_approval() {
    let (home, file) = config_file(
        "exec",
        "Match originalhost a exec \"check %h %p %%\"\n  Port 9\nMatch originalhost b exec never\n  Port 8\n",
    );
    let asked = RefCell::new(Vec::new());
    for (answer, port) in [(None, None), (Some(false), None), (Some(true), Some(9))] {
        let exec = |command: &str| {
            asked.borrow_mut().push(command.to_owned());
            answer
        };
        let config = Config {
            file: file.clone(),
            context: Context {
                home: home.clone(),
                local_user: "me".to_owned(),
            },
            exec: &exec,
        };
        assert_eq!(config.lookup("a", None, None).port, port);
    }
    // Only the block whose other criteria hold is asked about.
    assert_eq!(*asked.borrow(), ["check a 22 %"; 3]);
    let _ = std::fs::remove_dir_all(home);
}

/// 1C.8 and the things that must not hang.
#[test]
fn reports_what_it_does_not_use_and_survives_odd_input() {
    let text = "Host h\n  ForwardAgent yes\n  Port nonsense\n  Include config\n  ProxyCommand nc -x \"a b\" %h\n  LocalForward=8080 localhost:80\n";
    let (home, file) = config_file("notes", text);
    let config = Config {
        file,
        context: Context {
            home: home.clone(),
            local_user: "me".to_owned(),
        },
        exec: &|_| None,
    };
    let settings = config.lookup("h", None, None);
    let notes: Vec<&str> = settings.notes.iter().map(|n| n.text.as_str()).collect();
    assert!(notes.contains(&"ForwardAgent yes"), "{notes:?}");
    assert!(notes.contains(&"Port nonsense"), "{notes:?}");
    // The file includes itself: it stops, and says so.
    assert!(notes.contains(&"Include config"), "{notes:?}");
    assert_eq!(settings.proxy_command.as_deref(), Some("nc -x \"a b\" %h"));
    assert_eq!(settings.local_forwards, ["8080 localhost:80"]);
    assert_eq!(config.host_names().len(), 1);
    let _ = std::fs::remove_dir_all(home);
}

/// #196: the keepalive options are read, the first value wins.
#[test]
fn reads_the_keepalive_options() {
    let text = "Host h\n  ServerAliveInterval 15\n  ServerAliveCountMax 4\nHost *\n  ServerAliveInterval 60\n  ServerAliveCountMax often\n";
    let (home, file) = config_file("alive", text);
    let config = Config {
        file,
        context: Context {
            home: home.clone(),
            local_user: "me".to_owned(),
        },
        exec: &|_| None,
    };
    let h = config.lookup("h", None, None);
    assert_eq!(h.server_alive_interval, Some(15));
    assert_eq!(h.server_alive_count_max, Some(4));
    let other = config.lookup("other", None, None);
    assert_eq!(other.server_alive_interval, Some(60));
    assert_eq!(other.server_alive_count_max, None);
    assert_eq!(other.notes.len(), 1);
    let _ = std::fs::remove_dir_all(home);
}
