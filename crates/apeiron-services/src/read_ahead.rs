//! Reads small files before a backup needs them, several at once: opening
//! many files one after another takes longer than reading them.

use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};

/// Larger files are read when their turn comes, piece by piece.
pub(crate) const SMALL_FILE: u64 = 256 * 1024;
/// How many entries of a folder are looked at before their turn.
pub(crate) const WINDOW: usize = 64;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_READERS: usize = 8;

pub(crate) struct ReadFile {
    pub(crate) data: Vec<u8>,
    /// Whether that is all; otherwise the file is to be read again.
    pub(crate) whole: bool,
    /// As it was after reading.
    pub(crate) after: Option<Metadata>,
    pub(crate) xattrs: Vec<(Vec<u8>, Vec<u8>)>,
}

/// The file, once it was read.
pub(crate) struct Ticket {
    result: mpsc::Receiver<io::Result<ReadFile>>,
    len: u64,
    held: Arc<AtomicU64>,
}

impl Ticket {
    pub(crate) fn wait(self) -> io::Result<ReadFile> {
        self.result
            .recv()
            .unwrap_or_else(|_| Err(io::Error::other("the reader stopped")))
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.held.fetch_sub(self.len, Ordering::Relaxed);
    }
}

type Request = (PathBuf, mpsc::SyncSender<io::Result<ReadFile>>);

/// The readers, started with the first file. They end with this.
#[derive(Default)]
pub(crate) struct ReadAhead {
    requests: Option<mpsc::Sender<Request>>,
    /// Bytes asked for and not used yet.
    held: Arc<AtomicU64>,
}

impl ReadAhead {
    /// Starts reading the file at `path`; `None` if it is better read in its
    /// turn, because it is large or enough is being read already.
    pub(crate) fn request(&mut self, path: &Path, len: u64) -> Option<Ticket> {
        if len > SMALL_FILE || self.held.load(Ordering::Relaxed) + len > MAX_BYTES {
            return None;
        }
        let requests = self.requests.get_or_insert_with(start);
        let (send, result) = mpsc::sync_channel(1);
        requests.send((path.to_path_buf(), send)).ok()?;
        self.held.fetch_add(len, Ordering::Relaxed);
        Some(Ticket {
            result,
            len,
            held: self.held.clone(),
        })
    }
}

fn start() -> mpsc::Sender<Request> {
    let (send, receive) = mpsc::channel::<Request>();
    let receive = Arc::new(Mutex::new(receive));
    let readers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_READERS);
    for _ in 0..readers {
        let receive = receive.clone();
        // Without a thread, requests fail and files are read in their turn.
        let _ = std::thread::Builder::new()
            .name("read-ahead".to_owned())
            .spawn(move || {
                loop {
                    let next = receive
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .recv();
                    let Ok((path, send)) = next else { return };
                    // Nobody waits for it after an error or a cancellation.
                    let _ = send.send(read(&path));
                }
            });
    }
    send
}

fn read(path: &Path) -> io::Result<ReadFile> {
    let mut file = File::open(path)?;
    let mut data = Vec::new();
    // It may have grown, or its system may not tell its size, as in /proc.
    (&mut file).take(SMALL_FILE + 1).read_to_end(&mut data)?;
    Ok(ReadFile {
        whole: data.len() as u64 <= SMALL_FILE,
        data,
        after: file.metadata().ok(),
        xattrs: crate::tags::read_xattrs(path),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file may be larger than its size said, as it grew or the system
    /// does not tell: then the backup reads it again in its turn.
    #[test]
    fn a_file_larger_than_told_is_not_taken_as_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        for (len, whole) in [(0, true), (SMALL_FILE, true), (SMALL_FILE + 1, false)] {
            std::fs::write(&path, vec![7; len as usize]).unwrap();
            let read = ReadAhead::default().request(&path, 0).unwrap().wait();
            assert_eq!(read.unwrap().whole, whole);
        }
        assert!(
            ReadAhead::default()
                .request(&path, SMALL_FILE + 1)
                .is_none()
        );
    }
}
