//! Mounts a repository through the system and reads it like any folder.
//! Skipped where the system cannot mount, as in many containers, unless
//! `APEIRON_MOUNT_TEST` says it must.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use apeiron::{BackupRequest, Repository};

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn backup(repo: &Repository, src: &Path) {
    repo.backup(BackupRequest::new(src, "backup/docs"))
        .unwrap()
        .wait()
        .unwrap();
}

fn wait_for(file: &Path, content: &str) {
    let start = Instant::now();
    while fs::read_to_string(file).ok().as_deref() != Some(content) {
        assert!(start.elapsed() < Duration::from_secs(20), "not {content}");
        sleep(Duration::from_millis(200));
    }
}

#[test]
fn snapshots_read_like_folders() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::create_dir_all(src.join("many")).unwrap();
    for i in 0..1000 {
        fs::write(src.join(format!("many/a longer name {i:04}")), "x").unwrap();
    }
    fs::write(src.join("a.txt"), "one").unwrap();
    fs::write(src.join("empty"), "").unwrap();
    let big: Vec<u8> = (0..3_000_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    fs::write(src.join("sub/big.bin"), &big).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("../a.txt", src.join("sub/link")).unwrap();
    let repo = Repository::init(dir.path().join("repo")).unwrap();
    backup(&repo, &src);
    fs::write(src.join("a.txt"), "two").unwrap();
    backup(&repo, &src);
    let other = Repository::open(dir.path().join("repo")).unwrap();

    let at = dir.path().join("mnt");
    fs::create_dir(&at).unwrap();
    let mounted = match apeiron_mount::mount(repo, &at) {
        Ok(m) => m,
        Err(e) if std::env::var_os("APEIRON_MOUNT_TEST").is_none() => {
            eprintln!("skipped: cannot mount here: {e}");
            return;
        }
        Err(e) => panic!("cannot mount: {e}"),
    };
    assert!(mounted.is_mounted());
    let docs = at.join("backup/docs");
    let shown = names(&docs);
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert_eq!(shown[2], "latest");
    let latest = docs.join("latest");
    assert_eq!(fs::read_to_string(latest.join("a.txt")).unwrap(), "two");
    let contents: Vec<String> = shown[..2]
        .iter()
        .map(|n| fs::read_to_string(docs.join(n).join("a.txt")).unwrap())
        .collect();
    assert!(contents.contains(&"one".to_owned()), "{contents:?}");
    assert_eq!(names(&latest.join("many")).len(), 1000);
    assert_eq!(fs::read(latest.join("empty")).unwrap(), b"");
    assert!(fs::read(latest.join("sub/big.bin")).unwrap() == big);
    #[cfg(unix)]
    assert_eq!(fs::read_to_string(latest.join("sub/link")).unwrap(), "two");
    let missing = fs::metadata(latest.join("missing")).unwrap_err();
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound, "{missing}");

    // Nothing in it can be changed.
    assert!(fs::write(latest.join("a.txt"), "x").is_err());
    assert!(fs::write(latest.join("new.txt"), "x").is_err());
    assert!(fs::write(at.join("new.txt"), "x").is_err());
    assert!(fs::create_dir(latest.join("sub/new")).is_err());
    // Windows does not ask about every way to delete or change a file; it
    // goes back to what it was.
    let deleted = fs::remove_file(latest.join("a.txt")).is_ok();
    assert!(!deleted || cfg!(windows));
    if deleted {
        wait_for(&latest.join("a.txt"), "two");
    }
    #[cfg(windows)]
    {
        use std::io::Write;
        let file = latest.join("sub/big.bin");
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&file, permissions).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .and_then(|mut f| f.write_all(b"x"))
            .unwrap();
        let start = Instant::now();
        while fs::read(&file).ok().as_ref() != Some(&big) {
            assert!(start.elapsed() < Duration::from_secs(20), "stays changed");
            sleep(Duration::from_millis(200));
        }
    }
    assert!(fs::rename(latest.join("a.txt"), latest.join("b.txt")).is_err());
    let outside = dir.path().join("outside");
    fs::write(&outside, "x").unwrap();
    assert!(fs::rename(&outside, latest.join("moved")).is_err());
    // Windows allows a link; the file outside stays when it goes.
    let linked = fs::hard_link(&outside, latest.join("linked")).is_ok();
    assert!(!linked || cfg!(windows));
    assert_eq!(fs::read_to_string(latest.join("a.txt")).unwrap(), "two");

    // A new snapshot shows, also below `latest`, which was read before.
    fs::write(src.join("a.txt"), "three").unwrap();
    backup(&other, &src);
    wait_for(&latest.join("a.txt"), "three");
    assert_eq!(names(&docs).len(), 4);

    mounted.unmount().unwrap();
    assert!(names(&at).is_empty());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "x");
    // And it can be mounted again.
    let mounted = apeiron_mount::mount(other, &at).unwrap();
    assert_eq!(names(&docs).len(), 4);
    drop(mounted);
    assert!(names(&at).is_empty());
}

/// A mount whose program was killed leaves files in its folder, which can be
/// deleted like any other. (macOS takes such a mount away by itself, after a
/// minute that is not waited for here.)
#[cfg(windows)]
#[test]
fn a_folder_left_by_a_killed_mount_can_be_deleted() {
    const CHILD: &str = "APEIRON_MOUNT_CHILD";
    if let Some(dir) = std::env::var_os(CHILD) {
        let dir = Path::new(&dir);
        let repo = Repository::open(dir.join("repo")).unwrap();
        let _mounted = apeiron_mount::mount(repo, &dir.join("mnt")).unwrap();
        let read = fs::read_to_string(dir.join("mnt/backup/docs/latest/a.txt"));
        assert_eq!(read.unwrap(), "one");
        // As if killed: nothing is cleaned up.
        std::process::exit(7);
    }
    if std::env::var_os("APEIRON_MOUNT_TEST").is_none() {
        eprintln!("skipped: only where the system must be able to mount");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("mnt");
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::create_dir(&at).unwrap();
    fs::write(dir.path().join("src/a.txt"), "one").unwrap();
    let repo = Repository::init(dir.path().join("repo")).unwrap();
    backup(&repo, &dir.path().join("src"));
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["a_folder_left_by_a_killed_mount_can_be_deleted", "--exact"])
        .env(CHILD, dir.path())
        .status()
        .unwrap();
    assert_eq!(child.code(), Some(7));
    fs::remove_dir_all(&at).unwrap();
    fs::create_dir(&at).unwrap();
    let mounted = apeiron_mount::mount(repo, &at).unwrap();
    assert_eq!(names(&at), ["backup"]);
    mounted.unmount().unwrap();
}
