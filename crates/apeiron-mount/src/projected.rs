//! The Windows side of the mount (MOUNT.md §3.3), apart from the system
//! calls: paths, names and what Windows has put on the disk so far. It is
//! compiled in tests elsewhere too.
//!
//! Projected File System asks for a file once and then keeps it in the
//! folder. A snapshot never changes, but `latest` moves on, so what was read
//! below it is taken off the disk when it does.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::Mutex;

use apeiron::{Kind, Name, RefInfo, Repository};
use apeiron_sys::projfs::{Item, Provider};

use crate::cache::{Cached, lock};
use crate::tree::{Child, Node};

/// Seconds from 1601, where the time of Windows starts, to 1970.
const EPOCH: i64 = 11_644_473_600;
const NO_REFS: &[RefInfo] = &[];

/// Something that is on the disk.
struct Written {
    path: String,
    node: Node,
    dir: bool,
}

pub(crate) struct Projected {
    cached: Cached,
    /// By the path as [`key`] has it.
    written: Mutex<HashMap<String, Written>>,
    /// The refs what is on the disk was last compared with.
    seen: Mutex<Vec<RefInfo>>,
}

/// Windows takes names that differ only in case for the same.
fn key(path: &str) -> String {
    path.to_uppercase()
}

/// Whether [`key`] is the same for both, without making it: a lookup asks
/// this about every name of a folder.
fn same(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_uppercase)
        .eq(b.chars().flat_map(char::to_uppercase))
}

fn parts(path: &str) -> impl DoubleEndedIterator<Item = &str> {
    path.split('\\').filter(|p| !p.is_empty())
}

/// The name as Windows has it; `None` if it cannot hold it.
fn windows_name(name: &[u8]) -> Option<&str> {
    let name = std::str::from_utf8(name).ok()?;
    let bad = |c: char| c < ' ' || "\\/:*?\"<>|".contains(c);
    (!name.is_empty() && !name.contains(bad) && !name.ends_with([' ', '.'])).then_some(name)
}

fn error(e: apeiron::Error) -> io::Error {
    let kind = match e.kind {
        apeiron::ErrorKind::NotFound => io::ErrorKind::NotFound,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, e.to_string())
}

fn root() -> Child {
    Child {
        name: Vec::new(),
        node: Node::Folder(String::new()),
        kind: Kind::Dir,
        size: 0,
        mode: 0o555,
        mtime: apeiron::Time {
            seconds: 0,
            nanos: 0,
        },
        target: None,
    }
}

impl Projected {
    pub(crate) fn new(repo: Repository) -> Self {
        Projected {
            cached: Cached::new(repo),
            written: Mutex::default(),
            seen: Mutex::new(NO_REFS.to_vec()),
        }
    }

    /// The entries of a folder that Windows can show: of names that differ
    /// only in case, the first.
    fn shown(&self, node: &Node) -> apeiron::Result<Vec<Child>> {
        let (children, _) = self.cached.children(node)?;
        let mut names = HashSet::new();
        Ok(children
            .names()
            .enumerate()
            .filter(|(_, name)| windows_name(name).is_some_and(|n| names.insert(key(n))))
            .filter_map(|(i, _)| children.get(i))
            .collect())
    }

    /// What is at `path`, a path below the mount with `\` between names.
    fn find(&self, path: &str) -> apeiron::Result<Option<Child>> {
        let mut at = root();
        for part in parts(path) {
            if at.kind != Kind::Dir {
                return Ok(None);
            }
            // The first of the names that are the same to Windows, as in
            // `shown`.
            let (children, _) = self.cached.children(&at.node)?;
            let found = children
                .names()
                .position(|name| windows_name(name).is_some_and(|n| same(n, part)));
            match found.and_then(|i| children.get(i)) {
                Some(child) => at = child,
                None => return Ok(None),
            }
        }
        Ok(Some(at))
    }

    /// Whether the link at `path` leads to a folder; Windows has links to
    /// files and links to folders.
    fn leads_to_folder(&self, path: &str, target: &str) -> bool {
        if target.starts_with('\\') {
            return false;
        }
        let mut at: Vec<&str> = parts(path).collect();
        at.pop();
        for part in parts(target) {
            match part {
                "." => {}
                ".." => {
                    if at.pop().is_none() {
                        return false;
                    }
                }
                name => at.push(name),
            }
        }
        matches!(self.find(&at.join("\\")), Ok(Some(c)) if c.kind == Kind::Dir)
    }

    fn item_of(&self, path: &str, child: &Child) -> Item {
        let target = match (&child.kind, &child.target) {
            (Kind::Symlink, Some(t)) => Some(String::from_utf8_lossy(t).replace('/', "\\")),
            _ => None,
        };
        let seconds = child.mtime.seconds.max(-EPOCH).saturating_add(EPOCH);
        Item {
            name: String::from_utf8_lossy(&child.name).into_owned(),
            is_dir: match &target {
                Some(target) => self.leads_to_folder(path, target),
                None => child.kind == Kind::Dir,
            },
            size: match child.kind {
                Kind::File => child.size,
                _ => 0,
            },
            modified: seconds
                .saturating_mul(10_000_000)
                .saturating_add(i64::from(child.mtime.nanos / 100)),
            target,
        }
    }

