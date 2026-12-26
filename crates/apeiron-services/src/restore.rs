//! Writing a snapshot back into a folder.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use apeiron_core::{EntryKind, ObjectId, Repository, Tree, TreeEntry};
use serde::{Deserialize, Serialize};

use crate::control::{Control, Phase, Warning, WarningKind};
use crate::error::{Error, IoContext, Result};
use crate::list::{Node, lookup};
use crate::name::Name;
use crate::os::{self, Attrs};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RestoreOutcome {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub bytes: u64,
    pub warnings: Vec<Warning>,
}

/// Writes `path` of `snapshot` (everything for an empty path) into `target`,
/// which must not exist or be an empty folder. A file is written as
/// `target/<name>`. Nothing outside `target` is touched.
///
/// With `overwrite`, `target` may hold files already: a file of the snapshot
/// replaces the one at its path, written beside it and renamed over it, and
/// files the snapshot does not have stay. A path whose kind differs, such as
/// a folder where the snapshot has a file, is left alone with a warning.
///
/// If the operation fails or is cancelled, the files written so far stay;
/// a partly written file is removed.
pub fn restore(
    repo: &Repository,
    snapshot: &ObjectId,
    path: &[u8],
    target: &Path,
    overwrite: bool,
    ctl: &Control,
) -> Result<RestoreOutcome> {
    let root = repo.read_snapshot(snapshot)?.tree;
    let node = lookup(repo, &root, path)?;
    prepare_target(target, overwrite)?;

    ctl.set_phase(Phase::Scanning);
    let mut totals = (0, 0);
    match &node {
        Node::Tree(tree) => count_tree(repo, tree, ctl, &mut totals)?,
        Node::Entry(entry) => count_entry(repo, entry, ctl, &mut totals)?,
    }
    ctl.update(|p| {
        p.phase = Phase::Restoring;
        p.items_total = Some(totals.0);
        p.bytes_total = Some(totals.1);
    });

    // One call makes many new files durable. A file that replaces another
    // must be durable before it takes its place, so it is synced by itself.
    let sync_each =
        overwrite || totals.0 < SYNC_EACH_BELOW || !apeiron_sys::can_sync_file_system(target);
    let files = Files {
        repo,
        ctl,
        overwrite,
        sync_each,
        state: Mutex::new(FileState::default()),
        failed: AtomicBool::new(false),
    };
    let walked = std::thread::scope(|scope| {
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MAX_WRITERS);
        let (send, receive) = mpsc::sync_channel(workers * 4);
        let receive = Arc::new(Mutex::new(receive));
        for _ in 0..workers.min(usize::try_from(totals.0).unwrap_or(usize::MAX)) {
            let (receive, files) = (receive.clone(), &files);
            scope.spawn(move || files.work(&receive));
        }
        // Only the workers hold it, so that sending fails if all are gone.
        drop(receive);
        let mut run = Run {
            repo,
            ctl,
            overwrite,
            files: &files,
            send,
            place: 0,
            folders: Vec::new(),
            warnings: Vec::new(),
            out: RestoreOutcome::default(),
        };
        match node {
            Node::Tree(tree) => run.write_tree(&tree, target, &Name::default()),
            Node::Entry(entry) => run.write_entry(entry, target, &Name::default()),
        }
        .map(|()| run)
        // Dropping `send` with the run ends the workers.
        .map(Run::into_parts)
    });
    let state = files
        .state
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    // The error of the first file in order, which is why the walk ended.
    if let Some((_, e)) = state.error {
        return Err(e);
    }
    let (folders, mut warnings, mut out) = walked?;
    warnings.extend(state.warnings);
    // Times and permissions of folders come after all that is in them, so
    // that a read-only folder can still be filled.
    for (place, path, rel, entry) in folders {
        finish_attrs(&path, &entry, true, |message| {
            warnings.push((place, warning(&rel, message)));
        });
    }
    if !sync_each {
        apeiron_sys::sync_file_system(target).at(target)?;
    }
    warnings.sort_by_key(|(place, _)| *place);
    out.files = state.files;
    out.bytes = state.bytes;
    out.warnings = warnings.into_iter().map(|(_, w)| w).collect();
    ctl.set_phase(Phase::Done);
    Ok(out)
}

