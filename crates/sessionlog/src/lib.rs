//! Encrypted session logs, one file per session.
//!
//! A log may hold secrets that a device echoed, so nothing is ever written
//! readable except by an explicit export. Feed [`Writer::write`] what the
//! session *shows*, not what is typed.
//!
//! ```text
//! header:  magic "SSHMLOG\0" (8)  version (2)  file salt (32)
//! record:  length (4)  nonce (12)  ciphertext and tag (length - 12)
//! content: kind (1)  time (8, seconds since 1970)  data
//! ```
//! Numbers are big endian. Every file has its own AES-256-GCM key:
//! HKDF-SHA-256 over the log key with the file salt. The cryptographic module
//! picks the nonces. The header and the number of the record (0, 1, 2, ...)
//! are authenticated with each record, so that records cannot be changed,
//! reordered, left out or taken from another file.
//!
//! Record 0 is the start (data: host name), then output, and an end record
//! when the session was closed properly. Without it the log is
//! [`State::Unfinished`]: the session still runs, the program stopped, or the
//! file was cut off. These cannot be told apart.
//!
//! The log key is 32 random bytes of its own, to be kept inside the vault, so
//! that logs stay readable when the content key of the vault changes.

mod export;
mod retention;

pub use export::{EXPORT_HEADER, export};
pub use retention::{DEFAULT_DAYS, Pruned, prune};

use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use aws_lc_rs::aead::{AES_256_GCM, Aad, Nonce, RandomizedNonceKey};
use aws_lc_rs::{hkdf, rand};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"SSHMLOG\0";
const VERSION: u16 = 1;
const KEY: usize = 32;
const SALT: usize = 32;
const HEADER: usize = MAGIC.len() + 2 + SALT;
const NONCE: usize = 12;
const TAG: usize = 16;
/// Kind and time.
const PREFIX: usize = 9;
/// Longer output is split over several records.
pub const MAX_CHUNK: usize = 64 * 1024;
/// Longest host name, in bytes.
pub const MAX_HOST: usize = 1024;
const MIN_RECORD: usize = NONCE + PREFIX + TAG;
const MAX_RECORD: usize = MIN_RECORD + MAX_CHUNK;
/// Keeps a file key far below the 2^32 messages allowed with random nonces.
const MAX_RECORDS: u64 = 1 << 31;

const START: u8 = 0;
const OUTPUT: u8 = 1;
const END: u8 = 2;

const EXTENSION: &str = ".smlog";

/// No message holds anything from inside a log.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    NotALog,
    /// Written by a newer version of this program.
    Newer,
    /// The first record does not open: another log key, or a changed file.
    Unreadable,
    Damaged,
    HostTooLong,
    /// The log holds as many records as it may.
    Full,
    /// An earlier write failed; nothing more goes into this file.
    Stopped,
    Crypto,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "cannot use the log file: {error}"),
            Self::NotALog => f.write_str("this is not a session log"),
            Self::Newer => f.write_str("the log is from a newer version"),
            Self::Unreadable => f.write_str("the log does not open with this key"),
            Self::Damaged => f.write_str("the log is damaged"),
            Self::HostTooLong => f.write_str("the host name is too long"),
            Self::Full => f.write_str("the log is full"),
            Self::Stopped => f.write_str("logging stopped after an error"),
            Self::Crypto => f.write_str("the cryptographic module failed"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The key of all session logs. Not the content key of the vault.
pub struct LogKey(Zeroizing<[u8; KEY]>);

impl LogKey {
    pub fn generate() -> Result<Self, Error> {
        require_fips()?;
        let mut key = Zeroizing::new([0; KEY]);
        rand::fill(key.as_mut()).map_err(|_| Error::Crypto)?;
        Ok(Self(key))
    }

    /// A key stored earlier; `None` when it has the wrong length.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Some(Self(Zeroizing::new(bytes.try_into().ok()?)))
    }

    /// To store it, inside encrypted content only.
    pub fn bytes(&self) -> &[u8; KEY] {
        &self.0
    }

    /// The cipher of one file.
    fn file(&self, header: &[u8; HEADER]) -> Result<RandomizedNonceKey, Error> {
        let mut key = Zeroizing::new([0; KEY]);
        hkdf::Salt::new(hkdf::HKDF_SHA256, &header[HEADER - SALT..])
            .extract(self.0.as_ref())
            .expand(&[b"ssh-manager session log v1"], hkdf::HKDF_SHA256)
            .and_then(|out| out.fill(key.as_mut()))
            .map_err(|_| Error::Crypto)?;
        RandomizedNonceKey::new(&AES_256_GCM, key.as_ref()).map_err(|_| Error::Crypto)
    }
}

