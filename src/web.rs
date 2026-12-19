use crate::{node::Request as NodeRequest, transport::Fleet};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::StatusCode as Code,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::MetadataExt, path::PathBuf, sync::Arc};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::Semaphore, task::JoinSet};

struct Manager {
    root: PathBuf,
    fleet: Fleet,
    host: String,
    auth: String,
    readers: Semaphore,
    journal: std::sync::Mutex<crate::journal::Journal>,
}
type App = Arc<Manager>;
async fn gate(State(app): State<App>, req: Request, next: Next) -> Response {
    let h = req.headers();
    if h.get("host").is_none_or(|v| v != app.host.as_str())
        || h.get("origin")
            .is_some_and(|v| v != format!("http://{}", app.host).as_str())
    {
        return Code::FORBIDDEN.into_response();
    }
    if req.uri().path().starts_with("/api/")
        && h.get("authorization")
            .is_none_or(|v| !bool::from(app.auth.as_bytes().ct_eq(v.as_bytes())))
    {
        return Code::UNAUTHORIZED.into_response();
    }
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    headers.insert("cache-control", "no-store".parse().unwrap());
    headers.insert("referrer-policy", "no-referrer".parse().unwrap());
    headers.insert("x-content-type-options", "nosniff".parse().unwrap());
    headers.insert("content-security-policy","default-src 'self'; frame-src https: http://127.0.0.1:* http://localhost:*; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'".parse().unwrap());
    res
}
async fn inventory(State(app): State<App>) -> Result<Json<Vec<Value>>, Code> {
    let _permit = app
        .readers
        .try_acquire()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let mut tasks = JoinSet::new();
    for i in 0..app.fleet.machine.len() {
        let app = app.clone();
        tasks.spawn(async move {
            let m = &app.fleet.machine[i];
            let reply = m
                .call(&app.root, NodeRequest::Inventory { node: m.id.clone() })
                .await;
            let report = json!({
                "id":m.id, "group":m.group,
                "transport":if m.ssh.is_some(){"ssh"}else{"local"},
                "online":reply.is_ok(),
                "resources":reply.map(|r|r.resources).unwrap_or_default()
            });
            (i, report)
        });
    }
    let mut out = vec![Value::Null; app.fleet.machine.len()];
    while let Some(row) = tasks.join_next().await {
        let (i, m) = row.map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        out[i] = m;
    }
    Ok(Json(out))
}
pub async fn serve(root: PathBuf, port: u16) -> Result<()> {
    let root = root.canonicalize()?;
    ensure!(
        root.metadata()?.mode() & 0o077 == 0,
        "use a private manager directory (0700)"
    );
    let key = root.join("key");
    let meta = key.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.mode() & 0o077 == 0 && meta.len() <= 66,
        "use a private key file (0600)"
    );
    let key = fs::read_to_string(key)?;
    let key = key.trim_end();
    ensure!(
        key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
        "use 32 random bytes as hex"
    );
    let fleet = Fleet::load(&root)?;
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let host = listener.local_addr()?.to_string();
    for integration in &fleet.app {
        ensure!(
            integration.endpoint()?.origin().ascii_serialization() != format!("http://{host}"),
            "app needs a separate origin"
        );
    }
    let app = Arc::new(Manager {
        journal: std::sync::Mutex::new(crate::journal::Journal::open(&root)?),
        root,
        fleet,
        host: host.clone(),
        auth: format!("Bearer {key}"),
        readers: Semaphore::new(2),
    });
    let router = Router::new()
        .route(
            "/",
            get(|| async { axum::response::Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/setup.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/setup.js"),
                )
            }),
        )
        .route(
            "/manager.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/manager.js"),
                )
            }),
        )
        .route(
            "/style.css",
            get(|| async {
                (
                    [("content-type", "text/css; charset=utf-8")],
                    include_str!("../web/style.css"),
                )
            }),
        )
        .route(
            "/api/apps",
            get(|State(app): State<App>| async move { Json(json!(app.fleet.app)) }),
        )
        .route("/api/fleet", get(inventory))
        .route("/api/act", axum::routing::post(act))
        .route("/api/history", get(history))
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn_with_state(app.clone(), gate))
        .with_state(app);
    println!("http://{host}");
    axum::serve(listener, router).await?;
    Ok(())
}
fn storage_error<T>(_: T) -> Code {
    Code::INTERNAL_SERVER_ERROR
}
async fn history(State(app): State<App>) -> Result<Json<Vec<Value>>, Code> {
    Ok(Json(
        app.journal
            .lock()
            .map_err(storage_error)?
            .history()
            .map_err(storage_error)?,
    ))
}
async fn act(
    State(app): State<App>,
    Json(i): Json<crate::journal::Intent>,
) -> Result<Json<Value>, Code> {
    if !crate::node::valid(&i.id)
        || i.revision.len() != 64
        || !i.revision.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(Code::BAD_REQUEST);
    }
    let index = app
        .fleet
        .machine
        .iter()
        .position(|m| m.id == i.node)
        .ok_or(Code::NOT_FOUND)?;
    if !app
        .journal
        .lock()
        .map_err(storage_error)?
        .begin(&i)
        .map_err(storage_error)?
    {
        return Err(Code::CONFLICT);
    }
    // Once admitted, finish recording the outcome even if the browser disconnects.
    tokio::spawn(async move {
        let m = &app.fleet.machine[index];
        let result = m
            .call(
                &app.root,
                NodeRequest::Act {
                    node: i.node,
                    id: i.id,
                    revision: i.revision,
                    action: i.action,
                },
            )
            .await;
        let outcome = result
            .ok()
            .and_then(|r| r.outcome)
            .unwrap_or(crate::node::Outcome::Unknown);
        app.journal
            .lock()
            .map_err(storage_error)?
            .finish(i.ticket, &json!(outcome))
            .map_err(storage_error)?;
        Ok(Json(json!({"ticket":i.ticket,"outcome":outcome})))
    })
    .await
    .map_err(storage_error)?
}
