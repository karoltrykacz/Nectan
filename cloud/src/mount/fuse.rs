use crate::{
    api::{
        ListDirRequest, ListDirResponse, Node, NodeType,
        versions::FetchLatestVersionRequest,
    },
    client::CloudClient,
    filename::{FileName, NameError, PlainText},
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
use tracing::{debug, warn};
use uuid::Uuid;

const TTL: Duration = Duration::from_secs(1);
const BLOCK_SIZE: u32 = 64 * 1024;

impl From<NodeType> for FileType {
    fn from(t: NodeType) -> Self {
        match t {
            NodeType::File => FileType::RegularFile,
            NodeType::Directory => FileType::Directory,
        }
    }
}

struct NamedNode {
    node: Node,
    name: String,
    ino: INodeNo,
}

struct DirEntry {
    ino: INodeNo,
    kind: FileType,
    name: OsString,
}

#[derive(Clone, Copy)]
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
    directories: HashMap<u64, Vec<DirEntry>>,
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
        let root = client.root_node_id;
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
        fuser::spawn_mount(self, mountpoint, &mnt_cfg())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.runtime.block_on(future)
    }

    fn node_id(&self, ino: INodeNo) -> Result<Uuid, Errno> {
        self.state()
            .ids_by_ino
            .get(&ino)
            .copied()
            .ok_or(Errno::ENOENT)
    }

    fn inode_for_id(&self, id: Uuid) -> INodeNo {
        let mut state = self.state();
        if let Some(ino) = state.inos_by_id.get(&id) {
            return *ino;
        }

        loop {
            let ino = INodeNo(
                self.next_ino.fetch_add(1, Ordering::Relaxed),
            );
            if let std::collections::hash_map::Entry::Vacant(entry) =
                state.ids_by_ino.entry(ino)
            {
                entry.insert(id);
                state.inos_by_id.insert(id, ino);
                return ino;
            }
        }
    }

    fn remember_node(&self, node: Node) -> INodeNo {
        let ino = self.inode_for_id(node.id);
        self.state().nodes.insert(node.id, node);
        ino
    }

    fn invalidate_node(&self, id: Uuid) {
        self.state().nodes.remove(&id);
    }

    fn node(&self, ino: INodeNo) -> Result<Node, Errno> {
        let id = self.node_id(ino)?;
        if let Some(node) = self.state().nodes.get(&id).cloned() {
            return Ok(node);
        }

        let node = self.block_on(self.client.sync_node(id)).map_err(
            |e| {
                warn!("getattr: failed to fetch node {id}: {e:#}");
                anyhow_errno(&e)
            },
        )?;
        self.remember_node(node.clone());
        Ok(node)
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
            if node.deleted_at.is_some() {
                continue;
            }

            let cipher = self
                .block_on(self.client.get_cipher(node.id))
                .map_err(|e| {
                    warn!(
                        "readdir: failed to decrypt key for {}: {e}",
                        node.id
                    );
                    Errno::EIO
                })?;
            let name = node
                .sealed_name
                .open(node.id, &cipher)
                .map_err(|e| {
                    warn!(
                        "readdir: failed to decrypt name for {}: {e}",
                        node.id
                    );
                    Errno::EIO
                })?;
            let name = name.to_string();
            if !is_valid_name(&name) {
                warn!(
                    "readdir: node {} has an invalid exposed name",
                    node.id
                );
                return Err(Errno::EIO);
            }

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

    fn mkdir(
        &self,
        req: &Request,
        parent: INodeNo,
        name: &OsStr,
        _mode: u32,
        _umask: u32,
        _owner: Owner,
        reply: ReplyEntry,
    ) {
        let name = match parse_name(name) {
            Ok(name) => name,
            Err(errno) => {
                reply.error(errno);
                return;
            }
        };
        let parent_id = match self.node_id(parent) {
            Ok(id) => id,
            Err(errno) => {
                reply.error(errno);
                return;
            }
        };

        match self.find_child(parent, &name) {
            Ok(Some(_)) => {
                reply.error(Errno::EEXIST);
                return;
            }
            Err(errno) => {
                reply.error(errno);
                return;
            }
            Ok(None) => {}
        }

        let node = match self
            .block_on(self.client.create_dir(parent_id, name.clone()))
        {
            Ok(node) => node,
            Err(e) => {
                warn!(
                    "mkdir: create_dir returned an error for {name}: {e:#}"
                );
                match self.find_child(parent, &name) {
                    Ok(Some(child))
                        if child.node.node_type
                            == NodeType::Directory =>
                    {
                        child.node
                    }
                    _ => {
                        reply.error(anyhow_errno(&e));
                        return;
                    }
                }
            }
        };
        let ino = self.remember_node(node.clone());
        let attr = self.attr(req, ino, &node);
        reply.entry(&TTL, &attr, generation(&node));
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

    fn rmdir(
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
        if child.node.node_type != NodeType::Directory {
            reply.error(Errno::ENOTDIR);
            return;
        }
        match self.load_dir(child.ino) {
            Ok((_, children)) if !children.is_empty() => {
                reply.error(Errno::ENOTEMPTY);
                return;
            }
            Ok(_) => {}
            Err(errno) => {
                reply.error(errno);
                return;
            }
        }

        match self.block_on(self.client.trash_node(child.node.id)) {
            Ok(()) => {
                self.invalidate_node(child.node.id);
                reply.ok();
            }
            Err(e) => {
                warn!(
                    "rmdir: failed to trash {}: {e:#}",
                    child.node.id
                );
                reply.error(anyhow_errno(&e));
            }
        }
    }

    fn rename(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        newparent: INodeNo,
        newname: &OsStr,
        flags: RenameFlags,
        _owner: Option<Owner>,
        reply: ReplyEmpty,
    ) {
        let (name, newname) =
            match (parse_name(name), parse_name(newname)) {
                (Ok(name), Ok(newname)) => (name, newname),
                (Err(errno), _) | (_, Err(errno)) => {
                    reply.error(errno);
                    return;
                }
            };
        let no_replace = flags == RenameFlags::RENAME_NOREPLACE;
        if !flags.is_empty() && !no_replace {
            reply.error(Errno::ENOSYS);
            return;
        }

        let source = match self.find_child(parent, &name) {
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
        match self.find_child(newparent, &newname) {
            Ok(Some(target)) => {
                if target.node.id == source.node.id && !no_replace {
                    reply.ok();
                } else {
                    reply.error(Errno::EEXIST);
                }
                return;
            }
            Ok(None) => {}
            Err(errno) => {
                reply.error(errno);
                return;
            }
        }

        if parent == newparent && name == newname {
            if no_replace {
                reply.error(Errno::EEXIST);
            } else {
                reply.ok();
            }
            return;
        }

        let destination = match self.node_id(newparent) {
            Ok(id) => id,
            Err(errno) => {
                reply.error(errno);
                return;
            }
        };
        let result = self.block_on(async {
            if parent != newparent {
                self.client
                    .move_node(source.node.id, destination)
                    .await?;
            }
            if name != newname {
                let newname = FileName::<PlainText>::new(newname)?;
                self.client
                    .rename_node(&source.node, newname)
                    .await?;
            }
            Ok::<(), anyhow::Error>(())
        });
        match result {
            Ok(()) => {
                self.invalidate_node(source.node.id);
                reply.ok();
            }
            Err(e) => {
                self.invalidate_node(source.node.id);
                warn!(
                    "rename: failed to move/rename {}: {e:#}",
                    source.node.id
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
                warn!(
                    "read: failed for node {} version {}: {e:#}",
                    file.node_id, file.version_id
                );
                reply.error(anyhow_errno(&e));
            }
        }
    }

    fn flush(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _lock_owner: LockOwner,
        reply: ReplyEmpty,
    ) {
        if self.state().files.contains_key(&fh.0) {
            reply.ok();
        } else {
            reply.error(Errno::EBADF);
        }
    }

    fn release(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        self.state().files.remove(&fh.0);
        reply.ok();
    }

    fn fsync(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _datasync: bool,
        reply: ReplyEmpty,
    ) {
        if self.state().files.contains_key(&fh.0) {
            reply.ok();
        } else {
            reply.error(Errno::EBADF);
        }
    }

    fn opendir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _flags: OpenFlags,
        reply: ReplyOpen,
    ) {
        let (root, children) = match self.load_dir(ino) {
            Ok(dir) => dir,
            Err(errno) => {
                reply.error(errno);
                return;
            }
        };
        let parent = root
            .parent_id
            .map(|id| self.inode_for_id(id))
            .unwrap_or(INodeNo::ROOT);
        let mut entries = Vec::with_capacity(children.len() + 2);
        entries.push(DirEntry {
            ino,
            kind: FileType::Directory,
            name: OsString::from("."),
        });
        entries.push(DirEntry {
            ino: parent,
            kind: FileType::Directory,
            name: OsString::from(".."),
        });
        entries.extend(children.into_iter().map(|child| DirEntry {
            ino: child.ino,
            kind: child.node.node_type.into(),
            name: OsString::from(child.name),
        }));

        let fh = self.next_handle();
        self.state().directories.insert(fh, entries);
        reply.opened(FileHandle(fh), FopenFlags::empty());
    }

    fn readdir(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let state = self.state();
        let Some(entries) = state.directories.get(&fh.0) else {
            reply.error(Errno::EBADF);
            return;
        };
        let Ok(offset) = usize::try_from(offset) else {
            reply.ok();
            return;
        };
        for (index, entry) in entries.iter().skip(offset).enumerate()
        {
            let next_offset =
                offset.saturating_add(index).saturating_add(1) as u64;
            if reply.add(
                entry.ino,
                next_offset,
                entry.kind,
                &entry.name,
            ) {
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        reply: ReplyEmpty,
    ) {
        self.state().directories.remove(&fh.0);
        reply.ok();
    }
}

pub fn mnt_cfg() -> fuser::Config {
    let mut cfg = fuser::Config::default();
    cfg.mount_options = vec![
        fuser::MountOption::FSName("Nectan".into()),
        fuser::MountOption::DefaultPermissions,
        fuser::MountOption::NoAtime,
        fuser::MountOption::AutoUnmount,
    ];
    cfg.acl = fuser::SessionACL::RootAndOwner;
    cfg.n_threads = Some(4);
    cfg.clone_fd = true;
    cfg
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

fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= crate::filename::MAX_FILENAME_LEN
        && name != "."
        && name != ".."
        && !name.contains('/')
}

fn parse_name(name: &OsStr) -> Result<String, Errno> {
    let name = name.to_str().ok_or(Errno::EILSEQ)?;
    if !is_valid_name(name) {
        return Err(
            if name.len() > crate::filename::MAX_FILENAME_LEN {
                Errno::ENAMETOOLONG
            } else {
                Errno::EINVAL
            },
        );
    }
    FileName::<PlainText>::new(name)
        .map(|name| name.to_string())
        .map_err(name_errno)
}

fn name_errno(error: NameError) -> Errno {
    match error {
        NameError::TooLong { .. } => Errno::ENAMETOOLONG,
        NameError::InvalidUtf8(_) => Errno::EILSEQ,
        _ => Errno::EINVAL,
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