impl fmt::Debug for LogKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LogKey")
    }
}

/// There is no fallback outside the FIPS module.
fn require_fips() -> Result<(), Error> {
    aws_lc_rs::try_fips_mode().map_err(|_| Error::Crypto)
}

fn bound(header: &[u8; HEADER], number: u64) -> Vec<u8> {
    let mut out = header.to_vec();
    out.extend_from_slice(&number.to_be_bytes());
    out
}

/// Held by the writer, so that a running log is never removed.
struct Guard {
    path: PathBuf,
    _file: File,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn lock_path(log: &Path) -> PathBuf {
    log.with_extension("lock")
}

/// New files are readable by their owner only.
fn new_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn new_directory(path: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// The log of one running session. Every write goes to the operating system
/// at once; [`Writer::sync`] also waits for the disk.
pub struct Writer {
    file: File,
    path: PathBuf,
    cipher: RandomizedNonceKey,
    header: [u8; HEADER],
    number: u64,
    stopped: bool,
    _guard: Guard,
}

impl Writer {
    /// Start a new log in `directory`. The file name is random and says
    /// nothing about the host. `now` is in seconds since 1970.
    pub fn create(directory: &Path, key: &LogKey, host: &str, now: u64) -> Result<Self, Error> {
        require_fips()?;
        if host.len() > MAX_HOST {
            return Err(Error::HostTooLong);
        }
        new_directory(directory)?;
        let mut random = [0; 16 + SALT];
        rand::fill(&mut random).map_err(|_| Error::Crypto)?;
        let (name, salt) = random.split_at(16);
        let name: String = name.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = directory.join(format!("{name}{EXTENSION}"));

        let mut header = [0; HEADER];
        header[..8].copy_from_slice(MAGIC);
        header[8..10].copy_from_slice(&VERSION.to_be_bytes());
        header[10..].copy_from_slice(salt);
        let cipher = key.file(&header)?;

        // Locked before the log exists: there is no moment without the lock.
        let lock = new_file(&lock_path(&path))?;
        let guard = Guard {
            path: lock_path(&path),
            _file: lock,
        };
        match guard._file.try_lock() {
            Ok(()) => {}
            // Some file systems cannot lock; retention then keeps the log.
            Err(TryLockError::Error(error)) if error.kind() == io::ErrorKind::Unsupported => {}
            Err(TryLockError::WouldBlock) => return Err(Error::Stopped),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        // Header and start record in one write.
        let mut bytes = header.to_vec();
        bytes.extend_from_slice(&seal(&cipher, &header, 0, START, now, host.as_bytes())?);
        let mut file = new_file(&path)?;
        begin(&mut file, &path, &bytes)?;
        Ok(Self {
            file,
            path,
            cipher,
            header,
            number: 1,
            stopped: false,
            _guard: guard,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Add output of the session.
    pub fn write(&mut self, now: u64, output: &[u8]) -> Result<(), Error> {
        for chunk in output.chunks(MAX_CHUNK) {
            // One record stays free for the end.
            if self.number >= MAX_RECORDS - 1 {
                return Err(Error::Full);
            }
            let record = self.record(OUTPUT, now, chunk)?;
            self.put(&record)?;
        }
        Ok(())
    }

    pub fn sync(&mut self) -> Result<(), Error> {
        Ok(self.file.sync_data()?)
    }

    /// Mark the log as complete. A writer that is only dropped leaves it
    /// unfinished.
    pub fn finish(mut self, now: u64) -> Result<(), Error> {
        let record = self.record(END, now, &[])?;
        self.put(&record)?;
        Ok(self.file.sync_all()?)
    }

    /// The next record, ready to write.
    fn record(&mut self, kind: u8, time: u64, data: &[u8]) -> Result<Vec<u8>, Error> {
        if self.stopped {
            return Err(Error::Stopped);
        }
        let record = seal(&self.cipher, &self.header, self.number, kind, time, data)?;
        self.number += 1;
        Ok(record)
    }

    /// After a failed write the file may end in half a record; anything
    /// written behind that would be lost, so nothing is.
    fn put(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.file.write_all(bytes).inspect_err(|_| {
            self.stopped = true;
        })?;
        Ok(())
    }
}

/// The first write of a new log. When it fails the file, made just now, goes.
fn begin(file: &mut File, path: &Path, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes).inspect_err(|_| {
        let _ = fs::remove_file(path);
    })
}

fn seal(
    cipher: &RandomizedNonceKey,
    header: &[u8; HEADER],
    number: u64,
    kind: u8,
    time: u64,
    data: &[u8],
) -> Result<Vec<u8>, Error> {
    let mut sealed = Zeroizing::new(Vec::with_capacity(PREFIX + data.len() + TAG));
    sealed.push(kind);
    sealed.extend_from_slice(&time.to_be_bytes());
    sealed.extend_from_slice(data);
    let aad = bound(header, number);
    let nonce = cipher
        .seal_in_place_append_tag(Aad::from(aad.as_slice()), &mut *sealed)
        .map_err(|_| Error::Crypto)?;
    let length = u32::try_from(NONCE + sealed.len()).map_err(|_| Error::Crypto)?;
    let mut record = length.to_be_bytes().to_vec();
    record.extend_from_slice(nonce.as_ref());
    record.extend_from_slice(&sealed);
    Ok(record)
}

/// How a log ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Complete,
    /// No end record; everything before it is as written.
    Unfinished,
    /// A record does not check out; nothing from there on is used.
    Damaged,
}

struct Record {
    kind: u8,
    time: u64,
    /// Kind, time and data.
    plain: Zeroizing<Vec<u8>>,
}

fn open_record(
    cipher: &RandomizedNonceKey,
    header: &[u8; HEADER],
    number: u64,
    body: &[u8],
) -> Option<Record> {
    let (nonce, sealed) = body.split_first_chunk::<NONCE>()?;
    let mut plain = Zeroizing::new(sealed.to_vec());
    let aad = bound(header, number);
    let length = cipher
        .open_in_place(Nonce::from(nonce), Aad::from(aad.as_slice()), &mut plain)
        .ok()?
        .len();
    plain.truncate(length);
    let (&kind, rest) = plain.split_first()?;
    let time = u64::from_be_bytes(*rest.first_chunk::<8>()?);
    Some(Record { kind, time, plain })
}

/// Fill `buffer`; `false` when the file ends first. Also says how much came.
fn fill(from: &mut impl Read, buffer: &mut [u8]) -> io::Result<(bool, usize)> {
    let mut done = 0;
    while done < buffer.len() {
        match from.read(&mut buffer[done..]) {
            Ok(0) => return Ok((false, done)),
            Ok(read) => done += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok((true, done))
}

/// A time in seconds since 1970 and the output written then.
pub type Output = (u64, Zeroizing<Vec<u8>>);

/// Reads a log from the start, one piece of output at a time.
pub struct Reader {
    file: BufReader<File>,
    cipher: RandomizedNonceKey,
    header: [u8; HEADER],
    number: u64,
    host: String,
    started: u64,
    ended: bool,
    state: Option<State>,
}

enum Next {
    Record(Record),
    Stop(State),
}

impl Reader {
    /// Open a log and check that it is one of this key.
    pub fn open(path: &Path, key: &LogKey) -> Result<Self, Error> {
        require_fips()?;
        let mut file = BufReader::new(File::open(path)?);
        let mut header = [0; HEADER];
        let (whole, got) = fill(&mut file, &mut header)?;
        if got < MAGIC.len() || &header[..8] != MAGIC {
            return Err(Error::NotALog);
        }
        if !whole {
            return Err(Error::Damaged);
        }
        if u16::from_be_bytes([header[8], header[9]]) != VERSION {
            return Err(Error::Newer);
        }
        let mut reader = Self {
            file,
            cipher: key.file(&header)?,
            header,
            number: 0,
            host: String::new(),
            started: 0,
            ended: false,
            state: None,
        };
        match reader.record()? {
            Next::Record(record) if record.kind == START => {
                reader.host = String::from_utf8_lossy(&record.plain[PREFIX..]).into_owned();
                reader.started = record.time;
                Ok(reader)
            }
            _ => Err(Error::Unreadable),
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn started(&self) -> u64 {
        self.started
    }

    /// Known once [`Reader::next_output`] has returned `None`.
    pub fn state(&self) -> Option<State> {
        self.state
    }

    /// The next piece of output with its time, exactly as it was written.
    pub fn next_output(&mut self) -> Result<Option<Output>, Error> {
        while self.state.is_none() {
            match self.record()? {
                Next::Stop(state) => self.state = Some(state),
                // Nothing belongs after the end.
                Next::Record(_) if self.ended => self.state = Some(State::Damaged),
                Next::Record(mut record) if record.kind == OUTPUT => {
                    record.plain.drain(..PREFIX);
                    return Ok(Some((record.time, record.plain)));
                }
                Next::Record(record) if record.kind == END => self.ended = true,
                Next::Record(_) => self.state = Some(State::Damaged),
            }
        }
        Ok(None)
    }

    fn record(&mut self) -> Result<Next, Error> {
        let cut = if self.ended {
            State::Damaged
        } else {
            State::Unfinished
        };
        let mut length = [0; 4];
        let (whole, got) = fill(&mut self.file, &mut length)?;
        if !whole {
            return Ok(Next::Stop(match got {
                0 if self.ended => State::Complete,
                _ => cut,
            }));
        }
        let length = u32::from_be_bytes(length) as usize;
        if !(MIN_RECORD..=MAX_RECORD).contains(&length) {
            return Ok(Next::Stop(State::Damaged));
        }
        let mut body = vec![0; length];
        if !fill(&mut self.file, &mut body)?.0 {
            return Ok(Next::Stop(cut));
        }
        let Some(record) = open_record(&self.cipher, &self.header, self.number, &body) else {
            return Ok(Next::Stop(State::Damaged));
        };
        self.number += 1;
        Ok(Next::Record(record))
    }
}

/// What a list of logs shows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Summary {
    pub path: PathBuf,
    pub host: String,
    /// Seconds since 1970.
    pub started: u64,
    /// Time of the last whole record.
    pub last: u64,
    /// From the first and last records; only reading everything shows whether
    /// all in between is well.
    pub state: State,
}

/// Look at the first and last record only. When the last one does not open,
/// read from the front for the last one that does.
pub fn summary(path: &Path, key: &LogKey) -> Result<Summary, Error> {
    let mut reader = Reader::open(path, key)?;
    // Where reading from the front would go on.
    let after_start = reader.file.stream_position()?;
    let file = &mut reader.file;
    let size = file.seek(SeekFrom::End(0))?;
    let mut at = HEADER as u64;
    file.seek(SeekFrom::Start(at))?;
    let (mut last, mut number) = ((at, 0), 0);
    let mut bad_length = false;
    // Only the lengths, jumping over the rest.
    while at + 4 <= size {
        let mut length = [0; 4];
        file.read_exact(&mut length)?;
        let length = u32::from_be_bytes(length);
        let end = at + 4 + u64::from(length);
        bad_length = !(MIN_RECORD..=MAX_RECORD).contains(&(length as usize));
        if bad_length || end > size {
            break;
        }
        file.seek_relative(i64::from(length))?;
        last = (at + 4, length as usize);
        at = end;
        number += 1;
    }
    if number == 0 {
        return Err(Error::Damaged);
    }
    file.seek(SeekFrom::Start(last.0))?;
    let mut body = vec![0; last.1];
    file.read_exact(&mut body)?;
    let (last, state) = match open_record(&reader.cipher, &reader.header, number - 1, &body) {
        Some(record) => {
            let state = match (record.kind == END, at == size) {
                (true, true) => State::Complete,
                // Something follows the end.
                (true, false) => State::Damaged,
                (false, _) if bad_length => State::Damaged,
                (false, _) => State::Unfinished,
            };
            (record.time, state)
        }
        None => {
            reader.file.seek(SeekFrom::Start(after_start))?;
            let mut time = reader.started;
            while let Next::Record(record) = reader.record()? {
                time = record.time;
            }
            (time, State::Damaged)
        }
    };
    Ok(Summary {
        path: path.to_owned(),
        host: reader.host,
        started: reader.started,
        last,
        state,
    })
}

/// The logs in a directory.
#[derive(Debug, Default)]
pub struct Listing {
    /// Oldest first.
    pub logs: Vec<Summary>,
    /// Named like a log, but not readable with this key.
    pub unreadable: Vec<PathBuf>,
}

/// Whether a file name is one [`Writer::create`] makes.
fn is_log_name(name: &str) -> bool {
    name.strip_suffix(EXTENSION).is_some_and(|stem| {
        stem.len() == 32 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Links, directories and files with other names are not looked at.
pub fn list(directory: &Path, key: &LogKey) -> Result<Listing, Error> {
    let mut listing = Listing::default();
    let entries = match fs::read_dir(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(listing),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(is_log_name) || !entry.file_type()?.is_file() {
            continue;
        }
        match summary(&entry.path(), key) {
            Ok(summary) => listing.logs.push(summary),
            Err(Error::Crypto) => return Err(Error::Crypto),
            Err(_) => listing.unreadable.push(entry.path()),
        }
    }
    listing
        .logs
        .sort_by(|a, b| (a.started, &a.path).cmp(&(b.started, &b.path)));
    listing.unreadable.sort();
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_whose_first_write_fails_is_removed() {
        let path = std::env::temp_dir().join(format!("sessionlog-begin-{}", std::process::id()));
        fs::write(&path, "").expect("file");
        // Open for reading only, so that writing fails.
        let mut file = File::open(&path).expect("open");
        assert!(begin(&mut file, &path, b"header").is_err());
        assert!(!path.exists());
    }
}