    /// Takes off the disk what a moved or deleted ref no longer shows, by
    /// calling `delete` with each path. What is in use stays until the next
    /// call.
    pub(crate) fn refresh(&self, delete: impl Fn(&str) -> io::Result<()>) -> io::Result<()> {
        let refs = self.cached.repo().refs().map_err(error)?;
        if *lock(&self.seen) == refs {
            return Ok(());
        }
        self.cached.forget_folders();
        let mut current: HashMap<String, Option<Node>> = HashMap::new();
        let mut settled = true;
        for path in self.on_disk() {
            let Some((node, dir)) = lock(&self.written)
                .get(&key(&path))
                .map(|w| (w.node.clone(), w.dir))
            else {
                continue;
            };
            // The folder of the snapshot, or of the ref, it was found in.
            let (depth, expected) = match &node {
                Node::Snap { id, path } => {
                    let inside = path.as_bytes().split(|b| *b == b'/');
                    let root = Node::Snap {
                        id: *id,
                        path: Name::default(),
                    };
                    (inside.filter(|p| !p.is_empty()).count(), root)
                }
                node => (0, node.clone()),
            };
            let mut above: Vec<&str> = parts(&path).collect();
            above.truncate(above.len().saturating_sub(depth));
            let above = above.join("\\");
            let there = match current.get(&above) {
                Some(there) => there.clone(),
                None => {
                    let there = self.find(&above).map_err(error)?.map(|c| c.node);
                    current.insert(above, there.clone());
                    there
                }
            };
            if there == Some(expected) {
                continue;
            }
            // A folder has nothing of its own; its entries are asked for
            // each time.
            if dir
                && let Some(now) = self.find(&path).map_err(error)?
                && now.kind == Kind::Dir
            {
                if let Some(w) = lock(&self.written).get_mut(&key(&path)) {
                    w.node = now.node;
                }
                continue;
            }
            match delete(&path) {
                Ok(()) => {
                    lock(&self.written).remove(&key(&path));
                }
                Err(_) => settled = false,
            }
        }
        if settled {
            *lock(&self.seen) = refs;
        }
        Ok(())
    }

    /// Shows again as it is in the snapshot what `changed` says was changed
    /// or deleted on the disk.
    pub(crate) fn restore(
        &self,
        changed: impl Fn(&str) -> bool,
        delete: impl Fn(&str) -> io::Result<()>,
    ) {
        for path in self.on_disk() {
            if changed(&path) && delete(&path).is_ok() {
                lock(&self.written).remove(&key(&path));
            }
        }
    }

    /// The paths on the disk, those inside a folder before it.
    fn on_disk(&self) -> Vec<String> {
        let mut paths: Vec<String> = lock(&self.written)
            .values()
            .map(|w| w.path.clone())
            .collect();
        paths.sort_by_key(|p| std::cmp::Reverse(parts(p).count()));
        paths
    }
}

impl Provider for Projected {
    fn list(&self, path: &str) -> io::Result<Vec<Item>> {
        let dir = self
            .find(path)
            .map_err(error)?
            .filter(|c| c.kind == Kind::Dir)
            .ok_or(io::ErrorKind::NotFound)?;
        Ok(self
            .shown(&dir.node)
            .map_err(error)?
            .iter()
            .map(|c| {
                let name = String::from_utf8_lossy(&c.name);
                self.item_of(&format!("{path}\\{name}"), c)
            })
            .collect())
    }

    fn item(&self, path: &str) -> io::Result<Item> {
        let child = self
            .find(path)
            .map_err(error)?
            .ok_or(io::ErrorKind::NotFound)?;
        let item = self.item_of(path, &child);
        lock(&self.written).insert(
            key(path),
            Written {
                path: path.to_owned(),
                node: child.node,
                dir: child.kind == Kind::Dir,
            },
        );
        Ok(item)
    }

