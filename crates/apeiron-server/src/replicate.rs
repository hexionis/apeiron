//! Keeping replicas of a web server's repository up to date
//! (REPLICATION.md §4): every ref is pushed to each replica soon after a
//! backup and whenever the refs have changed.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};

use apeiron::{BackupRequest, Error, ErrorKind, ListRequest, RefInfo, RemoteRequest, Repository};
use serde_json::json;

use crate::audit::{Actor, Audit, Event, Opened, hash, newest_lines};
use crate::{App, Mode, lock};

/// How often the refs are compared with those last replicated.
const EVERY: Duration = Duration::from_secs(30);
/// The ref the primary keeps a copy of its audit log and share links in
/// (REPLICATION.md §6.1).
pub(crate) const WEB_REF: &str = "apeiron/web";
/// The shortest time between two such copies when only the log changed.
const COPY_EVERY: Duration = Duration::from_secs(300);
/// The event recorded for each push.
const PUSH: &str = "replicate";
/// How often a standby looks for a new copy.
const FOLLOW_EVERY: Duration = Duration::from_secs(5);

/// The files of the audit log and the links, with their times and sizes.
type Seen = Vec<(PathBuf, Option<SystemTime>, u64)>;

/// What the last copy held.
struct Copied {
    at: Instant,
    seen: Seen,
    /// The hash of the newest line of the log in it.
    line: Option<String>,
}

/// Stores the audit log and the share links as a snapshot of [`WEB_REF`]:
/// at once when the links changed, and when only the log did, once the
/// last copy is `every` old and more than pushes were recorded since.
fn copy_state(
    repo: &Repository,
    audit: &Audit,
    shares: &Path,
    every: Duration,
    last: &mut Option<Copied>,
) -> Result<(), Error> {
    let io = |e: std::io::Error| Error::new(ErrorKind::Io, e.to_string());
    let mut log = audit.open()?;
    let mut seen: Seen = log
        .iter()
        .map(|f| (f.path.clone(), f.modified, f.len))
        .collect();
    let links = fs::metadata(shares)
        .ok()
        .map(|m| (shares.to_path_buf(), m.modified().ok(), m.len()));
    let has_links = links.is_some();
    seen.extend(links);
    if seen.is_empty() {
        return Ok(());
    }
    if let Some(copied) = last.as_ref() {
        if copied.seen == seen {
            return Ok(());
        }
        let links = |s: &Seen| s.iter().find(|(f, _, _)| f == shares).cloned();
        if links(&copied.seen) == links(&seen)
            && (copied.at.elapsed() < every || only_pushes(&mut log, copied.line.as_deref())?)
        {
            return Ok(());
        }
    }
    let mut line = None;
    newest_lines(&mut log, |l| {
        line = Some(hash(l));
        false
    })?;
    // A folder beside the log, as private as the log itself.
    let Some(dir) = audit.file().parent().map(|d| d.join(".web-copy")) else {
        return Ok(());
    };
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("audit")).map_err(io)?;
    let copied = (|| {
        for file in &mut log {
            let name = file.path.file_name().unwrap_or_default();
            let to = dir.join("audit").join(name);
            // A part is never written again: as a link it keeps its time,
            // by which the backup knows it and does not read it again.
            if file.rotated && fs::hard_link(&file.path, &to).is_ok() {
                continue;
            }
            // From the opened file, which may be a part by now.
            file.file.seek(SeekFrom::Start(0)).map_err(io)?;
            let mut out = fs::File::create(&to).map_err(io)?;
            let mode = file.file.metadata().map_err(io)?.permissions();
            out.set_permissions(mode).map_err(io)?;
            std::io::copy(&mut (&file.file).take(file.len), &mut out).map_err(io)?;
            if let Some(time) = file.modified {
                out.set_modified(time).map_err(io)?;
            }
        }
        if has_links {
            fs::copy(shares, dir.join("shares.json")).map_err(io)?;
        }
        let mut request = BackupRequest::new(dir.clone(), WEB_REF);
        request.message = Some("the web server's audit log and share links".to_owned());
        repo.backup(request).and_then(apeiron::Job::wait)
    })();
    let _ = fs::remove_dir_all(&dir);
    copied?;
    *last = Some(Copied {
        at: Instant::now(),
        seen,
        line,
    });
    Ok(())
}

