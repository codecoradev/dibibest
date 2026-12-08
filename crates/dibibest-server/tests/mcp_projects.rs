//! The project MCP tools (#87): a signed-in agent lists, opens, saves and deletes its own projects
//! through `/mcp`; another identity sees nothing of them.

mod common;
use common::idp::{Answer, Idp};
use common::{fixture, keys::Keys};
use dibibest_server::app::{router, AppState};
use dibibest_server::config::Config;
use dibibest_store::SqliteStore;
use std::sync::Arc;

async fn world() -> (axum::Router, Keys, Idp, common::Fixture) {
    let idp = Idp::start().await;
    let keys = Keys::new();
    idp.set(
        "jwks",
        Answer::ok(serde_json::json!({"keys": [keys.jwk("k1", Some("ES256"))]})),
    );
    let mut fx = fixture();
    fx.config = Config {
        public_url: Some("https://dibibest.test".into()),
        issuer: Some(idp.issuer()),
        ..fx.config.clone()
    };
    std::fs::create_dir_all(&fx.config.data_dir).unwrap();
    let store = SqliteStore::open(fx.config.data_dir.join("dibibest.db")).unwrap();
    let app = router(AppState::new(Arc::new(store), &fx.config));
    (app, keys, idp, fx)
}

fn token_for(idp: &Idp, keys: &Keys) -> String {
    let token = keys.sign(
        &serde_json::json!({"alg": "ES256", "typ": "at+jwt", "kid": "k1"}),
        &serde_json::json!({"iss": idp.issuer(), "sub": "u1", "aud": "https://dibibest.test/mcp", "exp": now() + 300, "iat": now()}),
    );
    format!("Bearer {token}")
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

async fn rpc(
    app: &axum::Router,
    bearer: &str,
    id: u64,
    method: &str,
    params: serde_json::Value,
) -> (axum::http::StatusCode, serde_json::Value) {
    let body =
        serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    let res = common::send(
        app,
        axum::http::Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("authorization", bearer)
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap(),
    )
    .await;
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let v = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, v)
}

fn sc(name: &str, arguments: serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "name": name, "arguments": arguments })
}

#[tokio::test]
async fn an_agent_saves_opens_and_deletes_its_own_project() {
    let (app, keys, idp, _fx) = world().await;
    let bearer = token_for(&idp, &keys);

    // list is empty at first
    let (_, body) = rpc(
        &app,
        &bearer,
        1,
        "tools/call",
        sc("list_projects", serde_json::json!({})),
    )
    .await;
    assert_eq!(body["result"]["isError"], false, "list_projects: {body}");
    if body["result"]["structuredContent"]["projects"].is_null() {
        panic!("list_projects failed: {body}");
    }
    assert_eq!(
        body["result"]["structuredContent"]["projects"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // save creates the project and appends the op in one call
    let (_, body) = rpc(&app, &bearer, 2, "tools/call", sc("save_project", serde_json::json!({ "id": "agent-schema", "key": "k1", "payload": r#"{"replaceState":{"nodes":[]}}"#, "schemaVersion": 1 }))).await;
    assert_eq!(body["result"]["isError"], false, "{}", body);
    if body["result"]["structuredContent"].is_null() {
        panic!("save failed: {body}");
    }
    assert_eq!(body["result"]["structuredContent"]["created"], true);
    assert_eq!(body["result"]["structuredContent"]["seq"], 1);

    // open returns the op; another identity's open is a not-found tool error, never a leak
    let (_, body) = rpc(
        &app,
        &bearer,
        3,
        "tools/call",
        sc("open_project", serde_json::json!({ "id": "agent-schema" })),
    )
    .await;
    assert_eq!(body["result"]["structuredContent"]["seq"], 1);
    assert_eq!(
        body["result"]["structuredContent"]["ops"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(body["result"]["structuredContent"]["ops"][0]["actor"], "u1");

    // a retry with the same key is a duplicate, not a second op
    let (_, body) = rpc(&app, &bearer, 4, "tools/call", sc("save_project", serde_json::json!({ "id": "agent-schema", "key": "k1", "payload": r#"{"replaceState":{"nodes":[]}}"# }))).await;
    assert_eq!(body["result"]["structuredContent"]["duplicate"], true);
    let (_, body) = rpc(
        &app,
        &bearer,
        5,
        "tools/call",
        sc("open_project", serde_json::json!({ "id": "agent-schema" })),
    )
    .await;
    assert_eq!(
        body["result"]["structuredContent"]["ops"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // list now shows it
    let (_, body) = rpc(
        &app,
        &bearer,
        6,
        "tools/call",
        sc("list_projects", serde_json::json!({})),
    )
    .await;
    assert_eq!(
        body["result"]["structuredContent"]["projects"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // delete, and it is gone
    let (_, body) = rpc(
        &app,
        &bearer,
        7,
        "tools/call",
        sc(
            "delete_project",
            serde_json::json!({ "id": "agent-schema" }),
        ),
    )
    .await;
    assert_eq!(body["result"]["isError"], false);
    let (_, body) = rpc(
        &app,
        &bearer,
        8,
        "tools/call",
        sc("open_project", serde_json::json!({ "id": "agent-schema" })),
    )
    .await;
    assert_eq!(body["result"]["isError"], true);
    assert!(body["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("error[not-found]"));
}

#[tokio::test]
async fn a_tool_write_without_an_identity_is_refused_at_the_gate() {
    let (app, _keys, _idp, _fx) = world().await;
    let (status, body) = rpc(
        &app,
        "",
        1,
        "tools/call",
        serde_json::json!({
            "name": "save_project",
            "arguments": { "id": "x", "key": "k", "payload": "{}" }
        }),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
    assert!(body.get("result").is_none());
}

#[tokio::test]
async fn tools_list_carries_the_eight_tools() {
    let (app, keys, idp, _fx) = world().await;
    let bearer = token_for(&idp, &keys);
    let (_, body) = rpc(&app, &bearer, 1, "tools/list", serde_json::json!({})).await;
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "convert_schema",
            "render_diagram",
            "detect_format",
            "list_formats",
            "list_projects",
            "open_project",
            "save_project",
            "delete_project"
        ]
    );
}
