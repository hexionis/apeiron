//! What is kept of a repository between two requests: the folders of refs
//! for a second and, on macOS and Windows, the files last read.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use apeiron::{Error, ErrorKind, FileReader, ListRequest, Repository, Time};

use crate::tree::{Children, Node, Tree};

/// How long the folder of a ref is believed.
const REF_TTL: Duration = Duration::from_secs(1);
/// Files kept open for the next read.
const OPEN_FILES: usize = 32;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Folder {
    read: Instant,
    children: Children,
    changed: Time,
}

type Reader = Arc<Mutex<FileReader>>;

pub(crate) struct Cached {
    tree: Tree,
    folders: Mutex<HashMap<Node, Folder>>,
    /// The file read last is the last one.
    readers: Mutex<Vec<(Node, Reader)>>,
}

impl Cached {
    pub(crate) fn new(repo: Repository) -> Self {
        Cached {
            tree: Tree::new(repo),
            folders: Mutex::default(),
            readers: Mutex::default(),
        }
    }

    pub(crate) fn repo(&self) -> &Repository {
        self.tree.repo()
    }

    /// The entries of a folder and, for a folder of refs, when they were
    /// first seen to be these.
    pub(crate) fn children(&self, node: &Node) -> apeiron::Result<(Children, Option<Time>)> {
        if let Node::Snap { .. } = node {
            return Ok((self.tree.children(node)?, None));
        }
        if let Some(f) = lock(&self.folders).get(node)
            && f.read.elapsed() < REF_TTL
        {
            return Ok((f.children.clone(), Some(f.changed)));
        }
        let children = self.tree.children(node)?;
        let mut folders = lock(&self.folders);
        let changed = match folders.get(node) {
            Some(f) if f.children == children => f.changed,
            _ => now(),
        };
        folders.insert(
            node.clone(),
            Folder {
                read: Instant::now(),
                children: children.clone(),
                changed,
            },
        );
        Ok((children, Some(changed)))
    }

    /// How much longer the folder of a ref is believed.
    #[cfg(target_os = "linux")]
    pub(crate) fn fresh_for(&self, node: &Node) -> Duration {
        lock(&self.folders)
            .get(node)
            .map_or(Duration::ZERO, |f| REF_TTL.saturating_sub(f.read.elapsed()))
    }

    /// Reads the folders of refs again at their next use.
    #[cfg(any(windows, test))]
    pub(crate) fn forget_folders(&self) {
        lock(&self.folders).clear();
    }

    fn reader(&self, node: &Node) -> apeiron::Result<Reader> {
        let mut readers = lock(&self.readers);
        if let Some(i) = readers.iter().position(|(n, _)| n == node) {
            let found = readers.remove(i);
            let reader = found.1.clone();
            readers.push(found);
            return Ok(reader);
        }
        drop(readers);
        let Node::Snap { id, path } = node else {
            return Err(Error::new(ErrorKind::NotFound, "not a file"));
        };
        let reader = Arc::new(Mutex::new(self.repo().open_file(&ListRequest {
            snapshot: id.to_hex(),
            path: path.clone(),
        })?));
        let mut readers = lock(&self.readers);
        if readers.len() >= OPEN_FILES {
            readers.remove(0);
        }
        readers.push((node.clone(), reader.clone()));
        Ok(reader)
    }

    /// Fills `buf` with the file's bytes from `offset`; fewer only at its end.
    pub(crate) fn read(&self, node: &Node, offset: u64, buf: &mut [u8]) -> apeiron::Result<usize> {
        let reader = self.reader(node)?;
        let mut reader = lock(&reader);
        let mut done = 0;
        while done < buf.len() {
            match reader.read_at(offset + done as u64, &mut buf[done..])? {
                0 => break,
                n => done += n,
            }
        }
        Ok(done)
    }
}

fn now() -> Time {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Time {
        seconds: i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
        nanos: d.subsec_nanos(),
    }
}
