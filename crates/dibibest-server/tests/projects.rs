//! The project storage routes (issue #86): sign-in decides who the projects belong to, and an
//! unsigned caller gets nothing.

mod common;
use axum::body::Body;
use axum::http::Request;
use axum::Router;
use common::*;
use dibibest_server::app::{router, AppState};
use dibibest_store::{SqliteStore, Store};
use serde_json::Value;
use std::sync::Arc;

/// A fixture with sign-in on: an issuer and a session secret (no live provider needed — these
/// routes only read the signed cookie).
fn signed_in_fixture() -> Fixture {
    let mut fx = fixture();
    let secret = "x".repeat(16) + "session-secret-long-enough";
    fx.config.oidc = Some(dibibest_server::config::Oidc {
        issuer: "https://idp.test/api/auth".into(),
        client_id: "dibibest-test".into(),
        client_secret: "s3cret".into(),
        session_secret: secret.clone(),
        token_auth: dibibest_server::config::TokenAuth::Basic,
    });
    fx
}

/// A `dibibest_session` cookie for `sub` signed with the fixture's secret.
fn session_cookie(fx: &Fixture, sub: &str) -> String {
    let secret = fx.config.oidc.as_ref().unwrap().session_secret.clone();
    let session = dibibest_server::auth::flow::Session {
        sub: sub.into(),
        email: format!("{sub}@example.com"),
        name: None,
        exp: 4_102_444_800, // 2100-01-01, far ahead
    };
    let token = dibibest_server::auth::session::sign(&secret, &session);
    format!("dibibest_session={token}")
}

async fn json_request(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    body: Option<String>,
) -> (axum::http::StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(c) = cookie {
        builder = builder.header("cookie", c);
    }
    let res = send(
        app,
        builder.body(Body::from(body.unwrap_or_default())).unwrap(),
    )
    .await;
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let v = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, v)
}

