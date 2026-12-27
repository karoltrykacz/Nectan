mod nodes;
mod sync;
mod transfers;

use crate::{
    api::{Node, NodeType},
    crypto::{Key, SealedKey, parse_ed_key},
    filename::{FileName, SealedName},
};
use anyhow::Context;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{
    Connection, Row, ToSql, params,
    types::{
        FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef,
    },
};
use std::path::Path;
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};
use tracing::{info, warn};
use uuid::Uuid;

pub const TOMBSTONE_TTL: Duration = chrono::Duration::days(30);

#[derive(Debug, Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open() -> anyhow::Result<Self> {
        let _ = std::fs::create_dir_all(Database::parent_dir());
        let path = Database::db_dir();
        let conn = Arc::new(Mutex::new(Connection::open(path)?));

        let s = Database { conn };

        s.create_tables()?;

        Ok(s)
    }

    pub fn open_mem() -> anyhow::Result<Self> {
        info!("Opening in memory database.");
        let conn =
            Arc::new(Mutex::new(Connection::open_in_memory()?));

        let s = Database { conn };
        s.create_tables()?;

        Ok(s)
    }

    fn db_dir() -> PathBuf {
        Database::parent_dir().join("cloud.db")
    }

    pub(crate) fn purge_database() -> anyhow::Result<()> {
        Ok(std::fs::remove_file(Database::db_dir())?)
    }

    /// Collect tombstones.
    fn run_gravedigger(&self) -> anyhow::Result<()> {
        Ok(())
    }

    // call: db.clone().run_gc()?;

    fn parent_dir() -> PathBuf {
        dirs::data_dir().unwrap().join("nectan")
    }

    pub fn create_tables(&self) -> anyhow::Result<()> {
        info!("Creating tables.");

        let conn = self.conn.lock().unwrap();

        Database::create_nodes_tables(&conn)?;

        Database::create_transfers_tables(&conn)?;

        conn.execute_batch("
                CREATE TABLE IF NOT EXISTS app_data (
                    id                  INTEGER         PRIMARY KEY CHECK (id = 1),
                    last_synced         BIGINT
                );

                INSERT OR IGNORE INTO app_data (id, last_synced) VALUES (1, NULL);
                "
                )?;
        info!("Created tables.");
        Ok(())
    }

    fn drop_tables(&self) -> anyhow::Result<()> {
        warn!("Dropping tables.");
        let conn = self.conn.lock().unwrap();

        Database::drop_nodes_tables(&conn)?;

        Ok(())
    }

    pub fn purge_tables(&self) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "
                DROP TABLE IF EXISTS nodes;
                DROP TABLE IF EXISTS app_data;
            ",
        )?;
        info!("Purged all tables!");
        Ok(())
    }

    pub async fn get_last_synced(
        &self,
    ) -> anyhow::Result<Option<DateTime<Utc>>> {
        self.with_conn(|c| {
            let ts: Option<i64> = c.query_row(
                "SELECT last_synced FROM app_data WHERE id = 1",
                [],
                |r| r.get("last_synced"),
            )?;
            Ok(ts.and_then(|t| DateTime::from_timestamp(t, 0)))
        })
        .await
    }

    pub async fn set_last_synced(
        &self,
        t: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        self.with_conn(move |c| {
            c.execute(
                "UPDATE app_data SET last_synced = ?1 WHERE id = 1",
                [t.timestamp()],
            )?;
            Ok(())
        })
        .await
    }

    pub fn replace_nodes(
        &self,
        nodes: &[Node],
    ) -> anyhow::Result<()> {
        let s = Instant::now();
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().unwrap();

        tx.execute_batch("DROP TABLE IF EXISTS nodes")?;

        Database::create_nodes_tables(&*tx)?;

        // If node parent id references deleted node, sql fails.
        // To prevent this situation, we defer the check to the end of transaction.
        tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;

        {
            let mut stmt = tx.prepare(
                "
                INSERT INTO nodes (id, parent_id, node_type, epoch, sealed_key, owner, sealed_name, size, name_hash)
                SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9"
            )?;

            for n in nodes {
                stmt.execute(params![
                    n.id,
                    n.parent_id,
                    n.node_type,
                    n.epoch,
                    n.sealed_key.as_bytes(),
                    n.owner.as_bytes(),
                    n.sealed_name,
                    n.size as i64,
                    n.name_hash.as_bytes()
                ])?;
            }
        }
        tx.commit().context("Failed to commit transaction.")?;
        let e = s.elapsed();
        info!("Inserted all nodes [{e:?}].");

        Ok(())
    }

    /// List directories.
    pub async fn list_dirs(&self) -> anyhow::Result<Vec<Node>> {
        self.with_conn(|conn| {
            let s = Instant::now();
            let mut stmt = conn.prepare(concat!(
                "SELECT * FROM nodes WHERE node_type = ?1"
            ))?;
            let nodes = stmt
                .query_map([NodeType::Directory], NodeRow::from_row)?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(Node::try_from)
                .collect::<Result<Vec<Node>, _>>()?;
            Ok(nodes)
        })
        .await
    }

    async fn with_mut_conn<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&mut Connection) -> rusqlite::Result<T>
            + Send
            + 'static,
        T: Send + 'static,
    {
        let conn = self.conn.clone();
        Ok(tokio::task::spawn_blocking(move || {
            f(&mut conn.lock().unwrap())
        })
        .await?
        .context("Database failure.")?)
    }

    async fn with_conn<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&Connection) -> rusqlite::Result<T>
            + Send
            + 'static,
        T: Send + 'static,
    {
        let conn = self.conn.clone();
        Ok(tokio::task::spawn_blocking(move || {
            f(&conn.lock().unwrap())
        })
        .await?
        .context("Database failure.")?)
    }
}

