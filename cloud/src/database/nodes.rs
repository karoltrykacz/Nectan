use crate::{
    api::{Node, NodeType},
    database::{Database, NodeRow},
    filename::{FileName, SealedName},
};
use anyhow::bail;
use chrono::Utc;
use ed25519_dalek::VerifyingKey;
use rusqlite::{Connection, OptionalExtension, Row, params};
use tracing::{debug, error};
use uuid::Uuid;

macro_rules! node_cols {
    () => {
        "id, parent_id, node_type, sealed_key, owner, name_hash, sealed_name, epoch, size, deleted_at"
    };
}

macro_rules! on_conflict_update {
    () => {
        "
        ON CONFLICT(id) DO UPDATE SET
            parent_id = excluded.parent_id,
            node_type = excluded.node_type,
            sealed_key = excluded.sealed_key,
            name_hash = excluded.name_hash,
            sealed_name = excluded.sealed_name,
            epoch = excluded.epoch,
            size = excluded.size,
            deleted_at = excluded.deleted_at
        WHERE nodes.owner = excluded.owner
        "
    };
}

impl Database {
    pub fn create_nodes_tables(
        conn: &Connection,
    ) -> anyhow::Result<()> {
        conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS nodes (
                    id           BLOB     PRIMARY KEY,
                    parent_id    BLOB     REFERENCES nodes(id),
                    node_type    INTEGER  NOT NULL CHECK (node_type IN (0, 1)),
                    sealed_key   BLOB     NOT NULL CHECK (length(sealed_key) = 60),
                    owner        BLOB     NOT NULL CHECK (length(owner) = 32),
                    name_hash    BLOB     NOT NULL CHECK (length(name_hash) = 32),
                    sealed_name  BLOB     NOT NULL,
                    epoch        INTEGER  NOT NULL DEFAULT 0,
                    size         INTEGER  NOT NULL,
                    deleted_at   TEXT     DEFAULT NULL,
                    UNIQUE (id, owner),
                    CHECK (parent_id IS NOT id)
                );
                CREATE INDEX IF NOT EXISTS nodes_owners ON nodes (owner);
                CREATE INDEX IF NOT EXISTS parents ON nodes (parent_id);

                CREATE UNIQUE INDEX IF NOT EXISTS nodes_unique_name
                    ON nodes (parent_id, name_hash) WHERE deleted_at IS NULL;
                ",
            )?;
        Ok(())
    }

    pub fn drop_nodes_tables(
        conn: &Connection,
    ) -> anyhow::Result<()> {
        conn.execute_batch("DROP TABLE IF EXISTS nodes")?;
        Ok(())
    }

    pub async fn get_node(
        &self,
        id: Uuid,
    ) -> anyhow::Result<Option<Node>> {
        self.with_conn(move |c| {
            c.query_row(
                concat!(
                    "SELECT ",
                    node_cols!(),
                    " FROM nodes WHERE id = ?1"
                ),
                params![id],
                NodeRow::from_row,
            )
            .optional()?
            .map(Node::try_from)
            .transpose()
        })
        .await
    }
    pub async fn get_node_type(
        &self,
        id: Uuid,
    ) -> anyhow::Result<Option<NodeType>> {
        self.with_conn(move |c| {
            Ok(c.query_row(
                "SELECT node_type FROM nodes WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?)
        })
        .await
    }

    pub async fn insert_node(
        &self,
        node: &Node,
    ) -> anyhow::Result<Option<Node>> {
        let node = node.to_owned();
        self.with_conn(move |c| {
            c.query_row(
            concat!(
                "INSERT INTO nodes (",
                node_cols!(),
                ") VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                on_conflict_update!(),
                " RETURNING ",
                node_cols!(),
            ),
            params![
                node.id,
                node.parent_id,
                node.node_type,
                node.sealed_key,
                node.owner.as_bytes(),
                node.name_hash.as_bytes(),
                node.sealed_name,
                node.epoch,
                node.size as i64,
                node.deleted_at,
            ],
            NodeRow::from_row,
        )
        .optional()?
        .map(Node::try_from)
        .transpose()
        })
        .await
    }

    pub async fn insert_nodes(
        &self,
        nodes: Vec<Node>,
    ) -> anyhow::Result<usize> {
        let inserted = self
        .with_mut_conn(move |c| {
            let tx = c.transaction()?;
            let mut inserted = 0;
            {
                let mut stmt = tx.prepare_cached(concat!(
                    "INSERT INTO nodes (",
                    node_cols!(),
                    ") SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10",
                    " WHERE EXISTS (SELECT 1 FROM nodes",
                    " WHERE id = ?2 AND owner = ?5 AND node_type = ?11)",
                    on_conflict_update!(),
                ))?;

                for node in &nodes {
                    inserted += stmt.execute(params![
                        node.id,
                        node.parent_id,
                        node.node_type,
                        node.sealed_key,
                        node.owner.as_bytes(),
                        node.name_hash.as_bytes(),
                        node.sealed_name,
                        node.epoch,
                        node.size as i64,
                        node.deleted_at,
                        NodeType::Directory,
                    ])?;
                }
            }
            tx.commit()?;

            debug!("Upserted {inserted} nodes.");
            Ok(inserted)
        })
        .await?;

        Ok(inserted)
    }

    /// Trashes the nodes and their subtrees.
    pub async fn trash_nodes(
        &self,
        nodes: Vec<Uuid>,
    ) -> anyhow::Result<()> {
        self.with_mut_conn(move |c| {
        let tx = c.transaction()?;
        let now = Utc::now();

        {
            let mut delete = tx.prepare(
                "WITH RECURSIVE subtree AS (
                    SELECT id FROM nodes
                    WHERE id = ?1 AND parent_id IS NOT NULL AND deleted_at IS NULL
                    UNION ALL
                    SELECT n.id FROM nodes n JOIN subtree s ON n.parent_id = s.id
                    WHERE n.deleted_at IS NULL
                )
                UPDATE nodes
                SET deleted_at = ?2, epoch = (epoch + 1) % 2147483648
                WHERE id IN (SELECT id FROM subtree)",
            )?;
            let mut bump = tx.prepare(
                "UPDATE nodes SET epoch = (epoch + 1) % 2147483648
                 WHERE id = (SELECT parent_id FROM nodes WHERE id = ?1)",
            )?;

            for node in &nodes {
                if delete.execute(params![node, now])? > 0 {
                    bump.execute(params![node])?;
                }
            }
        }

        tx.commit()?;
        Ok(())
    })
    .await
    }

    /// Hard delete.
    pub async fn delete_nodes(
        &self,
        nodes: Vec<Uuid>,
    ) -> anyhow::Result<()> {
        self.with_mut_conn(move |c| {
            let tx = c.transaction()?;

            // If node parent id references deleted node, sql fails.
            // To prevent this situation, we defer the check to the end of transaction.
            tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;

            {
                let mut stmt =
                    tx.prepare("DELETE FROM nodes WHERE id = ?1")?;
                for node in &nodes {
                    stmt.execute(params![node])?;
                }
            }

            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Returns list of node where first node is root and last is targeted node.
    pub async fn get_path(
        &self,
        id: Uuid,
    ) -> anyhow::Result<Option<Vec<Node>>> {
        debug!("Get path to {id}");
        self.with_conn(move |c| {
            let sql = concat!(
                "
            WITH RECURSIVE path(node_id, next_id, depth) AS (
                SELECT id, parent_id, 0
                FROM nodes
                WHERE id = ?1
                UNION ALL
                SELECT n.id, n.parent_id, p.depth + 1
                FROM nodes n
                JOIN path p ON n.id = p.next_id
            )
            SELECT ",
                node_cols!(),
                " FROM nodes
            JOIN path ON nodes.id = path.node_id
            ORDER BY path.depth DESC"
            );

            let rows = c
                .prepare_cached(sql)?
                .query_map(params![id], NodeRow::from_row)?
                .collect::<Result<Vec<_>, _>>()?;

            if rows.is_empty() {
                debug!("Path to {id} not found.");
                return Ok(None);
            }

            rows.into_iter()
                .map(Node::try_from)
                .collect::<Result<Vec<_>, _>>()
                .map(Some)
        })
        .await
    }

    /// Returns conflicting node.
    pub async fn check_if_taken(
        &self,
        directory_id: Uuid,
        name_hash: blake3::Hash,
    ) -> anyhow::Result<Option<Node>> {
        self.with_conn(move |c| {
        c.query_row(
            "
                SELECT * FROM nodes
                WHERE parent_id = ?1 AND name_hash = ?2 AND deleted_at IS NULL
                LIMIT 1
            ",
            rusqlite::params![
                directory_id.as_bytes().as_slice(),
                name_hash.as_bytes().as_slice()
            ],
            NodeRow::from_row,
        )
        .optional()?
        .map(Node::try_from)
        .transpose()
    })
    .await
    }

    pub async fn get_children(
        &self,
        parent: Uuid,
    ) -> anyhow::Result<Vec<Node>> {
        self.with_conn(move |c| {
            let mut stmt = c.prepare(concat!(
                "SELECT ",
                node_cols!(),
                " FROM nodes WHERE parent_id = ?1"
            ))?;
            stmt.query_map([parent], NodeRow::from_row)?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(Node::try_from)
                .collect()
        })
        .await
    }

    /// True if `target` is `root` itself or somewhere beneath it.
    pub async fn is_descendant(
        &self,
        root: Uuid,
        target: Uuid,
    ) -> anyhow::Result<bool> {
        self.with_conn(move |c| {
            c.query_row(
                "
                WITH RECURSIVE ancestors AS (
                    SELECT id, parent_id FROM nodes WHERE id = ?2
                    UNION ALL
                    SELECT n.id, n.parent_id FROM nodes n JOIN ancestors a ON n.id = a.parent_id
                )
                SELECT EXISTS(SELECT 1 FROM ancestors WHERE id = ?1)",
                params![root, target],
                |r| r.get(0),
            )
        })
        .await
    }

    /// Returns true if node with given id and owner is found in database.
    pub async fn node_exists(
        &self,
        owner: VerifyingKey,
        node: Uuid,
    ) -> anyhow::Result<bool> {
        self.with_conn(move |c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM nodes WHERE id = ?1 AND owner = ?2)",
                params![node, owner.as_bytes().as_slice()],
                |r| r.get(0),
            )
        })
        .await
    }

    /// Get all nodes stored in database.
    pub async fn get_all_nodes(&self) -> anyhow::Result<Vec<Node>> {
        self.with_conn(move |c| {
            let mut stmt = c.prepare(concat!(
                "SELECT ",
                node_cols!(),
                " FROM nodes"
            ))?;
            let mut nodes = Vec::new();
            for row in stmt.query_map([], NodeRow::from_row)? {
                nodes.push(Node::try_from(row?)?);
            }
            Ok(nodes)
        })
        .await
    }

    /// Rename node and bump epoch.
    pub async fn move_node(
        &self,
        id: Uuid,
        new_name: FileName<SealedName>,
        name_hash: blake3::Hash,
    ) -> anyhow::Result<()> {
        todo!();
        self.with_mut_conn(move |c| {
            let tx = c.transaction()?;

            let row = tx
                .query_row(
                concat!(
                    "UPDATE nodes SET sealed_name = ?2, name_hash = ?3
                     WHERE id = ?1 AND deleted_at IS NULL
                     RETURNING ",
                    node_cols!()
                ),
                params![id, new_name, name_hash.as_bytes()],
                NodeRow::from_row,
                )
                .optional()?;

            if row.is_some() {
                tx.execute(
                    "UPDATE nodes SET epoch = (epoch + 1) % 2147483648
                    WHERE id = (SELECT parent_id FROM nodes WHERE id = ?1)",
                    params![id],
                )?;
            }

            tx.commit()?;

            Ok(row.map(Node::try_from).transpose()?)
        })
        .await?;
        Ok(())
    }

    /// Rename node and bump epoch.
    pub async fn rename_node(
        &self,
        id: Uuid,
        new_name: FileName<SealedName>,
        name_hash: blake3::Hash,
    ) -> anyhow::Result<()> {
        self.with_mut_conn(move |c| {
            let tx = c.transaction()?;

            let row = tx
                .query_row(
                concat!(
                    "UPDATE nodes SET sealed_name = ?2, name_hash = ?3
                     WHERE id = ?1 AND deleted_at IS NULL
                     RETURNING ",
                    node_cols!()
                ),
                params![id, new_name, name_hash.as_bytes()],
                NodeRow::from_row,
                )
                .optional()?;

            if row.is_some() {
                tx.execute(
                    "UPDATE nodes SET epoch = (epoch + 1) % 2147483648
                    WHERE id = (SELECT parent_id FROM nodes WHERE id = ?1)",
                    params![id],
                )?;
            }

            tx.commit()?;

            Ok(row.map(Node::try_from).transpose()?)
        })
        .await?;
        Ok(())
    }
}
