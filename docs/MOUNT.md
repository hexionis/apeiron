> **Türkçe:** [MOUNT.tr.md](MOUNT.tr.md)

# Mounting a Repository

> **Status: Done** on Linux, macOS and Windows. `apeiron mount` shows every snapshot of a repository as a read-only folder, so that its files can be opened, searched with `grep` or compared with `diff` without restoring them first. The decisions behind it are ADR-056 and ADR-063 ([DECISIONS.md](DECISIONS.md)).

## 1. Command

```text
$ mkdir ~/backups
$ apeiron --repo /run/media/user/disk/apeiron mount ~/backups
Mounted at /home/user/backups; press Ctrl+C or unmount it to stop
```

`apeiron mount <folder>` mounts the repository at an empty folder and serves it until Ctrl+C, or until the folder is unmounted from outside (`fusermount3 -u <folder>` on Linux, `umount <folder>` on macOS; on Windows only Ctrl+C or closing its window). An encrypted repository asks for its password first, as every command does.

## 2. What it shows

```text
~/backups/backup/documents/latest/…
~/backups/backup/documents/2026-11-20T103000Z_3f9ae1c2/…
~/backups/sync/photos/latest/…
```

| Path | Content |
| --- | --- |
| The root and its folders | One folder per part of each ref name: the ref `backup/documents` is the folder `backup/documents` |
| A ref's folder | `latest`, the snapshot the ref points to now, and one folder for each snapshot of its history (by first parent), named by its time in UTC and the start of its id |
| A snapshot's folder | Its files, folders and symbolic links, with their recorded sizes, times and permission bits |

Refs under `apeiron/` and `folder/` belong to Apeiron itself and are not shown. A ref made or moved while the repository is mounted appears within a second. Everything is read-only: writing, renaming and deleting fail, and permission bits are shown without their write bits. Files and folders belong to whoever looks at them, since the owners recorded at backup time may not exist on this computer.

### 2.1 A remote without a copy

`apeiron mount <folder> --remote <url>` mounts a remote, a folder or any URL a remote takes (CLI.md §2.2), on a computer that has no copy of it, such as a laptop looking into the backups on the home server. Only the remote's config, key files, index and refs are kept, in the user's cache folder (`~/.cache/apeiron/remotes/` on Linux, `~/Library/Caches/apeiron/remotes/` on macOS, `%LOCALAPPDATA%\apeiron\remotes\` on Windows), and each file's content is read from the remote as it is opened, object by object; nothing is written to the remote. Every object read is checked against its id as any is, and an encrypted remote asks for its password. The next mount brings the cache up to date with the remote's refs; a cache of another repository is made again.

## 3. How it works

The mount uses only the public API ([API.md](API.md)): the refs, the history of each ref and the listing of each folder come from `refs`, `log` and `list`, and a file is read from any offset with `FileReader::read_at`, so a program that reads a few bytes from the middle of a large file fetches only the chunks it needs. Every chunk is checked against its id as it is read, as in a restore. A snapshot never changes, so its listings are kept for as long as the repository is mounted and the system may keep its pages for an hour; the folders of refs are read again after a second.

How the files reach the system differs.

### 3.1 Linux

`apeiron` speaks the FUSE protocol with the kernel. Only the user who mounted the repository can look into it.

### 3.2 macOS

macOS has no FUSE of its own, but it has an NFS client, so `apeiron` answers it as an NFS version 3 server and mounts itself with `mount_nfs`. Nothing has to be installed, and no administrator password is needed.

The server listens only on this computer (`127.0.0.1`, a port the system picks), where programs of other users could still reach it. So it gives the root of the mount out once, to the mount itself: if another program were first, mounting fails. Every other file is named by a handle that starts with a random secret of this mount, and calls in the name of another user are refused, except the administrator's. If `apeiron` is killed, macOS removes the mount after about a minute.

### 3.3 Windows

Windows has Projected File System, which shows files a program gives it as if they were in a folder. It differs from the other two in what it keeps:

- A file that was read stays in the folder, on the disk, until the repository is unmounted; then it is deleted. This needs room for the files that are opened, and the files of an encrypted repository lie there readable meanwhile. If `apeiron` is killed or the computer loses power, they stay: delete the folder and make it again.
- When a ref moves on, what was read below `latest` is deleted within a second, so that it is read anew. A file that is still open keeps its old content until it is closed.
- Windows does not ask about every way to delete a file, and lets anyone clear its read-only mark and write to it. A file deleted or changed in the folder goes back to what it was within a few seconds, so keep nothing there; the repository is never touched. New files cannot be made or moved there.
- Names that Windows cannot hold (with `: * ? " < > | \` or ending in a dot or a space, or not UTF-8) are left out, and of names that differ only in upper and lower case only the first is shown. `apeiron ls` lists them all.

## 4. Systems

| System | Needs | Status |
| --- | --- | --- |
| Linux | FUSE 3: the `fuse3` package, which gives `fusermount3` | Done |
| macOS | Nothing | Done |
| Windows | Windows 10 version 1809 or newer, a folder on an NTFS disk, and the feature Projected File System, off at first; symbolic links are shown from version 2004 | Done |

An administrator turns the Windows feature on once, in PowerShell:

```powershell
Enable-WindowsOptionalFeature -Online -FeatureName Client-ProjFS
```

## 5. Not part of this work item

| Item | Where |
| --- | --- |
| Writing into a mounted snapshot | Not planned: snapshots never change; back up a folder instead |
| Mounting a remote of a plugin without its index | Not planned: every remote holds its index (FORMAT.md §15) |

## 6. Crates and libraries

| Crate | Role | Status |
| --- | --- | --- |
| `apeiron-mount` | The folders of the mount, the FUSE file system, the NFS server and the Windows side | Done |
| `apeiron-sys` | The system calls of Projected File System | Done |
| `apeiron-core`, `apeiron` | A remote opened in place: the cache, and objects read from the remote (§2.1) | Done |
| `apeiron-cli` | `apeiron mount`, `mount --remote` | Done |

| Need | Library | Reason |
| --- | --- | --- |
| FUSE | `fuser` without libfuse | Pure Rust; it speaks the FUSE protocol itself and needs only `fusermount3` to mount, so nothing has to be built against libfuse |
| NFS | `nfs3_server` | Speaks NFS version 3 and leaves the files to us; it also asks us who may call |
| Projected File System | `windows-sys` | Only its types: the library of the feature is loaded when a repository is mounted, so that `apeiron` starts where the feature is off |
