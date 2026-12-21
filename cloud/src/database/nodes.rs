use chrono::Utc;
use ed25519_dalek::VerifyingKey;
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};
use tracing::info;
use uuid::Uuid;

use crate::{
    api::{EpochsModel, Node, NodeType},
    database::{Database, NodeRow},
};

#[derive(Debug)]
pub enum Children {
    Ok((Node, Vec<Node>)),
    Forbidden,
}

pub struct Tree {
    pub node: Node,
    pub children: Vec<Node>,
}

macro_rules! node_cols {
    () => {
        "id, parent_id, node_type, sealed_key, owner, name_hash, sealed_name, epoch, size, deleted_at"
    };
}

impl Database {
    async fn call<T, F>(&self, f: F) -> T
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> T + Send + 'static,
    {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut c = conn.lock().unwrap();
            f(&mut c)
        })
        .await
        .expect("Database task panicked.")
    }

    pub async fn create_nodes_tables(&self) -> anyhow::Result<()> {
        self.call(|c| {
            c.execute_batch(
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
        })
        .await
    }

    pub async fn list_for_owner(
        &self,
        owner: VerifyingKey,
    ) -> anyhow::Result<Vec<Node>> {
        self.call(move |c| {
            let s = Instant::now();
            let mut stmt = c.prepare(concat!(
                "SELECT ",
                node_cols!(),
                " FROM nodes WHERE owner = ?1"
            ))?;
            let nodes = stmt
                .query_map(
                    [owner.as_bytes().as_slice()],
                    NodeRow::from_row,
                )?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(Node::try_from)
                .collect::<Result<Vec<Node>, _>>()?;
            info!(
                "Retrieved {} nodes in {:?}.",
                nodes.len(),
                s.elapsed()
            );
            Ok(nodes)
        })
        .await
    }

    pub async fn get_tree(
        &self,
        root: Uuid,
        owner: VerifyingKey,
    ) -> anyhow::Result<Tree> {
        self.call(move |c| {
            let s = Instant::now();
            let mut stmt = c.prepare(
                "WITH RECURSIVE tree AS (
                    SELECT id, parent_id, node_type, sealed_key, owner, sealed_name, epoch, size, deleted_at
                    FROM nodes WHERE id = ?1 AND owner = ?2
                    UNION ALL
                    SELECT n.id, n.parent_id, n.node_type, n.sealed_key, n.owner, n.sealed_name, n.epoch, n.size, n.deleted_at
                    FROM nodes n JOIN tree t ON n.parent_id = t.id
                )
                SELECT id, parent_id, node_type, sealed_key, owner, sealed_name, epoch, size, deleted_at FROM tree",
            )?;
            let nodes = stmt
                .query_map(params![root, owner.as_bytes().as_slice()], NodeRow::from_row)?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(Node::try_from)
                .collect::<Result<Vec<Node>, _>>()?;

            let mut root_node = None;
            let mut children = Vec::with_capacity(nodes.len().saturating_sub(1));
            for node in nodes {
                if node.id == root {
                    root_node = Some(node);
                } else {
                    children.push(node);
                }
            }
            let node = root_node.ok_or_else(|| {
                anyhow::anyhow!("root node {root} not found or not owned by caller")
            })?;

            info!("Listed (Recursively) {} nodes in {:?}.", children.len(), s.elapsed());
            Ok(Tree { node, children })
        })
        .await
    }

    /// Soft-deletes node and its whole subtree. Returns the deleted nodes.
    pub async fn delete_node(
        &self,
        node: Uuid,
        owner: &VerifyingKey,
    ) -> anyhow::Result<Vec<Node>> {
        let owner = owner.to_bytes();
        self.call(move |c| {
            let tx = c.transaction()?;
            let now = Utc::now();

            let rows = {
                let mut stmt = tx.prepare(concat!(
                    "WITH RECURSIVE subtree AS (
                        SELECT id FROM nodes
                        WHERE id = ?1 AND owner = ?2 AND parent_id IS NOT NULL AND deleted_at IS NULL
                        UNION ALL
                        SELECT n.id FROM nodes n JOIN subtree s ON n.parent_id = s.id
                        WHERE n.deleted_at IS NULL
                    )
                    UPDATE nodes
                    SET deleted_at = ?3, epoch = (epoch + 1) % 32768
                    WHERE id IN (SELECT id FROM subtree)
                    RETURNING ", node_cols!()
                ))?;
                stmt.query_map(params![node, owner.as_slice(), now], NodeRow::from_row)?
                    .collect::<Result<Vec<_>, _>>()?
            };

            if !rows.is_empty() {
                tx.execute(
                    "UPDATE nodes SET epoch = (epoch + 1) % 32768
                     WHERE id = (SELECT parent_id FROM nodes WHERE id = ?1)",
                    [node],
                )?;
            }
            tx.commit()?;

            Ok(rows
                .into_iter()
                .map(Node::try_from)
                .collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }

    pub async fn insert_unacked_node(
        &self,
        file_id: Uuid,
    ) -> anyhow::Result<()> {
        self.call(move |c| {
            c.execute(
                "INSERT INTO unacked_nodes (node_id) VALUES (?1)",
                [file_id],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn ack_node(&self, n: Uuid) -> anyhow::Result<bool> {
        self.call(move |c| {
            let r = c.execute(
                "DELETE FROM unacked_nodes WHERE node_id = ?1",
                [n],
            )?;
            Ok(r > 0)
        })
        .await
    }

    // async fn insert_checked(
    //     &self,
    //     n: &Node,
    // ) -> Result<(), InsertError> {
    //     let Some(parent) = n.parent_id else {
    //         return Err(InsertError::RootNotAllowed);
    //     };
    //     let n = n.clone();
    //     self.call(move |c| {
    //         // parent must exist, be owned by caller, and be a directory
    //         let changed = c.execute(
    //             "INSERT INTO nodes (id, parent_id, node_type, sealed_key, owner, sealed_name, size)
    //              SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
    //              WHERE EXISTS (SELECT 1 FROM nodes WHERE id = ?2 AND owner = ?5 AND node_type = ?8)",
    //             params![
    //                 n.id,
    //                 parent,
    //                 n.node_type,
    //                 n.sealed_key.as_slice(),
    //                 n.owner.as_bytes().as_slice(),
    //                 n.sealed_name,
    //                 n.size as i64,
    //                 NodeType::Directory,
    //             ],
    //         )?;
    //         if changed == 0 {
    //             return Err(InsertError::ParentNotFound);
    //         }
    //         Ok(())
    //     })
    //     .await
    // }
    //
    // pub async fn insert_file_node(
    //     &self,
    //     n: &Node,
    // ) -> Result<(), InsertError> {
    //     if n.node_type != NodeType::File {
    //         return Err(InsertError::NotAFile);
    //     }
    //     self.insert_checked(n).await
    // }

    // pub async fn create_dir(
    //     &self,
    //     node: &Node,
    //     owner: &VerifyingKey,
    // ) -> Result<Node, InsertError> {
    //     if node.parent_id.is_none() {
    //         return Err(InsertError::ParentNotFound);
    //     }
    //     if node.node_type != NodeType::Directory {
    //         return Err(InsertError::NotADirectory);
    //     }
    //     if node.owner != *owner {
    //         return Err(InsertError::NotOwner);
    //     }
    //     self.insert_checked(node).await?;
    //     Ok(node.clone())
    // }

    /// # Returns
    /// Returns list of node where first node is root and last is targeted node.
    pub async fn get_path_to_root(
        &self,
        id: Uuid,
    ) -> Result<Option<Vec<Node>>, rusqlite::Error> {
        self.call(move |c| {
            let sql = concat!(
                "WITH RECURSIVE path AS (
                SELECT id, parent_id, 0 AS depth
                FROM nodes
                WHERE id = ?1
                UNION ALL
                SELECT n.id, n.parent_id, p.depth + 1
                FROM nodes n
                JOIN path p ON n.id = p.parent_id
            )
            SELECT ",
                node_cols!(),
                " FROM nodes
            JOIN path USING (id)
            ORDER BY path.depth DESC"
            );

            let rows = c
                .prepare_cached(sql)?
                .query_map(params![id], NodeRow::from_row)?
                .collect::<Result<Vec<_>, _>>()?;

            if rows.is_empty() {
                return Ok(None);
            }

            rows.into_iter()
                .map(Node::try_from)
                .collect::<Result<Vec<_>, _>>()
                .map(Some)
        })
        .await
    }

    pub async fn get_node(
        &self,
        id: Uuid,
    ) -> Result<Option<Node>, rusqlite::Error> {
        self.call(move |c| {
            c.query_row(
                "SELECT * FROM nodes WHERE id = ?1",
                params![id],
                NodeRow::from_row,
            )
            .optional()?
            .map(Node::try_from)
            .transpose()
        })
        .await
    }

    // pub async fn move_node_if_owns(
    //     &self,
    //     r: MoveNodeRequest,
    //     user: VerifyingKey,
    // ) -> Result<(), MoveError> {
    //     self.call(move |c| {
    //         let owner = user.as_bytes().as_slice();
    //         let tx = c.transaction()?;
    //
    //         let old_parent: Option<Uuid> = tx
    //             .query_row(
    //                 "SELECT parent_id FROM nodes WHERE id = ?1 AND owner = ?2",
    //                 params![r.node_id, owner],
    //                 |row| row.get(0),
    //             )
    //             .optional()?
    //             .flatten();
    //
    //         let moved = tx.execute(
    //             "UPDATE nodes SET parent_id = ?2
    //              WHERE id = ?1 AND owner = ?3 AND parent_id IS NOT NULL
    //              AND EXISTS (SELECT 1 FROM nodes WHERE id = ?2 AND owner = ?3 AND node_type = ?4)
    //              AND NOT EXISTS (
    //                 WITH RECURSIVE ancestors AS (
    //                     SELECT id, parent_id FROM nodes WHERE id = ?2
    //                     UNION ALL
    //                     SELECT n.id, n.parent_id FROM nodes n JOIN ancestors a ON n.id = a.parent_id
    //                 )
    //                 SELECT 1 FROM ancestors WHERE id = ?1)",
    //             params![r.node_id, r.new_parent, owner, NodeType::Directory],
    //         )?;
    //
    //         if moved > 0 {
    //             tx.execute(
    //                 "UPDATE nodes SET epoch = (epoch + 1) % 32768 WHERE id IN (?1, ?2)",
    //                 params![old_parent, r.new_parent],
    //             )?;
    //             tx.commit()?;
    //             return Ok(());
    //         }
    //
    //         let row: Option<(Option<Uuid>, Option<NodeType>)> = tx
    //             .query_row(
    //                 "SELECT n.parent_id, t.node_type
    //                  FROM nodes n
    //                  LEFT JOIN nodes t ON t.id = ?2 AND t.owner = ?3
    //                  WHERE n.id = ?1 AND n.owner = ?3",
    //                 params![r.node_id, r.new_parent, owner],
    //                 |row| Ok((row.get(0)?, row.get(1)?)),
    //             )
    //             .optional()?;
    //
    //         match row {
    //             None => Err(MoveError::NotFound),
    //             Some((None, _)) => Err(MoveError::IsRoot),
    //             Some((_, None)) => Err(MoveError::ParentNotFound),
    //             Some((_, Some(t))) if t != NodeType::Directory => {
    //                 Err(MoveError::ParentNotFolder)
    //             }
    //             Some(_) => Err(MoveError::Cycle),
    //         }
    //     })
    //     .await
    // }

    pub async fn node_exists(
        &self,
        owner: VerifyingKey,
        node: Uuid,
    ) -> anyhow::Result<bool> {
        self.call(move |c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM nodes WHERE id = ?1 AND owner = ?2)",
                params![node, owner.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .map_err(|e| anyhow::anyhow!("{e}"))
        })
        .await
    }

    /// True if `target` is `root` itself or anywhere beneath it.
    pub async fn is_descendant(
        &self,
        root: Uuid,
        target: Uuid,
    ) -> Result<bool, rusqlite::Error> {
        self.call(move |c| {
            c.query_row(
                "WITH RECURSIVE ancestors AS (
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

    // /// Returns the old node.
    // pub async fn rename_node_if_owns(
    //     &self,
    //     id: Uuid,
    //     last_known_parent_epoch: i16,
    //     owner: VerifyingKey,
    //     sealed_name: &[u8],
    // ) -> Result<Node, RenameError> {
    //     let sealed_name = sealed_name.to_vec();
    //     self.call(move |c| {
    //         let owner = owner.as_bytes().as_slice();
    //         let tx = c.transaction()?;
    //
    //         let old: Option<NodeRow> = tx
    //             .query_row(
    //                 concat!(
    //                     "SELECT ", node_cols!(), " FROM nodes n
    //                      WHERE n.id = ?1 AND n.owner = ?2 AND n.parent_id IS NOT NULL
    //                      AND (SELECT p.epoch FROM nodes p WHERE p.id = n.parent_id) = ?3"
    //                 ),
    //                 params![id, owner, last_known_parent_epoch],
    //                 NodeRow::from_row,
    //             )
    //             .optional()?;
    //
    //         if let Some(row) = old {
    //             tx.execute(
    //                 "UPDATE nodes SET sealed_name = ?2 WHERE id = ?1",
    //                 params![id, sealed_name],
    //             )?;
    //             if let Some(p) = row.parent_id {
    //                 tx.execute(
    //                     "UPDATE nodes SET epoch = (epoch + 1) % 32768 WHERE id = ?1",
    //                     [p],
    //                 )?;
    //             }
    //             tx.commit()?;
    //             return Ok(Node::try_from(row)?);
    //         }
    //
    //         let parent: Option<Option<Uuid>> = tx
    //             .query_row(
    //                 "SELECT parent_id FROM nodes WHERE id = ?1 AND owner = ?2",
    //                 params![id, owner],
    //                 |r| r.get(0),
    //             )
    //             .optional()?;
    //
    //         match parent {
    //             None => Err(RenameError::NotFound),
    //             Some(None) => Err(RenameError::IsRoot),
    //             Some(Some(_)) => Err(RenameError::Conflict),
    //         }
    //     })
    //     .await
    // }

    pub async fn get_children(
        &self,
        parent: Uuid,
    ) -> Result<Vec<Node>, rusqlite::Error> {
        self.call(move |c| {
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

    /// Returns the existing node that conflicts with this name, if any.
    pub async fn check_name_collision(
        &self,
        directory_id: Uuid,
        name_hash: blake3::Hash,
    ) -> Result<Option<Node>, rusqlite::Error> {
        self.call(move |c| {
        c.query_row(
            "SELECT * FROM nodes
             WHERE parent_id = ?1 AND name_hash = ?2 AND deleted_at IS NULL
             LIMIT 1",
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

    pub async fn get_children_if_owns(
        &self,
        parent: Uuid,
    ) -> Result<Children, rusqlite::Error> {
        self.call(move |c| {
            let Some(parent_row) = c
                .query_row(
                    concat!(
                        "SELECT ",
                        node_cols!(),
                        " FROM nodes WHERE id = ?1"
                    ),
                    [parent],
                    NodeRow::from_row,
                )
                .optional()?
            else {
                return Ok(Children::Forbidden);
            };
            let parent_node = Node::try_from(parent_row)?;

            let mut stmt = c.prepare(concat!(
                "SELECT ",
                node_cols!(),
                " FROM nodes WHERE parent_id = ?1"
            ))?;
            let children = stmt
                .query_map([parent], NodeRow::from_row)?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(Node::try_from)
                .collect::<Result<Vec<_>, _>>()?;

            Ok(Children::Ok((parent_node, children)))
        })
        .await
    }
}
