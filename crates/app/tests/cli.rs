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

#[test]
fn rejects_unknown_arguments() {
    let (code, stdout) = run(&["--nope"]);
    assert_eq!(code, Some(2));
    assert!(stdout.is_empty());
}
