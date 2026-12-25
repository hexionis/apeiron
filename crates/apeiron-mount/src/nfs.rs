//! The macOS side of the mount (MOUNT.md §3.2): an NFS version 3 server that
//! only this computer reaches, for the NFS client of the system. It is
//! compiled in tests elsewhere, where a client of its own speaks to it.
//!
//! Any program of the computer can connect to the port, whoever runs it.
//! Files are named by handles that start with a secret of this mount, and
//! the first handle is given out once, to the mount itself.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use apeiron::{Kind, Repository, Time};
use bytes::Bytes;
use nfs3_server::nfs3_types::nfs3::{
    FSF3_HOMOGENEOUS, FSF3_SYMLINK, FSINFO3resok, createverf3, fattr3, filename3, ftype3, nfspath3,
    nfsstat3, nfstime3, post_op_attr, sattr3, specdata3, stable_how,
};
use nfs3_server::nfs3_types::rpc::auth_unix;
use nfs3_server::tcp::{Builder, NFSTcp};
use nfs3_server::vfs::{
    DirEntryPlus, FileHandle, FileHandleBytes, NextResult, NfsFileSystem, NfsReadFileSystem,
    ReadDirPlusIterator, VFSCapabilities,
};
use tokio::runtime::Runtime;

use crate::cache::Cached;
use crate::inodes::Inodes;
use crate::tree::{Child, Node};

/// The path the server exports, as `mount` shows it.
pub(crate) const EXPORT: &str = "/apeiron";
const ROOT: u64 = 1;
const SECRET: usize = 16;
/// The most one read asks for.
const READ_SIZE: u32 = 1024 * 1024;

type Handle = FileHandleBytes<'static>;

struct Shared {
    cached: Cached,
    inodes: Inodes,
    secret: [u8; SECRET],
    root: Handle,
    /// Who mounted it: files are shown as theirs, and only they and the
    /// administrator are answered.
    owner: (u32, u32),
    /// Whether the root has been given out.
    mounted: AtomicBool,
}

fn status(e: &apeiron::Error) -> nfsstat3 {
    match e.kind {
        apeiron::ErrorKind::NotFound => nfsstat3::NFS3ERR_NOENT,
        _ => nfsstat3::NFS3ERR_IO,
    }
}

fn nfs_time(t: Time) -> nfstime3 {
    nfstime3 {
        seconds: u32::try_from(t.seconds.max(0)).unwrap_or(u32::MAX),
        nseconds: t.nanos,
    }
}

fn handle(secret: &[u8; SECRET], number: u64) -> Option<Handle> {
    Handle::from_bytes(&[&secret[..], &number.to_be_bytes()].concat())
}

impl Shared {
    fn handle(&self, number: u64) -> Result<Handle, nfsstat3> {
        handle(&self.secret, number).ok_or(nfsstat3::NFS3ERR_SERVERFAULT)
    }

    /// The number and the node of a handle this mount gave out.
    fn node(&self, handle: &Handle) -> Result<(u64, Child), nfsstat3> {
        let number = handle
            .as_ref()
            .strip_prefix(&self.secret)
            .and_then(|n| n.try_into().ok())
            .map(u64::from_be_bytes)
            .ok_or(nfsstat3::NFS3ERR_BADHANDLE)?;
        let child = self.inodes.get(number).ok_or(nfsstat3::NFS3ERR_STALE)?;
        Ok((number, child))
    }

