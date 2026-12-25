//! Mounting on Windows (MOUNT.md §3.3), through Projected File System.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use apeiron::Repository;
use apeiron_sys::projfs::Projection;

use crate::projected::Projected;

/// How soon a moved ref shows.
const REFRESH: Duration = Duration::from_secs(1);

/// A mounted repository; dropping it unmounts it.
pub struct Mounted {
    at: PathBuf,
    running: Option<(Sender<()>, JoinHandle<()>)>,
}

impl Mounted {
    /// Whether it is still mounted.
    pub fn is_mounted(&self) -> bool {
        self.running.as_ref().is_some_and(|(_, t)| !t.is_finished())
    }

    /// Unmounts it and waits until that is done: the folder is empty again,
    /// unless a program still has a file of it open.
    pub fn unmount(mut self) -> io::Result<()> {
        self.stop()
    }

    fn stop(&mut self) -> io::Result<()> {
        let Some((stop, thread)) = self.running.take() else {
            return Ok(());
        };
        drop(stop);
        let _ = thread.join();
        // What was read is still there, and the folder itself belongs to
        // Projected File System. Nothing in it is anyone's own: files could
        // not be made or moved there, only linked from elsewhere.
        fs::remove_dir_all(&self.at)
            .and_then(|()| fs::create_dir(&self.at))
            .map_err(|e| {
                let at = self.at.display();
                io::Error::new(e.kind(), format!("{at} still has files in it: {e}"))
            })
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Follows the refs until `stop` closes.
fn serve(projection: &Projection, files: &Projected, stop: &Receiver<()>) {
    let mut wait = REFRESH;
    while stop.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
        let start = Instant::now();
        // A repository that is away for a moment is asked again.
        let _ = files.refresh(|path| projection.delete(path));
        files.restore(
            |path| projection.changed(path),
            |path| projection.delete(path),
        );
        // With very many files read, looking at them all stays a small part
        // of the time.
        wait = REFRESH.max(start.elapsed() * 20);
    }
}

/// Mounts the snapshots of `repo` read-only at the empty folder `at`.
pub fn mount(repo: Repository, at: &Path) -> io::Result<Mounted> {
    let at = std::path::absolute(at)?;
    if fs::read_dir(&at)?.next().is_some() {
        return Err(io::ErrorKind::DirectoryNotEmpty.into());
    }
    let files = Arc::new(Projected::new(repo));
    let projection = Projection::start(&at, files.clone())?;
    let (stop, stopped) = channel();
    Ok(Mounted {
        at,
        running: Some((
            stop,
            std::thread::spawn(move || serve(&projection, &files, &stopped)),
        )),
    })
}
