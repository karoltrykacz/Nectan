mod dirs;
mod nodes;
mod notifier;
mod options;
mod rename;
mod sync;

use crate::{
    api::{ListDirRequest, ListDirResponse, Node, NodeType, role::Role},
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
    ffi::OsStr,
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
const MAX_FILES: u32 = 500_000;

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

#[derive(Clone)]
pub struct Filesystem {
    client: Arc<CloudClient>,
    state: Arc<Mutex<State>>,
    next_ino: Arc<AtomicU64>,
    next_handle: Arc<AtomicU64>,
    uid: u32,
    gid: u32,
    drive_id: Uuid,
    root_node_id: Uuid,
    role: Role,
    personal_drive: bool,
}

impl Filesystem {
    pub fn new(client: Arc<CloudClient>) -> Self {
        let root = client.root_node_id();
        let mut filesystem =
            Self::new_for_drive(client, root, root, Role::Owner);
        filesystem.personal_drive = true;
        filesystem
    }

    pub fn new_for_drive(
        client: Arc<CloudClient>,
        drive_id: Uuid,
        root_node_id: Uuid,
        role: Role,
    ) -> Self {
        let mut state = State::default();
        state.ids_by_ino.insert(INodeNo::ROOT, root_node_id);
        state.inos_by_id.insert(root_node_id, INodeNo::ROOT);

        Self {
            client,
            state: Arc::new(Mutex::new(state)),
            next_ino: Arc::new(AtomicU64::new(2)),
            next_handle: Arc::new(AtomicU64::new(1)),
            uid: unsafe { libc::getuid() },
            gid: unsafe { libc::getgid() },
            drive_id,
            root_node_id,
            role,
            personal_drive: false,
        }
    }

    pub fn drive_id(&self) -> Uuid {
        self.drive_id
    }

    pub fn root_node_id(&self) -> Uuid {
        self.root_node_id
    }

    pub fn mount(
        self,
        mountpoint: impl AsRef<Path>,
    ) -> std::io::Result<BackgroundSession> {
        let mount_name = if self.personal_drive {
            self.client.mount_name()
        } else {
            format!("{}-{}", self.client.mount_name(), self.drive_id)
        };
        let read_only = self.read_only();
        fuser::spawn_mount(
            self,
            mountpoint,
            &mount_config(&mount_name, read_only),
        )
    }

    pub(crate) fn clear_state(&self) {
        let mut state = self.state();
        *state = State::default();
        state.ids_by_ino.insert(INodeNo::ROOT, self.root_node_id);
        state.inos_by_id.insert(self.root_node_id, INodeNo::ROOT);
    }

    fn read_only(&self) -> bool {
        matches!(self.role, Role::Viewer | Role::Commenter)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn load_dir(
        &self,
        ino: INodeNo,
    ) -> Result<(Node, Vec<NamedNode>), Errno> {
        let id = self.node_id(ino)?;
        let response = async move {
            debug!("Listing dir.");
            let response: ListDirResponse = self
                .client
                .post("nodes/list_dir", &ListDirRequest { root: id })
                .await?;
            Ok(response)
        }
        .await
        .map_err(|e| {
            warn!("readdir: failed to list directory {id}: {e:#}");
            anyhow_errno(&e)
        })?;

        self.remember_node(response.root.clone());
        let mut children = Vec::new();
        for node in response.children {
            if node.deleted_at.is_some() {
                continue;
            }

            let cipher = self.client.get_cipher(node.id).await?;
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

    async fn find_child(
        &self,
        parent: INodeNo,
        name: &str,
    ) -> Result<Option<NamedNode>, Errno> {
        Ok(self
            .load_dir(parent)
            .await?
            .1
            .into_iter()
            .find(|child| child.name == name))
    }

    fn attr(&self, ino: INodeNo, node: &Node) -> FileAttr {
        FileAttr {
            ino,
            size: node.size,
            blocks: node.size.div_ceil(512),
            atime: SystemTime::UNIX_EPOCH,
            mtime: SystemTime::UNIX_EPOCH,
            ctime: SystemTime::UNIX_EPOCH,
            crtime: SystemTime::UNIX_EPOCH,
            kind: node.node_type.into(),
            perm: perm(node.node_type, self.read_only()),
            uid: self.uid,
            gid: self.gid,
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
    fn init(
        &mut self,
        _req: &Request,
        _config: &mut fuser::KernelConfig,
    ) -> std::io::Result<()> {
        info!("Initialized filesystem.");
        Ok(())
    }

    fn write(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        data: &[u8],
        write_flags: fuser::WriteFlags,
        flags: OpenFlags,
        lock_owner: Option<LockOwner>,
        reply: fuser::ReplyWrite,
    ) {
        let read_only = self.read_only();
        tokio::spawn(async move {
            if read_only {
                reply.error(Errno::EROFS);
            } else {
                error!("Writing not supported.");
                reply.error(Errno::ENOSYS);
            }
        });
    }

    fn interrupt(
        &self,
        _req: &Request,
        unique: fuser::RequestId,
    ) -> Result<(), Errno> {
        Ok(())
    }

    fn forget(&self, _req: &Request, _ino: INodeNo, _nlookup: u64) {}

    fn statfs(
        &self,
        _req: &Request,
        _ino: INodeNo,
        reply: fuser::ReplyStatfs,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            let result = if this.personal_drive {
                this.client.fetch_stats().await
            } else {
                this.client.fetch_stats_for_drive(this.drive_id).await
            };
            let r = match result {
                Ok(r) => r,
                Err(e) => {
                    error!("Failed to fetch {e}.");
                    reply.error(anyhow_errno(&e));
                    return;
                }
            };
            let total_space = r.total_space;
            let free_space = r.avaliable_space.min(r.total_space);

            let block_size = u64::from(BLOCK_SIZE);
            let blocks = total_space / block_size;
            let bfree = free_space / block_size;
            let files = u64::from(MAX_FILES);
            let used_nodes =
                u64::from(r.files) + u64::from(r.directories);
            let ffree = files.saturating_sub(used_nodes);
            let namelen = crate::filename::MAX_FILENAME_LEN as u32;

            reply.statfs(
                blocks, bfree, bfree, files, ffree, BLOCK_SIZE,
                namelen, BLOCK_SIZE,
            );
        });
    }

    // fn batch_forget(&self, req: &Request, nodes: &[ForgetOne]) {
    //
    // }
    fn setxattr(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _name: &OsStr,
        _value: &[u8],
        _flags: fuser::XattrFlags,
        _position: u32,
        _flag: bool,
        reply: ReplyEmpty,
    ) {
        tokio::spawn(async move {
            reply.error(fuser::Errno::ENOSYS);
        });
    }

    // fn tmpfile(
    //     &self,
    //     _req: &Request,
    //     _parent: INodeNo,
    //     _mode: fuser::Mode,
    //     _umask: fuser::Mode,
    //     _flags: fuser::OpenFlags,
    //     _flag: bool,
    //     _owner: fuser::Owner,
    //     _security: &[fuser::SecurityContext<'_>],
    //     reply: fuser::ReplyCreate,
    // ) {
    //     reply.error(fuser::Errno::ENOSYS);
    // }
    //
    // fn tmpfile(
    //     &self,
    //     _req: &Request,
    //     parent: INodeNo,
    //     mode: u32,
    //     umask: u32,
    //     flags: i32,
    //     kill_suid_gid: bool,
    //     _owner: Owner,
    //     reply: fuser::ReplyCreate,
    // ) {
    // }
    //
    // fn create(
    //     &self,
    //     _req: &Request,
    //     parent: INodeNo,
    //     name: &OsStr,
    //     mode: u32,
    //     umask: u32,
    //     flags: i32,
    //     kill_suid_gid: bool,
    //     _owner: Owner,
    //     reply: fuser::ReplyCreate,
    // ) {
    //     error!("Create not implemented.");
    //     reply.error(Errno::ENOSYS);
    // }
    //
    // fn copy_file_range(
    //     &self,
    //     _req: &Request,
    //     ino_in: INodeNo,
    //     fh_in: FileHandle,
    //     offset_in: u64,
    //     ino_out: INodeNo,
    //     fh_out: FileHandle,
    //     offset_out: u64,
    //     len: u64,
    //     flags: fuser::CopyFileRangeFlags,
    //     reply: fuser::ReplyWrite,
    // ) {
    // }
    //
    // fn lseek(
    //     &self,
    //     _req: &Request,
    //     ino: INodeNo,
    //     fh: FileHandle,
    //     offset: i64,
    //     whence: i32,
    //     reply: fuser::ReplyLseek,
    // ) {
    //     warn!("Lseek not implemented.");
    //     reply.error(Errno::ENOSYS);
    // }

    fn lookup(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        reply: ReplyEntry,
    ) {
        let this = self.clone();
        let name = name.to_owned();
        tokio::spawn(async move {
            let name = match parse_name(&name) {
                Ok(name) => name,
                Err(errno) => {
                    reply.error(errno);
                    return;
                }
            };

            match this.find_child(parent, &name).await {
                Ok(Some(child)) => {
                    let attr = this.attr(child.ino, &child.node);
                    reply.entry(&TTL, &attr, generation(&child.node));
                }
                Ok(None) => reply.error(Errno::ENOENT),
                Err(errno) => reply.error(errno),
            }
        });
    }

    fn getattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: Option<FileHandle>,
        reply: ReplyAttr,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            match this.node(ino).await {
                Ok(node) => reply.attr(&TTL, &this.attr(ino, &node)),
                Err(errno) => reply.error(errno),
            }
        });
    }

    fn unlink(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        reply: ReplyEmpty,
    ) {
        let this = self.clone();
        let name = name.to_owned();
        tokio::spawn(async move {
            let name = match parse_name(&name) {
                Ok(name) => name,
                Err(errno) => {
                    reply.error(errno);
                    return;
                }
            };
            let child = match this.find_child(parent, &name).await {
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

            match this.client.trash_node(child.node.id).await {
                Ok(()) => {
                    this.invalidate_node(child.node.id);
                    reply.ok();
                }
                Err(e) => {
                    warn!("Failed to trash {}: {e:#}", child.node.id);
                    reply.error(anyhow_errno(&e));
                }
            }
        });
    }

    fn open(
        &self,
        _req: &Request,
        ino: INodeNo,
        _flags: OpenFlags,
        _kill_suid_gid: bool,
        reply: ReplyOpen,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            let node = match this.node(ino).await {
                Ok(node) => node,
                Err(errno) => {
                    reply.error(errno);
                    return;
                }
            };

            match this.client.fetch_latest_version(node.id).await {
                Ok(version) => {
                    let fh = this.next_handle();
                    this.state().files.insert(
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
        });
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
        let this = self.clone();
        tokio::spawn(async move {
            let file = this.state().files.get(&fh.0).copied();
            let Some(file) = file else {
                error!("Read failed. File not found.");
                reply.error(Errno::EBADF);
                return;
            };
            let result = this
                .client
                .read(
                    file.node_id,
                    file.version_id,
                    offset,
                    size.into(),
                )
                .await;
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
        });
    }

    fn mkdir(
        &self,
        req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: fuser::Mode,
        umask: fuser::Mode,
        owner: Owner,
        _security_contexts: &[fuser::SecurityContext<'_>],
        reply: ReplyEntry,
    ) {
        Filesystem::mkdir(
            self, req, parent, name, mode, umask, owner, reply,
        );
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
            KmsError::KeyCorrupted | KmsError::Internal(_) => {
                Errno::EIO
            }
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
