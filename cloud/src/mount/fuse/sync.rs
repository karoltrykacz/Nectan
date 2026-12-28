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
        if let Some(r) = self.state().files.remove(&fh.0) {
            info!("Released filehandle. {r:#?}.");
        } else {
            warn!("Filehandle not found. {fh}");
        }
        reply.ok();
    }

    pub(super) fn flush(
        &self,
        _req: &fuser::Request,
        _ino: fuser::INodeNo,
        _fh: fuser::FileHandle,
        _lock_owner: fuser::LockOwner,
        reply: fuser::ReplyEmpty,
    ) {
        reply.ok();
    }

    pub(super) fn fsync(
        &self,
        _req: &fuser::Request,
        _ino: fuser::INodeNo,
        _fh: fuser::FileHandle,
        _datasync: bool,
        reply: fuser::ReplyEmpty,
    ) {
        reply.ok();
    }

    pub(super) fn fsyncdir(
        &self,
        _req: &fuser::Request,
        _ino: fuser::INodeNo,
        _fh: fuser::FileHandle,
        _datasync: bool,
        reply: fuser::ReplyEmpty,
    ) {
        reply.ok();
    }
}
