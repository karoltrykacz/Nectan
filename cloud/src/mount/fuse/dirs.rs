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
use tracing::{debug, error, info, trace, warn};

#[derive(Clone)]
pub struct DirEntry {
    pub ino: INodeNo,
    pub kind: FileType,
    pub name: OsString,
}

#[derive(Default)]
pub struct Directories(HashMap<u64, Vec<DirEntry>>);

impl Directories {
    pub fn get(&self, fh: impl Into<u64>) -> Option<&Vec<DirEntry>> {
        let fh = fh.into();
        self.0.get(&fh)
    }

    pub fn get_owned(
        &self,
        fh: impl Into<u64>,
    ) -> Option<Vec<DirEntry>> {
        let fh = fh.into();
        self.0.get(&fh).map(|entires| entires.to_vec())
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
        let (root, children) = try_reply!(self.load_dir(ino), reply);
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
        reply.opened(FileHandle(fh), FopenFlags::empty());
    }

    pub(super) fn readdir(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let state = self.state();
        let Some(entries) = state.directories.get(fh) else {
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

    pub(super) fn rmdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        reply: ReplyEmpty,
    ) {
        let name = try_reply!(parse_name(name), reply);

        let Some(child) =
            try_reply!(self.find_child(parent, &name), reply)
        else {
            reply.error(Errno::ENOENT);
            return;
        };

        if child.node.node_type != NodeType::Directory {
            reply.error(Errno::ENOTDIR);
            return;
        }

        // TODO just check if its empty
        let (_, children) =
            try_reply!(self.load_dir(child.ino), reply);

        if !children.is_empty() {
            reply.error(Errno::ENOTEMPTY);
            return;
        }

        match self.block_on(self.client.trash_node(child.node.id)) {
            Ok(()) => {
                trace!("Trashed node [{}].", child.node.id);
                self.invalidate_node(child.node.id);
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
    }

    pub(super) fn mkdir(
        &self,
        req: &Request,
        parent: INodeNo,
        name: &OsStr,
        _mode: u32,
        _umask: u32,
        _owner: Owner,
        reply: ReplyEntry,
    ) {
        let name = try_reply!(parse_name(name), reply);
        let parent_id = try_reply!(self.node_id(parent), reply);

        if let Some(r) =
            try_reply!(self.find_child(parent, &name), reply)
        {
            error!("Directory already exisits {r:#?}.");
            reply.error(Errno::EEXIST);
            return;
        }

        let node = match self
            .block_on(self.client.create_dir(parent_id, name.clone()))
        {
            Ok(node) => node,
            Err(e) => {
                error!("Failed to create dir [{name}] {e:#}.");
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

        debug!("Created new directory [{name}]");
        reply.entry(&TTL, &attr, generation(&node));
    }
}
