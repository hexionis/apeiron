//! The audit log of the web interface (AUDIT.md): JSON lines, each holding
//! the hash of the line before it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use apeiron::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Longest string kept in `detail` (AUDIT.md §2).
const MAX_TEXT: usize = 256;
/// Size past which the log goes on in a new file (AUDIT.md §3).
const ROTATE_AT: u64 = 16 * 1024 * 1024;
/// `prev` of the first line.
const START: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// One line of the log (AUDIT.md §2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub time: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub event: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub detail: Value,
    pub outcome: String,
    pub prev: String,
}

/// What `verify` found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Verified {
    /// Lines checked.
    pub events: u64,
    /// The `seq` of the first line checked: 1, or more when older parts
    /// were removed.
    pub first: u64,
    /// SHA-256 of the last line, hex; worth keeping elsewhere (AUDIT.md §3).
    pub last: String,
}

/// Who did something and from where.
#[derive(Clone, Debug, Default)]
pub struct Actor {
    pub user: Option<String>,
    pub from: Option<String>,
}

pub(crate) fn hash(line: &[u8]) -> String {
    Sha256::digest(line)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn io_error(path: &Path, e: io::Error) -> Error {
    Error::new(ErrorKind::Io, format!("{}: {e}", path.display()))
}

/// Cuts long strings, so one request cannot fill the log.
fn shorten(value: Value) -> Value {
    match value {
        Value::String(s) if s.chars().count() > MAX_TEXT => {
            Value::String(s.chars().take(MAX_TEXT).chain(['…']).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(shorten).collect()),
        Value::Object(map) => {
            Value::Object(map.into_iter().map(|(k, v)| (k, shorten(v))).collect())
        }
        other => other,
    }
}

/// Where a copy of each event is sent (AUDIT.md §5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Syslog {
    /// A syslog server, as `host:port`, over UDP.
    Udp(String),
    /// A local syslog socket, such as `/dev/log`.
    #[cfg(unix)]
    Socket(PathBuf),
}

impl std::str::FromStr for Syslog {
    type Err = String;

    /// `udp://host:port`, or the path of a local socket.
    fn from_str(text: &str) -> Result<Self, String> {
        if let Some(address) = text.strip_prefix("udp://") {
            return if address.contains(':') {
                Ok(Syslog::Udp(address.to_owned()))
            } else {
                Err(format!("{text}: a port is needed, as in udp://logs:514"))
            };
        }
        #[cfg(unix)]
        if text.starts_with('/') {
            return Ok(Syslog::Socket(PathBuf::from(text)));
        }
        Err(format!(
            "{text}: give udp://host:port or the path of a local socket such as /dev/log"
        ))
    }
}

/// Facility `authpriv` (10), severity `info` (6).
const PRIORITY: u8 = 10 * 8 + 6;

impl Syslog {
    /// Sends `line`, an event of the log, as one RFC 5424 message from
    /// the program `app`.
    fn send(&self, app: &str, event: &Event, line: &[u8]) -> io::Result<()> {
        let host = gethostname::gethostname()
            .into_string()
            .ok()
            .filter(|h| !h.is_empty() && h.is_ascii() && !h.contains(' '))
            .unwrap_or_else(|| "-".to_owned());
        let msgid: String = event
            .event
            .chars()
            .filter(|c| c.is_ascii_graphic())
            .take(32)
            .collect();
        let mut message = format!(
            "<{PRIORITY}>1 {} {host} {app} - {} - ",
            event.time,
            if msgid.is_empty() { "-" } else { &msgid }
        )
        .into_bytes();
        message.extend_from_slice(line);
        match self {
            Syslog::Udp(address) => {
                let socket = std::net::UdpSocket::bind(if address.starts_with('[') {
                    "[::]:0"
                } else {
                    "0.0.0.0:0"
                })?;
                socket.send_to(&message, address.as_str()).map(drop)
            }
            #[cfg(unix)]
            Syslog::Socket(path) => {
                let socket = std::os::unix::net::UnixDatagram::unbound()?;
                socket.send_to(&message, path).map(drop)
            }
        }
    }
}

/// The audit log: `audit.log` and the parts it went on from.
#[derive(Clone, Debug)]
pub struct Audit {
    file: PathBuf,
    rotate_at: u64,
    /// Where copies go, and the app name they carry.
    syslog: Option<(Syslog, String)>,
}

impl Audit {
    pub fn new(file: impl Into<PathBuf>) -> Self {
        Audit {
            file: file.into(),
            rotate_at: ROTATE_AT,
            syslog: None,
        }
    }

    /// The same log, sending a copy of each event to `syslog` after it is
    /// written (AUDIT.md §5): as `apeiron`, or `apeiron-<tenant>`.
    pub fn copying_to(mut self, syslog: Syslog, tenant: Option<&str>) -> Self {
        let app: String = match tenant {
            Some(t) => format!("apeiron-{t}"),
            None => "apeiron".to_owned(),
        }
        .chars()
        .filter(|c| c.is_ascii_graphic())
        .take(48)
        .collect();
        self.syslog = Some((syslog, app));
        self
    }

    /// The same log, going on in a new file past `bytes` instead of 16 MiB.
    pub fn rotating_at(mut self, bytes: u64) -> Self {
        self.rotate_at = bytes;
        self
    }

    /// `audit.log.<suffix>` beside the log.
    fn beside(&self, suffix: &str) -> PathBuf {
        let mut name = self.file.file_name().unwrap_or_default().to_owned();
        name.push(".");
        name.push(suffix);
        self.file.with_file_name(name)
    }

    /// Takes the lock that orders writers and readers, exclusive to write.
    fn lock(&self, write: bool) -> Result<File, Error> {
        let path = self.beside("lock");
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| io_error(&path, e))?;
        if write {
            file.lock()
        } else {
            file.lock_shared()
        }
        .map_err(|e| io_error(&path, e))?;
        Ok(file)
    }

    /// The parts the log went on from, oldest first (AUDIT.md §3).
    fn parts(&self) -> Result<Vec<PathBuf>, Error> {
        let dir = self.file.parent().unwrap_or(Path::new("."));
        let prefix = format!(
            "{}.",
            self.file.file_name().unwrap_or_default().to_string_lossy()
        );
        let entries = match fs::read_dir(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_error(dir, e)),
            Ok(entries) => entries,
        };
        let mut parts = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| io_error(dir, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_part = name
                .strip_prefix(&prefix)
                .is_some_and(|n| n.len() == 12 && n.bytes().all(|b| b.is_ascii_digit()));
            if is_part {
                parts.push(entry.path());
            }
        }
        parts.sort();
        Ok(parts)
    }

    /// Renames a full `audit.log` to the part named by its last event.
    fn rotate(&self) -> Result<(), Error> {
        let path = &self.file;
        let size = match fs::metadata(path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io_error(path, e)),
        };
        if size < self.rotate_at {
            return Ok(());
        }
        let mut file = File::open(path).map_err(|e| io_error(path, e))?;
        let last = last_line(&mut file).map_err(|e| io_error(path, e))?;
        drop(file);
        let Some(seq) = last
            .and_then(|l| serde_json::from_slice::<Event>(&l).ok())
            .map(|e| e.seq)
        else {
            // A file ending in a broken line keeps growing; `verify` shows it.
            return Ok(());
        };
        let part = self.beside(&format!("{seq:012}"));
        if part.exists() {
            return Ok(());
        }
        fs::rename(path, &part).map_err(|e| io_error(path, e))
    }

    /// `audit.log` in the state folder (AUDIT.md §2).
    pub fn default_file() -> Option<PathBuf> {
        dirs::state_dir()
            .or_else(dirs::data_local_dir)
            .map(|d| d.join("apeiron").join("audit.log"))
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Appends an event and flushes it to disk.
    pub fn record(
        &self,
        actor: &Actor,
        event: &str,
        detail: Value,
        outcome: &str,
    ) -> Result<(), Error> {
        let path = &self.file;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
        }
        // The server and `apeiron web user` may write at the same time.
        let _lock = self.lock(true)?;
        self.rotate()?;
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(path)
            .map_err(|e| io_error(path, e))?;
        let mut last = last_line(&mut file).map_err(|e| io_error(path, e))?;
        // A new file goes on from the last part.
        if last.is_none()
            && let Some(part) = self.parts()?.pop()
        {
            let mut old = File::open(&part).map_err(|e| io_error(&part, e))?;
            last = last_line(&mut old).map_err(|e| io_error(&part, e))?;
        }
        let (seq, prev) = match last {
            None => (1, START.to_owned()),
            Some(line) => {
                let seq = serde_json::from_slice::<Event>(&line).map_or(0, |e| e.seq);
                (seq + 1, hash(&line))
            }
        };
        let event = Event {
            seq,
            time: jiff::Timestamp::now()
                .round(jiff::Unit::Second)
                .map_or_else(|_| jiff::Timestamp::now().to_string(), |t| t.to_string()),
            user: actor.user.clone(),
            from: actor.from.clone(),
            event: event.to_owned(),
            detail: shorten(detail),
            outcome: outcome.to_owned(),
            prev,
        };
        let mut line = serde_json::to_vec(&event)
            .map_err(|e| Error::new(ErrorKind::Internal, e.to_string()))?;
        line.push(b'\n');
        // A line cut short by a crash stays alone on its line; `verify`
        // reports it.
        if ends_open(&mut file).map_err(|e| io_error(path, e))? {
            line.insert(0, b'\n');
        }
        file.write_all(&line)
            .and_then(|()| file.sync_data())
            .map_err(|e| io_error(path, e))?;
        // The file is the record; a copy that cannot be sent does not stop
        // the request, but is reported.
        if let Some((syslog, app)) = &self.syslog
            && let Err(e) = syslog.send(app, &event, line.trim_ascii())
        {
            eprintln!("apeiron: audit event {seq} not sent to syslog: {e}");
        }
        Ok(())
    }

    /// The parts of the log and `audit.log`, oldest first, opened as they
    /// are now. The lock is held only here: an opened file stays the same
    /// one when it is renamed to a part, and nothing past the lengths noted
    /// is read, so events may be written while the log is read.
    pub(crate) fn open(&self) -> Result<Vec<Opened>, Error> {
        let _lock = match self.file.parent() {
            Some(dir) if !dir.as_os_str().is_empty() && !dir.exists() => return Ok(Vec::new()),
            _ => self.lock(false)?,
        };
        let mut paths = self.parts()?;
        paths.push(self.file.clone());
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let opened = File::open(&path).and_then(|file| Ok((file.metadata()?, file)));
            match opened {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(io_error(&path, e)),
                Ok((metadata, file)) => files.push(Opened {
                    rotated: path != self.file,
                    len: metadata.len(),
                    modified: metadata.modified().ok(),
                    path,
                    file,
                }),
            }
        }
        Ok(files)
    }

    /// The newest `limit` events, of `user` only if given, oldest first.
    pub fn read(&self, limit: usize, user: Option<&str>) -> Result<Vec<Event>, Error> {
        newest(self.open()?, limit, user)
    }

    /// Checks the chain of the whole log, across its parts (AUDIT.md §3).
    pub fn verify(&self) -> Result<Verified, Error> {
        check(self.open()?)
    }
}

