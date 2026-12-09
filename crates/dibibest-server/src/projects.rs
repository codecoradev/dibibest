//! Project storage over HTTP (issue #86, the core of epic #84): the web app and any signed-in
//! client list, open, create and delete their projects on the server. Ownership is the signed-in
//! identity (the session's Gatehouse `sub`); `local` is the server itself and never exposed here.
//!
//! - `GET    /projects`            → the caller's projects (id, seq, schema_version, created_at)
//! - `POST   /projects`            → create `{ id, schemaVersion }`; 409 when the id is taken
//! - `GET    /projects/:id`        → open: the latest snapshot plus the ops after it
//! - `POST   /projects/:id/ops`    → append one op `{ key, actor, payload, schemaVersion }`
//! - `DELETE /projects/:id`        → delete with its log and snapshots
//!
//! The actor of an op is the server-side identity, never a client-supplied string: the store's
//! idempotency keys stay meaningful and an agent grant later (#87) plugs into the same field.

use crate::app::AppState;
use crate::auth::session::{verify, SESSION_COOKIE};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dibibest_store::{OpInput, Store, StoreError};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects", get(list).post(create))
        .route("/projects/{id}", get(open).delete(delete).patch(rename))
        .route("/projects/{id}/ops", post(append_op))
        .route("/projects/{id}/versions", get(versions))
        .route("/projects/{id}/state", get(state_at))
}

/// Milliseconds since the Unix epoch (0 if the clock is before it).
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

pub fn json_response(status: StatusCode, body: serde_json::Value) -> Response {
    (status, Json(body)).into_response()
}

/// The signed-in identity from the session cookie: `Some(sub)` when sign-in is on and the cookie
/// carries a live session. Project routes answer 401 without one; there is no anonymous storage.
pub fn current_user_public(state: &AppState, headers: &HeaderMap) -> Option<String> {
    current_user(state, headers)
}

fn current_user(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let oidc = state.auth.oidc.as_ref()?;
    let raw = headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|c| c.trim().strip_prefix(&format!("{SESSION_COOKIE}=")))?
        .to_string();
    verify::<crate::auth::flow::Session>(&oidc.session_secret, &raw, now()).map(|s| s.sub)
}

fn store_error(status_unavailable: StoreError) -> Response {
    match status_unavailable {
        StoreError::NotFound => json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "project not found" }),
        ),
        StoreError::StaleBase { cloud_seq } => json_response(
            StatusCode::CONFLICT,
            json!({ "error": "stale-base", "cloudSeq": cloud_seq }),
        ),
        StoreError::AlreadyExists => json_response(
            StatusCode::CONFLICT,
            json!({ "error": "a project with this id already exists" }),
        ),
        StoreError::Busy => json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "the store is busy, retry shortly" }),
        ),
        StoreError::Full => json_response(
            StatusCode::INSUFFICIENT_STORAGE,
            json!({ "error": "the store is full" }),
        ),
        StoreError::SnapshotRefused(why) | StoreError::KeyConflict(why) => {
            json_response(StatusCode::CONFLICT, json!({ "error": why }))
        }
        StoreError::Io(why) => {
            tracing::warn!("store io: {why}");
            json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "error": "the store failed" }),
            )
        }
    }
}

/// `GET /projects`
async fn list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(user) = current_user(&state, &headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "sign in to use projects" }),
        );
    };
    let rows = state.store.projects_of(&user);
    let res = match rows {
        Ok(rows) => json_response(
            StatusCode::OK,
            json!({
                "projects": rows.iter().map(|p| json!({
                    "id": p.id,
                    "title": p.title,
                    "seq": p.seq,
                    "schemaVersion": p.schema_version,
                    "createdAt": p.created_at_ms,
                })).collect::<Vec<_>>()
            }),
        ),
        Err(e) => store_error(e),
    };
    res
}

/// The open page: the ops after `after`, at most `limit` (capped).
#[derive(Clone, Deserialize)]
struct PageQuery {
    after: Option<u64>,
    limit: Option<usize>,
}

/// How many ops one `GET /projects/{id}` returns at most (then page with `?after=`).
const MAX_PAGE_LIMIT: usize = 500;
/// The default page size.
const DEFAULT_PAGE_LIMIT: usize = 200;

