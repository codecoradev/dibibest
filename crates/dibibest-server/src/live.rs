//! Live editing over a WebSocket (spike, issue #88). See `docs/spikes/live-editing.md`.
//!
//! `GET /v1/live/{project}?since_seq=N&actor=name` upgrades to a WebSocket whose frames are in [`frames`]. The
//! room actor in [`room`] orders the changes, [`gate`] decides what is let in, [`text`] rebases. Authentication
//! is a stub here: the actor is a query parameter. The real build takes it from the session.

pub mod frames;
pub mod gate;
pub mod room;
pub mod text;

use crate::app::AppState;
use crate::auth::jwt::{TokenError, VerifyOptions};
use crate::projects::json_response;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use dibibest_store::SqliteStore;
use dibibest_store::Store;
use frames::{ClientFrame, RejectCode, ServerFrame};
use futures_util::{SinkExt, StreamExt};
use gate::Actor;
use room::{Next, RoomConfig, RoomHandle};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use text::Change;

/// The rooms of one server, one per project, started when first used.
///
/// The spike never stops a room (no idle eviction) and holds the map's lock while a room loads from the log.
pub struct Rooms {
    cfg: RoomConfig,
    map: tokio::sync::Mutex<HashMap<(String, String), RoomHandle>>,
}

impl Rooms {
    pub fn new(cfg: RoomConfig) -> Self {
        Self {
            cfg,
            map: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    pub async fn get(
        &self,
        store: &Arc<SqliteStore>,
        owner: &str,
        project: &str,
    ) -> Result<RoomHandle, dibibest_store::StoreError> {
        let key = (owner.to_string(), project.to_string());
        // check without holding the lock across the (slow) load
        if let Some(h) = self.map.lock().await.get(&key) {
            return Ok(h.clone());
        }
        // load OUTSIDE the mutex: one slow or large project must not block every other room
        let h = RoomHandle::open(store.clone(), owner, project, self.cfg.clone()).await?;
        let mut map = self.map.lock().await;
        // take the map's entry if another task loaded it while we were loading: returning ours
        // would give the project a second actor with its own seq (breaking the order guarantee)
        match map.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => Ok(e.get().clone()),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(h.clone());
                Ok(h)
            }
        }
    }

    pub async fn len(&self) -> usize {
        self.map.lock().await.len()
    }

    pub async fn is_empty(&self) -> bool {
        self.len().await == 0
    }
}

/// Verifies an agent's bearer token (the same JWTs the MCP endpoint accepts) and returns the
/// identity (`sub`) — the shared verification path, so one change keeps both in step.
async fn verify_agent_token(
    state: &AppState,
    ctx: &crate::mcp::Ctx<'_>,
    token: &str,
) -> Result<String, String> {
    let Some(jwks_uri) = ctx.provider.discovery().await.ok().and_then(|d| d.jwks_uri) else {
        return Err("the identity provider cannot be reached".into());
    };
    let resource = ctx.resource();
    let opts = VerifyOptions {
        issuer: ctx.issuer,
        audience: &resource,
        jwks_uri: &jwks_uri,
        now: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX)),
    };
    match state.auth.verifier.verify(token, &opts).await {
        Ok(claims) => {
            // a write needs a write scope — identity scopes (openid) or no scopes at all do
            // not authorize edits on someone's project (#89 defines the final scope set)
            let granted = claims.scope.as_deref().unwrap_or("");
            let ok = granted
                .split(' ')
                .any(|s| matches!(s, "write" | "projects:write" | "live:write" | "mcp:use"));
            if !ok {
                return Err(format!(
                    "the token's scopes ({}) do not allow editing",
                    if granted.is_empty() { "none" } else { granted }
                ));
            }
            Ok(claims.sub)
        }
        Err(TokenError::Invalid(why)) => Err(format!("token refused: {why}")),
        Err(TokenError::Unavailable(_)) => Err("the signing keys cannot be fetched".into()),
    }
}

pub fn routes() -> Router<AppState> {
    routes_with(RoomConfig::default())
}

/// The routes with a room config of their own (the tests use small windows and queues).
pub fn routes_with(cfg: RoomConfig) -> Router<AppState> {
    routes_with_rooms(Arc::new(Rooms::new(cfg)))
}

/// The routes over rooms the caller holds, so that a test (or a future MCP entry point in the same process) can
/// reach a room without a socket.
pub fn routes_with_rooms(rooms: Arc<Rooms>) -> Router<AppState> {
    Router::new()
        .route("/v1/live/{project}", get(connect))
        .route("/v1/live/{project}/agent-changes", post(agent_changes))
        .layer(Extension(rooms))
}

#[derive(Deserialize)]
struct ConnectQuery {
    since_seq: Option<u64>,
}

fn store_error(e: dibibest_store::StoreError) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({ "error": e.to_string() })),
    )
        .into_response()
}