fn prepare_target(target: &Path, overwrite: bool) -> Result<()> {
    match fs::read_dir(target) {
        Ok(mut listing) => {
            if !overwrite && listing.next().is_some() {
                return Err(Error::AlreadyExists(target.to_path_buf()));
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir_all(target).at(target),
        Err(_) if target.exists() => Err(Error::AlreadyExists(target.to_path_buf())),
        Err(e) => Err(e).at(target),
    }
}

pub(crate) fn count_tree(
    repo: &Repository,
    tree: &Tree,
    ctl: &Control,
    totals: &mut (u64, u64),
) -> Result<()> {
    for entry in &tree.entries {
        count_entry(repo, entry, ctl, totals)?;
    }
    Ok(())
}

pub(crate) fn count_entry(
    repo: &Repository,
    entry: &TreeEntry,
    ctl: &Control,
    totals: &mut (u64, u64),
) -> Result<()> {
    ctl.check()?;
    match &entry.kind {
        EntryKind::File { size, .. } => {
            totals.0 += 1;
            totals.1 += size;
        }
        EntryKind::Directory { tree } => count_tree(repo, &repo.read_tree(tree)?, ctl, totals)?,
        EntryKind::Symlink { .. } => {}
    }
    Ok(())
}

fn attrs_of(entry: &TreeEntry) -> Attrs {
    Attrs {
        mode: entry.mode,
        mtime: entry.mtime,
        uid: entry.uid,
        gid: entry.gid,
    }
}

/// More writers than this only wait for the disk.
const MAX_WRITERS: usize = 8;
/// With fewer files than this, each is synced by itself.
const SYNC_EACH_BELOW: u64 = 64;

/// Where in the walk something was, to keep warnings in its order.
type Place = u64;

fn warning(path: &Name, message: impl ToString) -> Warning {
    Warning {
        path: path.clone(),
        kind: WarningKind::NotRestored,
        message: message.to_string(),
    }
}

/// A file to be written.
struct Job {
    place: Place,
    path: PathBuf,
    rel: Name,
    entry: TreeEntry,
}

#[derive(Default)]
struct FileState {
    files: u64,
    bytes: u64,
    warnings: Vec<(Place, Warning)>,
    error: Option<(Place, Error)>,
}

/// Writes files, several at once.
struct Files<'a> {
    repo: &'a Repository,
    ctl: &'a Control,
    overwrite: bool,
    sync_each: bool,
    state: Mutex<FileState>,
    failed: AtomicBool,
}

impl Files<'_> {
    fn lock(&self) -> MutexGuard<'_, FileState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn work(&self, jobs: &Mutex<mpsc::Receiver<Job>>) {
        loop {
            let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
            let Ok(job) = job else { return };
            self.run(&job);
        }
    }

    fn run(&self, job: &Job) {
        if self.failed.load(Ordering::Relaxed) {
            return;
        }
        let EntryKind::File { size, blob } = &job.entry.kind else {
            return;
        };
        let written = self
            .ctl
            .check()
            .and_then(|()| self.write_file(job, blob.as_ref()));
        let mut warnings = Vec::new();
        if written.is_ok() {
            self.ctl.update(|p| p.items_done += 1);
            if let Err(e) = crate::tags::write_xattrs(&job.path, &job.entry) {
                warnings.push(format!("the tags could not be set: {e}"));
            }
            finish_attrs(&job.path, &job.entry, false, |w| warnings.push(w));
        }
        let mut state = self.lock();
        match written {
            Ok(()) => {
                state.files += 1;
                state.bytes += size;
                for w in warnings {
                    state.warnings.push((job.place, warning(&job.rel, w)));
                }
            }
            Err(e) => {
                if state.error.as_ref().is_none_or(|(p, _)| job.place < *p) {
                    state.error = Some((job.place, e));
                }
                self.failed.store(true, Ordering::Relaxed);
            }
        }
    }

    fn write_file(&self, job: &Job, blob: Option<&ObjectId>) -> Result<()> {
        let path = &job.path;
        self.ctl.update(|p| p.current = Some(job.rel.clone()));
        if !self.overwrite {
            let mut file = File::create_new(path).at(path)?;
            let written = self.copy_blob(&mut file, path, blob);
            drop(file);
            if written.is_err() {
                let _ = fs::remove_file(path);
            }
            return written;
        }
        // Written beside the old file and renamed over it, so a failure
        // leaves the old file whole. The name is made up, as the snapshot may
        // hold one derived from this file's.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let temp = path.with_file_name(format!(
            ".{:x}-{nanos:x}-{:x}.apeiron-restore",
            std::process::id(),
            job.place
        ));
        let mut file = File::create_new(&temp).at(&temp)?;
        let written = self
            .copy_blob(&mut file, &temp, blob)
            .and_then(|()| fs::rename(&temp, path).at(path));
        drop(file);
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
        written
    }

    fn copy_blob(&self, file: &mut File, path: &Path, blob: Option<&ObjectId>) -> Result<()> {
        let Some(blob) = blob else {
            return Ok(());
        };
        self.repo
            .read_chunks(&self.repo.read_blob(blob)?.chunks, |data| {
                self.ctl.check()?;
                file.write_all(&data).at(path)?;
                self.ctl.update(|p| p.bytes_done += data.len() as u64);
                Ok::<_, Error>(())
            })?;
        if self.sync_each {
            file.sync_all().at(path)?;
        }
        Ok(())
    }
}