struct NodeRow {
    id: Uuid,
    size: i64,
    parent_id: Option<Uuid>,
    node_type: NodeType,
    sealed_key: Vec<u8>,
    owner: Vec<u8>,
    sealed_name: Vec<u8>,
    name_hash: [u8; 32],
    epoch: i32,
    deleted_at: Option<DateTime<Utc>>,
}

impl NodeRow {
    fn from_row(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(NodeRow {
            id: r.get("id")?,
            parent_id: r.get("parent_id")?,
            node_type: r.get("node_type")?,
            sealed_key: r.get("sealed_key")?,
            name_hash: r.get("name_hash")?,
            owner: r.get("owner")?,
            sealed_name: r.get("sealed_name")?,
            epoch: r.get("epoch")?,
            size: r.get("size")?,
            deleted_at: r.get("deleted_at")?,
        })
    }
}

fn decode_err(msg: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Blob,
        msg.into(),
    )
}

impl ToSql for NodeType {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let v: i64 = match self {
            NodeType::Directory => 0,
            NodeType::File => 1,
        };
        Ok(ToSqlOutput::from(v))
    }
}

impl FromSql for NodeType {
    fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
        match v.as_i64()? {
            0 => Ok(NodeType::Directory),
            1 => Ok(NodeType::File),
            n => Err(FromSqlError::OutOfRange(n)),
        }
    }
}

impl TryFrom<NodeRow> for Node {
    type Error = rusqlite::Error;
    fn try_from(r: NodeRow) -> Result<Self, rusqlite::Error> {
        Ok(Node {
            id: r.id,
            size: r.size as u64,
            parent_id: r.parent_id,
            node_type: r.node_type,
            name_hash: blake3::Hash::from(r.name_hash),
            sealed_key: Key::<SealedKey>::from_bytes(&r.sealed_key)
                .map_err(|e| decode_err(e.to_string()))?,
            sealed_name: FileName::<SealedName>::from_bytes(
                &r.sealed_name,
            )
            .map_err(|e| decode_err(e.to_string()))?,
            owner: parse_ed_key(&r.owner)
                .map_err(|e| decode_err(e.to_string()))?,
            epoch: r.epoch,
            deleted_at: r.deleted_at,
        })
    }
}

#[derive(Debug, Clone)]
pub struct DbPath(pub PathBuf);

#[cfg(unix)]
fn path_to_bytes(p: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().to_vec()
}
#[cfg(unix)]
fn path_from_bytes(b: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(b))
}

#[cfg(windows)]
fn path_to_bytes(p: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str()
        .encode_wide()
        .flat_map(|u| u.to_le_bytes())
        .collect()
}
#[cfg(windows)]
fn path_from_bytes(b: Vec<u8>) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    let wide: Vec<u16> = b
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    PathBuf::from(std::ffi::OsString::from_wide(&wide))
}

impl ToSql for DbPath {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(path_to_bytes(&self.0).into())
    }
}

impl FromSql for DbPath {
    fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
        Ok(DbPath(path_from_bytes(v.as_blob()?.to_vec())))
    }
}

impl From<PathBuf> for DbPath {
    fn from(p: PathBuf) -> Self {
        DbPath(p)
    }
}

impl From<DbPath> for PathBuf {
    fn from(p: DbPath) -> Self {
        p.0
    }
}

impl AsRef<Path> for DbPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}