#[derive(Deserialize)]
struct CreateBody {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(rename = "schemaVersion", default = "default_schema_version")]
    schema_version: u32,
}

fn default_schema_version() -> u32 {
    1
}

/// `POST /projects`
async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateBody>,
) -> Response {
    let Some(user) = current_user(&state, &headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "sign in to use projects" }),
        );
    };
    let id = body.id.trim();
    if id.is_empty() || id.len() > 128 || !id.chars().all(|c| c.is_ascii_graphic() && c != '/') {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "id must be 1-128 printable characters without `/`" }),
        );
    }
    let store = Arc::clone(&state.store) as Arc<dyn Store>;
    let id_owned = id.to_string();
    let title_owned = body.title.trim().to_string();
    let created = tokio::task::spawn_blocking(move || {
        store
            .create_project_for(&id_owned, &title_owned, body.schema_version, &user)
            .map(|_| id_owned)
    })
    .await
    .unwrap_or_else(|_| Err(StoreError::Io("the store worker stopped".into())));
    match created {
        Ok(id) => json_response(StatusCode::CREATED, json!({ "id": id })),
        // only the caller's own id can conflict; another owner's id is invisible to them
        Err(e) => store_error(e),
    }
}

/// `GET /projects/:id` — open: the snapshot (if any) and the ops after it, so a client can
/// restore the resolved state and replay the rest.
async fn open(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(page): Query<PageQuery>,
) -> Response {
    let Some(user) = current_user(&state, &headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "sign in to use projects" }),
        );
    };
    // store calls block on the writer thread: keep them off the async workers — one blocking
    // job for the whole read, so a page is one hop to the writer
    let store = Arc::clone(&state.store) as Arc<dyn Store>;
    let user2 = user.clone();
    let id2 = id.clone();
    let page2 = page.clone();
    let opened = tokio::task::spawn_blocking(move || -> Result<_, StoreError> {
        let (user, id) = (user2, id2);
        if !store.owner_is(&user, &id) {
            // a foreign project is 404, never a leak
            return Err(StoreError::NotFound);
        }
        let snapshot = store.latest_snapshot(&user, &id)?;
        let after = page2
            .after
            .or_else(|| snapshot.as_ref().map(|s| s.seq))
            .unwrap_or(0);
        let limit = page2
            .limit
            .unwrap_or(DEFAULT_PAGE_LIMIT)
            .min(MAX_PAGE_LIMIT);
        let ops = store.ops_after(&user, &id, after, limit)?;
        let latest_seq = store.latest_seq(&user, &id)?;
        Ok((snapshot, after, limit, ops, latest_seq))
    })
    .await
    .unwrap_or_else(|_| Err(StoreError::Io("the store worker stopped".into())));
    let (snapshot, after, limit, ops, latest_seq) = match opened {
        Ok(v) => v,
        Err(e) => return store_error(e),
    };
    json_response(
        StatusCode::OK,
        json!({
            "id": id,
            "seq": latest_seq,
            "snapshot": snapshot.map(|s| json!({
                "seq": s.seq,
                "state": s.state,
                "schemaVersion": s.schema_version,
            })),
            "ops": ops.iter().map(|o| json!({
                "seq": o.seq,
                "key": o.key,
                "actor": o.actor,
                "payload": o.payload,
                "schemaVersion": o.schema_version,
            })).collect::<Vec<_>>(),
            "opsAfter": after,
            "opsLimit": limit,
            "hasMore": ops.last().is_some_and(|last| latest_seq > last.seq),
        }),
    )
}

#[derive(Deserialize)]
struct OpBody {
    key: String,
    payload: String,
    #[serde(rename = "schemaVersion", default = "default_schema_version")]
    schema_version: u32,
    #[serde(rename = "snapshotSeq")]
    snapshot_seq: Option<u64>,
    #[serde(rename = "snapshotState")]
    snapshot_state: Option<String>,
    /// Optimistic concurrency (#157): the seq the client last read or wrote. Present and stale
    /// → 409 with the current seq; absent → the MCP-style unconditional append.
    #[serde(rename = "baseSeq")]
    base_seq: Option<u64>,
}

