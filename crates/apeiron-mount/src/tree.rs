//! The folders a mounted repository shows (MOUNT.md §2), worked out from
//! the public API; snapshots never change, so what is read of them is kept.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use apeiron::{EntryInfo, Kind, ListRequest, LogRequest, Name, ObjectId, Repository, Time};

/// What a path of the mount stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Node {
    /// A folder of ref names, such as `backup` for `backup/documents`; the
    /// root is the empty one.
    Folder(String),
    /// A ref: `latest` and one folder per snapshot of its history.
    Ref(String),
    /// A path inside a snapshot; its root is the empty path.
    Snap { id: ObjectId, path: Name },
}

/// One entry of a folder of the mount.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Child {
    pub name: Vec<u8>,
    pub node: Node,
    pub kind: Kind,
    pub size: u64,
    /// Permission bits; folders of the mount itself are 0o555.
    pub mode: u16,
    pub mtime: Time,
    pub target: Option<Vec<u8>>,
}

const EPOCH: Time = Time {
    seconds: 0,
    nanos: 0,
};

/// The name of a snapshot's folder: its time in UTC and the start of its id,
/// such as `2026-11-20T103000Z_3f9ae1c2`.
pub fn snapshot_name(time: Time, id: &ObjectId) -> String {
    let when = jiff::Timestamp::from_second(time.seconds)
        .map(|t| t.strftime("%Y-%m-%dT%H%M%SZ").to_string())
        .unwrap_or_else(|_| "0000-00-00T000000Z".to_owned());
    let hex = id.to_hex();
    format!("{when}_{}", &hex[..8])
}

/// Refs under these names belong to Apeiron itself, not to backups.
fn shown(name: &str) -> bool {
    !(name.starts_with("apeiron/") || name.starts_with("folder/"))
}

/// The entries of a folder, sorted by name. Those of a snapshot are made
/// into a [`Child`] only as they are asked for: a folder can have a hundred
/// thousand, and most requests want one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Children(Source);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Made(Arc<Vec<Child>>),
    Snap {
        id: ObjectId,
        path: Name,
        entries: Arc<Vec<EntryInfo>>,
    },
}

impl Children {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match &self.0 {
            Source::Made(made) => made.len(),
            Source::Snap { entries, .. } => entries.len(),
        }
    }

    /// The names, in order.
    pub fn names(&self) -> impl Iterator<Item = &[u8]> {
        (0..self.len()).filter_map(|i| self.name(i))
    }

    fn name(&self, index: usize) -> Option<&[u8]> {
        match &self.0 {
            Source::Made(made) => made.get(index).map(|c| c.name.as_slice()),
            Source::Snap { entries, .. } => entries.get(index).map(|e| e.name.as_bytes()),
        }
    }

    /// The entry at `index`; `None` past the last one.
    pub fn get(&self, index: usize) -> Option<Child> {
        let (id, path, e) = match &self.0 {
            Source::Made(made) => return made.get(index).cloned(),
            Source::Snap { id, path, entries } => (id, path, entries.get(index)?),
        };
        Some(Child {
            name: e.name.as_bytes().to_vec(),
            node: Node::Snap {
                id: *id,
                path: path.join(e.name.as_bytes()),
            },
            kind: e.kind,
            size: e.size.unwrap_or(0),
            mode: e.mode.unwrap_or(match e.kind {
                Kind::Dir => 0o755,
                _ => 0o644,
            }),
            mtime: e.mtime.unwrap_or(EPOCH),
            target: e.target.as_ref().map(|t| t.as_bytes().to_vec()),
        })
    }

    /// The entries from `index` on.
    pub fn starting_at(&self, index: usize) -> impl Iterator<Item = Child> {
        (index..self.len()).filter_map(|i| self.get(i))
    }

    /// The entry called `name`, if there is one.
    pub fn find(&self, name: &[u8]) -> Option<Child> {
        let found = match &self.0 {
            Source::Made(made) => made.binary_search_by(|c| c.name.as_slice().cmp(name)),
            Source::Snap { entries, .. } => {
                entries.binary_search_by(|e| e.name.as_bytes().cmp(name))
            }
        };
        self.get(found.ok()?)
    }
}

/// How many entries the kept listings have together, about 20 MB.
const KEPT_ENTRIES: usize = 100_000;

/// Listings of snapshot folders already read, by snapshot and path.
#[derive(Default)]
struct Listings {
    kept: HashMap<(ObjectId, Name), Listing>,
    /// The listings by when they were last used, the oldest first.
    order: BTreeMap<u64, (ObjectId, Name)>,
    /// Counts the uses.
    clock: u64,
    /// The entries of all of them.
    entries: usize,
}

struct Listing {
    entries: Arc<Vec<EntryInfo>>,
    used: u64,
}

/// What a listing counts for; an empty one takes room too.
fn weight(entries: &[EntryInfo]) -> usize {
    entries.len() + 1
}