/// A file of the log as it was when opened.
pub(crate) struct Opened {
    /// Its name then; `audit.log` may be a part by now.
    pub(crate) path: PathBuf,
    pub(crate) file: File,
    /// What was written then; more may follow.
    pub(crate) len: u64,
    pub(crate) modified: Option<SystemTime>,
    /// Whether it was a part already, which is never written again.
    pub(crate) rotated: bool,
}

/// Gives the lines of `files` to `each`, newest first, until it returns
/// `false`; empty lines are left out.
pub(crate) fn newest_lines(
    files: &mut [Opened],
    mut each: impl FnMut(&[u8]) -> bool,
) -> Result<(), Error> {
    for opened in files.iter_mut().rev() {
        let go_on = lines_back(&mut opened.file, opened.len, &mut each)
            .map_err(|e| io_error(&opened.path, e))?;
        if !go_on {
            break;
        }
    }
    Ok(())
}

/// The first `len` bytes of `file` as lines, last first, read from the end
/// in steps; whether `each` wants more.
fn lines_back(file: &mut File, len: u64, each: &mut impl FnMut(&[u8]) -> bool) -> io::Result<bool> {
    let mut start = len;
    let mut step = 64 * 1024;
    // What was read of a line whose start was not reached yet.
    let mut rest = Vec::new();
    while start > 0 {
        let from = start.saturating_sub(step);
        file.seek(SeekFrom::Start(from))?;
        let mut chunk = vec![0; (start - from) as usize];
        file.read_exact(&mut chunk)?;
        start = from;
        let first = match chunk.iter().position(|b| *b == b'\n') {
            _ if from == 0 => 0,
            Some(i) => i + 1,
            None => {
                // A line longer than a step: read more at once.
                step *= 2;
                chunk.append(&mut rest);
                rest = chunk;
                continue;
            }
        };
        chunk.append(&mut rest);
        for line in chunk[first..].rsplit(|b| *b == b'\n') {
            if !line.is_empty() && !each(line) {
                return Ok(false);
            }
        }
        chunk.truncate(first);
        rest = chunk;
    }
    Ok(true)
}

