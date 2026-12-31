use crate::{
    filename::{FileName, PlainText},
    mount::fuse::{Filesystem, anyhow_errno, parse_name},
};
use fuser::{
    Errno, INodeNo, Owner, RenameFlags, ReplyEmpty, Request,
};
use std::ffi::OsStr;
use tracing::{error, trace};

impl Filesystem {
    pub(super) fn rename(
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
        let this = self.clone();
        let name = name.to_owned();
        let newname = newname.to_owned();
        tokio::spawn(async move {
            let (name, newname) =
                match (parse_name(&name), parse_name(&newname)) {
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

            let source = match this.find_child(parent, &name).await {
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
            match this.find_child(newparent, &newname).await {
                Ok(Some(target)) => {
                    if target.node.id == source.node.id && !no_replace
                    {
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

            let destination = match this.node_id(newparent) {
                Ok(id) => id,
                Err(errno) => {
                    reply.error(errno);
                    return;
                }
            };
            let result = async {
                if parent != newparent {
                    this.client
                        .move_node(source.node.id, destination)
                        .await?;
                }
                if name != newname {
                    let newname =
                        FileName::<PlainText>::new(newname)?;
                    this.client
                        .rename_node(&source.node, newname)
                        .await?;
                }
                Ok::<(), anyhow::Error>(())
            }
            .await;

            match result {
                Ok(()) => {
                    trace!("Renamed node.");
                    this.invalidate_node(source.node.id);
                    reply.ok();
                }
                Err(e) => {
                    this.invalidate_node(source.node.id);
                    error!("Failed to rename node {e:#}.");
                    reply.error(anyhow_errno(&e));
                }
            }
        });
    }
}