/// Walks the snapshot, makes folders and links and hands out the files.
struct Run<'a> {
    repo: &'a Repository,
    ctl: &'a Control,
    overwrite: bool,
    files: &'a Files<'a>,
    send: mpsc::SyncSender<Job>,
    place: Place,
    /// Folders whose times and permissions are still to be set, each after
    /// the folders in it.
    folders: Vec<(Place, PathBuf, Name, TreeEntry)>,
    warnings: Vec<(Place, Warning)>,
    out: RestoreOutcome,
}

type Folders = Vec<(Place, PathBuf, Name, TreeEntry)>;

impl Run<'_> {
    fn into_parts(self) -> (Folders, Vec<(Place, Warning)>, RestoreOutcome) {
        (self.folders, self.warnings, self.out)
    }

    fn warn(&mut self, path: &Name, message: impl ToString) {
        self.warnings.push((self.place, warning(path, message)));
    }

    fn write_tree(&mut self, tree: &Tree, dir: &Path, rel: &Name) -> Result<()> {
        for entry in &tree.entries {
            self.write_entry(entry.clone(), dir, rel)?;
        }
        Ok(())
    }

    fn write_entry(&mut self, entry: TreeEntry, dir: &Path, rel: &Name) -> Result<()> {
        self.ctl.check()?;
        self.place += 1;
        let child = rel.join(&entry.name);
        let Some(name) = os::os_name(&entry.name) else {
            self.warn(&child, "the name cannot be used on this system");
            return Ok(());
        };
        let path = dir.join(name);
        // Only with `overwrite` can something be there already.
        let existing = if self.overwrite {
            fs::symlink_metadata(&path).ok()
        } else {
            None
        };
        if let Some(meta) = &existing {
            let wants_dir = matches!(entry.kind, EntryKind::Directory { .. });
            if meta.is_dir() != wants_dir {
                let there = if meta.is_dir() { "a folder" } else { "a file" };
                self.warn(&child, format!("{there} is in the way"));
                return Ok(());
            }
        }
        match &entry.kind {
            EntryKind::File { size, .. } => {
                let job = Job {
                    place: self.place,
                    path,
                    rel: child,
                    entry: entry.clone(),
                };
                if self.files.failed.load(Ordering::Relaxed) {
                    // Its error is kept in `files`.
                    return Err(Error::Cancelled);
                }
                if *size > LARGE_FILE {
                    // One at a time: its chunks are read in parallel.
                    self.files.run(&job);
                } else if self.send.send(job).is_err() {
                    return Err(Error::Cancelled);
                }
            }
            EntryKind::Directory { tree } => {
                if existing.is_none() {
                    fs::create_dir(&path).at(&path)?;
                }
                let place = self.place;
                self.write_tree(&self.repo.read_tree(tree)?, &path, &child)?;
                self.out.dirs += 1;
                self.folders.push((place, path, child, entry));
            }
            EntryKind::Symlink { target } => match existing
                .map_or(Ok(()), |_| fs::remove_file(&path))
                .and_then(|()| os::make_symlink(target, &path))
            {
                Ok(()) => self.out.symlinks += 1,
                Err(e) => self.warn(
                    &child,
                    format!("the symbolic link could not be created: {e}"),
                ),
            },
        }
        Ok(())
    }
}

/// Larger files are written one at a time, as their chunks fill memory.
const LARGE_FILE: u64 = 4 * 1024 * 1024;

/// Sets the time and permissions; `warn` gets what could not be set.
fn finish_attrs(path: &Path, entry: &TreeEntry, is_dir: bool, mut warn: impl FnMut(String)) {
    let attrs = attrs_of(entry);
    if let Some(time) = attrs.mtime.and_then(os::from_time) {
        let set = if is_dir {
            os::set_dir_mtime(path, time)
        } else {
            File::options()
                .write(true)
                .open(path)
                .and_then(|f| f.set_modified(time))
        };
        if let Err(e) = set {
            warn(format!("the modification time could not be set: {e}"));
        }
    }
    if let Err(e) = os::apply_attrs(path, &attrs) {
        warn(format!("the permissions could not be set: {e}"));
    }
}
