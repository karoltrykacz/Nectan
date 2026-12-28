use crate::{
    api::Node,
    filename::{FileName, PlainText},
    mount::fuse::{Filesystem, anyhow_errno, parse_name},
};
use fuser::{
    Errno, FileHandle, INodeNo, LockOwner, OpenFlags, Owner,
    RenameFlags, ReplyEmpty, Request,
};
use std::{ffi::OsStr, sync::atomic::Ordering};
use tracing::{error, info, trace, warn};
use uuid::Uuid;

#[derive(Debug)]
pub struct NamedNode {
    pub node: Node,
    pub name: String,
    pub ino: INodeNo,
}

impl Filesystem {
    pub(super) fn node_id(
        &self,
        ino: INodeNo,
    ) -> Result<Uuid, Errno> {
        self.state()
            .ids_by_ino
            .get(&ino)
            .copied()
            .ok_or(Errno::ENOENT)
    }

    pub fn inode_for_id(&self, id: Uuid) -> INodeNo {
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

    pub fn remember_node(&self, node: Node) -> INodeNo {
        let ino = self.inode_for_id(node.id);
        self.state().nodes.insert(node.id, node);
        ino
    }

    pub fn invalidate_node(&self, id: Uuid) {
        self.state().nodes.remove(&id);
    }

    pub fn node(&self, ino: INodeNo) -> Result<Node, Errno> {
        let id = self.node_id(ino)?;
        if let Some(node) = self.state().nodes.get(&id).cloned() {
            return Ok(node);
        }
        let node = self.block_on(self.client.sync_node(id)).map_err(
            |e| {
                error!("Failed to fetch node {e:#}");
                anyhow_errno(&e)
            },
        )?;
        trace!("Synced node.");
        self.remember_node(node.clone());
        Ok(node)
    }
}