/// `POST /projects/:id/ops` — append one op. The actor is the signed-in identity.
async fn append_op(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<OpBody>,
) -> Response {
    let Some(user) = current_user(&state, &headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "sign in to use projects" }),
        );
    };
    let store = Arc::clone(&state.store) as Arc<dyn Store>;
    let id2 = id.clone();
    let user2 = user.clone();
    let input = OpInput {
        key: body.key,
        actor: user.clone(),
        payload: body.payload,
        schema_version: body.schema_version,
    };
    let snap_seq = body.snapshot_seq;
    let snap_state = body.snapshot_state;
    let base_seq = body.base_seq;
    let appended = tokio::task::spawn_blocking(move || -> Result<_, StoreError> {
        let (user, id) = (user2, id2);
        if !store.owner_is(&user, &id) {
            // a foreign project is 404, never a leak
            return Err(StoreError::NotFound);
        }
        // optimistic concurrency (#157): check + append in ONE serialized step (a race between
        // two writers with the same base cannot both pass). A durable retry (same key) is
        // answered with its original seq whatever the base. No baseSeq = unconditional append.
        let a = match base_seq {
            Some(base) => store.append_checked(&user, &id, base, input)?,
            None => store.append(&user, &id, input)?,
        };
        // snapshot at the appended op's seq when only the state is given (the web's
        // save-and-snapshot in one call); an explicit `snapshotSeq` wins. A duplicate
        // op gets no snapshot: one already exists at that seq, and a retry must succeed.
        if let Some(state) = snap_state.filter(|_| !a.duplicate) {
            let seq = snap_seq.unwrap_or(a.seq);
            store.save_snapshot(&user, &id, seq, &state, body.schema_version)?;
        }
        Ok(a)
    })
    .await
    .unwrap_or_else(|_| Err(StoreError::Io("the store worker stopped".into())));
    match appended {
        Ok(a) => json_response(
            StatusCode::OK,
            json!({ "seq": a.seq, "duplicate": a.duplicate, "cloudSeq": a.seq }),
        ),
        Err(StoreError::StaleBase { cloud_seq }) => json_response(
            StatusCode::CONFLICT,
            json!({ "error": "stale-base", "cloudSeq": cloud_seq }),
        ),
        Err(e) => store_error(e),
    }
}

/// `GET /projects/:id/versions` — the version boundaries: every snapshot, plus the log head as
/// the final version (the ops between two snapshots are one version window each).
async fn versions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(user) = current_user(&state, &headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "sign in to use projects" }),
        );
    };
    let store = Arc::clone(&state.store) as Arc<dyn Store>;
    let opened = tokio::task::spawn_blocking(move || -> Result<_, StoreError> {
        if !store.owner_is(&user, &id) {
            return Err(StoreError::NotFound);
        }
        let snapshots = store.snapshots_of(&user, &id)?;
        let latest = store.latest_seq(&user, &id)?;
        Ok((snapshots, latest))
    })
    .await
    .unwrap_or_else(|_| Err(StoreError::Io("the store worker stopped".into())));
    let (snapshots, latest) = match opened {
        Ok(v) => v,
        Err(e) => return store_error(e),
    };
    // the versions: one entry per snapshot (the state at that seq) plus the head (the state the
    // replay from the last snapshot produces) — the client previews either by calling /state
    let mut versions: Vec<serde_json::Value> = snapshots
        .iter()
        .map(|s| {
            json!({
                "seq": s.seq,
                "kind": "snapshot",
                "schemaVersion": s.schema_version,
                "createdAt": s.created_at_ms,
            })
        })
        .collect();
    if latest > snapshots.last().map_or(0, |s| s.seq) {
        versions.push(json!({
            "seq": latest,
            "kind": "head",
            "createdAt": null,
        }));
    }
    json_response(
        StatusCode::OK,
        json!({ "versions": versions, "head": latest }),
    )
}