#[tokio::test]
async fn projects_answer_401_without_a_session() {
    let fx = signed_in_fixture();
    let app = app(&fx);
    let (status, _) = json_request(&app, "GET", "/projects", None, None).await;
    assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
    let (status, _) = json_request(
        &app,
        "POST",
        "/projects",
        None,
        Some(r#"{ "id": "a" }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_project_is_created_listed_opened_and_owned() {
    let fx = signed_in_fixture();
    let cookie = session_cookie(&fx, "user-1");
    let app = app(&fx);

    let (status, body) = json_request(
        &app,
        "POST",
        "/projects",
        Some(&cookie),
        Some(r#"{ "id": "my-schema", "title": "My Schema", "schemaVersion": 1 }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::CREATED, "{body}");

    // the same id again is a conflict, also for its owner
    let (status, _) = json_request(
        &app,
        "POST",
        "/projects",
        Some(&cookie),
        Some(r#"{ "id": "my-schema" }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::CONFLICT);

    // listed only for its owner
    let (status, body) = json_request(&app, "GET", "/projects", Some(&cookie), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["projects"].as_array().unwrap().len(), 1);
    assert_eq!(body["projects"][0]["id"], "my-schema");
    assert_eq!(body["projects"][0]["title"], "My Schema");
    let other = session_cookie(&fx, "user-2");
    let (status, body) = json_request(&app, "GET", "/projects", Some(&other), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["projects"].as_array().unwrap().len(), 0);

    // append one op, then open sees the log with the caller as its actor
    let (status, body) = json_request(
        &app,
        "POST",
        "/projects/my-schema/ops",
        Some(&cookie),
        Some(r#"{ "key": "k1", "payload": "{}", "schemaVersion": 1 }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(body["seq"], 1);

    let (status, body) =
        json_request(&app, "GET", "/projects/my-schema", Some(&cookie), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["seq"], 1);
    assert_eq!(body["ops"].as_array().unwrap().len(), 1);
    assert_eq!(body["ops"][0]["actor"], "user-1");

    // the other user cannot open, append to or delete it: 404, never a leak
    for (method, uri, body) in [
        ("GET", "/projects/my-schema", None),
        (
            "POST",
            "/projects/my-schema/ops",
            Some(r#"{ "key": "k2", "payload": "{}" }"#.into()),
        ),
        ("DELETE", "/projects/my-schema", None),
    ] {
        let (status, _) = json_request(&app, method, uri, Some(&other), body).await;
        assert_eq!(status, axum::http::StatusCode::NOT_FOUND, "{method} {uri}");
    }

    // rename, then the list carries the new title
    let (status, body) = json_request(
        &app,
        "PATCH",
        "/projects/my-schema",
        Some(&cookie),
        Some(r#"{ "title": "Renamed" }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    let (_, body) = json_request(&app, "GET", "/projects", Some(&cookie), None).await;
    assert_eq!(body["projects"][0]["title"], "Renamed");

    // an idempotent retry with snapshotState does not error on the snapshot (Cora fix)
    let (status, body) = json_request(
        &app,
        "POST",
        "/projects/my-schema/ops",
        Some(&cookie),
        Some(r#"{ "key": "k1", "payload": "{}", "snapshotState": "{}" }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(body["duplicate"], true);

    // optimistic concurrency (#157): a stale baseSeq is refused with the current head
    let (status, body) = json_request(
        &app,
        "POST",
        "/projects/my-schema/ops",
        Some(&cookie),
        Some(r#"{ "key": "k-stale", "payload": "{}", "baseSeq": 0 }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "stale-base");
    let head = body["cloudSeq"].as_u64().unwrap();

    // the current baseSeq appends fine
    let (status, body) = json_request(
        &app,
        "POST",
        "/projects/my-schema/ops",
        Some(&cookie),
        Some(format!(
            r#"{{ "key": "k-current", "payload": "{{}}", "baseSeq": {head} }}"#
        )),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(body["cloudSeq"], head + 1);

    // no baseSeq keeps the unconditional MCP-style append
    let (status, _) = json_request(
        &app,
        "POST",
        "/projects/my-schema/ops",
        Some(&cookie),
        Some(r#"{ "key": "k-nobase", "payload": "{}" }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);

    // version history (#158): snapshots are the boundaries, the head is a version
    let head_of = |body: &serde_json::Value| body["head"].as_u64().unwrap_or(0);
    let (status, _) = json_request(
        &app,
        "POST",
        "/projects/my-schema/ops",
        Some(&cookie),
        Some(
            r#"{ "key": "k2", "payload": "{\"step\":2}", "snapshotState": "{\"step\":2}" }"#.into(),
        ),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let (status, _) = json_request(
        &app,
        "POST",
        "/projects/my-schema/ops",
        Some(&cookie),
        Some(r#"{ "key": "k3", "payload": "{\"step\":3}" }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);

    let _ = head_of(&body);
    let (status, body) = json_request(
        &app,
        "GET",
        "/projects/my-schema/versions",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    let head = body["head"].as_u64().unwrap();
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    let versions = body["versions"].as_array().unwrap();
    // one snapshot (at the seq of op k2, where snapshotState was sent) + the head
    assert_eq!(versions.len(), 2, "{body}");
    assert_eq!(versions[0]["kind"], "snapshot");
    assert_eq!(versions[0]["seq"], head - 1);
    assert_eq!(versions[1]["kind"], "head");
    assert_eq!(versions[1]["seq"], head);

    // state at an early seq (before the snapshot): the op payload then, no snapshot boundary
    let (status, body) = json_request(
        &app,
        "GET",
        "/projects/my-schema/state?seq=1",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(body["seq"], 1);
    assert_eq!(body["snapshot"], serde_json::Value::Null);
    assert_eq!(body["ops"].as_array().unwrap().len(), 1);
    assert_eq!(body["ops"][0]["payload"], "{}");

    // state at the head: the snapshot + the op after it
    let (status, body) = json_request(
        &app,
        "GET",
        "/projects/my-schema/state",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["seq"], head);
    assert_eq!(body["snapshot"]["seq"], head - 1);
    assert_eq!(body["ops"].as_array().unwrap().len(), 1);

    // a seq ahead of the log is refused
    let (status, body) = json_request(
        &app,
        "GET",
        "/projects/my-schema/state?seq=99",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "{body}");

    // the owner deletes it, and the id is free again
    let (status, _) =
        json_request(&app, "DELETE", "/projects/my-schema", Some(&cookie), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let (status, _) = json_request(&app, "GET", "/projects/my-schema", Some(&cookie), None).await;
    assert_eq!(status, axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_same_id_in_two_owners_is_two_projects_and_never_a_probe() {
    let fx = signed_in_fixture();
    let a = session_cookie(&fx, "user-1");
    let b = session_cookie(&fx, "user-2");
    let app = app(&fx);

    // both create the SAME id: both succeed — an id is scoped to its owner
    let (status, _) = json_request(
        &app,
        "POST",
        "/projects",
        Some(&a),
        Some(r#"{ "id": "shared-name" }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::CREATED);
    let (status, _) = json_request(
        &app,
        "POST",
        "/projects",
        Some(&b),
        Some(r#"{ "id": "shared-name" }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::CREATED);

    // each sees only their own
    let (_, body) = json_request(&app, "GET", "/projects", Some(&a), None).await;
    assert_eq!(body["projects"][0]["id"], "shared-name");
    assert_eq!(body["projects"].as_array().unwrap().len(), 1);
    // b deleting "shared-name" removes b's copy, a's stays
    let (status, _) = json_request(&app, "DELETE", "/projects/shared-name", Some(&b), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let (_, body) = json_request(&app, "GET", "/projects", Some(&a), None).await;
    assert_eq!(body["projects"].as_array().unwrap().len(), 1);
    let (_, body) = json_request(&app, "GET", "/projects", Some(&b), None).await;
    assert_eq!(body["projects"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn open_pages_the_ops_instead_of_one_giant_answer() {
    let fx = signed_in_fixture();
    let cookie = session_cookie(&fx, "user-1");
    let app = app(&fx);

    let (status, _) = json_request(
        &app,
        "POST",
        "/projects",
        Some(&cookie),
        Some(r#"{ "id": "paged" }"#.into()),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::CREATED);
    for i in 0..10 {
        let (status, _) = json_request(
            &app,
            "POST",
            "/projects/paged/ops",
            Some(&cookie),
            Some(format!(r#"{{ "key": "k{i}", "payload": "{i}" }}"#)),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK);
    }

    // a small page comes back with hasMore
    let (status, body) =
        json_request(&app, "GET", "/projects/paged?limit=3", Some(&cookie), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["ops"].as_array().unwrap().len(), 3);
    assert_eq!(body["hasMore"], true);
    let first = body["ops"][0]["seq"].as_u64().unwrap();

    // the next page continues after it
    let (status, body) = json_request(
        &app,
        "GET",
        "/projects/paged?limit=3&after=3",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let ops = body["ops"].as_array().unwrap();
    assert_eq!(ops[0]["seq"], first + 3);

    // an absurd limit is capped, not trusted
    let (status, body) = json_request(
        &app,
        "GET",
        "/projects/paged?limit=99999999",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["opsLimit"], 500, "the cap applies");
}

#[tokio::test]
async fn an_invalid_id_is_refused() {
    let fx = signed_in_fixture();
    let cookie = session_cookie(&fx, "user-1");
    let app = app(&fx);
    for bad in ["", "a/b", "x".repeat(200).as_str()] {
        let body = serde_json::json!({ "id": bad }).to_string();
        let (status, _) = json_request(&app, "POST", "/projects", Some(&cookie), Some(body)).await;
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST, "id {bad:?}");
    }
}

#[tokio::test]
async fn the_server_its_own_projects_stay_local_and_are_not_listed() {
    let fx = signed_in_fixture();
    std::fs::create_dir_all(&fx.config.data_dir).unwrap();
    let store = SqliteStore::open(fx.config.data_dir.join("dibibest.db")).unwrap();
    store.create_project("server-own", 1).unwrap();
    let app = router(AppState::new(Arc::new(store), &fx.config));
    let cookie = session_cookie(&fx, "user-1");
    let (status, body) = json_request(&app, "GET", "/projects", Some(&cookie), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["projects"].as_array().unwrap().len(), 0, "{body}");
}
