//! Colour rules change neither what is copied nor what is logged.

use highlight::{Highlighter, Vendor};
use sessionlog::{LogKey, Writer, export};
use termscreen::{Selecting, Terminal};

#[test]
fn copy_and_log_stay_uncoloured() {
    let output = b"GigabitEthernet0/0/1 up 192.0.2.7\r\n";
    let plain = "GigabitEthernet0/0/1 up 192.0.2.7";

    let mut terminal = Terminal::new(80, 5, 10);
    terminal.feed(output);
    let before = terminal.runs(0);
    // A search stops after a short time, which a busy test machine can use up.
    let highlighter = Highlighter::new(Vendor::Huawei);
    let spans = (0..100)
        .map(|_| highlighter.spans(&terminal.row_text(0)))
        .find(|spans| spans.len() == 3)
        .unwrap_or_default();
    assert_eq!(spans.len(), 3, "there is something to colour");
    assert_eq!(terminal.runs(0), before);
    terminal.select_from(0, 0, false, Selecting::Lines);
    assert_eq!(terminal.selected_text().expect("copy").trim_end(), plain);

    let dir = std::env::temp_dir().join(format!("highlight-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let key = LogKey::generate().expect("key");
    let mut log = Writer::create(&dir, &key, "h", 1).expect("log");
    log.write(1, output).expect("write");
    let path = log.path().to_owned();
    log.finish(2).expect("finish");
    let text = dir.join("out.txt");
    export(&path, &key, &text).expect("export");
    assert_eq!(
        std::fs::read_to_string(&text).expect("text"),
        format!("{}{plain}\n", sessionlog::EXPORT_HEADER)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
