//! `apeiron mount` (MOUNT.md): every snapshot of a repository as a
//! read-only folder, through FUSE on Linux, the system's own NFS client on
//! macOS and Projected File System on Windows. It uses only the public
//! `apeiron` crate.
//!
//! ```text
//! <mountpoint>/backup/documents/latest/…
//! <mountpoint>/backup/documents/2026-11-20T103000Z_3f9ae1c2/…
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

#[cfg(any(target_os = "macos", windows, test))]
mod cache;
#[cfg(target_os = "linux")]
mod fs;
#[cfg(unix)]
mod inodes;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", all(unix, test)))]
mod nfs;
#[cfg(any(windows, test))]
mod projected;
mod tree;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use fs::{Mounted, mount};
#[cfg(target_os = "macos")]
pub use macos::{Mounted, mount};
pub use tree::{Node, Tree, snapshot_name};
#[cfg(windows)]
pub use windows::{Mounted, mount};

/// Whether this system can mount a repository.
pub const SUPPORTED: bool = cfg!(any(target_os = "linux", target_os = "macos", windows));
