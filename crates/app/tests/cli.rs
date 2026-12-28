use std::process::Command;

fn run(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ssh-manager"))
        .args(args)
        .output()
        .expect("binary starts");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn prints_its_version() {
    let (code, stdout) = run(&["--version"]);
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout.trim(),
        concat!("ssh-manager ", env!("CARGO_PKG_VERSION"))
    );
}

/// A console program (a terminal waits for it and gets its output) that asks
/// Windows for no console window of its own.
#[cfg(windows)]
#[test]
fn asks_for_no_console_window() {
    let program = std::fs::read(env!("CARGO_BIN_EXE_ssh-manager")).expect("program");
    let pe = u32::from_le_bytes(program[0x3c..0x40].try_into().expect("offset")) as usize;
    assert_eq!(program[pe + 92..pe + 94], [3, 0], "console subsystem");
    let policy = b">detached</consoleAllocationPolicy>";
    assert!(program.windows(policy.len()).any(|part| part == policy));
}

#[test]
fn rejects_unknown_arguments() {
    let (code, stdout) = run(&["--nope"]);
    assert_eq!(code, Some(2));
    assert!(stdout.is_empty());
}

/// From a pipe nothing happens, whatever is fed in. A copy of the program is
/// used, in a directory of its own.
#[cfg(target_os = "linux")]
#[test]
fn destroy_needs_a_terminal_and_the_phrase() {
    use std::io::Write as _;
    use std::process::Stdio;

    let dir = std::env::temp_dir().join(format!("wipe-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("data");
    std::fs::create_dir_all(&data).expect("dir");
    let program = dir.join("ssh-manager");
    std::fs::copy(env!("CARGO_BIN_EXE_ssh-manager"), &program).expect("copy");
    std::fs::write(data.join("appearance.toml"), "language = \"en\"").expect("data");

    // `script` gives the program a terminal.
    let run = |mut command: Command, typed: &str| {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Another test starting a program may briefly hold the fresh copy.
        let mut child = loop {
            match command.spawn() {
                Ok(child) => break child,
                Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(error) => panic!("cannot start: {error}"),
            }
        };
        let mut input = child.stdin.take().expect("stdin");
        let _ = input.write_all(typed.as_bytes());
        drop(input);
        let out = child.wait_with_output().expect("run");
        let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.code(), said)
    };
    let terminal = || {
        let mut command = Command::new("script");
        command.args(["-qec", "./ssh-manager --destroy", "/dev/null"]);
        command.current_dir(&dir);
        command
    };

    let mut piped = Command::new(&program);
    piped.arg("--destroy");
    let (code, said) = run(piped, "destroy everything\n");
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("terminal"), "{said}");
    assert!(program.exists() && data.join("appearance.toml").exists());

    let (_, said) = run(terminal(), "no\n");
    assert!(said.contains("nothing was removed"), "{said}");
    assert!(program.exists() && data.join("appearance.toml").exists());

    let (code, said) = run(terminal(), "destroy everything\n");
    assert_eq!(code, Some(0), "{said}");
    assert!(!program.exists() && !data.exists(), "{said}");
    std::fs::remove_dir(&dir).expect("only the empty directory is left");
}