impl Listings {
    fn get(&mut self, key: &(ObjectId, Name)) -> Option<Arc<Vec<EntryInfo>>> {
        let listing = self.kept.get_mut(key)?;
        self.clock += 1;
        if let Some(key) = self.order.remove(&listing.used) {
            self.order.insert(self.clock, key);
        }
        listing.used = self.clock;
        Some(listing.entries.clone())
    }

    /// Keeps a listing and lets go of those not used for longest while there
    /// are more than `most` entries. The new one stays however large it is,
    /// or a large folder would be read again for each part of its listing.
    fn insert(&mut self, key: (ObjectId, Name), entries: Arc<Vec<EntryInfo>>, most: usize) {
        self.clock += 1;
        self.entries += weight(&entries);
        self.order.insert(self.clock, key.clone());
        let used = self.clock;
        // Two requests can have read the same folder at once.
        if let Some(old) = self.kept.insert(key, Listing { entries, used }) {
            self.order.remove(&old.used);
            self.entries -= weight(&old.entries);
        }
        while self.entries > most && self.order.len() > 1 {
            let Some((_, key)) = self.order.pop_first() else {
                break;
            };
            if let Some(old) = self.kept.remove(&key) {
                self.entries -= weight(&old.entries);
            }
        }
    }
}

/// The folders of a repository, read through the public API.
pub struct Tree {
    repo: Repository,
    listings: Mutex<Listings>,
}

impl Tree {
    pub fn new(repo: Repository) -> Self {
        Tree {
            repo,
            listings: Mutex::default(),
        }
    }

    fn folder(name: Vec<u8>, node: Node, mtime: Time) -> Child {
        Child {
            name,
            node,
            kind: Kind::Dir,
            size: 0,
            mode: 0o555,
            mtime,
            target: None,
        }
    }