/// Whether every line of the log after the one with the hash `copied` is
/// about a push to a replica. A copy made for those would be pushed and
/// recorded in turn, and so without end; they go with the next copy.
fn only_pushes(log: &mut [Opened], copied: Option<&str>) -> Result<bool, Error> {
    let mut only = true;
    newest_lines(log, |line| {
        if copied == Some(hash(line).as_str()) {
            return false;
        }
        only = serde_json::from_slice::<Event>(line).is_ok_and(|e| e.event == PUSH);
        only
    })?;
    Ok(only)
}

/// On a standby: takes the share links of the primary's last copy
/// (REPLICATION.md §6.1) whenever [`WEB_REF`] moves, so links made on the
/// primary work here too. Ends when the site does.
pub(crate) fn follow(app: Weak<App>) {
    let _ = std::thread::Builder::new()
        .name("apeiron-follow".to_owned())
        .spawn(move || {
            let mut taken = None;
            loop {
                let Some(app) = app.upgrade() else { return };
                if let (Mode::Web(web), Ok(repo)) = (&app.mode, app.repo())
                    && let Ok(id) = repo.resolve(WEB_REF)
                    && taken != Some(id)
                {
                    let mut shares = Vec::new();
                    let request = ListRequest {
                        snapshot: id.to_string(),
                        path: "shares.json".into(),
                    };
                    let read = repo.read_file(&request, &mut shares);
                    // A copy without links leaves the copied ones as they are.
                    let done = match read {
                        Ok(_) => web.shares.take_copies(&shares),
                        Err(e) if e.kind == ErrorKind::NotFound => Ok(()),
                        Err(e) => Err(e),
                    };
                    if done.is_ok() {
                        taken = Some(id);
                    }
                }
                drop(app);
                std::thread::sleep(FOLLOW_EVERY);
            }
        });
}

/// Wakes the thread that pushes to the replicas.
pub(crate) struct Replicator {
    nudge: Mutex<Sender<()>>,
}

impl Replicator {
    /// Starts the thread for the site `app` will be; it ends when the site
    /// does, and its first round waits for [`Replicator::nudge`]. `None`
    /// when there are no replicas.
    pub(crate) fn start(remotes: Vec<String>, app: Weak<App>) -> Option<Replicator> {
        if remotes.is_empty() {
            return None;
        }
        let (nudge, woken) = mpsc::channel();
        std::thread::Builder::new()
            .name("apeiron-replicate".to_owned())
            .spawn(move || run(&remotes, &app, &woken))
            .ok()?;
        Some(Replicator {
            nudge: Mutex::new(nudge),
        })
    }

    /// Replicates now, without waiting for the next round.
    pub(crate) fn nudge(&self) {
        let _ = lock(&self.nudge).send(());
    }
}

fn run(remotes: &[String], app: &Weak<App>, woken: &Receiver<()>) {
    // The refs as last pushed to every replica.
    let mut done: Option<Vec<RefInfo>> = None;
    // The last failure recorded per replica, so a lasting one is recorded
    // once.
    let mut failing: HashMap<&str, String> = HashMap::new();
    let mut copied = None;
    loop {
        if let Err(RecvTimeoutError::Disconnected) = woken.recv_timeout(EVERY) {
            return;
        }
        let Some(app) = app.upgrade() else { return };
        let (Mode::Web(web), Ok(repo)) = (&app.mode, app.repo()) else {
            return;
        };
        // A copy that fails is tried again next round; replicas still get
        // the refs.
        if !web.standby() {
            let _ = copy_state(
                &repo,
                &web.audit,
                web.shares.file(),
                COPY_EVERY,
                &mut copied,
            );
        }
        let Ok(refs) = repo.refs() else { continue };
        if done.as_ref() == Some(&refs) {
            continue;
        }
        let mut all = true;
        for remote in remotes {
            let (outcome, detail) = push(&repo, remote);
            if outcome != "ok" {
                all = false;
                let message = detail.to_string();
                if failing.get(remote.as_str()) == Some(&message) {
                    continue;
                }
                failing.insert(remote, message);
            } else {
                failing.remove(remote.as_str());
            }
            record(&web.audit, detail, &outcome);
        }
        if all {
            done = Some(refs);
        }
    }
}

