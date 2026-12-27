use crate::{
    api::uploads::part_size,
    client::upload::{DonePart, PartSpec, Transfer},
    crypto::{Key, PlainKey},
    database::Database,
    filename::{FileName, PlainText},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::PathBuf, time::UNIX_EPOCH};
use uuid::Uuid;

impl Database {
    pub(crate) fn create_transfers_tables(
        conn: &Connection,
    ) -> anyhow::Result<()> {
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS transfers(
                id                  BLOB        PRIMARY KEY CHECK (length(id) = 16),
                parent_id           BLOB        NOT NULL CHECK (length(parent_id) = 16),
                node_id             BLOB        CHECK (length(node_id) = 16),
                version_id          BLOB        CHECK (length(version_id) = 16),
                key                 BLOB        NOT NULL CHECK (length(key) = 32),
                filename            TEXT        NOT NULL,
                path                BLOB        NOT NULL,
                size                INTEGER     NOT NULL,
                part_size           INTEGER     NOT NULL,
                mtime               INTEGER     NOT NULL,
                as_new_version      BOOLEAN     NOT NULL,
                upload_id           TEXT
            );

            CREATE TABLE IF NOT EXISTS parts(
                transfer_id     BLOB        NOT NULL REFERENCES transfers(id) ON DELETE CASCADE,
                nth             INTEGER     NOT NULL,
                etag            TEXT        NOT NULL,
                PRIMARY KEY (transfer_id, nth)
            ) WITHOUT ROWID;
            ",
        )?;

        let mut stmt =
            conn.prepare("PRAGMA table_info(transfers)")?;
        let columns = stmt
            .query_map([], |row| row.get::<_, String>("name"))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        if !columns.iter().any(|name| name == "version_id") {
            conn.execute(
                "ALTER TABLE transfers ADD COLUMN version_id BLOB CHECK (length(version_id) = 16)",
                [],
            )?;
        }