    /// The entries of the folder `node`, sorted by name.
    pub fn children(&self, node: &Node) -> apeiron::Result<Children> {
        let mut out: Vec<Child> = match node {
            Node::Folder(prefix) => {
                let refs = self.repo.refs()?;
                let mut names: Vec<(String, bool)> = Vec::new();
                for r in refs.iter().filter(|r| shown(&r.name)) {
                    let rest = match prefix.as_str() {
                        "" => Some(r.name.as_str()),
                        p => r.name.strip_prefix(p).and_then(|r| r.strip_prefix('/')),
                    };
                    let Some(rest) = rest else { continue };
                    let (first, deeper) = match rest.split_once('/') {
                        Some((first, _)) => (first, true),
                        None => (rest, false),
                    };
                    if !names.iter().any(|(n, _)| n == first) {
                        names.push((first.to_owned(), deeper));
                    }
                }
                names
                    .into_iter()
                    .map(|(name, deeper)| {
                        let full = match prefix.as_str() {
                            "" => name.clone(),
                            p => format!("{p}/{name}"),
                        };
                        let node = if deeper {
                            Node::Folder(full)
                        } else {
                            Node::Ref(full)
                        };
                        Self::folder(name.into_bytes(), node, EPOCH)
                    })
                    .collect()
            }
            Node::Ref(name) => {
                let mut out = Vec::new();
                let mut start = Some(name.clone());
                let mut first = true;
                while let Some(spec) = start.take() {
                    let page = match self.repo.log(&LogRequest {
                        start: spec,
                        limit: 1000,
                        grep: None,
                    }) {
                        Ok(page) => page,
                        // A ref deleted meanwhile has nothing in it.
                        Err(e) if e.kind == apeiron::ErrorKind::NotFound => break,
                        Err(e) => return Err(e),
                    };
                    for s in &page.snapshots {
                        let root = Node::Snap {
                            id: s.id,
                            path: Name::default(),
                        };
                        if first {
                            out.push(Self::folder(b"latest".to_vec(), root.clone(), s.time));
                            first = false;
                        }
                        let label = snapshot_name(s.time, &s.id).into_bytes();
                        out.push(Self::folder(label, root, s.time));
                    }
                    start = page.next.map(|id| id.to_hex());
                }
                out
            }
            Node::Snap { id, path } => {
                return Ok(Children(Source::Snap {
                    id: *id,
                    path: path.clone(),
                    entries: self.listing(id, path)?,
                }));
            }
        };
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Children(Source::Made(Arc::new(out))))
    }

    /// The entry `name` of the folder `node`, if there is one.
    pub fn child(&self, node: &Node, name: &[u8]) -> apeiron::Result<Option<Child>> {
        Ok(self.children(node)?.find(name))
    }

    fn listing(&self, id: &ObjectId, path: &Name) -> apeiron::Result<Arc<Vec<EntryInfo>>> {
        let key = (*id, path.clone());
        if let Some(known) = self.lock().get(&key) {
            return Ok(known);
        }
        let mut entries = self.repo.list(&ListRequest {
            snapshot: id.to_hex(),
            path: path.clone(),
        })?;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let entries = Arc::new(entries);
        self.lock().insert(key, entries.clone(), KEPT_ENTRIES);
        Ok(entries)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Listings> {
        self.listings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn repo(&self) -> &Repository {
        &self.repo
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apeiron::BackupRequest;
    use std::fs;

    #[test]
    fn refs_snapshots_and_files_become_folders() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path().join("repo")).unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.txt"), "first").unwrap();
        fs::write(src.join("sub/b.txt"), "second").unwrap();
        for _ in 0..2 {
            let request = BackupRequest::new(&src, "backup/documents");
            repo.backup(request).unwrap().wait().unwrap();
            fs::write(src.join("a.txt"), "changed").unwrap();
        }
        let tree = Tree::new(repo);
        let names = |node: &Node| -> Vec<String> {
            tree.children(node)
                .unwrap()
                .names()
                .map(|n| String::from_utf8(n.to_vec()).unwrap())
                .collect()
        };
        assert_eq!(names(&Node::Folder(String::new())), ["backup"]);
        assert_eq!(names(&Node::Folder("backup".into())), ["documents"]);
        let snapshots = names(&Node::Ref("backup/documents".into()));
        assert_eq!(snapshots.len(), 3, "{snapshots:?}");
        assert_eq!(snapshots[2], "latest");
        let latest = tree
            .child(&Node::Ref("backup/documents".into()), b"latest")
            .unwrap()
            .unwrap();
        assert_eq!(names(&latest.node), ["a.txt", "sub"]);
        let file = tree.child(&latest.node, b"a.txt").unwrap().unwrap();
        assert_eq!((file.kind, file.size), (Kind::File, 7));
        assert!(tree.child(&latest.node, b"missing").unwrap().is_none());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn a_lookup_finds_what_the_listing_shows() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path().join("repo")).unwrap();
        let src = dir.path().join("src");
        fs::create_dir(&src).unwrap();
        // Folders beside files their names start, other cases, names that
        // are not UTF-8 or that other systems cannot hold.
        fs::create_dir(src.join("a")).unwrap();
        for name in [
            &b"a.txt"[..],
            b"a-",
            b"a0",
            b"A",
            b"\xff\xfe",
            b"\xc3\xa9",
            b" ",
            b"a:b?",
            b"a\\b",
            b"line\nbreak",
            b"~",
        ] {
            fs::write(src.join(OsStr::from_bytes(name)), name).unwrap();
        }
        repo.backup(BackupRequest::new(&src, "backup/docs"))
            .unwrap()
            .wait()
            .unwrap();
        let tree = Tree::new(repo);
        let docs = Node::Ref("backup/docs".into());
        let latest = tree.child(&docs, b"latest").unwrap().unwrap().node;
        for (node, count) in [(docs, 2), (latest, 12)] {
            let children = tree.children(&node).unwrap();
            assert_eq!(children.len(), count);
            let names: Vec<&[u8]> = children.names().collect();
            assert!(names.is_sorted());
            for (i, child) in children.starting_at(0).enumerate() {
                assert_eq!(child.name, names[i]);
                assert_eq!(tree.child(&node, names[i]).unwrap(), Some(child));
            }
            assert_eq!(children.starting_at(count - 1).count(), 1);
            assert_eq!(children.starting_at(count + 1).count(), 0);
            for missing in [&b""[..], b"a\0", b"b", b"\xff"] {
                assert_eq!(tree.child(&node, missing).unwrap(), None);
            }
        }
    }

    #[test]
    fn the_listings_used_last_are_kept() {
        let entry = EntryInfo {
            name: Name(b"x".to_vec()),
            kind: Kind::File,
            size: None,
            mode: None,
            mtime: None,
            target: None,
            tags: Vec::new(),
        };
        let of = |n: usize| Arc::new(vec![entry.clone(); n]);
        let key = |name: &str| (ObjectId::from_bytes([0; 32]), Name(name.into()));
        let mut listings = Listings::default();
        listings.insert(key("a"), of(4), 12);
        listings.insert(key("b"), of(4), 12);
        assert!(listings.get(&key("a")).is_some());
        listings.insert(key("c"), of(4), 12);
        assert!(listings.get(&key("b")).is_none(), "used least recently");
        assert!(listings.get(&key("a")).is_some());
        // The same folder twice counts once.
        listings.insert(key("a"), of(4), 12);
        assert!(listings.get(&key("c")).is_some());
        // One larger than all the room is kept, alone.
        listings.insert(key("large"), of(50), 12);
        assert_eq!(listings.get(&key("large")).unwrap().len(), 50);
        assert_eq!((listings.kept.len(), listings.order.len()), (1, 1));
        listings.insert(key("a"), of(4), 12);
        assert_eq!((listings.kept.len(), listings.entries), (1, 5));
    }
}