async fn connect(
    ws: WebSocketUpgrade,
    Path(project): Path<String>,
    Query(q): Query<ConnectQuery>,
    State(state): State<AppState>,
    headers: HeaderMap,
    Extension(rooms): Extension<Arc<Rooms>>,
) -> Response {
    // #160: the spike's stub is replaced by the real identity — the session cookie (the same
    // one the project REST routes read, SameSite=Lax so a cross-site page cannot attach it),
    // and the room only opens for the owner of the project. Defence in depth: an Origin header
    // that is present must match the server's host (browsers do not apply CORS to WebSocket
    // handshakes; this is the one check that closes that gap).
    if let Some(origin) = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
    {
        let host = headers
            .get(axum::http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let origin_host = origin
            .trim_start_matches("http://")
            .trim_start_matches("https://");
        if !origin_host.is_empty() && origin_host != host {
            return json_response(
                StatusCode::FORBIDDEN,
                serde_json::json!({ "error": "cross-origin live editing is refused" }),
            );
        }
    }
    let Some(user) = crate::projects::current_user_public(&state, &headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "sign in to edit live" }),
        );
    };
    let store = Arc::clone(&state.store);
    let user2 = user.clone();
    let project2 = project.clone();
    let owned = tokio::task::spawn_blocking(move || {
        use dibibest_store::Store;
        store.owner_is(&user2, &project2)
    })
    .await
    .unwrap_or(false);
    if !owned {
        // a foreign project is 404, never a leak
        return json_response(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "project not found" }),
        );
    }
    let room = match rooms.get(&state.store, &user, &project).await {
        Ok(r) => r,
        Err(e) => return store_error(e),
    };
    let actor = Actor::human(user);
    ws.max_message_size(1 << 20)
        .on_upgrade(move |socket| session(socket, room, actor, q.since_seq))
}

/// One connection: a writer task drains the queue the room fills, this task reads frames and hands them to the
/// room. Neither waits for the other.
async fn session(socket: WebSocket, room: RoomHandle, actor: Actor, since: Option<u64>) {
    let (mut sink, mut stream) = socket.split();
    let queue = room.new_queue();
    let Some(info) = room.join(&actor.name, since, queue.clone()).await else {
        return;
    };
    let conn = info.conn;
    let writer = {
        let (queue, room) = (queue.clone(), room.clone());
        tokio::spawn(async move {
            loop {
                match queue.next().await {
                    Next::Frame(f) => {
                        if sink
                            .send(Message::Text(f.to_string().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Next::NeedResync => room.resync(conn).await,
                    Next::Closed => break,
                }
            }
            let _ = sink.close().await;
        })
    };
    while let Some(Ok(msg)) = stream.next().await {
        let Message::Text(t) = msg else {
            if matches!(msg, Message::Close(_)) {
                break;
            }
            continue;
        };
        match serde_json::from_str::<ClientFrame>(&t) {
            Ok(ClientFrame::Submit {
                key,
                base_seq,
                changes,
            }) => {
                room.submit_from(conn, actor.clone(), key, base_seq, changes)
                    .await
            }
            Ok(ClientFrame::Presence { cursor, selection }) => {
                room.presence(conn, cursor, selection).await
            }
            Err(e) => {
                // Straight into the queue: not worth a trip to the room.
                let f = ServerFrame::Rejected {
                    key: None,
                    code: RejectCode::BadFrame,
                    message: e.to_string(),
                    seq: 0,
                };
                queue.push_control_public(Arc::from(serde_json::to_string(&f).unwrap_or_default()));
            }
        }
    }
    room.leave(conn).await;
    writer.abort();
}

#[derive(Deserialize)]
struct AgentChanges {
    key: String,
    base_seq: u64,
    changes: Vec<Change>,
}

/// The entry point that is not a socket: what an MCP tool or a REST client would call. The actor is a body
/// field in the spike; the real build takes it from the grant.
async fn agent_changes(
    Path(project): Path<String>,
    State(state): State<AppState>,
    headers: HeaderMap,
    Extension(rooms): Extension<Arc<Rooms>>,
    Json(body): Json<AgentChanges>,
) -> Response {
    // #160: two identity paths, both checked for ownership — a session cookie (a person posting
    // a change for their project) or a bearer token (an agent, verified like the MCP endpoint).
    // Without either: 401. The actor of the change is always the verified identity.
    let identity = if let Some(user) = crate::projects::current_user_public(&state, &headers) {
        user
    } else {
        let Some(ctx) = crate::mcp::Ctx::new(&state.auth) else {
            return json_response(
                StatusCode::UNAUTHORIZED,
                serde_json::json!({ "error": "sign in to submit agent changes" }),
            );
        };
        let Some(token) = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        else {
            return json_response(
                StatusCode::UNAUTHORIZED,
                serde_json::json!({ "error": "sign in to submit agent changes" }),
            );
        };
        let token = token.strip_prefix("Bearer ").unwrap_or(token);
        match verify_agent_token(&state, &ctx, token).await {
            Ok(identity) => identity,
            Err(e) => {
                return json_response(StatusCode::UNAUTHORIZED, serde_json::json!({ "error": e }))
            }
        }
    };
    let store = Arc::clone(&state.store);
    let identity2 = identity.clone();
    let project2 = project.clone();
    let owned = tokio::task::spawn_blocking(move || {
        use dibibest_store::Store;
        store.owner_is(&identity2, &project2)
    })
    .await
    .unwrap_or(false);
    if !owned {
        return json_response(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "project not found" }),
        );
    }
    let room = match rooms.get(&state.store, &identity, &project).await {
        Ok(r) => r,
        Err(e) => return store_error(e),
    };
    match room
        .submit(
            Actor::agent(identity),
            body.key,
            body.base_seq,
            body.changes,
        )
        .await
    {
        Ok(a) => {
            Json(serde_json::json!({ "seq": a.seq, "duplicate": a.duplicate })).into_response()
        }
        Err(r) => {
            let status = match r.code {
                RejectCode::Refused => StatusCode::UNPROCESSABLE_ENTITY,
                RejectCode::TooOld | RejectCode::BaseInFuture | RejectCode::KeyConflict => {
                    StatusCode::CONFLICT
                }
                RejectCode::Busy => StatusCode::SERVICE_UNAVAILABLE,
                RejectCode::BadFrame | RejectCode::BadChange => StatusCode::BAD_REQUEST,
                RejectCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (
                status,
                Json(serde_json::json!({ "code": r.code, "message": r.message, "seq": r.seq })),
            )
                .into_response()
        }
    }
}
