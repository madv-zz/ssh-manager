//! What NetBox needs is kept in the vault and nowhere in readable form. Tokens
//! and passwords are made at run time.

use std::fs;

use ssh_manager::netbox_source::Token;
use ssh_manager::prefs::Prefs;
use ssh_manager::storage::Storage;

fn secret() -> String {
    let bytes = vault::new_key_file().expect("random");
    bytes[..16].iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn the_token_is_only_in_the_vault() {
    let directory = std::env::temp_dir().join(format!("app-netbox-vault-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    let (password, token) = (secret(), secret());
    let mut storage = Storage::create(&directory, &password).expect("create");
    storage.data.netboxes.push(Default::default());
    storage.data.netboxes[0].address = "https://netbox.example.com".to_owned();
    storage.data.netboxes[0].token = Token(token.clone());
    storage.data.note("NetBox settings saved");
    storage.save(Prefs::default()).expect("save");
    assert!(!format!("{:?}", storage.data.netboxes[0]).contains(&token));
    storage.export_log().expect("log");
    drop(storage);
    for entry in fs::read_dir(&directory).expect("data") {
        let bytes = fs::read(entry.expect("entry").path()).unwrap_or_default();
        assert!(!bytes.windows(token.len()).any(|w| w == token.as_bytes()));
    }
    let again = Storage::open(&directory, &password).expect("open");
    assert_eq!(again.data.netboxes[0].token.0, token);
    drop(again);
    let _ = fs::remove_dir_all(&directory);
}
