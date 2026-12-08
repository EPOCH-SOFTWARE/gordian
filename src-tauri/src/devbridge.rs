//! Development-only HTTP bridge to the running app.
//!
//! Lets the UI run in an ordinary browser tab against the *real* engine and
//! app state, which makes it possible to drive and screenshot the interface
//! with browser tooling. Each POST `/invoke/<command>` calls the same
//! command function the webview uses; `/events` drains the events emitted
//! since the last poll.
//!
//! Only compiled with `--features devbridge` and bound to 127.0.0.1, so it
//! never ships in a release build.

use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Listener, Manager};

use crate::commands::{self, AppState, CmdError};

const ADDR: &str = "127.0.0.1:1430";

pub fn start(app: AppHandle) {
    // Bridge sessions are driven from a browser or scripts; keep the native
    // window out of the way so testing never pops up on the user's screen.
    if std::env::var_os("GORDIAN_BRIDGE_SHOW_WINDOW").is_none() {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.hide();
        }
    }
    let events: Arc<Mutex<Vec<Value>>> = Arc::default();
    for name in ["open-progress", "search", "open-paths-available", "menu"] {
        let sink = events.clone();
        app.listen_any(name, move |e| {
            let payload: Value = serde_json::from_str(e.payload()).unwrap_or(Value::Null);
            sink.lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(json!({ "event": name, "payload": payload }));
        });
    }

    std::thread::spawn(move || {
        let server = match tiny_http::Server::http(ADDR) {
            Ok(s) => s,
            Err(e) => return log::warn!("dev bridge could not bind {ADDR}: {e}"),
        };
        log::info!("dev bridge listening on http://{ADDR}");
        for mut req in server.incoming_requests() {
            let (app, events) = (app.clone(), events.clone());
            std::thread::spawn(move || {
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let url = req.url().to_string();
                let (status, out) = if url == "/events" {
                    (
                        200,
                        Value::Array(std::mem::take(
                            &mut *events.lock().unwrap_or_else(|p| p.into_inner()),
                        )),
                    )
                } else if let Some(cmd) = url.strip_prefix("/invoke/") {
                    let args: Value = serde_json::from_str(&body).unwrap_or_else(|_| json!({}));
                    match tauri::async_runtime::block_on(dispatch(&app, cmd, &args)) {
                        Ok(v) => (200, v),
                        Err(v) => (500, v),
                    }
                } else {
                    (404, Value::Null)
                };
                let header = tiny_http::Header::from_bytes("Content-Type", "application/json")
                    .expect("static header");
                let _ = req.respond(
                    tiny_http::Response::from_string(out.to_string())
                        .with_status_code(status)
                        .with_header(header),
                );
            });
        }
    });
}

fn reply<T: Serialize>(r: Result<T, CmdError>) -> Result<Value, Value> {
    r.map(|v| serde_json::to_value(v).unwrap_or(Value::Null))
        .map_err(|e| serde_json::to_value(e).unwrap_or(Value::Null))
}

async fn dispatch(app: &AppHandle, cmd: &str, a: &Value) -> Result<Value, Value> {
    macro_rules! arg {
        ($name:literal) => {
            serde_json::from_value(a.get($name).cloned().unwrap_or(Value::Null))
                .map_err(|e| json!({ "kind": "bad_args", "message": format!("{}: {e}", $name), "snippet": [] }))?
        };
    }
    let st = || app.state::<AppState>();
    match cmd {
        "open_file" => reply(commands::open_file(app.clone(), st(), arg!("path")).await),
        "open_clipboard" => reply(commands::open_clipboard(app.clone(), st()).await),
        "open_url" => reply(commands::open_url(app.clone(), st(), arg!("url")).await),
        "file_state" => reply(commands::file_state(st(), arg!("docId")).await),
        "cancel_open" => reply(commands::cancel_open(st()).await),
        "close_doc" => reply(commands::close_doc(st(), arg!("docId")).await),
        "set_recent" => reply(commands::set_recent(app.clone(), st(), arg!("paths")).await),
        "take_pending_paths" => reply(commands::take_pending_paths(st()).await),
        "get_rows" => {
            reply(commands::get_rows(st(), arg!("docId"), arg!("start"), arg!("count")).await)
        }
        "toggle" => {
            reply(commands::toggle(st(), arg!("docId"), arg!("node"), arg!("expand")).await)
        }
        "expand_all" => reply(commands::expand_all(st(), arg!("docId"), arg!("node")).await),
        "collapse_all" => reply(commands::collapse_all(st(), arg!("docId")).await),
        "reveal" => reply(commands::reveal(st(), arg!("docId"), arg!("node")).await),
        "find_path" => reply(commands::find_path(st(), arg!("docId"), arg!("path")).await),
        "parent_row" => reply(commands::parent_row(st(), arg!("docId"), arg!("node")).await),
        "node_detail" => reply(commands::node_detail(st(), arg!("docId"), arg!("node")).await),
        "node_span" => reply(commands::node_span(st(), arg!("docId"), arg!("node")).await),
        "copy_node" => reply(
            commands::copy_node(
                app.clone(),
                st(),
                arg!("docId"),
                arg!("node"),
                arg!("format"),
            )
            .await,
        ),
        "copy_text" => reply(commands::copy_text(app.clone(), arg!("text")).await),
        "export_node" => reply(
            commands::export_node(
                st(),
                arg!("docId"),
                arg!("node"),
                arg!("dest"),
                arg!("format"),
            )
            .await,
        ),
        "search_start" => {
            reply(commands::search_start(app.clone(), st(), arg!("docId"), arg!("opts")).await)
        }
        "search_cancel" => reply(commands::search_cancel(st()).await),
        "table_info" => reply(commands::table_info(st(), arg!("docId"), arg!("node")).await),
        "table_sort" => {
            reply(commands::table_sort(st(), arg!("docId"), arg!("node"), arg!("sort")).await)
        }
        "table_rows" => reply(
            commands::table_rows(
                st(),
                arg!("docId"),
                arg!("node"),
                arg!("start"),
                arg!("count"),
                arg!("columns"),
                arg!("sort"),
            )
            .await,
        ),
        "table_export" => reply(
            commands::table_export(
                st(),
                arg!("docId"),
                arg!("node"),
                arg!("columns"),
                arg!("sort"),
                arg!("dest"),
            )
            .await,
        ),
        "run_query" => {
            reply(commands::run_query(st(), arg!("docId"), arg!("query"), arg!("limit")).await)
        }
        "hit_views" => reply(commands::hit_views(st(), arg!("docId"), arg!("nodes")).await),
        _ => Err(
            json!({ "kind": "unknown", "message": format!("unknown command {cmd}"), "snippet": [] }),
        ),
    }
}