    fn read(&self, path: &str, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        // The file the disk has, even if `latest` has moved on since.
        let node = lock(&self.written).get(&key(path)).map(|w| w.node.clone());
        let node = match node {
            Some(node) => node,
            None => {
                self.find(path)
                    .map_err(error)?
                    .ok_or(io::ErrorKind::NotFound)?
                    .node
            }
        };
        if self.cached.read(&node, offset, buf).map_err(error)? < buf.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apeiron::BackupRequest;
    use std::cell::RefCell;
    use std::fs;

    fn read(p: &Projected, path: &str) -> String {
        let size = p.item(path).unwrap().size;
        let mut buf = vec![0; size as usize];
        p.read(path, 0, &mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn latest_moves_on_and_the_rest_stays() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.txt"), "one").unwrap();
        fs::write(src.join("sub/b.txt"), "same").unwrap();
        let repo = Repository::init(dir.path().join("repo")).unwrap();
        let other = Repository::open(dir.path().join("repo")).unwrap();
        let backup = |to: &str| {
            let request = BackupRequest::new(&src, to);
            other.backup(request).unwrap().wait().unwrap();
        };
        backup("backup/docs");
        backup("backup/other");
        let p = Projected::new(repo);
        let docs = "backup\\docs";
        let dated = p.list(docs).unwrap()[0].name.clone();

        // As Windows asks: each folder of the path, then the file.
        for path in [
            "backup",
            docs,
            "backup\\docs\\latest",
            "backup\\docs\\latest\\sub",
        ] {
            assert!(p.item(path).unwrap().is_dir, "{path}");
        }
        let old = format!("{docs}\\{dated}\\a.txt");
        assert_eq!(read(&p, "BACKUP\\docs\\Latest\\A.TXT"), "one");
        assert_eq!(read(&p, "backup\\docs\\latest\\sub\\b.txt"), "same");
        assert_eq!(read(&p, "backup\\other\\latest\\a.txt"), "one");
        assert_eq!(read(&p, &old), "one");
        assert_eq!(p.item(docs).unwrap().name, "docs");
        assert!(p.item("backup\\docs\\missing").is_err());
        assert!(p.list(&old).is_err());

        let deleted = RefCell::new(Vec::new());
        let delete = |path: &str| {
            deleted.borrow_mut().push(path.to_owned());
            Ok(())
        };
        p.refresh(delete).unwrap();
        assert!(deleted.borrow().is_empty(), "{deleted:?}");

        fs::write(src.join("a.txt"), "second").unwrap();
        backup("backup/docs");
        // Until it is taken away, the file on the disk stays whole.
        let mut buf = [0; 3];
        p.read("backup\\docs\\latest\\a.txt", 0, &mut buf).unwrap();
        assert_eq!(&buf, b"one");
        // One that is in use is tried again.
        let busy = |_: &str| Err(io::ErrorKind::ResourceBusy.into());
        p.refresh(busy).unwrap();
        p.refresh(delete).unwrap();
        let mut gone = deleted.borrow().clone();
        gone.sort();
        assert_eq!(
            gone,
            [
                "BACKUP\\docs\\Latest\\A.TXT",
                "backup\\docs\\latest\\sub\\b.txt"
            ]
        );
        assert_eq!(read(&p, "backup\\docs\\latest\\a.txt"), "second");
        assert_eq!(read(&p, &old), "one");
        p.refresh(|path| panic!("{path} is current")).unwrap();
        // A file someone deleted is virtual again, and nothing else is.
        let deleted = RefCell::new(Vec::new());
        p.restore(
            |path| path == old,
            |path| {
                deleted.borrow_mut().push(path.to_owned());
                Ok(())
            },
        );
        assert_eq!(*deleted.borrow(), std::slice::from_ref(&old));
        let left = p.on_disk();
        assert!(!left.contains(&old));
        assert_eq!(left.last().map(String::as_str), Some("backup"));
    }

    #[test]
    fn names_and_times_as_windows_has_them() {
        for good in ["a.txt", ".hidden", "ğüş", "a b"] {
            assert_eq!(windows_name(good.as_bytes()), Some(good));
        }
        for bad in ["a:b", "a.", "a ", "a?", "", "a\nb"] {
            assert_eq!(windows_name(bad.as_bytes()), None, "{bad:?}");
        }
        assert_eq!(windows_name(b"\xff"), None);
        for (a, b) in [
            ("straße", "STRASSE"),
            ("ΟΔΟΣ", "οδος"),
            ("ı", "i"),
            ("a", "b"),
        ] {
            assert_eq!(same(a, b), key(a) == key(b), "{a} {b}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_know_whether_they_lead_to_a_folder() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(src.join("sub/deep")).unwrap();
        fs::write(src.join("A"), "A").unwrap();
        fs::write(src.join("a"), "a").unwrap();
        symlink("../sub/deep", src.join("sub/up")).unwrap();
        symlink("../a", src.join("sub/file")).unwrap();
        symlink("/etc", src.join("sub/out")).unwrap();
        let repo = Repository::init(dir.path().join("repo")).unwrap();
        repo.backup(BackupRequest::new(&src, "backup/docs"))
            .unwrap()
            .wait()
            .unwrap();
        let p = Projected::new(repo);
        let sub = "backup\\docs\\latest\\sub";
        let links: Vec<_> = p
            .list(sub)
            .unwrap()
            .into_iter()
            .map(|i| (i.name, i.is_dir, i.target))
            .collect();
        let link = |name: &str, dir: bool, to: &str| (name.to_owned(), dir, Some(to.to_owned()));
        assert_eq!(
            links,
            [
                ("deep".to_owned(), true, None),
                link("file", false, "..\\a"),
                link("out", false, "\\etc"),
                link("up", true, "..\\sub\\deep"),
            ]
        );
        // Of `A` and `a`, one, and a lookup of either finds that one.
        let latest = p.list("backup\\docs\\latest").unwrap();
        assert_eq!(latest.len(), 2);
        assert_eq!(latest[0].name, "A");
        assert_eq!(p.item("backup\\docs\\latest\\a").unwrap().name, "A");
    }
}
