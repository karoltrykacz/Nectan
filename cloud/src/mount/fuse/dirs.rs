use crate::{
    api::NodeType,
    mount::fuse::{
        Filesystem, TTL, anyhow_errno, generation, parse_name,
        try_reply,
    },
};
use fuser::{
    Errno, FileHandle, FileType, FopenFlags, INodeNo, OpenFlags,
    Owner, ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen,
    Request,
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
};
use tracing::{debug, error, trace};

#[derive(Clone)]
pub struct DirEntry {
    pub ino: INodeNo,
    pub kind: FileType,
    pub name: OsString,
}

#[derive(Default)]
pub struct Directories(HashMap<u64, Vec<DirEntry>>);

impl Directories {
    pub fn get_owned(
        &self,
        fh: impl Into<u64>,
    ) -> Option<Vec<DirEntry>> {
        self.0.get(&fh.into()).cloned()
    }

    pub fn insert(&mut self, fh: u64, entries: Vec<DirEntry>) {
        self.0.insert(fh, entries);
    }

    pub fn remove(&mut self, fh: u64) {
        self.0.remove(&fh);
    }
}

impl Filesystem {
    pub(super) fn opendir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _flags: OpenFlags,
        reply: ReplyOpen,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            let (root, children) =
                try_reply!(this.load_dir(ino).await, reply);
            let parent = root
                .parent_id
                .map(|id| this.inode_for_id(id))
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
            entries.extend(children.into_iter().map(|child| {
                DirEntry {
                    ino: child.ino,
                    kind: child.node.node_type.into(),
                    name: OsString::from(child.name),
                }
            }));
            let fh = this.next_handle();
            this.state().directories.insert(fh, entries);
            reply.opened(FileHandle(fh), FopenFlags::empty());
        });
    }

    pub(super) fn readdir(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            let entries = this.state().directories.get_owned(fh);
            let Some(entries) = entries else {
                reply.error(Errno::EBADF);
                return;
            };

            let Ok(offset) = usize::try_from(offset) else {
                reply.ok();
                return;
            };
            for (index, entry) in
                entries.iter().skip(offset).enumerate()
            {
                let next_offset =
                    offset.saturating_add(index).saturating_add(1)
                        as u64;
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
        });
    }

    pub(super) fn rmdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        reply: ReplyEmpty,
    ) {
        let this = self.clone();
        let name = name.to_owned();
        tokio::spawn(async move {
            let name = try_reply!(parse_name(&name), reply);
            let Some(child) = try_reply!(
                this.find_child(parent, &name).await,
                reply
            ) else {
                reply.error(Errno::ENOENT);
                return;
            };

            if child.node.node_type != NodeType::Directory {
                reply.error(Errno::ENOTDIR);
                return;
            }

            let (_, children) =
                try_reply!(this.load_dir(child.ino).await, reply);
            if !children.is_empty() {
                reply.error(Errno::ENOTEMPTY);
                return;
            }

            match this.client.trash_node(child.node.id).await {
                Ok(()) => {
                    trace!("Trashed node [{}].", child.node.id);
                    this.invalidate_node(child.node.id);
                    reply.ok();
                }
                Err(e) => {
                    error!(
                        "Failed to trash node [{}] {e:#}.",
                        child.node.id
                    );
                    reply.error(anyhow_errno(&e));
                }
            }
            debug!("Removed directory [{name}]");
        });
    }

    pub(super) fn mkdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        _mode: fuser::Mode,
        _umask: fuser::Mode,
        _owner: Owner,
        reply: ReplyEntry,
    ) {
        let this = self.clone();
        let name = name.to_owned();
        tokio::spawn(async move {
            let name = try_reply!(parse_name(&name), reply);
            let parent_id = try_reply!(this.node_id(parent), reply);

            if let Some(existing) = try_reply!(
                this.find_child(parent, &name).await,
                reply
            ) {
                error!("Directory already exists {existing:#?}.");
                reply.error(Errno::EEXIST);
                return;
            }

            let node = match this
                .client
                .create_dir(parent_id, name.clone())
                .await
            {
                Ok(node) => node,
                Err(e) => {
                    error!("Failed to create dir [{name}] {e:#}.");
                    match this.find_child(parent, &name).await {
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
            let ino = this.remember_node(node.clone());
            let attr = this.attr(ino, &node);

            debug!("Created new directory [{name}]");
            reply.entry(&TTL, &attr, generation(&node));
        });
    }
}