        Ok(())
    }

    pub(crate) async fn get_unfinished(&self) -> Option<Transfer> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT id, parent_id, node_id, version_id, filename, path, size, part_size, mtime, upload_id, key, as_new_version
                 FROM transfers LIMIT 1",
                [],
                |r| {
                    let node_id: Option<Uuid> = r.get("node_id")?;
                    let version_id: Option<Uuid> =
                        r.get("version_id")?;
                    let upload_id: Option<String> =
                        r.get("upload_id")?;
                    Ok(Transfer {
                        id: r.get("id")?,
                        parent_id: r.get("parent_id")?,
                        node_id,
                        version_id,
                        upload_id,
                        filename: r.get("filename")?,
                        path: r.get("path")?,
                        size: r.get("size")?,
                        part_size: r.get("part_size")?,
                        mtime: r.get("mtime")?,
                        key: r.get("key")?,
                        as_new_version: r.get("as_new_version")?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
        })
        .await
        .ok()?
    }

    pub(crate) async fn set_upload_destination(
        &self,
        id: Uuid,
        node_id: Uuid,
        version_id: Uuid,
        upload_id: Option<String>,
    ) -> anyhow::Result<()> {
        self.with_conn(move |conn| {
            let changed = conn.execute(
                "UPDATE transfers
                 SET node_id = ?2, version_id = ?3, upload_id = ?4
                 WHERE id = ?1",
                params![
                    id.as_bytes(),
                    node_id.as_bytes(),
                    version_id.as_bytes(),
                    upload_id
                ],
            )?;
            if changed == 0 {
                return Err(
                    rusqlite::Error::StatementChangedRows(0).into()
                );
            }
            Ok(())
        })
        .await
    }

    pub(crate) async fn new_transfer(
        &self,
        filename: FileName<PlainText>,
        parent_id: Uuid,
        path: PathBuf,
        node_id: Option<Uuid>,
    ) -> anyhow::Result<()> {
        let file = tokio::fs::File::open(&path).await?;
        let meta = file.metadata().await?;
        let start_mtime = meta.modified()?;
        let size = meta.len();
        let part_size = part_size(size) as i64;
        let as_new_version = node_id.is_some();

        let t = Transfer {
            id: Uuid::new_v4(),
            filename,
            parent_id,
            key: Key::<PlainKey>::generate(),
            node_id,
            version_id: None,
            upload_id: None,
            path: path.into(),
            size: size as i64,
            part_size,
            mtime: start_mtime
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0),
            as_new_version,
        };

        self.with_conn(move |conn| {
            conn.execute(
                "
                INSERT INTO transfers(id, parent_id, node_id, filename, path, size, part_size, mtime, key, as_new_version)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                ",
                params![
                    t.id.as_bytes(),
                    t.parent_id.as_bytes(),
                    t.node_id.map(|id| id.into_bytes()),
                    t.filename.as_str(),
                    t.path,
                    t.size,
                    t.part_size,
                    t.mtime,
                    t.key.as_bytes().as_slice(),
                    t.as_new_version
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn next_missing_part(
        &self,
        t: &Transfer,
    ) -> anyhow::Result<Option<PartSpec>> {
        let total = t.total_parts();
        let id = *t.id.as_bytes();

        let n = self
        .with_conn(move |conn| {
            conn.query_row(
                "WITH RECURSIVE seq(n) AS (
                     SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?2
                 )
                 SELECT n FROM seq
                 WHERE n NOT IN (SELECT nth FROM parts WHERE transfer_id = ?1)
                 LIMIT 1",
                params![id.as_slice(), total],
                |r| r.get::<_, u32>("n"),
            )
            .optional()
            .map_err(Into::into)
        })
        .await?;

        Ok(n.map(|n| t.part_spec(n)))
    }

    pub(crate) async fn ack_part(
        &self,
        id: Uuid,
        nth: u32,
        etag: String,
    ) -> anyhow::Result<()> {
        self.with_conn(move|conn|{
        conn.execute(
            "INSERT OR REPLACE INTO parts(transfer_id, nth, etag) VALUES (?1, ?2, ?3)",
            params![id.as_bytes().as_slice(), nth, etag],
        )?;
        Ok(())
        }).await
    }

    pub(crate) fn missing_parts(
        conn: &Connection,
        t: &Transfer,
    ) -> anyhow::Result<Vec<PartSpec>> {
        let mut stmt = conn.prepare(
            "
            WITH RECURSIVE seq(n) AS (
                 SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?2
             )
             SELECT n FROM seq
             WHERE n NOT IN (SELECT nth FROM parts WHERE transfer_id = ?1)
             ORDER BY n",
        )?;
        let rows = stmt.query_map(
            params![t.id.as_bytes().as_slice(), t.total_parts()],
            |r| r.get::<_, u32>("n"),
        )?;
        rows.map(|n| Ok(t.part_spec(n?))).collect()
    }

    pub(crate) async fn etags(
        &self,
        t: &Transfer,
    ) -> anyhow::Result<Vec<String>> {
        let id = *t.id.as_bytes();
        let total = t.total_parts();

        self.with_conn(move |conn| {
            let mut stmt = conn.prepare(
                "
                SELECT nth, etag FROM parts
                WHERE transfer_id = ?1 AND nth BETWEEN 1 AND ?2
                ORDER BY nth
                ",
            )?;
            let parts = stmt
                .query_map(params![id.as_slice(), total], |r| {
                    Ok(r.get("etag")?)
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(parts)
        })
        .await
    }

    pub(crate) fn done_parts(
        conn: &Connection,
        id: Uuid,
    ) -> anyhow::Result<Vec<DonePart>> {
        let mut stmt = conn.prepare(
            "SELECT nth, etag FROM parts WHERE transfer_id = ?1 ORDER BY nth",
        )?;
        let rows =
            stmt.query_map([id.as_bytes().as_slice()], |r| {
                Ok(DonePart {
                    nth: r.get("nth")?,
                    etag: r.get("etag")?,
                })
            })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn finish_transfer(
        conn: &Connection,
        id: Uuid,
    ) -> anyhow::Result<()> {
        conn.execute(
            "DELETE FROM transfers WHERE id = ?1",
            [id.as_bytes().as_slice()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_version_id_to_existing_transfer_tables() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE transfers (
                id BLOB PRIMARY KEY,
                parent_id BLOB NOT NULL,
                node_id BLOB,
                key BLOB NOT NULL,
                filename TEXT NOT NULL,
                path BLOB NOT NULL,
                size INTEGER NOT NULL,
                part_size INTEGER NOT NULL,
                mtime INTEGER NOT NULL,
                as_new_version BOOLEAN NOT NULL,
                upload_id TEXT
            )",
        )
        .unwrap();

        Database::create_transfers_tables(&conn).unwrap();

        let mut stmt =
            conn.prepare("PRAGMA table_info(transfers)").unwrap();
        let columns = stmt
            .query_map([], |row| row.get::<_, String>("name"))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(columns.iter().any(|name| name == "version_id"));
    }

    #[tokio::test]
    async fn transfer_and_multipart_state_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.txt");
        tokio::fs::write(&path, b"contents").await.unwrap();

        let db = Database::open_mem().unwrap();
        let parent_id = Uuid::new_v4();
        let original_node_id = Uuid::new_v4();
        db.new_transfer(
            FileName::new("file.txt").unwrap(),
            parent_id,
            path.clone(),
            Some(original_node_id),
        )
        .await
        .unwrap();

        let transfer = db.get_unfinished().await.unwrap();
        assert_eq!(transfer.parent_id, parent_id);
        assert_eq!(transfer.node_id, Some(original_node_id));
        assert_eq!(transfer.filename.as_str(), "file.txt");
        assert_eq!(PathBuf::from(transfer.path.clone()), path);
        assert_eq!(transfer.size, 8);
        assert!(transfer.as_new_version);
        assert!(transfer.version_id.is_none());
        assert!(transfer.upload_id.is_none());
        let key = *transfer.key.as_bytes();

        let node_id = Uuid::new_v4();
        let version_id = Uuid::new_v4();
        db.set_upload_destination(
            transfer.id,
            node_id,
            version_id,
            Some("upload-id".to_owned()),
        )
        .await
        .unwrap();
        db.ack_part(transfer.id, 1, "etag".to_owned())
            .await
            .unwrap();

        let transfer = db.get_unfinished().await.unwrap();
        assert_eq!(transfer.key.as_bytes(), &key);
        assert_eq!(transfer.node_id, Some(node_id));
        assert_eq!(transfer.version_id, Some(version_id));
        assert_eq!(transfer.upload_id.as_deref(), Some("upload-id"));
        assert_eq!(db.etags(&transfer).await.unwrap(), ["etag"]);
        assert!(
            db.next_missing_part(&transfer).await.unwrap().is_none()
        );

        {
            let conn = db.conn.lock().unwrap();
            Database::finish_transfer(&conn, transfer.id).unwrap();
        }
        assert!(db.get_unfinished().await.is_none());

        let conn = db.conn.lock().unwrap();
        let parts: u32 = conn
            .query_row("SELECT COUNT(*) FROM parts", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(parts, 0);
    }
}
