mod dirs;
mod nodes;
mod notifier;
mod options;
mod rename;
mod sync;

use crate::{
    api::{ListDirRequest, ListDirResponse, Node, NodeType},
    client::{CloudClient, kms::KmsError},
    filename::{FileName, NameError, PlainText},
    mount::fuse::{
        dirs::Directories, nodes::NamedNode, options::mount_config,
    },
};
use fuser::{
    BackgroundSession, Errno, FileAttr, FileHandle, FileType,
    FopenFlags, Generation, INodeNo, LockOwner, OpenFlags, Owner,
    RenameFlags, ReplyAttr, ReplyData, ReplyDirectory, ReplyEmpty,
    ReplyEntry, ReplyOpen, Request,
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    future::Future,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

pub(super) const TTL: Duration = Duration::from_secs(60);
const BLOCK_SIZE: u32 = 64 * 1024;

#[derive(Debug, Clone, Copy)]
struct OpenFile {
    node_id: Uuid,
    version_id: Uuid,
}

#[derive(Default)]
struct State {
    ids_by_ino: HashMap<INodeNo, Uuid>,
    inos_by_id: HashMap<Uuid, INodeNo>,
    nodes: HashMap<Uuid, Node>,
    files: HashMap<u64, OpenFile>,
    directories: Directories,
}

pub struct Filesystem {
    client: Arc<CloudClient>,
    runtime: tokio::runtime::Handle,
    state: Mutex<State>,
    next_ino: AtomicU64,
    next_handle: AtomicU64,
}

impl Filesystem {
    pub fn new(client: Arc<CloudClient>) -> Self {
        let root = client.root_node_id();
        let mut state = State::default();
        state.ids_by_ino.insert(INodeNo::ROOT, root);
        state.inos_by_id.insert(root, INodeNo::ROOT);

        Self {
            client,
            runtime: tokio::runtime::Handle::current(),
            state: Mutex::new(state),
            next_ino: AtomicU64::new(2),
            next_handle: AtomicU64::new(1),
        }
    }

    pub fn mount(
        self,
        mountpoint: impl AsRef<Path>,
    ) -> std::io::Result<BackgroundSession> {
        let mount_name = self.client.mount_name();
        fuser::spawn_mount(
            self,
            mountpoint,
            &mount_config(&mount_name),
        )
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }

    fn load_dir(
        &self,
        ino: INodeNo,
    ) -> Result<(Node, Vec<NamedNode>), Errno> {
        let id = self.node_id(ino)?;
        let response = self
            .block_on({
                let this = &self.client;
                async move {
                    debug!("Listing dir.");
                    let r: ListDirResponse = this
                        .post(
                            "nodes/list_dir",
                            &ListDirRequest { root: id },
                        )
                        .await?;
                    Ok(r)
                }
            })
            .map_err(|e| {
                warn!(
                    "readdir: failed to list directory {id}: {e:#}"
                );
                anyhow_errno(&e)
            })?;

        self.remember_node(response.root.clone());
        let mut children = Vec::new();
        for node in response.children {
            // Skip trashed nodes.
            if node.deleted_at.is_some() {
                continue;
            }

            let cipher =
                self.block_on(self.client.get_cipher(node.id))?;

            let name = node
                .sealed_name
                .open(node.id, &cipher)
                .unwrap_or_default()
                .to_string();

            let child_ino = self.remember_node(node.clone());

            children.push(NamedNode {
                node,
                name,
                ino: child_ino,
            });
        }
        children.sort_by(|a, b| a.name.cmp(&b.name));
        Ok((response.root, children))
    }

    fn find_child(
        &self,
        parent: INodeNo,
        name: &str,
    ) -> Result<Option<NamedNode>, Errno> {
        Ok(self
            .load_dir(parent)?
            .1
            .into_iter()
            .find(|child| child.name == name))
    }

    fn attr(
        &self,
        req: &Request,
        ino: INodeNo,
        node: &Node,
    ) -> FileAttr {
        let uid =
            req.uid().unwrap_or_else(|| unsafe { libc::getuid() });
        let gid =
            req.gid().unwrap_or_else(|| unsafe { libc::getgid() });

        FileAttr {
            ino,
            size: node.size,
            blocks: node.size.div_ceil(512),
            atime: SystemTime::UNIX_EPOCH,
            mtime: SystemTime::UNIX_EPOCH,
            ctime: SystemTime::UNIX_EPOCH,
            crtime: SystemTime::UNIX_EPOCH,
            kind: node.node_type.into(),
            perm: perm(node.node_type),
            uid,
            gid,
            nlink: if node.node_type == NodeType::Directory {
                2
            } else {
                1
            },
            rdev: 0,
            blksize: BLOCK_SIZE,
            flags: 0,
        }
    }

    fn next_handle(&self) -> u64 {
        self.next_handle.fetch_add(1, Ordering::Relaxed)
    }
}

impl fuser::Filesystem for Filesystem {
    fn lookup(
        &self,
        req: &Request,
        parent: INodeNo,
        name: &OsStr,
        reply: ReplyEntry,
    ) {
        let name = match parse_name(name) {
            Ok(name) => name,
            Err(errno) => {
                reply.error(errno);
                return;
            }
        };

        match self.find_child(parent, &name) {
            Ok(Some(child)) => {
                let attr = self.attr(req, child.ino, &child.node);
                reply.entry(&TTL, &attr, generation(&child.node));
            }
            Ok(None) => reply.error(Errno::ENOENT),
            Err(errno) => reply.error(errno),
        }
    }

    fn getattr(
        &self,
        req: &Request,
        ino: INodeNo,
        _fh: Option<FileHandle>,
        reply: ReplyAttr,
    ) {
        match self.node(ino) {
            Ok(node) => reply.attr(&TTL, &self.attr(req, ino, &node)),
            Err(errno) => reply.error(errno),
        }
    }

    fn unlink(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        reply: ReplyEmpty,
    ) {
        let name = match parse_name(name) {
            Ok(name) => name,
            Err(errno) => {
                reply.error(errno);
                return;
            }
        };
        let child = match self.find_child(parent, &name) {
            Ok(Some(child)) => child,
            Ok(None) => {
                reply.error(Errno::ENOENT);
                return;
            }
            Err(errno) => {
                reply.error(errno);
                return;
            }
        };
        if child.node.node_type != NodeType::File {
            reply.error(Errno::EISDIR);
            return;
        }

        match self.block_on(self.client.trash_node(child.node.id)) {
            Ok(()) => {
                self.invalidate_node(child.node.id);
                reply.ok();
            }
            Err(e) => {
                warn!(
                    "unlink: failed to trash {}: {e:#}",
                    child.node.id
                );
                reply.error(anyhow_errno(&e));
            }
        }
    }

    fn open(
        &self,
        _req: &Request,
        ino: INodeNo,
        _flags: OpenFlags,
        _kill_suid_gid: bool,
        reply: ReplyOpen,
    ) {
        let node = match self.node(ino) {
            Ok(node) => node,
            Err(errno) => {
                reply.error(errno);
                return;
            }
        };

        let result = self.block_on(async {
            self.client.fetch_latest_version(node.id).await
        });

        match result {
            Ok(version) => {
                let fh = self.next_handle();
                self.state().files.insert(
                    fh,
                    OpenFile {
                        node_id: node.id,
                        version_id: version.version_id,
                    },
                );
                reply.opened(FileHandle(fh), FopenFlags::empty());
            }
            Err(e) => {
                warn!(
                    "open: failed to fetch latest version for {}: {e:#}",
                    node.id
                );
                reply.error(anyhow_errno(&e));
            }
        }
    }

    fn read(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyData,
    ) {
        let file = self.state().files.get(&fh.0).copied();
        let Some(file) = file else {
            error!("Read failed. File not found.");
            reply.error(Errno::EBADF);
            return;
        };
        let result = self.block_on(self.client.read(
            file.node_id,
            file.version_id,
            offset,
            size.into(),
        ));
        match result {
            Ok(data) => reply.data(&data),
            Err(e) => {
                error!(
                    "Read failed. Node {}, version {}. {e:#}",
                    file.node_id, file.version_id
                );
                reply.error(anyhow_errno(&e));
            }
        }
    }

    fn opendir(
        &self,
        req: &Request,
        ino: INodeNo,
        flags: OpenFlags,
        reply: ReplyOpen,
    ) {
        Filesystem::opendir(self, req, ino, flags, reply);
    }

    fn readdir(
        &self,
        req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        reply: ReplyDirectory,
    ) {
        Filesystem::readdir(self, req, ino, fh, offset, reply);
    }

    fn rmdir(
        &self,
        req: &Request,
        parent: INodeNo,
        name: &OsStr,
        reply: ReplyEmpty,
    ) {
        Filesystem::rmdir(self, req, parent, name, reply);
    }

    fn mkdir(
        &self,
        req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: u32,
        umask: u32,
        owner: Owner,
        reply: ReplyEntry,
    ) {
        Filesystem::mkdir(
            self, req, parent, name, mode, umask, owner, reply,
        );
    }

    fn rename(
        &self,
        req: &Request,
        parent: INodeNo,
        name: &OsStr,
        newparent: INodeNo,
        newname: &OsStr,
        flags: RenameFlags,
        owner: Option<Owner>,
        reply: ReplyEmpty,
    ) {
        Filesystem::rename(
            self, req, parent, name, newparent, newname, flags,
            owner, reply,
        );
    }

    fn release(
        &self,
        req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        flags: OpenFlags,
        lock_owner: Option<LockOwner>,
        flush: bool,
        reply: ReplyEmpty,
    ) {
        Filesystem::release(
            self, req, ino, fh, flags, lock_owner, flush, reply,
        );
    }

    fn flush(
        &self,
        req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        lock_owner: LockOwner,
        reply: ReplyEmpty,
    ) {
        Filesystem::flush(self, req, ino, fh, lock_owner, reply);
    }

    fn fsync(
        &self,
        req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        datasync: bool,
        reply: ReplyEmpty,
    ) {
        Filesystem::fsync(self, req, ino, fh, datasync, reply);
    }

    fn fsyncdir(
        &self,
        req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        datasync: bool,
        reply: ReplyEmpty,
    ) {
        Filesystem::fsyncdir(self, req, ino, fh, datasync, reply);
    }
}

fn generation(node: &Node) -> Generation {
    Generation(node.epoch.max(0) as u64)
}

fn perm(kind: NodeType) -> u16 {
    match kind {
        NodeType::Directory => 0o755,
        NodeType::File => 0o644,
    }
}

fn parse_name(name: &OsStr) -> Result<String, Errno> {
    Ok(FileName::<PlainText>::new(name)?.to_string())
}

impl From<NameError> for Errno {
    fn from(error: NameError) -> Self {
        match error {
            NameError::Empty => Errno::EINVAL,
            NameError::TooLong { .. } => Errno::ENAMETOOLONG,
            NameError::InvalidUtf8(_) => Errno::EILSEQ,
            NameError::NotPortable => Errno::EINVAL,
            NameError::TooShort { .. } => Errno::EIO,
            NameError::Decryption => Errno::EIO,
        }
    }
}

impl From<NodeType> for FileType {
    fn from(t: NodeType) -> Self {
        match t {
            NodeType::File => FileType::RegularFile,
            NodeType::Directory => FileType::Directory,
        }
    }
}

impl From<KmsError> for Errno {
    fn from(error: KmsError) -> Self {
        match error {
            KmsError::NotFound => Errno::ENOENT,
            KmsError::KeyCorrupted | KmsError::Internal => Errno::EIO,
        }
    }
}

fn anyhow_errno(error: &anyhow::Error) -> Errno {
    for cause in error.chain() {
        if let Some(e) = cause.downcast_ref::<reqwest::Error>()
            && let Some(status) = e.status()
        {
            return match status {
                reqwest::StatusCode::NOT_FOUND => Errno::ENOENT,
                reqwest::StatusCode::UNAUTHORIZED
                | reqwest::StatusCode::FORBIDDEN => Errno::EACCES,
                reqwest::StatusCode::CONFLICT => Errno::EEXIST,
                reqwest::StatusCode::BAD_REQUEST => Errno::EINVAL,
                _ => Errno::EIO,
            };
        }
        if let Some(e) = cause.downcast_ref::<std::io::Error>() {
            return e.kind().into();
        }
    }
    Errno::EIO
}

macro_rules! try_reply {
    ($expr:expr, $reply:ident) => {
        match $expr {
            Ok(value) => value,
            Err(error) => {
                $reply.error(error.into());
                return;
            }
        }
    };
}
pub(super) use try_reply;
