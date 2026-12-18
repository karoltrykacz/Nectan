// use anyhow::{Context, Result, bail};
// use ed25519_dalek::VerifyingKey;
// use rusqlite::{
//     Connection, OptionalExtension, Row, params, types::Type,
// };
// use std::{
//     path::PathBuf,
//     sync::{Arc, Mutex},
// };
// use uuid::Uuid;
//
// use crate::{
//     api::{Node, NodeType},
//     crypto::SEALED_KEY_LEN,
// };
//
// pub const FUSE_ROOT_INO: u64 = 1;
//
// #[derive(Debug, Clone)]
// pub struct Database {
//     conn: Arc<Mutex<Connection>>,
// }
//
// impl Database {
//     #[cfg(debug_assertions)]
//     pub fn new_mem() -> Result<Self> {
//         Self::init(Connection::open_in_memory()?)
//     }
//
//     pub fn new() -> Result<Self> {
//         let path: PathBuf = dirs::data_dir()
//             .context("no data dir")?
//             .join("nectan/mount.sqlite");
//         if let Some(dir) = path.parent() {
//             std::fs::create_dir_all(dir)?;
//         }
//         let conn = Connection::open(&path).with_context(|| {
//             format!("failed to open {}", path.display())
//         })?;
//         Self::init(conn)
//     }
//
//     fn init(conn: Connection) -> Result<Self> {
//         conn.execute_batch(
//             "
//             PRAGMA foreign_keys = ON;
//
//             CREATE TABLE IF NOT EXISTS nodes (
//                 id              BLOB PRIMARY KEY CHECK (length(id) = 16),
//                 parent_id       BLOB REFERENCES nodes(id) CHECK (parent_id != id),
//                 node_type       INTEGER NOT NULL CHECK (node_type IN (0, 1)),
//                 epoch       INTEGER NOT NULL DEFAULT 0,
//                 sealed_key  BLOB NOT NULL CHECK (length(sealed_key) = 60),
//                 name_hash   BLOB NOT NULL CHECK (length(name_hash) = 32),
//                 owner       BLOB NOT NULL CHECK (length(owner) = 32),
//                 sealed_name BLOB NOT NULL,
//                 size        INTEGER NOT NULL CHECK (size >= 0),
//                 UNIQUE (id, owner)
//             );
//
//             CREATE TABLE IF NOT EXISTS inode_map (
//                 ino     INTEGER PRIMARY KEY AUTOINCREMENT,
//                 node_id BLOB NOT NULL UNIQUE REFERENCES nodes(id) ON DELETE CASCADE
//             );
//
//             CREATE TRIGGER IF NOT EXISTS nodes_create_inode
//             AFTER INSERT ON nodes
//             BEGIN
//                 INSERT INTO inode_map (node_id) VALUES (NEW.id);
//             END;
//
//             -- reserve ino 1 for the FUSE root: next AUTOINCREMENT value is 2
//             INSERT INTO sqlite_sequence (name, seq)
//             SELECT 'inode_map', 1
//             WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'inode_map');",
//         )?;
//         Ok(Self {
//             conn: Arc::new(Mutex::new(conn)),
//         })
//     }
//
//     pub fn find_child_by_name(
//         &self,
//         parent_id: &Uuid,
//         name: &str,
//     ) -> Result<Option<Node>> {
//         let conn = self.conn.lock().unwrap();
//         conn
//         .query_row(
//             "
//             SELECT id, parent_id, node_type, epoch, sealed_key, name_hash, owner, sealed_name, size
//             FROM nodes
//             WHERE parent_id = ?1 AND sealed_name = ?2 ",
//             params![parent_id.as_bytes().as_slice(), name.as_bytes()],
//             row_to_node,
//         )
//         .optional()
//         .with_context(|| format!("failed lookup child {name:?} under {parent_id}"))
//     }
//
//     /// Looks up an existing FUSE `ino` (>= 2) for `node_id`, or allocates a new one.
//     /// Reserves `1` (`FUSE_ROOT_INO`) for the root directory.
//     pub fn get_or_create_inode(&self, node_id: &Uuid) -> Result<u64> {
//         let mut conn = self.conn.lock().unwrap();
//         let tx = conn
//             .transaction()
//             .context("failed to start inode transaction")?;
//
//         if let Some(existing) = tx
//             .query_row(
//                 "SELECT ino FROM inode_map WHERE node_id = ?1",
//                 params![node_id.as_bytes().as_slice()],
//                 |row| row.get::<_, i64>(0),
//             )
//             .optional()
//             .context("failed querying existing inode")?
//         {
//             let ino = u64::try_from(existing)
//                 .context("stored inode was negative")?;
//             tx.commit().context("failed committing inode lookup")?;
//             return Ok(ino);
//         }
//
//         let next_ino: i64 = tx
//             .query_row(
//                 "SELECT COALESCE(MAX(ino), 1) + 1 FROM inode_map",
//                 [],
//                 |row| row.get(0),
//             )
//             .context("failed computing next inode")?;
//
//         if next_ino < 2 {
//             bail!("invalid next inode computed: {next_ino}");
//         }
//
//         tx.execute(
//             "INSERT OR IGNORE INTO inode_map (ino, node_id) VALUES (?1, ?2)",
//             params![next_ino, node_id.as_bytes().as_slice()],
//         )
//         .context("failed inserting inode mapping")?;
//
//         let persisted_ino: i64 = tx
//             .query_row(
//                 "SELECT ino FROM inode_map WHERE node_id = ?1",
//                 params![node_id.as_bytes().as_slice()],
//                 |row| row.get(0),
//             )
//             .context("failed fetching persisted inode")?;
//
//         tx.commit().context("failed committing inode allocation")?;
//
//         u64::try_from(persisted_ino)
//             .context("persisted inode was negative")
//     }
//
//     /// Inserts a node and returns its FUSE inode (created by trigger).
//     pub fn insert_node(&self, node: &Node) -> Result<u64> {
//         let conn = self.conn.lock().unwrap();
//         conn.execute(
//             "INSERT INTO nodes (id, parent_id, node_type, epoch, sealed_key,
//                                 name_hash, owner, sealed_name, size)
//              VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
//             params![
//                 node.id,
//                 node.parent_id,
//                 node.node_type as i64,
//                 node.epoch,
//                 node.sealed_key,
//                 node.name_hash,
//                 node.owner.to_bytes(),
//                 node.sealed_name,
//                 node.size as i64,
//             ],
//         )
//         .context("failed to insert node")?;
//         let ino: i64 = conn
//             .query_row(
//                 "SELECT ino FROM inode_map WHERE node_id = ?1",
//                 params![node.id],
//                 |r| r.get("ino"),
//             )
//             .context("inode missing after insert")?;
//         Ok(ino as u64)
//     }
//
//     pub fn rename_node(
//         &self,
//         id: &Uuid,
//         new_name: &str,
//     ) -> Result<bool> {
//         let hash = *blake3::hash(new_name.as_bytes()).as_bytes();
//         let n = self
//             .conn
//             .lock()
//             .unwrap()
//             .execute(
//                 "UPDATE nodes SET sealed_name = ?1, name_hash = ?2 WHERE id = ?3",
//                 params![new_name.as_bytes(), hash, id],
//             )
//             .context("failed to rename node")?;
//         Ok(n > 0)
//     }
//
//     pub fn delete_node(&self, id: &Uuid) -> Result<bool> {
//         let n = self
//             .conn
//             .lock()
//             .unwrap()
//             .execute("DELETE FROM nodes WHERE id = ?1", params![id])
//             .context("failed to delete node")?;
//         Ok(n > 0)
//     }
//
//     pub fn get_node(&self, id: &Uuid) -> Result<Option<Node>> {
//         self.conn
//             .lock()
//             .unwrap()
//             .query_row(
//                 "SELECT id, parent_id, node_type, epoch, sealed_key,
//                         name_hash, owner, sealed_name, size
//                  FROM nodes WHERE id = ?1",
//                 params![id],
//                 row_to_node,
//             )
//             .optional()
//             .context("failed to fetch node")
//     }
//
//     /// FUSE inode for `node_id`.
//     pub fn get_inode(&self, node_id: &Uuid) -> Result<Option<u64>> {
//         Ok(self
//             .conn
//             .lock()
//             .unwrap()
//             .query_row(
//                 "SELECT ino FROM inode_map WHERE node_id = ?1",
//                 params![node_id],
//                 |r| r.get::<_, i64>("ino"),
//             )
//             .optional()?
//             .map(|i| i as u64))
//     }
//
//     pub fn get_node_id_by_ino(
//         &self,
//         ino: u64,
//     ) -> Result<Option<Uuid>> {
//         if ino == FUSE_ROOT_INO {
//             return Ok(None);
//         }
//         Ok(self
//             .conn
//             .lock()
//             .unwrap()
//             .query_row(
//                 "SELECT node_id FROM inode_map WHERE ino = ?1",
//                 params![ino as i64],
//                 |r| r.get("node_id"),
//             )
//             .optional()?)
//     }
//
//     pub fn get_node_by_ino(&self, ino: u64) -> Result<Option<Node>> {
//         if ino == FUSE_ROOT_INO {
//             return Ok(None);
//         }
//         self.conn
//             .lock()
//             .unwrap()
//             .query_row(
//                 "SELECT n.id, n.parent_id, n.node_type, n.epoch, n.sealed_key,
//                         n.name_hash, n.owner, n.sealed_name, n.size
//                  FROM inode_map m JOIN nodes n ON n.id = m.node_id
//                  WHERE m.ino = ?1",
//                 params![ino as i64],
//                 row_to_node,
//             )
//             .optional()
//             .context("failed to look up node by inode")
//     }
// }
//
// fn conv_err<E>(col: usize, ty: Type, e: E) -> rusqlite::Error
// where
//     E: Into<Box<dyn std::error::Error + Send + Sync>>,
// {
//     rusqlite::Error::FromSqlConversionFailure(col, ty, e.into())
// }
//
// fn row_to_node(row: &Row<'_>) -> rusqlite::Result<Node> {
//     let node_type = match row.get::<_, i64>("node_type")? {
//         0 => NodeType::File,
//         1 => NodeType::Directory,
//         n => {
//             return Err(conv_err(
//                 2,
//                 Type::Integer,
//                 format!("invalid node_type {n}"),
//             ));
//         }
//     };
//     let owner_bytes: [u8; 32] = row.get("owner")?;
//     let owner = VerifyingKey::from_bytes(&owner_bytes)
//         .map_err(|e| conv_err(6, Type::Blob, e))?;
//
//     Ok(Node {
//         id: row.get("id")?,
//         parent_id: row.get("parent_id")?,
//         node_type,
//         epoch: row.get("epoch")?,
//         sealed_key: row
//             .get::<_, [u8; SEALED_KEY_LEN]>("sealed_key")?,
//         owner,
//         sealed_name: row.get("sealed_name")?,
//         size: row.get::<_, i64>("size")? as u64,
//         deleted_at:
//     })
// }
