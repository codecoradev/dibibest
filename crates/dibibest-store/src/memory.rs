//! The in-memory adapter: the reference for what a store does, and the double used in tests.

use crate::{Appended, OpInput, ProjectSummary, Result, Snapshot, Store, StoreError, StoredOp};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

struct Project {
    title: String,
    schema_version: u32,
    created_at_ms: i64,
    ops: Vec<StoredOp>,
    snapshots: Vec<Snapshot>,
}

/// The key of a project: `(owner, id)` — the same id can exist for several owners.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProjectKey {
    owner: String,
    id: String,
}

#[derive(Default)]
pub struct MemoryStore {
    projects: Mutex<HashMap<ProjectKey, Project>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        MemoryStore {
            projects: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_projects(projects: Vec<(&str, &str)>) -> Self
    where
        Self: Sized,
    {
        let store = MemoryStore::new();
        for (id, owner) in projects {
            store.create_project_for(id, "", 1, owner).unwrap();
        }
        store
    }

    fn with<T>(
        &self,
        owner: &str,
        project: &str,
        f: impl FnOnce(&mut Project) -> Result<T>,
    ) -> Result<T> {
        let mut projects = self.projects.lock().unwrap();
        f(projects
            .get_mut(&ProjectKey {
                owner: owner.to_string(),
                id: project.to_string(),
            })
            .ok_or(StoreError::NotFound)?)
    }
}

/// Milliseconds since the Unix epoch (0 if the clock is before it).
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Store for MemoryStore {
    fn create_project(&self, id: &str, schema_version: u32) -> Result<()> {
        self.create_project_for(id, "", schema_version, "local")
    }

    fn create_project_for(
        &self,
        id: &str,
        title: &str,
        schema_version: u32,
        owner: &str,
    ) -> Result<()> {
        let mut projects = self.projects.lock().unwrap();
        let key = ProjectKey {
            owner: owner.to_string(),
            id: id.to_string(),
        };
        if projects.contains_key(&key) {
            return Err(StoreError::AlreadyExists);
        }
        projects.insert(
            key,
            Project {
                title: title.to_string(),
                schema_version,
                created_at_ms: now_ms(),
                ops: Vec::new(),
                snapshots: Vec::new(),
            },
        );
        Ok(())
    }

    fn rename_project(&self, owner: &str, project: &str, title: &str) -> Result<()> {
        let mut projects = self.projects.lock().unwrap();
        let p = projects
            .get_mut(&ProjectKey {
                owner: owner.to_string(),
                id: project.to_string(),
            })
            .ok_or(StoreError::NotFound)?;
        p.title = title.to_string();
        Ok(())
    }

    fn append_checked(
        &self,
        owner: &str,
        project: &str,
        base_seq: u64,
        op: OpInput,
    ) -> Result<Appended> {
        self.with(owner, project, |p| {
            // dedupe first: a retry of a durable op is answered with its original seq
            if let Some(old) = p.ops.iter().find(|o| o.key == op.key) {
                if old.actor != op.actor {
                    return Err(StoreError::KeyConflict("the key belongs to another actor"));
                }
                if old.payload != op.payload {
                    return Err(StoreError::KeyConflict(
                        "the key was used for other content",
                    ));
                }
                return Ok(Appended {
                    seq: old.seq,
                    duplicate: true,
                });
            }
            let head = p.ops.len() as u64;
            if base_seq != head {
                return Err(StoreError::StaleBase { cloud_seq: head });
            }
            let seq = head + 1;
            p.ops.push(StoredOp {
                seq,
                key: op.key,
                actor: op.actor,
                payload: op.payload,
                schema_version: op.schema_version,
                created_at_ms: now_ms(),
            });
            Ok(Appended {
                seq,
                duplicate: false,
            })
        })
    }

    fn append(&self, owner: &str, project: &str, op: OpInput) -> Result<Appended> {
        self.with(owner, project, |p| {
            if let Some(old) = p.ops.iter().find(|o| o.key == op.key) {
                if old.actor != op.actor {
                    return Err(StoreError::KeyConflict("the key belongs to another actor"));
                }
                if old.payload != op.payload {
                    return Err(StoreError::KeyConflict(
                        "the key was used for other content",
                    ));
                }
                return Ok(Appended {
                    seq: old.seq,
                    duplicate: true,
                });
            }
            let seq = p.ops.len() as u64 + 1;
            p.ops.push(StoredOp {
                seq,
                key: op.key,
                actor: op.actor,
                payload: op.payload,
                schema_version: op.schema_version,
                created_at_ms: now_ms(),
            });
            Ok(Appended {
                seq,
                duplicate: false,
            })
        })
    }

    fn ops_after(
        &self,
        owner: &str,
        project: &str,
        after: u64,
        limit: usize,
    ) -> Result<Vec<StoredOp>> {
        self.with(owner, project, |p| {
            Ok(p.ops
                .iter()
                .filter(|o| o.seq > after)
                .take(limit)
                .cloned()
                .collect())
        })
    }

    fn latest_seq(&self, owner: &str, project: &str) -> Result<u64> {
        self.with(owner, project, |p| Ok(p.ops.len() as u64))
    }

    fn save_snapshot(
        &self,
        owner: &str,
        project: &str,
        seq: u64,
        state: &str,
        schema_version: u32,
    ) -> Result<()> {
        self.with(owner, project, |p| {
            if seq > p.ops.len() as u64 {
                return Err(StoreError::SnapshotRefused(
                    "the snapshot is ahead of the log",
                ));
            }
            if p.snapshots.last().is_some_and(|s| seq <= s.seq) {
                return Err(StoreError::SnapshotRefused(
                    "the snapshot is not newer than the latest one",
                ));
            }
            p.snapshots.push(Snapshot {
                seq,
                state: state.to_string(),
                schema_version,
                created_at_ms: now_ms(),
            });
            Ok(())
        })
    }

    fn latest_snapshot(&self, owner: &str, project: &str) -> Result<Option<Snapshot>> {
        self.with(owner, project, |p| Ok(p.snapshots.last().cloned()))
    }

    fn delete_project(&self, owner: &str, project: &str) -> Result<()> {
        let mut projects = self.projects.lock().unwrap();
        projects
            .remove(&ProjectKey {
                owner: owner.to_string(),
                id: project.to_string(),
            })
            .ok_or(StoreError::NotFound)?;
        Ok(())
    }

    fn projects_of(&self, owner: &str) -> Result<Vec<ProjectSummary>> {
        let projects = self.projects.lock().unwrap();
        let mut rows: Vec<ProjectSummary> = projects
            .iter()
            .filter(|(k, _)| k.owner == owner)
            .map(|(k, p)| ProjectSummary {
                id: k.id.clone(),
                owner: k.owner.clone(),
                title: p.title.clone(),
                schema_version: p.schema_version,
                seq: p.ops.len() as u64,
                created_at_ms: p.created_at_ms,
            })
            .collect();
        rows.sort_by_key(|r| (r.created_at_ms, r.id.clone()));
        Ok(rows)
    }

    fn owner_is(&self, owner: &str, project: &str) -> bool {
        self.projects.lock().unwrap().contains_key(&ProjectKey {
            owner: owner.to_string(),
            id: project.to_string(),
        })
    }

    fn snapshots_of(&self, owner: &str, project: &str) -> Result<Vec<Snapshot>> {
        self.with(owner, project, |p| {
            Ok(p.snapshots
                .iter()
                .map(|s| Snapshot {
                    state: String::new(),
                    ..s.clone()
                })
                .collect())
        })
    }

    fn latest_snapshot_at(&self, owner: &str, project: &str, seq: u64) -> Result<Option<Snapshot>> {
        self.with(owner, project, |p| {
            Ok(p.snapshots.iter().rev().find(|s| s.seq <= seq).cloned())
        })
    }
}
