/// Can i rely on local operations being in sync with the cloud???
/// So model becomes: action -> network request -> mirror that in local database???
/// And then live events through the websockets???
/// How fucking reliable this will be???
///
/// For example what if the request will be lost???
///
/// -> Local db will become desynchronized..
/// But its fine.
/// Beacause its just ... and can recover itself.
/// Where the desynchronized state may hurt???
/// The KMS!!!
/// If the client has incorrect model of current items view the decryption will fail!!!
/// But sync all covers that. Or does it?
/// Maybe fucking sync path request???
/// Client sequence numbers will keep logical order...
/// And sync all will ensure
///
///
///
///
///
//
// use chrono::{DateTime, Utc};
// use ed25519_dalek::VerifyingKey;
// use std::time::Instant;
// use tracing::info;
// use uuid::Uuid;
//
// use crate::{
//     api::{
//         EpochsModel, Node, NodeType, node_operations::MoveNodeRequest,
//     },
//     database::Database,
// };
//
// struct NodeRow {
//     id: Uuid,
//     size: i64,
//     parent_id: Option<Uuid>,
//     node_type: NodeType,
//     sealed_key: Vec<u8>,
//     owner: Vec<u8>,
//     sealed_name: Vec<u8>,
//     epoch: i16,
//     deleted_at: Option<DateTime<Utc>>,
// }
//
// impl TryFrom<NodeRow> for Node {
//     type Error = sqlx::Error;
//     fn try_from(r: NodeRow) -> Result<Self, sqlx::Error> {
//         Ok(Node {
//             id: r.id,
//             size: r.size as u64,
//             parent_id: r.parent_id,
//             node_type: r.node_type,
//             sealed_key: r.sealed_key.try_into().map_err(|_| {
//                 sqlx::Error::Decode(
//                     "Sealed_key must be 60 bytes".into(),
//                 )
//             })?,
//             sealed_name: r.sealed_name,
//             owner: parse_ed_key(&r.owner)
//                 .map_err(|e| sqlx::Error::Decode(e.into()))?,
//             epoch: r.epoch,
//             deleted_at: r.deleted_at,
//         })
//     }
// }
//
// #[derive(Debug)]
// pub enum Children {
//     /// Root node, children of root node.
//     Ok((Node, Vec<Node>)),
//     /// Parent node is missing or not owned by caller
//     Forbidden,
// }
//
// pub struct Tree {
//     pub node: Node,
//     pub children: Vec<Node>,
// }
//
// macro_rules! node_cols {
//     () => {
//         "id, parent_id, node_type, sealed_key, owner, sealed_name, epoch, size, deleted_at"
//     };
// }
//
// impl Database {
//     pub async fn create_nodes_tables(&self) -> anyhow::Result<()> {
//         sqlx::query(
//             "CREATE TABLE IF NOT EXISTS nodes (
//                     id                  UUID        PRIMARY KEY,
//                     parent_id           UUID        REFERENCES nodes(id),
//                     node_type           SMALLINT    NOT NULL CHECK (node_type IN (0, 1)),
//                     sealed_key          BYTEA       NOT NULL CHECK (octet_length(sealed_key) = 60),
//                     owner               BYTEA       NOT NULL CHECK (octet_length(owner) = 32),
//                     sealed_name         BYTEA       NOT NULL,
//                     epoch               SMALLINT    NOT NULL DEFAULT 0,
//                     size                BIGINT      NOT NULL,
//                     deleted_at          TIMESTAMPTZ DEFAULT NULL,
//                     UNIQUE (id, owner),
//                     CHECK (parent_id IS DISTINCT FROM id)
//                     );
//             ",
//         )
//         .execute(&self.pool)
//         .await?;
//
//         sqlx::query(
//             "CREATE TABLE IF NOT EXISTS node_versions (
//                     version_id      UUID            PRIMARY KEY, -- id is actual s3 blob
//                     node_id         UUID            NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
//                     size            BIGINT          NOT NULL,
//                     created_at      TIMESTAMPTZ     NOT NULL DEFAULT now()
//             );",
//         )
//         .execute(&self.pool)
//         .await?;
//
//         // Unacked nodes table
//         sqlx::query(
//             "CREATE TABLE IF NOT EXISTS unacked_nodes (
//                     node_id                 UUID                PRIMARY KEY,
//                     inserted_at             TIMESTAMPTZ         NOT NULL DEFAULT now()
//
//             );",
//         )
//         .execute(&self.pool)
//         .await?;
//
//         // Owners index.
//         sqlx::query("CREATE INDEX IF NOT EXISTS nodes_owners ON nodes (owner);")
//             .execute(&self.pool)
//             .await?;
//
//         // Parent ids index.
//         sqlx::query("CREATE INDEX IF NOT EXISTS parents ON nodes (parent_id);")
//             .execute(&self.pool)
//             .await?;
//
//         Ok(())
//     }
//     /// List
//     pub async fn list_changed_for_owner(
//         &self,
//         owner: VerifyingKey,
//         known: &EpochsModel,
//     ) -> anyhow::Result<Vec<Node>> {
//         let s = Instant::now();
//         let (ids, epochs): (Vec<Uuid>, Vec<i16>) =
//             known.inner.iter().copied().unzip();
//
//         let rows: Vec<NodeRow> = sqlx::query_as(concat!(
//             "SELECT ",
//             node_cols!(),
//             "
//                 FROM nodes
//                 WHERE owner = $1
//                 AND NOT EXISTS (
//                     SELECT 1
//                     FROM UNNEST($2::uuid[], $3::int2[]) AS c(cid, cepoch)
//                     WHERE c.cid = nodes.id AND c.cepoch = nodes.epoch
//                 )"
//         ))
//         .bind(owner.as_bytes())
//         .bind(&ids)
//         .bind(&epochs)
//         .fetch_all(&self.pool)
//         .await?;
//
//         let nodes = rows
//             .into_iter()
//             .map(Node::try_from)
//             .collect::<Result<Vec<Node>, _>>()?;
//
//         info!(
//             "Retrieved {} (changed only) nodes in {:?}.",
//             nodes.len(),
//             s.elapsed()
//         );
//         Ok(nodes)
//     }
//
//     /// Collect all nodes of owner.
//     pub async fn list_for_owner(
//         &self,
//         owner: VerifyingKey,
//     ) -> anyhow::Result<Vec<Node>> {
//         let s = Instant::now();
//         let rows: Vec<NodeRow> = sqlx::query_as(
//             "
//                 SELECT *
//                 FROM nodes
//                 WHERE owner = $1
//             ",
//         )
//         .bind(owner.as_bytes())
//         .fetch_all(&self.pool)
//         .await?;
//
//         let nodes: Vec<Node> = rows
//             .into_iter()
//             .map(Node::try_from)
//             .collect::<Result<Vec<Node>, _>>()?;
//         let e = s.elapsed();
//
//         info!("Retrieved {} nodes in {e:?}.", nodes.len());
//
//         Ok(nodes)
//     }
//     /// Recursively collect nodes.
//     pub async fn list_recursive(
//         &self,
//         root: Uuid,
//         owner: VerifyingKey,
//     ) -> anyhow::Result<Tree> {
//         let s = Instant::now();
//         // Check ownership on the root node; descendants share the same owner.
//         let rows: Vec<NodeRow> = sqlx::query_as(
//             "
//             WITH RECURSIVE tree AS (
//                 SELECT
//                     id, parent_id, node_type, sealed_key, owner, sealed_name, epoch, size, deleted_at
//                 FROM nodes
//                 WHERE id = $1 AND owner = $2
//                 UNION ALL
//                 SELECT
//                     n.id, n.parent_id, n.node_type, n.sealed_key, n.owner, n.sealed_name, n.epoch, n.size, n.deleted_at
//                 FROM nodes n
//                 JOIN tree t ON n.parent_id = t.id
//             )
//             SELECT id, parent_id, node_type, sealed_key, owner, sealed_name, epoch, size, deleted_at
//             FROM tree
//             ",
//         )
//         .bind(root)
//         .bind(owner.as_bytes())
//         .fetch_all(&self.pool)
//         .await?;
//
//         let nodes: Vec<Node> = rows
//             .into_iter()
//             .map(Node::try_from)
//             .collect::<Result<Vec<Node>, _>>()?;
//
//         let mut root_node: Option<Node> = None;
//         let mut children: Vec<Node> =
//             Vec::with_capacity(nodes.len().saturating_sub(1));
//
//         for node in nodes {
//             if node.id == root {
//                 root_node = Some(node);
//             } else {
//                 children.push(node);
//             }
//         }
//
//         let node = root_node.ok_or_else(|| {
//             anyhow::anyhow!(
//                 "root node {root} not found or not owned by caller"
//             )
//         })?;
//
//         let e = s.elapsed();
//         info!(
//             "Listed (Recursively) {} nodes in {e:?}.",
//             children.len()
//         );
//
//         Ok(Tree { node, children })
//     }
//
//     /// Soft-deletes node and its whole subtree. Returns the deleted nodes.
//     pub async fn delete_node(
//         &self,
//         node: Uuid,
//         owner: &VerifyingKey,
//     ) -> anyhow::Result<()> {
//         let owner = owner.as_bytes().as_slice();
//         let rows: Vec<NodeRow> = sqlx::query_as(concat!(
//             "
//         WITH RECURSIVE subtree AS (
//             SELECT id FROM nodes
//             WHERE id = $1 AND owner = $2 AND parent_id IS NOT NULL AND deleted_at IS NULL
//             UNION ALL
//             SELECT n.id FROM nodes n
//             JOIN subtree s ON n.parent_id = s.id
//             WHERE n.deleted_at IS NULL
//         ),
//         deleted AS (
//             UPDATE nodes
//             SET deleted_at = now(),
//                 epoch = ((epoch::int + 1) % 32768)::int2
//             WHERE id IN (SELECT id FROM subtree)
//             RETURNING ",
//             node_cols!(),
//             "
//         ),
//         bumped AS (
//             UPDATE nodes
//             SET epoch = ((epoch::int + 1) % 32768)::int2
//             WHERE id = (SELECT parent_id FROM deleted WHERE id = $1)
//         )
//         SELECT ",
//             node_cols!(),
//             " FROM deleted"
//         ))
//         .bind(node)
//         .bind(owner)
//         .fetch_all(&self.pool)
//         .await?;
//     }
//
//     pub async fn insert_unacked_node(
//         &self,
//         file_id: Uuid,
//     ) -> anyhow::Result<()> {
//         sqlx::query(
//             "INSERT INTO unacked_nodes (node_id) VALUES ($1)",
//         )
//         .bind(file_id)
//         .execute(&self.pool)
//         .await?;
//         Ok(())
//     }
//
//     pub async fn ack_node(&self, n: Uuid) -> anyhow::Result<bool> {
//         let r = sqlx::query(
//             "DELETE FROM unacked_nodes WHERE node_id = $1",
//         )
//         .bind(n)
//         .execute(&self.pool)
//         .await?;
//         Ok(r.rows_affected() > 0)
//     }
//
//     async fn insert_checked(&self, n: &Node) -> anyhow::Result<()> {
//         let Some(parent) = n.parent_id else {
//             return Err(InsertError::RootNotAllowed);
//         };
//         let owner = n.owner.as_bytes().as_slice();
//
//         let res = sqlx::query(
//             "
//                 INSERT INTO nodes (id, parent_id, node_type, sealed_key, owner, sealed_name, size)
//                 SELECT $1, $2, $3, $4, $5, $6, $7
//                 WHERE EXISTS (SELECT 1 FROM nodes WHERE id = $2 AND owner = $5 AND node_type = $8)",
//         )
//         .bind(n.id)
//         .bind(parent)
//         .bind(n.node_type)
//         .bind(n.sealed_key.as_slice())
//         .bind(owner)
//         .bind(&n.sealed_name)
//         .bind(n.size as i64) // parent must be a directory
//         .bind(NodeType::Directory) // parent must be a directory
//         .execute(&self.pool)
//         .await?;
//         Ok(())
//     }
//
//     /// Insert new file node
//     pub async fn insert_file_node(
//         &self,
//         n: &Node,
//     ) -> Result<(), InsertError> {
//         if n.node_type != NodeType::File {
//             return Err(InsertError::NotAFile);
//         }
//         self.insert_checked(n).await
//     }
//
//     /// Creating new directory.
//     pub async fn create_dir(
//         &self,
//         node: &Node,
//         owner: &VerifyingKey,
//     ) -> Result<Node, InsertError> {
//         let Some(_parent_id) = node.parent_id else {
//             return Err(InsertError::ParentNotFound);
//         };
//
//         if node.node_type != NodeType::Directory {
//             return Err(InsertError::NotADirectory);
//         }
//
//         if node.owner != *owner {
//             return Err(InsertError::NotOwner);
//         }
//
//         match self.insert_checked(node).await {
//             Ok(()) => Ok(node.clone()),
//             Err(other) => Err(other),
//         }
//     }
//
//     pub async fn get_node(
//         &self,
//         id: Uuid,
//         owner: VerifyingKey,
//     ) -> Result<Option<Node>, sqlx::Error> {
//         sqlx::query_as::<_, NodeRow>(concat!(
//             "SELECT ",
//             node_cols!(),
//             " FROM nodes
//                 WHERE id = $1 AND owner = $2"
//         ))
//         .bind(id)
//         .bind(owner.as_bytes())
//         .fetch_optional(&self.pool)
//         .await?
//         .map(Node::try_from)
//         .transpose()
//     }
//
//     /// Move node under new root.
//     /// Bumps the epoch of parent node.
//     /// Moving node into its current parent is a noop success.
//     pub async fn move_node_if_owns(
//         &self,
//         r: MoveNodeRequest,
//         user: VerifyingKey,
//     ) -> Result<(), MoveError> {
//         let owner = user.as_bytes().as_slice();
//
//         let res = sqlx::query(
//             "
//                 WITH old_parent AS (
//                     SELECT parent_id FROM nodes where id = $1 AND owner = $3
//                 ),
//                 moved AS (
//                     UPDATE nodes SET parent_id = $2
//                     WHERE id = $1 AND owner = $3 AND parent_id IS NOT NULL
//                     AND EXISTS (SELECT 1 FROM nodes WHERE id = $2 AND owner = $3 AND node_type = $4)
//                     AND NOT EXISTS (
//                     WITH RECURSIVE ancestors AS (
//                         SELECT id, parent_id FROM nodes WHERE id = $2
//                         UNION ALL
//                         SELECT n.id, n.parent_id FROM nodes n JOIN ancestors a ON n.id = a.parent_id
//                     )
//                     SELECT 1 FROM ancestors WHERE id = $1)
//                     RETURNING id
//                 ),
//                 bumped AS (
//                     UPDATE nodes SET epoch = ((epoch::int + 1) % 32768)::int2
//                     WHERE id IN (SELECT parent_id FROM old_parent UNION SELECT $2)
//                     AND EXISTS (SELECT 1 FROM moved)
//                 )
//                 SELECT id FROM moved",
//         )
//         .bind(r.node_id)
//         .bind(r.new_parent)
//         .bind(owner)
//         .bind(NodeType::Directory)
//         .execute(&self.pool)
//         .await;
//
//         match res {
//             Ok(x) if x.rows_affected() > 0 => Ok(()),
//             Ok(_) => {
//                 let row: Option<(Option<Uuid>, Option<NodeType>)> = sqlx::query_as(
//                     "
//                         SELECT n.parent_id, t.node_type
//                         FROM nodes n
//                         LEFT JOIN nodes t ON t.id = $2 AND t.owner = $3
//                         WHERE n.id = $1 AND n.owner = $3
//                         ",
//                 )
//                 .bind(r.node_id)
//                 .bind(r.new_parent)
//                 .bind(owner)
//                 .fetch_optional(&self.pool)
//                 .await?;
//
//                 match row {
//                     None => Err(MoveError::NotFound),
//                     Some((None, _)) => Err(MoveError::IsRoot),
//                     Some((_, None)) => Err(MoveError::ParentNotFound),
//                     Some((_, Some(t)))
//                         if t != NodeType::Directory =>
//                     {
//                         Err(MoveError::ParentNotFolder)
//                     }
//                     Some(_) => Err(MoveError::Cycle),
//                 }
//             }
//             Err(e) => Err(e.into()),
//         }
//     }
//
//     pub async fn node_exists(
//         &self,
//         owner: VerifyingKey,
//         node: Uuid,
//     ) -> anyhow::Result<bool> {
//         sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM nodes WHERE id = $1 AND owner = $2)")
//             .bind(node)
//             .bind(owner.as_bytes())
//             .fetch_one(&self.pool)
//             .await
//             .map_err(|e| anyhow::anyhow!("Db failed: {e}"))
//     }
//
//     /// True if `target` is `root` itself or anywhere beneath it.
//     pub async fn is_descendant(
//         &self,
//         root: Uuid,
//         target: Uuid,
//     ) -> Result<bool, sqlx::Error> {
//         sqlx::query_scalar(
//             "WITH RECURSIVE ancestors AS (
//                         SELECT id, parent_id FROM nodes WHERE id = $2
//                         UNION ALL
//                         SELECT n.id, n.parent_id FROM nodes n JOIN ancestors a ON n.id = a.parent_id
//                     )
//                     SELECT EXISTS(SELECT 1 FROM ancestors WHERE id = $1)",
//         )
//         .bind(root)
//         .bind(target)
//         .fetch_one(&self.pool)
//         .await
//     }
//
//     /// Returns the old node.
//     pub async fn rename_node_if_owns(
//         &self,
//         id: Uuid,
//         last_known_parent_epoch: i16,
//         owner: VerifyingKey,
//         sealed_name: &[u8],
//     ) -> Result<Node, RenameError> {
//         let owner = owner.as_bytes().as_slice();
//
//         let old: Option<NodeRow> = sqlx::query_as(concat!(
//             "WITH old_node AS (
//             SELECT ",
//             node_cols!(),
//             " FROM nodes n
//             WHERE n.id = $1 AND n.owner = $3 AND n.parent_id IS NOT NULL
//             AND (SELECT p.epoch FROM nodes p WHERE p.id = n.parent_id) = $4
//         ),
//         updated AS (
//             UPDATE nodes SET sealed_name = $2
//             WHERE id IN (SELECT id FROM old_node)
//         ),
//         bumped AS (
//             UPDATE nodes SET epoch = ((epoch::int + 1) % 32768)::int2
//             WHERE id = (SELECT parent_id FROM old_node)
//         )
//         SELECT ",
//             node_cols!(),
//             " FROM old_node"
//         ))
//         .bind(id)
//         .bind(sealed_name)
//         .bind(owner)
//         .bind(last_known_parent_epoch)
//         .fetch_optional(&self.pool)
//         .await?;
//
//         if let Some(row) = old {
//             return Ok(Node::try_from(row)?);
//         }
//
//         let parent: Option<Option<Uuid>> =
//             sqlx::query_scalar("SELECT parent_id FROM nodes WHERE id = $1 AND owner = $2")
//                 .bind(id)
//                 .bind(owner)
//                 .fetch_optional(&self.pool)
//                 .await?;
//
//         match parent {
//             None => Err(RenameError::NotFound),
//             Some(None) => Err(RenameError::IsRoot),
//             Some(Some(_)) => Err(RenameError::Conflict),
//         }
//     }
//
//     pub async fn get_children(
//         &self,
//         parent: Uuid,
//     ) -> Result<Vec<Node>, sqlx::Error> {
//         sqlx::query_as::<_, NodeRow>(concat!(
//             "SELECT ",
//             node_cols!(),
//             " FROM nodes WHERE parent_id = $1"
//         ))
//         .bind(parent)
//         .fetch_all(&self.pool)
//         .await?
//         .into_iter()
//         .map(Node::try_from)
//         .collect()
//     }
//
//     pub async fn get_children_if_owns(
//         &self,
//         parent: Uuid,
//     ) -> Result<Children, sqlx::Error> {
//         let Some(parent_row) = sqlx::query_as::<_, NodeRow>(concat!(
//             "SELECT ",
//             node_cols!(),
//             " FROM nodes WHERE id = $1"
//         ))
//         .bind(parent)
//         .fetch_optional(&self.pool)
//         .await?
//         else {
//             return Ok(Children::Forbidden);
//         };
//
//         let parent_node = Node::try_from(parent_row)?;
//
//         let child_rows = sqlx::query_as::<_, NodeRow>(concat!(
//             "SELECT ",
//             node_cols!(),
//             " FROM nodes WHERE parent_id = $1"
//         ))
//         .bind(parent)
//         .fetch_all(&self.pool)
//         .await?;
//
//         let children = child_rows
//             .into_iter()
//             .map(Node::try_from)
//             .collect::<Result<Vec<_>, _>>()?;
//
//         Ok(Children::Ok((parent_node, children)))
//     }
// }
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
        "id, parent_id, node_type, sealed_key, owner, sealed_name, epoch, size, deleted_at"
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
                    sealed_name  BLOB     NOT NULL,
                    epoch        INTEGER  NOT NULL DEFAULT 0,
                    size         INTEGER  NOT NULL,
                    deleted_at   TEXT     DEFAULT NULL,
                    UNIQUE (id, owner),
                    CHECK (parent_id IS NOT id)
                );
                CREATE INDEX IF NOT EXISTS nodes_owners ON nodes (owner);
                CREATE INDEX IF NOT EXISTS parents ON nodes (parent_id);",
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