    fn attr(&self, number: u64, child: &Child) -> Result<fattr3, nfsstat3> {
        let mut time = child.mtime;
        // The client keeps a listing for as long as the folder's time stays.
        if !matches!(child.node, Node::Snap { .. })
            && let (_, Some(changed)) = self.cached.children(&child.node).map_err(|e| status(&e))?
        {
            time = changed;
        }
        let time = nfs_time(time);
        let dir = child.kind == Kind::Dir;
        Ok(fattr3 {
            type_: match child.kind {
                Kind::Dir => ftype3::NF3DIR,
                Kind::File => ftype3::NF3REG,
                Kind::Symlink => ftype3::NF3LNK,
            },
            // Read-only, whatever the backup recorded.
            mode: u32::from(child.mode & 0o555),
            nlink: if dir { 2 } else { 1 },
            uid: self.owner.0,
            gid: self.owner.1,
            size: child.size,
            used: child.size,
            rdev: specdata3::default(),
            fsid: 0,
            fileid: number,
            atime: time,
            mtime: time,
            ctime: time,
        })
    }
}

/// The entries of a folder that are still to be sent.
struct Entries {
    shared: Arc<Shared>,
    children: Arc<Vec<Child>>,
    next: usize,
}

impl ReadDirPlusIterator<Handle> for Entries {
    async fn next(&mut self) -> NextResult<DirEntryPlus<Handle>> {
        let Some(child) = self.children.get(self.next) else {
            return NextResult::Eof;
        };
        self.next += 1;
        let number = self.shared.inodes.number(child);
        let handle = match self.shared.handle(number) {
            Ok(handle) => handle,
            Err(e) => return NextResult::Err(e),
        };
        // The time of a folder of refs needs its listing; the client asks
        // for it when it looks into the folder.
        let attributes = match child.node {
            Node::Snap { .. } => self.shared.attr(number, child).ok(),
            _ => None,
        };
        NextResult::Ok(DirEntryPlus {
            fileid: number,
            name: filename3::from(child.name.clone()),
            cookie: self.next as u64,
            name_attributes: attributes,
            name_handle: Some(handle),
        })
    }
}

struct Export(Arc<Shared>);

impl Export {
    /// Runs `f` where it may wait for the disk or a remote.
    async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Arc<Shared>) -> Result<T, nfsstat3> + Send + 'static,
    ) -> Result<T, nfsstat3> {
        let shared = self.0.clone();
        tokio::task::spawn_blocking(move || f(&shared))
            .await
            .unwrap_or(Err(nfsstat3::NFS3ERR_SERVERFAULT))
    }
}

impl NfsReadFileSystem for Export {
    type Handle = Handle;

    fn root_dir(&self) -> Handle {
        self.0.root.clone()
    }

    fn authorize(&self, auth: Option<&auth_unix>) -> bool {
        // A call without a user is only the client looking for the server,
        // or holds a handle it could not have guessed.
        auth.is_none_or(|a| a.uid == self.0.owner.0 || a.uid == 0)
    }

    async fn lookup_by_path(&self, path: &str) -> Result<Handle, nfsstat3> {
        if !path.is_empty() || self.0.mounted.swap(true, Ordering::SeqCst) {
            return Err(nfsstat3::NFS3ERR_ACCES);
        }
        Ok(self.root_dir())
    }

    async fn lookup(&self, dir: &Handle, name: &filename3<'_>) -> Result<Handle, nfsstat3> {
        let dir = dir.clone();
        let name = name.0.as_ref().to_vec();
        self.blocking(move |s| {
            let (number, parent) = s.node(&dir)?;
            if name == b"." || (name == b".." && number == ROOT) {
                return s.handle(number);
            }
            let (children, _) = s.cached.children(&parent.node).map_err(|e| status(&e))?;
            let child = children
                .iter()
                .find(|c| c.name == name)
                .ok_or(nfsstat3::NFS3ERR_NOENT)?;
            s.handle(s.inodes.number(child))
        })
        .await
    }

    async fn getattr(&self, id: &Handle) -> Result<fattr3, nfsstat3> {
        let id = id.clone();
        self.blocking(move |s| {
            let (number, child) = s.node(&id)?;
            s.attr(number, &child)
        })
        .await
    }

