//! Mounting on macOS (MOUNT.md §3.2): the server of [`crate::nfs`] and the
//! `mount_nfs` and `umount` commands every Mac has.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use apeiron::Repository;

use crate::nfs::{EXPORT, Server};

/// A mounted repository; dropping it unmounts it.
pub struct Mounted {
    _server: Server,
    at: PathBuf,
    /// The disk the folder is on, to tell whether something is mounted on it.
    disk: u64,
}

fn run(command: &mut Command) -> io::Result<()> {
    let out = command.stdin(Stdio::null()).output()?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(io::Error::other(said.trim().to_owned()))
}

impl Mounted {
    /// Whether it is still mounted: unmounting it from outside, as with
    /// `umount` or in the Finder, ends it.
    pub fn is_mounted(&self) -> bool {
        // An error is an answer of the mount, not of the folder below it.
        fs::symlink_metadata(&self.at).map_or(true, |m| m.dev() != self.disk)
    }

    /// Unmounts it and waits until that is done.
    pub fn unmount(self) -> io::Result<()> {
        self.stop()
    }

    /// Nothing can be lost by force: the mount is read-only.
    fn stop(&self) -> io::Result<()> {
        run(Command::new("/sbin/umount").arg(&self.at))
            .or_else(|_| run(Command::new("/sbin/umount").arg("-f").arg(&self.at)))
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        if self.is_mounted() {
            let _ = self.stop();
        }
    }
}

/// Mounts the snapshots of `repo` read-only at the empty folder `at`.
pub fn mount(repo: Repository, at: &Path) -> io::Result<Mounted> {
    let at = fs::canonicalize(at)?;
    let folder = fs::metadata(&at)?;
    if fs::read_dir(&at)?.next().is_some() {
        return Err(io::ErrorKind::DirectoryNotEmpty.into());
    }
    // Only the owner of a folder may mount on it.
    let server = Server::start(repo, (folder.uid(), folder.gid()))?;
    let port = server.port;
    // Folders are asked for again after a second, as on Linux; a mount
    // whose server is gone goes away by itself after a minute.
    let options = format!(
        "vers=3,tcp,port={port},mountport={port},rdonly,nosuid,nodev,nolocks,\
         rsize=1048576,acdirmin=1,acdirmax=1,deadtimeout=60"
    );
    run(Command::new("/sbin/mount_nfs")
        .arg("-o")
        .arg(options)
        .arg(format!("127.0.0.1:{EXPORT}"))
        .arg(&at))?;
    Ok(Mounted {
        _server: server,
        at,
        disk: folder.dev(),
    })
}