fn newest(mut files: Vec<Opened>, limit: usize, user: Option<&str>) -> Result<Vec<Event>, Error> {
    let mut events = Vec::new();
    if limit == 0 {
        return Ok(events);
    }
    newest_lines(&mut files, |line| {
        if let Ok(event) = serde_json::from_slice::<Event>(line)
            && user.is_none_or(|u| event.user.as_deref() == Some(u))
        {
            events.push(event);
        }
        events.len() < limit
    })?;
    events.reverse();
    Ok(events)
}

fn check(files: Vec<Opened>) -> Result<Verified, Error> {
    let mut prev = START.to_owned();
    let mut next = None;
    let mut first = 1;
    let mut count = 0;
    let mut line = Vec::new();
    for opened in files {
        let path = opened.path;
        let mut reader = BufReader::new(opened.file.take(opened.len));
        let mut n = 0;
        loop {
            line.clear();
            let read = reader
                .read_until(b'\n', &mut line)
                .map_err(|e| io_error(&path, e))?;
            if read == 0 {
                break;
            }
            let line = line.strip_suffix(b"\n").unwrap_or(&line);
            if line.is_empty() {
                continue;
            }
            n += 1;
            let broken = |why: &str| {
                Error::new(
                    ErrorKind::Corrupt,
                    format!("{}: line {n} {why}", path.display()),
                )
            };
            let event: Event =
                serde_json::from_slice(line).map_err(|_| broken("is not an event"))?;
            match next {
                // The log starts at 1 unless older parts were removed; then
                // the chain is checked from the oldest line left.
                None if event.seq > 1 => {
                    first = event.seq;
                    prev.clone_from(&event.prev);
                }
                None => {}
                Some(seq) if event.seq != seq => {
                    return Err(broken("is out of order or a line before it is missing"));
                }
                Some(_) => {}
            }
            if event.prev != prev {
                return Err(broken("does not follow the line before it"));
            }
            prev = hash(line);
            next = Some(event.seq + 1);
            count += 1;
        }
    }
    Ok(Verified {
        events: count,
        first,
        last: prev,
    })
}