    async fn read(&self, id: &Handle, offset: u64, count: u32) -> Result<(Bytes, bool), nfsstat3> {
        let id = id.clone();
        self.blocking(move |s| {
            let (_, child) = s.node(&id)?;
            if child.kind != Kind::File {
                return Err(nfsstat3::NFS3ERR_INVAL);
            }
            let mut buf = vec![0; count.min(READ_SIZE) as usize];
            let n = s
                .cached
                .read(&child.node, offset, &mut buf)
                .map_err(|e| status(&e))?;
            buf.truncate(n);
            Ok((buf.into(), offset + n as u64 >= child.size))
        })
        .await
    }

    async fn readdirplus(
        &self,
        dir: &Handle,
        cookie: u64,
    ) -> Result<impl ReadDirPlusIterator<Handle>, nfsstat3> {
        let dir = dir.clone();
        self.blocking(move |s| {
            let (_, child) = s.node(&dir)?;
            if child.kind != Kind::Dir {
                return Err(nfsstat3::NFS3ERR_NOTDIR);
            }
            let (children, _) = s.cached.children(&child.node).map_err(|e| status(&e))?;
            Ok(Entries {
                shared: s.clone(),
                children,
                next: usize::try_from(cookie).unwrap_or(usize::MAX),
            })
        })
        .await
    }

    async fn readlink(&self, id: &Handle) -> Result<nfspath3<'_>, nfsstat3> {
        let (_, child) = self.0.node(id)?;
        child
            .target
            .map(nfspath3::from)
            .ok_or(nfsstat3::NFS3ERR_INVAL)
    }

    async fn fsinfo(&self, root: &Handle) -> Result<FSINFO3resok, nfsstat3> {
        Ok(FSINFO3resok {
            obj_attributes: self
                .getattr(root)
                .await
                .map_or(post_op_attr::None, post_op_attr::Some),
            rtmax: READ_SIZE,
            rtpref: READ_SIZE,
            rtmult: 4096,
            wtmax: READ_SIZE,
            wtpref: READ_SIZE,
            wtmult: 4096,
            dtpref: 64 * 1024,
            maxfilesize: i64::MAX as u64,
            time_delta: nfstime3 {
                seconds: 0,
                nseconds: 1,
            },
            properties: FSF3_SYMLINK | FSF3_HOMOGENEOUS,
        })
    }
}

const READ_ONLY: nfsstat3 = nfsstat3::NFS3ERR_ROFS;

/// Every change is refused. The library has a wrapper that does this, but it
/// answers a mount without asking [`NfsReadFileSystem::lookup_by_path`].
impl NfsFileSystem for Export {
    fn capabilities(&self) -> VFSCapabilities {
        VFSCapabilities::ReadOnly
    }

    async fn setattr(&self, _: &Handle, _: sattr3) -> Result<fattr3, nfsstat3> {
        Err(READ_ONLY)
    }

    async fn write(
        &self,
        _: &Handle,
        _: u64,
        _: Bytes,
        _: stable_how,
    ) -> Result<(fattr3, stable_how), nfsstat3> {
        Err(READ_ONLY)
    }

    async fn create(
        &self,
        _: &Handle,
        _: &filename3<'_>,
        _: sattr3,
    ) -> Result<(Handle, fattr3), nfsstat3> {
        Err(READ_ONLY)
    }

    async fn create_exclusive(
        &self,
        _: &Handle,
        _: &filename3<'_>,
        _: createverf3,
    ) -> Result<Handle, nfsstat3> {
        Err(READ_ONLY)
    }

    async fn mkdir(
        &self,
        _: &Handle,
        _: &filename3<'_>,
        _: sattr3,
    ) -> Result<(Handle, fattr3), nfsstat3> {
        Err(READ_ONLY)
    }

    async fn remove(&self, _: &Handle, _: &filename3<'_>) -> Result<(), nfsstat3> {
        Err(READ_ONLY)
    }