/// `GET /projects/:id/state?seq=N` — the resolved state at `N`: the latest snapshot ≤ N plus the
/// ops up to N (replay is the caller's; this returns the same ingredients as `open`, cut at N).
/// Without `seq`, the head.
async fn state_at(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(page): Query<StateQuery>,
) -> Response {
    let Some(user) = current_user(&state, &headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "sign in to use projects" }),
        );
    };
    let store = Arc::clone(&state.store) as Arc<dyn Store>;
    let user2 = user.clone();
    let id2 = id.clone();
    let seq_want = page.seq;
    let resolved = tokio::task::spawn_blocking(move || -> Result<_, StoreError> {
        let (user, id) = (user2, id2);
        if !store.owner_is(&user, &id) {
            return Err(StoreError::NotFound);
        }
        let head = store.latest_seq(&user, &id)?;
        let seq = seq_want.unwrap_or(head);
        if seq > head {
            return Err(StoreError::SnapshotRefused(
                "the requested seq is ahead of the log",
            ));
        }
        // the newest snapshot at or before seq
        let base = store.latest_snapshot_at(&user, &id, seq)?;
        let after = base.as_ref().map_or(0, |s| s.seq);
        // page through the window from the base snapshot to the requested seq in page-sized
        // chunks, so a long window never pulls the whole log at once and the caller always gets
        // the COMPLETE state at seq (no truncation the client would have to detect)
        let mut ops: Vec<dibibest_store::StoredOp> = Vec::new();
        let mut cursor = after;
        while cursor < seq {
            let limit = MAX_PAGE_LIMIT;
            let page = store.ops_after(&user, &id, cursor, limit)?;
            if page.is_empty() {
                break;
            }
            cursor = page
                .last()
                .map(|o| o.seq)
                .ok_or(StoreError::Io("an empty ops page".into()))?;
            ops.extend(page);
        }
        let ops: Vec<_> = ops.into_iter().filter(|o| o.seq <= seq).collect();
        Ok((head, seq, base, ops))
    })
    .await
    .unwrap_or_else(|_| Err(StoreError::Io("the store worker stopped".into())));
    match resolved {
        Ok((head, seq, base, ops)) => json_response(
            StatusCode::OK,
            json!({
                "id": id,
                "head": head,
                "seq": seq,
                "snapshot": base.map(|s| json!({
                    "seq": s.seq,
                    "state": s.state,
                    "schemaVersion": s.schema_version,
                })),
                "ops": ops.iter().map(|o| json!({
                    "seq": o.seq,
                    "key": o.key,
                    "actor": o.actor,
                    "payload": o.payload,
                    "schemaVersion": o.schema_version,
                })).collect::<Vec<_>>(),
            }),
        ),
        Err(StoreError::NotFound) => json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "project not found" }),
        ),
        Err(StoreError::SnapshotRefused(why)) => {
            json_response(StatusCode::BAD_REQUEST, json!({ "error": why }))
        }
        Err(e) => store_error(e),
    }
}

#[derive(Deserialize)]
struct StateQuery {
    seq: Option<u64>,
}

#[derive(Deserialize)]
struct RenameBody {
    title: String,
}

/// `PATCH /projects/:id` — rename, owner-only.
async fn rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<RenameBody>,
) -> Response {
    let Some(user) = current_user(&state, &headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "sign in to use projects" }),
        );
    };
    let title = body.title.trim().to_string();
    if title.is_empty() || title.len() > 200 {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "title must be 1-200 characters" }),
        );
    }
    let store = Arc::clone(&state.store) as Arc<dyn Store>;
    let id2 = id.clone();
    let title2 = title.clone();
    let renamed = tokio::task::spawn_blocking(move || store.rename_project(&user, &id2, &title2))
        .await
        .unwrap_or_else(|_| Err(StoreError::Io("the store worker stopped".into())));
    match renamed {
        Ok(()) => json_response(StatusCode::OK, json!({ "id": id, "title": title })),
        Err(e) => store_error(e),
    }
}

/// `DELETE /projects/:id` — owner-only.
async fn delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(user) = current_user(&state, &headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "sign in to use projects" }),
        );
    };
    match state.store.delete_project(&user, &id) {
        Ok(()) => json_response(StatusCode::OK, json!({ "deleted": id })),
        // a foreign project is 404, never a leak
        Err(StoreError::NotFound) => json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "project not found" }),
        ),
        Err(e) => store_error(e),
    }
}