/// Whether `file` is not empty and does not end with a newline.
fn ends_open(file: &mut File) -> io::Result<bool> {
    let len = file.seek(SeekFrom::End(0))?;
    if len == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(len - 1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    Ok(last[0] != b'\n')
}

/// The last line of `file` without its newline, read from the end.
fn last_line(file: &mut File) -> io::Result<Option<Vec<u8>>> {
    let len = file.seek(SeekFrom::End(0))?;
    let mut tail = Vec::new();
    let mut start = len;
    // Read backwards in growing steps until a whole line is in `tail`.
    let mut step = 4096;
    loop {
        let from = start.saturating_sub(step);
        file.seek(SeekFrom::Start(from))?;
        let mut chunk = vec![0; (start - from) as usize];
        file.read_exact(&mut chunk)?;
        chunk.extend_from_slice(&tail);
        tail = chunk;
        start = from;
        let body = tail.strip_suffix(b"\n").unwrap_or(&tail);
        if let Some(i) = body.iter().rposition(|b| *b == b'\n') {
            return Ok(Some(body[i + 1..].to_vec()));
        }
        if start == 0 {
            return Ok((!body.is_empty()).then(|| body.to_vec()));
        }
        step *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::{Actor, Audit, Syslog, check, lines_back, newest};

    #[test]
    fn a_log_opened_before_a_rotation_reads_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let audit = Audit::new(dir.path().join("audit.log")).rotating_at(1000);
        let record = |n: u64| {
            for i in 0..n {
                audit
                    .record(&Actor::default(), "e", serde_json::json!({ "i": i }), "ok")
                    .unwrap();
            }
        };
        record(12);
        let last = audit.verify().unwrap().last;
        // Opened twice, then the log goes on into new parts: nothing waits
        // for the readers, and they see neither more nor less than before.
        let (reading, checking) = (audit.open().unwrap(), audit.open().unwrap());
        assert!(reading.len() > 1);
        record(12);
        assert!(audit.open().unwrap().len() > reading.len());
        let seqs = |events: Vec<super::Event>| events.iter().map(|e| e.seq).collect::<Vec<_>>();
        assert_eq!(
            seqs(newest(reading, 100, None).unwrap()),
            (1..=12).collect::<Vec<_>>()
        );
        let verified = check(checking).unwrap();
        assert_eq!((verified.events, verified.last), (12, last));
        // Across parts, only as many as asked for.
        assert_eq!(
            seqs(audit.read(9, None).unwrap()),
            (16..=24).collect::<Vec<_>>()
        );
        assert!(audit.read(0, None).unwrap().is_empty());
        assert_eq!(audit.verify().unwrap().events, 24);
    }

    #[test]
    fn lines_longer_than_a_step_are_read_from_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lines");
        let lines = ["a".to_owned(), "b".repeat(300_000), "c".repeat(65_535)];
        std::fs::write(&path, format!("{}\n\nd", lines.join("\n"))).unwrap();
        let mut file = std::fs::File::open(&path).unwrap();
        let len = file.metadata().unwrap().len();
        let mut read = Vec::new();
        let mut each = |line: &[u8]| {
            read.push(String::from_utf8(line.to_vec()).unwrap());
            true
        };
        assert!(lines_back(&mut file, len, &mut each).unwrap());
        read.reverse();
        assert_eq!(read[..3], lines);
        assert_eq!(read[3], "d");
    }

    #[test]
    fn events_are_copied_to_syslog() {
        let receiver = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let target: Syslog = format!("udp://{}", receiver.local_addr().unwrap())
            .parse()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("apeiron-syslog-{}", std::process::id()));
        let audit = Audit::new(dir.join("audit.log")).copying_to(target, None);
        let actor = Actor {
            user: Some("ayse".to_owned()),
            from: None,
        };
        audit
            .record(&actor, "sign_in", serde_json::json!({}), "ok")
            .unwrap();
        let mut buf = [0; 2048];
        let n = receiver.recv(&mut buf).unwrap();
        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
        assert!(text.starts_with("<86>1 "), "{text}");
        assert!(text.contains(" apeiron - sign_in - {\"seq\":1,"), "{text}");
        assert!(text.ends_with('}'), "{text}");
        assert_eq!(audit.verify().unwrap().events, 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn targets_are_read() {
        assert!("udp://logs:514".parse::<Syslog>().is_ok());
        assert!("udp://logs".parse::<Syslog>().is_err());
        assert!("logs:514".parse::<Syslog>().is_err());
    }
}