    async fn rename<'a>(
        &self,
        _: &Handle,
        _: &filename3<'a>,
        _: &Handle,
        _: &filename3<'a>,
    ) -> Result<(), nfsstat3> {
        Err(READ_ONLY)
    }

    async fn symlink<'a>(
        &self,
        _: &Handle,
        _: &filename3<'a>,
        _: &nfspath3<'a>,
        _: &sattr3,
    ) -> Result<(Handle, fattr3), nfsstat3> {
        Err(READ_ONLY)
    }

    async fn commit(&self, _: &Handle, _: u64, _: u32) -> Result<(), nfsstat3> {
        Err(READ_ONLY)
    }
}

/// A running server; dropping it stops it.
pub(crate) struct Server {
    runtime: Option<Runtime>,
    pub(crate) port: u16,
}

impl Server {
    /// Serves the snapshots of `repo` to `owner`, a user and a group.
    pub(crate) fn start(repo: Repository, owner: (u32, u32)) -> io::Result<Self> {
        let mut secret = [0; SECRET];
        getrandom::fill(&mut secret).map_err(io::Error::other)?;
        let root = handle(&secret, ROOT).ok_or(io::ErrorKind::InvalidData)?;
        let export = Export(Arc::new(Shared {
            cached: Cached::new(repo),
            inodes: Inodes::new(),
            secret,
            root,
            owner,
            mounted: AtomicBool::new(false),
        }));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("apeiron-mount")
            .enable_all()
            .build()?;
        let listener = runtime.block_on(
            Builder::new()
                .filesystem(export)
                .export_name(EXPORT)
                .bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
        )?;
        let port = listener.get_listen_port();
        runtime.spawn(async move { listener.handle_forever().await });
        Ok(Server {
            runtime: Some(runtime),
            port,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apeiron::BackupRequest;
    use nfs3_client::nfs3_types::nfs3::{
        GETATTR3args, GETATTR3res, LOOKUP3args, LOOKUP3res, READ3args, READ3res, READDIRPLUS3args,
        READDIRPLUS3res, REMOVE3args, REMOVE3res, cookieverf3, diropargs3, nfs_fh3,
    };
    use nfs3_client::nfs3_types::rpc::opaque_auth;
    use nfs3_client::nfs3_types::xdr_codec::BoundedOpaque;
    use nfs3_client::tokio::{TokioConnector, TokioIo};
    use nfs3_client::{Nfs3Connection, Nfs3ConnectionBuilder};
    use std::fs;
    use tokio::net::TcpStream;

    type Client = Nfs3Connection<TokioIo<TcpStream>>;

    async fn connect(port: u16, uid: Option<u32>) -> Option<Client> {
        let mut builder = Nfs3ConnectionBuilder::new(TokioConnector, "127.0.0.1", EXPORT)
            .connect_from_privileged_port(false)
            .mount_port(port)
            .nfs3_port(port);
        if let Some(uid) = uid {
            let user = auth_unix {
                uid,
                gid: uid,
                ..auth_unix::default()
            };
            builder = builder.credential(opaque_auth::auth_unix(&user).unwrap());
        }
        builder.mount().await.ok()
    }

    async fn walk(client: &mut Client, path: &str) -> nfs_fh3 {
        let mut at = client.root_nfs_fh3();
        for name in path.split('/') {
            let args = LOOKUP3args {
                what: diropargs3 {
                    dir: at,
                    name: name.as_bytes().into(),
                },
            };
            match client.lookup(&args).await.unwrap() {
                LOOKUP3res::Ok(found) => at = found.object,
                LOOKUP3res::Err((e, _)) => panic!("{name}: {e}"),
            }
        }
        at
    }

    async fn names(client: &mut Client, dir: &nfs_fh3) -> Vec<String> {
        let mut out = Vec::new();
        let mut cookie = 0;
        loop {
            // Small answers, so that a folder takes several.
            let args = READDIRPLUS3args {
                dir: dir.clone(),
                cookie,
                cookieverf: cookieverf3::default(),
                dircount: 512,
                maxcount: 1024,
            };
            let READDIRPLUS3res::Ok(page) = client.readdirplus(&args).await.unwrap() else {
                panic!("readdirplus");
            };
            for e in &page.reply.entries.0 {
                out.push(String::from_utf8(e.name.0.as_ref().to_vec()).unwrap());
                cookie = e.cookie;
            }
            if page.reply.eof {
                return out;
            }
        }
    }

    async fn mtime(client: &mut Client, of: &nfs_fh3) -> (u32, u32) {
        let args = GETATTR3args { object: of.clone() };
        let GETATTR3res::Ok(a) = client.getattr(&args).await.unwrap() else {
            panic!("getattr");
        };
        (
            a.obj_attributes.mtime.seconds,
            a.obj_attributes.mtime.nseconds,
        )
    }

    #[test]
    fn a_client_reads_snapshots_and_no_one_else_does() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(src.join("many")).unwrap();
        for i in 0..100 {
            fs::write(src.join(format!("many/{i:03}")), "x").unwrap();
        }
        let big: Vec<u8> = (0..3_000_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        fs::write(src.join("big.bin"), &big).unwrap();
        let repo = Repository::init(dir.path().join("repo")).unwrap();
        let backup = |repo: &Repository| {
            let request = BackupRequest::new(&src, "backup/docs");
            repo.backup(request).unwrap().wait().unwrap();
        };
        backup(&repo);
        let other = Repository::open(dir.path().join("repo")).unwrap();
        let server = Server::start(repo, (1234, 1234)).unwrap();
        let port = server.port;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            assert!(connect(port, Some(4321)).await.is_none(), "another user");
            let mut client = connect(port, Some(1234)).await.expect("the owner");
            for uid in [None, Some(1234), Some(0)] {
                assert!(connect(port, uid).await.is_none(), "a second mount");
            }

            let docs = walk(&mut client, "backup/docs").await;
            assert_eq!(names(&mut client, &docs).await.len(), 2);
            let many = walk(&mut client, "backup/docs/latest/many").await;
            let listed = names(&mut client, &many).await;
            assert_eq!(listed.len(), 100);
            assert_eq!((&*listed[0], &*listed[99]), ("000", "099"));

            let file = walk(&mut client, "backup/docs/latest/big.bin").await;
            let mut read = Vec::new();
            loop {
                let args = READ3args {
                    file: file.clone(),
                    offset: read.len() as u64,
                    count: 700_001,
                };
                let READ3res::Ok(part) = client.read(&args).await.unwrap() else {
                    panic!("read");
                };
                read.extend_from_slice(part.data.as_ref());
                if part.eof {
                    break;
                }
            }
            assert!(read == big);

            let remove = REMOVE3args {
                object: diropargs3 {
                    dir: many.clone(),
                    name: b"000".as_slice().into(),
                },
            };
            assert!(matches!(
                client.remove(&remove).await.unwrap(),
                REMOVE3res::Err((nfsstat3::NFS3ERR_ROFS, _))
            ));

            // A handle without the secret of this mount.
            let mut bytes = file.data.as_ref().to_vec();
            let secret_at = bytes.len() - 24;
            bytes[secret_at] ^= 1;
            let forged = GETATTR3args {
                object: nfs_fh3 {
                    data: BoundedOpaque::from_slice(&bytes).unwrap().into_owned(),
                },
            };
            assert!(matches!(
                client.getattr(&forged).await.unwrap(),
                GETATTR3res::Err(_)
            ));

            // A new snapshot shows within a second, and the folder's time
            // tells the client so.
            let before = mtime(&mut client, &docs).await;
            fs::write(src.join("new.txt"), "new").unwrap();
            backup(&other);
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
            assert!(mtime(&mut client, &docs).await > before);
            assert_eq!(names(&mut client, &docs).await.len(), 3);
            walk(&mut client, "backup/docs/latest/new.txt").await;
        });
    }
}
