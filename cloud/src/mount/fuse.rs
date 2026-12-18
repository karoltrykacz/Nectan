// use crate::{
//     api::{Node, NodeType},
//     crypto::SEALED_KEY_LEN,
//     events::PostcardBytes,
// };
// use ed25519_dalek::{SECRET_KEY_LENGTH, VerifyingKey};
// use fuser::{
//     BsdFileFlags, CopyFileRangeFlags, Errno, FileAttr, FileHandle,
//     Generation, INodeNo, Owner, ReplyAttr, ReplyData, ReplyEntry,
//     ReplyStatx, ReplyWrite, Request, StatxMask, TimeOrNow,
// };
// use std::{
//     collections::HashMap,
//     ffi::OsStr,
//     path::Path,
//     sync::atomic::{AtomicU64, Ordering},
//     time::{Duration, SystemTime},
// };
// use tracing::{error, info, warn};
// use uuid::Uuid;
//
// impl From<NodeType> for fuser::FileType {
//     fn from(t: NodeType) -> Self {
//         match t {
//             NodeType::File => fuser::FileType::RegularFile,
//             NodeType::Directory => fuser::FileType::Directory,
//         }
//     }
// }
//
// pub struct Filesystem {
//     db: Database,
// }
//
// impl Filesystem {
//     pub fn new() -> anyhow::Result<Self> {
//         let db = Database::new_mem()?;
//         Ok(Self { db })
//     }
// }
//
// impl fuser::Filesystem for Filesystem {
//     /// Look up a directory entry by name and get its attributes.
//     fn lookup(
//         &self,
//         req: &Request,
//         parent: INodeNo,
//         name: &OsStr,
//         reply: ReplyEntry,
//     ) {
//         let Some(name) = name.to_str() else {
//             error!("[lookup] Non UTF8 names are not supported.");
//             reply.error(Errno::ENOENT);
//             return;
//         };
//
//         let uid =
//             req.uid().unwrap_or_else(|| unsafe { libc::getuid() });
//         let gid =
//             req.gid().unwrap_or_else(|| unsafe { libc::getgid() });
//
//         let parent_uuid: Uuid = match self
//             .db
//             .get_node_id_by_ino(u64::from(parent))
//         {
//             Ok(Some(id)) => id,
//             Ok(None) => {
//                 reply.error(Errno::ENOENT);
//                 return;
//             }
//             Err(err) => {
//                 warn!(
//                     "[lookup] failed resolving parent inode {parent:?}: {err:#}"
//                 );
//                 reply.error(Errno::EIO);
//                 return;
//             }
//         };
//
//         let node = match self
//             .db
//             .find_child_by_name(&parent_uuid, name)
//         {
//             Ok(Some(n)) => n,
//             Ok(None) => {
//                 reply.error(Errno::ENOENT);
//                 return;
//             }
//             Err(err) => {
//                 warn!(
//                     "[lookup] DB query failed for {name:?}: {err:#}"
//                 );
//                 reply.error(Errno::EIO);
//                 return;
//             }
//         };
//
//         let size = node.size;
//         let perm = match node.node_type {
//             NodeType::Directory => 0o755,
//             NodeType::File => 0o644,
//         };
//         let child_ino = match self.db.get_or_create_inode(&node.id) {
//             Ok(ino) => ino,
//             Err(err) => {
//                 warn!(
//                     "[lookup] failed getting/creating inode for {}: {err:#}",
//                     node.id
//                 );
//                 reply.error(Errno::EIO);
//                 return;
//             }
//         };
//
//         let attr = FileAttr {
//             ino: INodeNo(child_ino),
//             size,
//             blocks: size.div_ceil(512),
//             atime: SystemTime::now(),
//             mtime: SystemTime::UNIX_EPOCH,
//             ctime: SystemTime::UNIX_EPOCH,
//             crtime: SystemTime::UNIX_EPOCH,
//             kind: fuser::FileType::Directory,
//             perm,
//             uid,
//             gid,
//             nlink: 1,
//             rdev: 0,
//             blksize: 65536,
//             flags: 0,
//         };
//         reply.entry(&Duration::ZERO, &attr, Generation(0));
//     }
//
//     /// Get file attributes.
//     fn getattr(
//         &self,
//         req: &Request,
//         ino: INodeNo,
//         fh: Option<FileHandle>,
//         reply: ReplyAttr,
//     ) {
//         // info!("getattr(ino: {ino:#x?}, fh: {fh:#x?})");
//         // let uid =
//         //     req.uid().unwrap_or_else(|| unsafe { libc::getuid() });
//         // let gid =
//         //     req.gid().unwrap_or_else(|| unsafe { libc::getgid() });
//         // let lock = self.tree.read().unwrap();
//         //
//         // let Some(node) = lock.nodes.get(&ino) else {
//         //     reply.error(Errno::ENOENT);
//         //     warn!("Node {ino} not found.");
//         //     return;
//         // };
//         //
//         // let size = node.size;
//         // let attr = FileAttr {
//         //     ino,
//         //     size,
//         //     blocks: size.div_ceil(512),
//         //     atime: SystemTime::now(),
//         //     mtime: SystemTime::UNIX_EPOCH,
//         //     ctime: SystemTime::UNIX_EPOCH,
//         //     crtime: SystemTime::UNIX_EPOCH,
//         //     kind: node.kind.into(),
//         //     perm: perm(node.kind),
//         //     uid,
//         //     gid,
//         //     nlink: 1,
//         //     rdev: 0,
//         //     blksize: 65536,
//         //     flags: 0,
//         // };
//         // drop(lock);
//         // reply.attr(&Duration::ZERO, &attr);
//     }
//
//     /// Create a directory.
//     fn mkdir(
//         &self,
//         req: &Request,
//         parent: INodeNo,
//         name: &OsStr,
//         _mode: u32,
//         _umask: u32,
//         _owner: Owner,
//         reply: ReplyEntry,
//     ) {
//         let Some(name) = name.to_str() else {
//             error!("Name contains non UTF8 characters.");
//             reply.error(Errno::EILSEQ);
//             return;
//         };
//
//         info!("mkdir(parent: {parent:#x?}, name: {name:?}");
//
//         let uid =
//             req.uid().unwrap_or_else(|| unsafe { libc::getuid() });
//         let gid =
//             req.gid().unwrap_or_else(|| unsafe { libc::getgid() });
//
//         let Ok(Some(parent_uuid)) =
//             self.db.get_node_id_by_ino(parent.0)
//         else {
//             error!("Parent not found.");
//             reply.error(Errno::ENOENT);
//             return;
//         };
//
//         let node = Node {
//             id: uuid::Uuid::new_v4(),
//             parent_id: Some(parent_uuid),
//             node_type: NodeType::Directory,
//             sealed_key: [0u8; SEALED_KEY_LEN],
//             sealed_name: name.as_bytes().to_vec(),
//             size: 0,
//             owner: VerifyingKey::default(),
//             epoch: 0,
//             deleted_at: None,
//         };
//         let Ok(ino) = self.db.insert_node(&node) else {
//             reply.error(Errno::EIO);
//             return;
//         };
//
//         let attr = FileAttr {
//             ino: INodeNo(ino),
//             atime: SystemTime::now(),
//             mtime: SystemTime::now(),
//             ctime: SystemTime::now(),
//             crtime: SystemTime::now(),
//             kind: fuser::FileType::Directory,
//             perm: perm(NodeType::Directory),
//             uid,
//             gid,
//             nlink: 2,
//             rdev: 0,
//             size: 0,
//             blocks: 0,
//             blksize: 65536,
//             flags: 0,
//         };
//
//         reply.entry(&Duration::ZERO, &attr, Generation(0));
//         info!("Created new directory! {name}");
//     }
//
//     fn copy_file_range(
//         &self,
//         _req: &Request,
//         ino_in: INodeNo,
//         fh_in: FileHandle,
//         offset_in: u64,
//         ino_out: INodeNo,
//         fh_out: FileHandle,
//         offset_out: u64,
//         len: u64,
//         flags: CopyFileRangeFlags,
//         reply: ReplyWrite,
//     ) {
//         // Copy the file on server
//         warn!(
//             "[Not Implemented] copy_file_range(ino_in: {ino_in:#x?}, fh_in: {fh_in}, \
//             offset_in: {offset_in}, ino_out: {ino_out:#x?}, fh_out: {fh_out}, \
//             offset_out: {offset_out}, len: {len}, flags: {flags:?})"
//         );
//         reply.error(Errno::ENOSYS);
//     }
// }
//
// fn mnt_cfg() -> fuser::Config {
//     let mut cfg = fuser::Config::default();
//     cfg.mount_options = vec![
//         fuser::MountOption::FSName("Nectan".into()),
//         fuser::MountOption::DefaultPermissions,
//         fuser::MountOption::NoAtime,
//         fuser::MountOption::AutoUnmount,
//     ];
//     cfg.acl = fuser::SessionACL::RootAndOwner;
//     cfg.n_threads = Some(8);
//     cfg.clone_fd = true;
//     cfg
// }
//
// static NEXT_INO: AtomicU64 = AtomicU64::new(2);
//
// fn alloc_ino() -> u64 {
//     let ino = NEXT_INO.fetch_add(1, Ordering::Relaxed);
//     info!("Allocated ino {ino}");
//     ino
// }
//
// fn perm(kind: NodeType) -> u16 {
//     match kind {
//         NodeType::Directory => 0o755,
//         NodeType::File => 0o644,
//     }
// }
