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
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dibibest_store::{OpInput, Store, StoreError};
use serde::Deserialize;
use serde_json::json;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects", get(list).post(create))
        .route("/projects/{id}", get(open).delete(delete))
        .route("/projects/{id}/ops", post(append_op))
}

/// Milliseconds since the Unix epoch (0 if the clock is before it).
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn json_response(status: StatusCode, body: serde_json::Value) -> Response {
    (status, Json(body)).into_response()
}

/// The signed-in identity from the session cookie: `Some(sub)` when sign-in is on and the cookie
/// carries a live session. Project routes answer 401 without one; there is no anonymous storage.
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

#[derive(Deserialize)]
struct CreateBody {
    id: String,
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
    match state
        .store
        .create_project_for(id, body.schema_version, &user)
    {
        Ok(()) => json_response(StatusCode::CREATED, json!({ "id": id })),
        Err(e) => store_error(e),
    }
}

/// `GET /projects/:id` — open: the snapshot (if any) and the ops after it, so a client can
/// restore the resolved state and replay the rest.
async fn open(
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
    if let Err(e) = state.store.owner_of(&id) {
        return store_error(e);
    }
    let owner = state.store.owner_of(&id).unwrap_or_default();
    if owner != user {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "project not found" }),
        );
    }
    let snapshot = match state.store.latest_snapshot(&id) {
        Ok(s) => s,
        Err(e) => return store_error(e),
    };
    let after = snapshot.as_ref().map_or(0, |s| s.seq);
    let ops = match state.store.ops_after(&id, after, usize::MAX) {
        Ok(o) => o,
        Err(e) => return store_error(e),
    };
    let latest_seq = match state.store.latest_seq(&id) {
        Ok(s) => s,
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
        }),
    )
}

#[derive(Deserialize)]
struct OpBody {
    key: String,
    payload: String,
    #[serde(rename = "schemaVersion", default = "default_schema_version")]
    schema_version: u32,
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
    if let Err(e) = state.store.owner_of(&id) {
        return store_error(e);
    }
    let owner = state.store.owner_of(&id).unwrap_or_default();
    if owner != user {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "project not found" }),
        );
    }
    let input = OpInput {
        key: body.key,
        actor: user.clone(),
        payload: body.payload,
        schema_version: body.schema_version,
    };
    match state.store.append(&id, input) {
        Ok(a) => json_response(
            StatusCode::OK,
            json!({ "seq": a.seq, "duplicate": a.duplicate }),
        ),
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
    if let Err(e) = state.store.owner_of(&id) {
        return store_error(e);
    }
    let owner = state.store.owner_of(&id).unwrap_or_default();
    if owner != user {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "project not found" }),
        );
    }
    match state.store.delete_project(&id) {
        Ok(()) => json_response(StatusCode::OK, json!({ "deleted": id })),
        Err(e) => store_error(e),
    }
}