/// Pushes every ref to `remote`: `ok`, `conflict` when a ref was left, or
/// the kind of the error; and the detail for the audit log.
fn push(repo: &Repository, remote: &str) -> (String, serde_json::Value) {
    let request = RemoteRequest {
        remote: remote.to_owned(),
        rate: None,
    };
    match repo.push_all(request).and_then(apeiron::Job::wait) {
        Ok(report) => {
            let objects: u64 = report
                .refs
                .iter()
                .filter_map(|r| r.report.as_ref())
                .map(|r| r.objects)
                .sum();
            let conflicts: Vec<&str> = report.conflicts().map(|r| r.name.as_str()).collect();
            let outcome = if conflicts.is_empty() {
                "ok"
            } else {
                "conflict"
            };
            let detail = json!({
                "remote": remote, "refs": report.refs.len(), "objects": objects,
                "conflicts": conflicts,
            });
            (outcome.to_owned(), detail)
        }
        Err(e) => (
            crate::outcome(Err(&e)),
            json!({"remote": remote, "error": e.message}),
        ),
    }
}

/// Records a round; a log that cannot be written stops nothing, the next
/// round tries again.
fn record(audit: &Audit, detail: serde_json::Value, outcome: &str) {
    let _ = audit.record(&Actor::default(), PUSH, detail, outcome);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_alone_makes_no_new_copy() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path().join("repo")).unwrap();
        let state = dir.path().join("state");
        let audit = Audit::new(state.join("audit.log")).rotating_at(1000);
        let shares = state.join("shares.json");
        let mut last = None;
        let mut copy = |every| {
            copy_state(&repo, &audit, &shares, every, &mut last).unwrap();
            repo.resolve(WEB_REF).ok()
        };
        let now = Duration::ZERO;
        assert_eq!(copy(now), None);
        let real = || audit.record(&Actor::default(), "call:list", json!({}), "ok");
        let pushed = |outcome: &str| record(&audit, json!({"remote": "dr"}), outcome);

        real().unwrap();
        let first = copy(now);
        assert!(first.is_some());
        // Neither a push that worked nor one that failed, which the log
        // still holds, leads to another; also once the log was rotated.
        pushed("ok");
        assert_eq!(copy(now), first);
        for _ in 0..12 {
            pushed("io");
            assert_eq!(copy(now), first);
        }
        assert!(audit.open().unwrap().len() > 1);
        assert_eq!(audit.read(100, None).unwrap().len(), 14);

        // A real event does, with pushes before and after it.
        real().unwrap();
        pushed("ok");
        assert_eq!(copy(COPY_EVERY), first);
        let second = copy(now);
        assert_ne!(second, first);
        pushed("ok");
        assert_eq!(copy(now), second);
        // So do new links, at once.
        fs::write(&shares, "{}").unwrap();
        assert_ne!(copy(COPY_EVERY), second);

        // The copy is a whole log, and the parts and the folder stay.
        let out = dir.path().join("out");
        let request = apeiron::RestoreRequest {
            snapshot: WEB_REF.to_owned(),
            target: out.clone(),
            path: "".into(),
            overwrite: false,
        };
        repo.restore(request).unwrap().wait().unwrap();
        let copied = Audit::new(out.join("audit/audit.log"));
        assert_eq!(copied.verify().unwrap(), audit.verify().unwrap());
        assert!(!state.join(".web-copy").exists());
    }

    #[test]
    #[cfg(unix)]
    fn parts_go_into_the_copy_as_they_are() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path().join("repo")).unwrap();
        let audit = Audit::new(dir.path().join("state/audit.log")).rotating_at(1000);
        for _ in 0..12 {
            audit
                .record(&Actor::default(), "call:list", json!({}), "ok")
                .unwrap();
        }
        let shares = dir.path().join("state/shares.json");
        copy_state(&repo, &audit, &shares, Duration::ZERO, &mut None).unwrap();
        let entries = repo
            .list(&ListRequest {
                snapshot: WEB_REF.to_owned(),
                path: "audit".into(),
            })
            .unwrap();
        let log = audit.open().unwrap();
        assert!(log.len() > 1);
        assert_eq!(entries.len(), log.len());
        // The time is what a backup knows an unchanged file by.
        for file in log {
            let name = file.path.file_name().unwrap().to_string_lossy();
            let entry = entries.iter().find(|e| e.name.to_string() == name).unwrap();
            let time = entry.mtime.as_ref().unwrap();
            let kept = file.file.metadata().unwrap();
            assert_eq!(
                (time.seconds, i64::from(time.nanos)),
                (kept.mtime(), kept.mtime_nsec())
            );
        }
    }
}
