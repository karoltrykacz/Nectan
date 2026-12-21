use crate::{
    client::transfers::{DonePart, PartSpec, Transfer},
    database::Database,
    filename::{FileName, PlainText},
};
use anyhow::Context;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
use uuid::Uuid;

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

fn uuid_col(r: &rusqlite::Row, i: usize) -> rusqlite::Result<Uuid> {
    let b: Vec<u8> = r.get(i)?;
    Uuid::from_slice(&b).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            i,
            rusqlite::types::Type::Blob,
            Box::new(e),
        )
    })
}

impl Database {
    pub fn create_transfers_tables(
        conn: &Connection,
    ) -> anyhow::Result<()> {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS transfers(
                id          BLOB    PRIMARY KEY CHECK (length(id) = 16),
                parent_id   BLOB    NOT NULL CHECK (length(parent_id) = 16),
                node_id     BLOB    NOT NULL CHECK (length(node_id) = 16),
                filename    TEXT    NOT NULL,
                path        BLOB    NOT NULL,
                size        INTEGER NOT NULL,
                part_size   INTEGER NOT NULL,
                mtime       INTEGER NOT NULL,
                upload_id   TEXT
            );

            CREATE TABLE IF NOT EXISTS parts(
                transfer_id     BLOB        NOT NULL REFERENCES transfers(id) ON DELETE CASCADE,
                nth             INTEGER     NOT NULL,
                etag            TEXT        NOT NULL,
                PRIMARY KEY (transfer_id, nth)
            ) WITHOUT ROWID;
            ",
        )?;
        Ok(())
    }

    pub async fn get_unfinished(&self) -> Option<Transfer> {
        self.with_conn(|conn| {
            let t = conn
                .query_row(
                    "SELECT id, parent_id, node_id, filename, path, size, part_size, mtime, upload_id
                     FROM transfers LIMIT 1",
                    [],

                    |r| {
                        let n:String =r.get(3)?;
                        Ok(Transfer {
                            id: uuid_col(r, 0)?,
                            parent_id: uuid_col(r, 1)?,
                            node_id: uuid_col(r, 2)?,
                            filename: FileName::<PlainText>::new(n)
                                .unwrap(),
                            path: path_from_bytes(r.get::<_, Vec<u8>>(4)?),
                            size: r.get(5)?,
                            part_size: r.get(6)?,
                            mtime: r.get(7)?,
                            upload_id: r.get(8)?,
                        })
                    },
                )
                .optional()?;
            Ok(t)
        })
        .await
        .ok()?
    }

    pub async fn new_transfer(
        &self,
        t: Transfer,
    ) -> anyhow::Result<()> {
        self.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO transfers(id, parent_id, node_id, filename, path, size, part_size, mtime, upload_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    t.id.as_bytes().as_slice(),
                    t.parent_id.as_bytes().as_slice(),
                    t.node_id.as_bytes().as_slice(),
                    t.filename.as_str(),
                    path_to_bytes(&t.path),
                    t.size,
                    t.part_size,
                    t.mtime,
                    t.upload_id
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn next_missing_part(
        &self,
        t: &Transfer,
        after: u32,
    ) -> anyhow::Result<Option<PartSpec>> {
        let total = t.total_parts();
        if after >= total {
            return Ok(None);
        }
        let id = *t.id.as_bytes();

        let n = self
            .with_conn(move |conn| {
                conn.query_row(
                    "WITH RECURSIVE seq(n) AS (
                         SELECT ?3 + 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?2
                     )
                     SELECT n FROM seq
                     WHERE n NOT IN (SELECT nth FROM parts WHERE transfer_id = ?1)
                     LIMIT 1",
                    params![id.as_slice(), total, after],
                    |r| r.get::<_, u32>(0),
                )
                .optional()
                .map_err(Into::into)
            })
            .await?;

        Ok(n.map(|n| t.part_spec(n)))
    }

    pub fn ack_part(
        conn: &Connection,
        id: Uuid,
        nth: u32,
        etag: &str,
    ) -> anyhow::Result<()> {
        conn.execute(
            "INSERT OR REPLACE INTO parts(transfer_id, nth, etag) VALUES (?1, ?2, ?3)",
            params![id.as_bytes().as_slice(), nth, etag],
        )?;
        Ok(())
    }

    pub fn missing_parts(
        conn: &Connection,
        t: &Transfer,
    ) -> anyhow::Result<Vec<PartSpec>> {
        let mut stmt = conn.prepare(
            "WITH RECURSIVE seq(n) AS (
                 SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?2
             )
             SELECT n FROM seq
             WHERE n NOT IN (SELECT nth FROM parts WHERE transfer_id = ?1)
             ORDER BY n",
        )?;
        let rows = stmt.query_map(
            params![t.id.as_bytes().as_slice(), t.total_parts()],
            |r| r.get::<_, u32>(0),
        )?;
        rows.map(|n| Ok(t.part_spec(n?))).collect()
    }

    pub fn done_parts(
        conn: &Connection,
        id: Uuid,
    ) -> anyhow::Result<Vec<DonePart>> {
        let mut stmt = conn.prepare(
            "SELECT nth, etag FROM parts WHERE transfer_id = ?1 ORDER BY nth",
        )?;
        let rows =
            stmt.query_map([id.as_bytes().as_slice()], |r| {
                Ok(DonePart {
                    nth: r.get(0)?,
                    etag: r.get(1)?,
                })
            })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn finish_transfer(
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
