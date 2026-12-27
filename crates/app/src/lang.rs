//! Every text of the interface, in each language. A text that is missing in
//! one language does not compile.

/// Put the values in the places marked `{}`, in order.
pub fn fill(template: &str, values: &[&str]) -> String {
    let mut parts = template.split("{}");
    let mut out = parts.next().unwrap_or_default().to_owned();
    let mut values = values.iter();
    for part in parts {
        out.push_str(values.next().copied().unwrap_or_default());
        out.push_str(part);
    }
    out
}

macro_rules! texts {
    ($($name:ident: $en:literal, $nl:literal;)*) => {
        pub struct Texts {
            $(pub $name: &'static str,)*
        }

        pub const ENGLISH: Texts = Texts { $($name: $en,)* };
        pub const DUTCH: Texts = Texts { $($name: $nl,)* };

        /// Each text by name, in both languages; for the tests.
        pub const PAIRS: &[(&str, &str, &str)] = &[$((stringify!($name), $en, $nl),)*];
    };
}

texts! {
    paste_title: "Paste several lines?", "Meerdere regels plakken?";
    paste_count: "{} lines will be sent to the session:", "{} regels gaan naar de sessie:";
    paste_more: "and {} more", "en nog {}";
    cancel: "Cancel", "Annuleren";
    paste: "Paste", "Plakken";
    copy: "Copy", "Kopiëren";
    line_by_line: "Line by line", "Regel voor regel";
    search: "Search:", "Zoeken:";
    older: "Older", "Ouder";
    newer: "Newer", "Nieuwer";
    close: "Close", "Sluiten";
    not_found: "Not found", "Niet gevonden";
    press_enter: "{} Press Enter to connect again.", "{} Druk op Enter om opnieuw te verbinden.";
    host_key_title: "Unknown host key", "Onbekende hostsleutel";
    host_key_is: "{} is not in known_hosts. Its key fingerprint is:", "{} staat niet in known_hosts. De vingerafdruk van de sleutel is:";
    host_key_compare: "Compare it with a trusted source before going on.", "Vergelijk deze met een vertrouwde bron voordat je verdergaat.";
    do_not_connect: "Do not connect", "Niet verbinden";
    trust_once: "Trust this once", "Deze keer vertrouwen";
    command_title: "Run a command on this computer?", "Een commando op deze computer uitvoeren?";
    command_wants: "Your SSH configuration wants to run:", "Je SSH-configuratie wil dit uitvoeren:";
    do_not_run: "Do not run", "Niet uitvoeren";
    run: "Run", "Uitvoeren";
    passphrase_title: "Passphrase for the key file", "Wachtwoordzin van het sleutelbestand";
    open: "Open", "Openen";
    fixed_delay: "Fixed delay", "Vaste vertraging";
    pause: "Pause", "Pauze";
    resume: "Resume", "Hervatten";
    send_all: "Send all", "Alles versturen";
    stop: "Stop", "Stoppen";
    line_hint: "Ctrl+Enter sends one line", "Ctrl+Enter verstuurt één regel";
    next_line: "Next: line {} of {}", "Volgende: regel {} van {}";
    sent_of: "{} of {} sent", "{} van {} verstuurd";
    sending: "Sending: {}", "Bezig: {}";
    paused: "Paused: {}", "Gepauzeerd: {}";
    done: "Done: {}", "Klaar: {}";
    stopped: "Stopped after {}: {}", "Gestopt na {}: {}";
    device_error: "error: {}", "fout: {}";
    device_asks: "the device asks: {}", "het apparaat vraagt: {}";
    no_prompt: "no prompt came back", "er kwam geen prompt terug";
    connection_lost: "connection lost", "verbinding verbroken";
    stopped_by_you: "stopped by you", "door jou gestopt";
    other: "Other", "Overig";
    quick_hint: "user@host, then Enter", "gebruiker@host, dan Enter";
    search_hosts: "Search hosts", "Hosts zoeken";
    group_by: "Group by", "Groeperen op";
    group_file: "File", "Bestand";
    group_site: "Site", "Locatie";
    group_tag: "Tag", "Tag";
    pick_host: "Pick a host on the left, or type user@host.", "Kies links een host, of typ gebruiker@host.";
    connecting_again: "connecting again", "opnieuw verbinden";
    production: "PRODUCTION: {}", "PRODUCTIE: {}";
    settings: "Settings", "Instellingen";
    language: "Language", "Taal";
    theme: "Theme", "Thema";
    theme_system: "System", "Systeem";
    theme_light: "Light", "Licht";
    theme_dark: "Dark", "Donker";
    keys_and_mouse: "Keys and mouse", "Toetsen en muis";
    profile_title: "Which program are you used to?", "Welk programma ben je gewend?";
    profile_explain: "This decides what selecting and the mouse buttons do. You can change it under Settings.", "Dit bepaalt wat selecteren en de muisknoppen doen. Je kunt het wijzigen bij Instellingen.";
    session_ended: "Session ended.", "Sessie beëindigd.";
    not_used: "Not used from your SSH configuration: {}", "Niet gebruikt uit je SSH-configuratie: {}";
    nothing_to_connect: "Nothing to connect to.", "Niets om mee te verbinden.";
    command_refused: "A command from the SSH configuration was not allowed.", "Een commando uit de SSH-configuratie is niet toegestaan.";
    key_changed: "The host key differs from the one in known_hosts. Not connecting.", "De hostsleutel wijkt af van die in known_hosts. Er wordt niet verbonden.";
    key_revoked: "The host key is revoked in known_hosts. Not connecting.", "De hostsleutel is ingetrokken in known_hosts. Er wordt niet verbonden.";
    key_not_trusted: "The host key was not trusted.", "De hostsleutel is niet vertrouwd.";
    key_refused: "The host key was refused.", "De hostsleutel is geweigerd.";
    auth_refused: "The server did not accept the key.", "De server accepteerde de sleutel niet.";
    weak_key: "This key is too short to use.", "Deze sleutel is te kort om te gebruiken.";
    timeout: "The server did not answer in time.", "De server antwoordde niet op tijd.";
    connection_failed: "Connection failed: {}", "Verbinden mislukt: {}";
    proxy_not_started: "The proxy command did not start: {}", "Het proxycommando startte niet: {}";
    proxy_no_pipes: "The proxy command has no input or output.", "Het proxycommando heeft geen in- of uitvoer.";
    no_key: "{}: No key to log in with.", "{}: Geen sleutel om mee in te loggen.";
    no_passphrase: "No passphrase given.", "Geen wachtwoordzin gegeven.";
    wrong_passphrase: "The key file could not be opened with that passphrase.", "Het sleutelbestand kon niet worden geopend met die wachtwoordzin.";
    key_unreadable: "The key file could not be read: {}", "Het sleutelbestand kon niet worden gelezen: {}";
    vault_open_title: "Open the vault", "Kluis openen";
    vault_new_title: "Make a vault", "Kluis aanmaken";
    vault_new_explain: "What the program keeps is encrypted with a master password of at least {} characters. If you lose it, the content is lost.", "Wat het programma bewaart wordt versleuteld met een hoofdwachtwoord van minstens {} tekens. Raak je het kwijt, dan is de inhoud verloren.";
    password: "Master password", "Hoofdwachtwoord";
    password_again: "Again", "Nogmaals";
    create: "Create", "Aanmaken";
    without_storage: "Continue without storing", "Doorgaan zonder opslaan";
    passwords_differ: "The two passwords differ.", "De twee wachtwoorden verschillen.";
    wrong_password: "Wrong password.", "Onjuist wachtwoord.";
    password_short: "Use at least {} characters.", "Gebruik minstens {} tekens.";
    vault_in_use: "The vault is open in another window.", "De kluis is in een ander venster geopend.";
    vault_newer: "The vault was written by a newer version.", "De kluis is door een nieuwere versie geschreven.";
    vault_damaged: "The vault is damaged.", "De kluis is beschadigd.";
    vault_recovered: "Saving was interrupted; the last complete copy was restored. Check your latest changes.", "Opslaan was onderbroken; de laatste complete kopie is teruggezet. Controleer je laatste wijzigingen.";
    storage_failed: "Cannot store: {}", "Opslaan lukt niet: {}";
    trust_remember: "Trust and remember", "Vertrouwen en onthouden";
    keys: "Vault", "Kluis";
    no_keys: "No keys in the vault yet.", "Nog geen sleutels in de kluis.";
    key_hosts_hint: "use first for, e.g. *.lab", "eerst gebruiken voor, bv. *.lab";
    copy_public: "Copy public key", "Publieke sleutel kopiëren";
    delete: "Delete", "Verwijderen";
    really_delete: "Really delete", "Echt verwijderen";
    key_name: "Name", "Naam";
    generate: "Generate", "Maken";
    import: "Import", "Importeren";
    key_path_hint: "path of a private key file", "pad van een privésleutelbestand";
    passphrase_hint: "passphrase, if any", "wachtwoordzin, indien nodig";
    key_failed: "The key could not be made.", "De sleutel kon niet worden gemaakt.";
    key_file_unreadable: "That file cannot be read.", "Dat bestand kan niet worden gelezen.";
    key_needs_passphrase: "This key needs its passphrase.", "Voor deze sleutel is de wachtwoordzin nodig.";
    key_name_needed: "Give the key a name that is not used yet.", "Geef de sleutel een naam die nog niet bestaat.";
    password_title: "Password", "Wachtwoord";
    password_for: "{} wants the password of {}.", "{} vraagt het wachtwoord van {}.";
    remember_password: "Remember in the vault", "Onthouden in de kluis";
    log_in: "Log in", "Inloggen";
    passwords: "Passwords", "Wachtwoorden";
    password_hosts_hint: "hosts, e.g. *.lab", "hosts, bv. *.lab";
    password_user_hint: "user (empty: any)", "gebruiker (leeg: elke)";
    add: "Add", "Toevoegen";
    exceptions: "Exceptions for old algorithms", "Uitzonderingen voor oude algoritmes";
    exception_reason: "reason", "reden";
    exception_until: "until, YYYY-MM-DD", "tot en met, JJJJ-MM-DD";
    expired: "expired", "verlopen";
    needs_exception: "{}: the SSH configuration names old algorithms. They are only used with an exception that has not ended (Settings, Vault).", "{}: de SSH-configuratie noemt oude algoritmes. Die worden alleen gebruikt met een uitzondering die niet verlopen is (Instellingen, Kluis).";
    change_password: "Change master password", "Hoofdwachtwoord wijzigen";
    changed: "Changed.", "Gewijzigd.";
    audit_log: "Audit log", "Logboek";
    export: "Export", "Exporteren";
    exported_to: "Written to {} (not encrypted).", "Geschreven naar {} (niet versleuteld).";
    favourites: "Favourites", "Favorieten";
    recent: "Recent", "Recent";
    key_file_path: "Key file (on another drive)", "Sleutelbestand (op een andere schijf)";
    make_key_file: "Make a key file there", "Daar een sleutelbestand maken";
    key_file_made: "Key file made. Choose a password below to start using it.", "Sleutelbestand gemaakt. Kies hieronder een wachtwoord om het te gaan gebruiken.";
    key_file_bad: "That key file cannot be used.", "Dat sleutelbestand kan niet worden gebruikt.";
    same_drive: "A key file on the same drive as the vault is no second factor.", "Een sleutelbestand op dezelfde schijf als de kluis is geen tweede factor.";
    key_file_needed: "This vault also needs its key file.", "Deze kluis heeft ook het sleutelbestand nodig.";
    or_recovery: "The recovery code works here too.", "De herstelcode werkt hier ook.";
    new_recovery: "New recovery code", "Nieuwe herstelcode";
    recovery_shown: "Write this down and keep it away from the computer. It is not shown again and opens the vault without password or key file.", "Schrijf deze op en bewaar hem los van de computer. Hij wordt niet opnieuw getoond en opent de kluis zonder wachtwoord of sleutelbestand.";
    backup: "Make backup", "Back-up maken";
    backup_path: "file for the backup", "bestand voor de back-up";
    backup_made: "Backup written. It opens with today's password.", "Back-up geschreven. Hij opent met het wachtwoord van nu.";
    restore: "Restore a backup", "Back-up terugzetten";
    restore_now: "Restore", "Terugzetten";
    restored: "Restored. Open it with the password of that backup.", "Teruggezet. Open hem met het wachtwoord van die back-up.";
    lock_now: "Lock now", "Nu vergrendelen";
    drop_key_file: "Stop using the key file", "Sleutelbestand niet meer gebruiken";
    telnet_needs_exception: "{}: telnet sends everything readable. It only works with an exception that has not ended (Settings, Vault).", "{}: telnet verstuurt alles leesbaar. Het werkt alleen met een uitzondering die niet verlopen is (Instellingen, Kluis).";
    serial_port: "Serial port", "Seriële poort";
    serial_refresh: "Search ports", "Poorten zoeken";
    serial_none: "No serial ports found.", "Geen seriële poorten gevonden.";
    send_break: "Break", "Break";
    commands: "Commands", "Commando's";
    command_name: "name", "naam";
    command_text: "command, fields as {{name}}", "commando, invulvelden als {{naam}}";
    use_command: "Put in the line panel", "In het regelpaneel zetten";
    session_logs: "Session logs", "Sessielogs";
    log_hosts: "Log the sessions of these hosts (encrypted)", "Log de sessies van deze hosts (versleuteld)";
    log_days: "Days to keep", "Dagen bewaren";
    refresh: "Refresh", "Vernieuwen";
    log_failed: "The session log cannot be written.", "Het sessielog kan niet geschreven worden.";
    logging: "logged", "gelogd";
    too_many_jumps: "Too many jump hosts, or a loop.", "Te veel tussenstations, of een lus.";
    bad_jump: "Cannot read ProxyJump {}.", "ProxyJump {} is niet te lezen.";
    unsafe_name: "The host or user name has characters that are not safe in a command.", "De host- of gebruikersnaam bevat tekens die niet veilig zijn in een commando.";
    import_hosts: "Import hosts", "Hosts importeren";
    import_title: "Import from another program", "Uit een ander programma importeren";
    import_explain: "PuTTY (.reg file, or the sessions folder), MobaXterm (.mxtsessions or .ini), Xshell (.xsh file, or a folder of them). Passwords are not taken over and no key file is opened. You see the result before anything is stored.", "PuTTY (.reg-bestand of de sessiemap), MobaXterm (.mxtsessions of .ini), Xshell (.xsh-bestand of een map daarvan). Wachtwoorden worden niet overgenomen en er wordt geen sleutelbestand geopend. Je ziet het resultaat voordat er iets wordt opgeslagen.";
    import_path: "path of the file or folder", "pad van het bestand of de map";
    import_read: "Show what is in it", "Laat zien wat erin zit";
    import_reading: "Reading…", "Bezig met lezen…";
    import_summary: "To be imported: {}. Skipped: {}.", "Te importeren: {}. Overgeslagen: {}.";
    import_losing: "{} of them lose settings and may connect in another way than before. Check them.", "{} daarvan verliezen instellingen en verbinden mogelijk anders dan eerst. Controleer ze.";
    import_lost: "    not taken over: {}", "    niet overgenomen: {}";
    import_key: "    key file, not opened: {}", "    sleutelbestand, niet geopend: {}";
    import_skipped: "Skipped: {} ({})", "Overgeslagen: {} ({})";
    import_proxy: "proxy or proxy command", "proxy of proxycommando";
    import_jump: "jump host", "tussenstation";
    import_forwarding: "port forwarding", "poortdoorsturing";
    import_command: "command run after login", "commando na het inloggen";
    import_bad_key: "unusable key reference", "onbruikbare sleutelverwijzing";
    import_unsupported: "kind of session that is not supported", "soort sessie die niet wordt ondersteund";
    import_invalid: "no usable address, port or user name", "geen bruikbaar adres, poort of gebruikersnaam";
    import_name_taken: "a host with this name exists already", "er is al een host met deze naam";
    import_full: "no room for more imported hosts", "geen ruimte voor meer geïmporteerde hosts";
    import_unknown: "not a session file that can be read", "geen leesbaar sessiebestand";
    import_zipped: "An .xts file is a zip archive. Unpack it and choose the folder.", "Een .xts-bestand is een zip-archief. Pak het uit en kies de map.";
    import_too_large: "The file is too large.", "Het bestand is te groot.";
    import_too_many: "There are too many files or sessions.", "Er zijn te veel bestanden of sessies.";
    import_link: "a link, which is not followed", "een koppeling, die niet wordt gevolgd";
    import_too_deep: "folders nested too deeply", "mappen te diep genest";
    import_store: "Import {} hosts", "{} hosts importeren";
    import_stored: "Imported: {}.", "Geïmporteerd: {}.";
}
