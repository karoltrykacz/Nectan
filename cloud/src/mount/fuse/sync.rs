use crate::mount::fuse::Filesystem;
use fuser::{
    FileHandle, INodeNo, LockOwner, OpenFlags, ReplyEmpty, Request,
};
use tracing::{info, warn};

impl Filesystem {
    pub(super) fn release(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        let this = self.clone();
        tokio::spawn(async move {
            if let Some(r) = this.state().files.remove(&fh.0) {
                info!("Released filehandle. {r:#?}.");
            } else {
                warn!("Filehandle not found. {fh}");
            }
            this.state().directories.remove(fh.0);
            reply.ok();
        });
    }

    pub(super) fn flush(
        &self,
        _req: &fuser::Request,
        _ino: fuser::INodeNo,
        _fh: fuser::FileHandle,
        _lock_owner: fuser::LockOwner,
        reply: fuser::ReplyEmpty,
    ) {
        tokio::spawn(async move {
            reply.ok();
        });
    }

    pub(super) fn fsync(
        &self,
        _req: &fuser::Request,
        _ino: fuser::INodeNo,
        _fh: fuser::FileHandle,
        _datasync: bool,
        reply: fuser::ReplyEmpty,
    ) {
        tokio::spawn(async move {
            reply.ok();
        });
    }

    pub(super) fn fsyncdir(
        &self,
        _req: &fuser::Request,
        _ino: fuser::INodeNo,
        _fh: fuser::FileHandle,
        _datasync: bool,
        reply: fuser::ReplyEmpty,
    ) {
        tokio::spawn(async move {
            reply.ok();
        });
    }
}
