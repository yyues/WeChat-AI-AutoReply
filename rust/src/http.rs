//! Axum HTTP API compatible with the existing React control center.

use crate::paths;
use crate::sandbox;
use crate::service::AppService;
use crate::stickers;
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use tokio_stream::wrappers::ReceiverStream;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

type Svc = Arc<AppService>;

fn ok_json(value: Value) -> Response {
    Json(value).into_response()
}

fn err_json(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"detail": message}))).into_response()
}

fn api_result(result: Result<Value, String>) -> Response {
    match result {
        Ok(v) => ok_json(v),
        Err(e) => err_json(StatusCode::BAD_REQUEST, &e),
    }
}

fn body_str(body: &Value, key: &str) -> String {
    body.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string()
}

fn body_bool(body: &Value, key: &str, default: bool) -> bool {
    body.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

pub fn build_router(svc: Svc) -> Router {
    let api = Router::new()
        .route("/api/health", get(health))
        .route("/api/stream", get(stream))
        .route("/api/bot/start", post(bot_start))
        .route("/api/bot/stop", post(bot_stop))
        .route("/api/bot/restart", post(bot_restart))
        .route("/api/wechat/toggle-offscreen", post(toggle_offscreen))
        .route("/api/desktop-shortcut", post(desktop_shortcut))
        .route("/api/logs/open", post(logs_open))
        .route("/api/logs/clear", post(logs_clear))
        .route("/api/engine", get(engine_get).put(engine_put))
        .route("/api/stickers", get(stickers_get))
        .route("/api/stickers/config", put(stickers_config_put))
        .route("/api/stickers/upload", post(stickers_upload))
        .route("/api/stickers/update", post(stickers_update))
        .route("/api/stickers/delete", post(stickers_delete))
        .route("/api/stickers/file/{id}", get(stickers_file))
        .route("/api/lists", get(lists_get))
        .route("/api/whitelist/mode", put(whitelist_mode))
        .route("/api/whitelist/config", post(whitelist_config_save))
        .route("/api/whitelist/add", post(whitelist_add))
        .route("/api/lists/{kind}/add", post(lists_add))
        .route("/api/lists/{kind}/remove", post(lists_remove))
        .route("/api/profiles", get(profiles_get))
        .route("/api/profiles/self", post(self_profile_save))
        .route("/api/profiles/self/{name}", delete(self_profile_delete))
        .route("/api/profiles/self/{name}/default", post(self_profile_default))
        .route("/api/profiles/contact", post(contact_profile_save))
        .route("/api/profiles/contact/{contact}", delete(contact_profile_delete))
        .route("/api/custom-replies", get(custom_replies_get).post(custom_reply_save))
        .route("/api/custom-replies/toggle", post(custom_reply_toggle))
        .route("/api/custom-replies/preview", post(custom_reply_preview))
        .route("/api/custom-replies/{name}", delete(custom_reply_delete))
        .route("/api/analyze", get(analyze_get).post(analyze_start))
        .route("/api/analyze/status", get(analyze_status))
        .route("/api/analyze/batch", post(analyze_batch_start))
        .route("/api/analyze/batch/status", get(analyze_batch_status))
        .route("/api/kb", get(kb_get))
        .route("/api/kb/config", put(kb_config))
        .route("/api/kb/upload", post(kb_upload))
        .route("/api/kb/note", post(kb_note))
        .route("/api/kb/toggle", post(kb_toggle))
        .route("/api/kb/delete", post(kb_delete))
        .route("/api/kb/doc/{doc_id}", get(kb_doc))
        .route("/api/kb/open-folder", post(kb_open_folder))
        .route("/api/kb/search", post(kb_search))
        .route("/api/sandbox", post(sandbox))
        .route("/api/sandbox/inspect", post(sandbox_inspect))
        .route("/api/proactive", get(proactive_get))
        .route("/api/proactive/settings", put(proactive_settings))
        .route("/api/proactive/contacts", post(proactive_contact_save))
        .route("/api/proactive/contacts/{name}", delete(proactive_contact_delete))
        .route("/api/proactive/drafts/action", post(proactive_draft_action))
        .route("/api/proactive/trigger", post(proactive_trigger))
        .route("/api/proactive/open-folder", post(proactive_open_folder))
        .route("/", get(index_html))
        .with_state(svc);

    let ui_dir = paths::ui_dist_dir();
    if ui_dir.exists() {
        let index = ui_dir.join("index.html");
        let serve = ServeDir::new(ui_dir).fallback(ServeFile::new(index));
        api.fallback_service(serve).layer(CorsLayer::permissive())
    } else {
        api.layer(CorsLayer::permissive())
    }
}

async fn index_html() -> Response {
    let index = paths::ui_dist_dir().join("index.html");
    match fs::read(&index) {
        Ok(bytes) => {
            let mut resp = (StatusCode::OK, bytes).into_response();
            resp.headers_mut().insert(
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("text/html; charset=utf-8"),
            );
            resp.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store, no-cache, must-revalidate"),
            );
            resp
        }
        Err(_) => (StatusCode::NOT_FOUND, "UI not built").into_response(),
    }
}

async fn health(State(svc): State<Svc>) -> Response {
    ok_json(json!({"ok": true, "config_error": svc.config_error()}))
}

async fn stream(State(svc): State<Svc>) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(64);
    tokio::spawn(async move {
        let (text, offset, mut gen_id) = svc.log_snapshot();
        let first = json!({"type": "logs", "reset": true, "data": text});
        if tx.send(Ok(Event::default().data(first.to_string()))).await.is_err() {
            return;
        }
        let mut offset = offset;
        let mut last_status: Option<Value> = None;
        loop {
            let st = svc.get_status();
            if last_status.as_ref() != Some(&st) {
                last_status = Some(st.clone());
                let frame = json!({"type": "status", "data": st});
                if tx.send(Ok(Event::default().data(frame.to_string()))).await.is_err() {
                    return;
                }
            }
            let (text, new_offset, new_gen, reset) = svc.read_logs(offset, gen_id);
            offset = new_offset;
            gen_id = new_gen;
            if reset {
                let frame = json!({"type": "logs", "reset": true, "data": text});
                if tx.send(Ok(Event::default().data(frame.to_string()))).await.is_err() {
                    return;
                }
            } else if !text.is_empty() {
                let frame = json!({"type": "logs", "data": text});
                if tx.send(Ok(Event::default().data(frame.to_string()))).await.is_err() {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });
    let stream = ReceiverStream::new(rx);
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

async fn bot_start(State(svc): State<Svc>) -> Response {
    ok_json(svc.start_bot())
}

async fn bot_stop(State(svc): State<Svc>) -> Response {
    ok_json(svc.stop_bot())
}

async fn bot_restart(State(svc): State<Svc>) -> Response {
    ok_json(svc.restart_bot())
}

async fn toggle_offscreen(State(svc): State<Svc>) -> Response {
    ok_json(svc.toggle_offscreen_wechat())
}

async fn desktop_shortcut(State(svc): State<Svc>) -> Response {
    ok_json(svc.create_desktop_shortcut())
}

async fn logs_open(State(svc): State<Svc>) -> Response {
    ok_json(svc.open_log_file())
}

async fn logs_clear(State(svc): State<Svc>) -> Response {
    match svc.clear_logs() {
        Ok(()) => ok_json(json!({"ok": true})),
        Err(e) => err_json(StatusCode::BAD_REQUEST, &e),
    }
}

async fn engine_get(State(svc): State<Svc>) -> Response {
    ok_json(svc.engine_payload())
}

async fn engine_put(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    api_result(svc.save_engine_public(&body))
}

async fn lists_get(State(svc): State<Svc>) -> Response {
    ok_json(svc.lists_payload())
}

async fn stickers_get(State(svc): State<Svc>) -> Response {
    ok_json(svc.stickers_payload())
}

async fn stickers_config_put(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    api_result(svc.save_stickers_config(&body))
}

async fn stickers_upload(State(svc): State<Svc>, mut multipart: Multipart) -> Response {
    let tmpdir = std::env::temp_dir().join(format!("sticker_upload_{}", uuid::Uuid::new_v4().simple()));
    if let Err(e) = fs::create_dir_all(&tmpdir) {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, &format!("创建临时目录失败: {}", e));
    }
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    let mut used = std::collections::HashSet::new();
    loop {
        match multipart.next_field().await {
            Ok(Some(field)) => {
                let raw_name = field.file_name().unwrap_or("sticker").to_string();
                let base = std::path::Path::new(&raw_name)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("sticker")
                    .to_string();
                let safe_name = regex::Regex::new(r#"[\\/:*?"<>|]+"#).unwrap().replace_all(&base, "_").to_string();
                let safe_name = if safe_name.trim().is_empty() { "sticker".to_string() } else { safe_name };
                let mut candidate = safe_name.clone();
                let mut n = 1;
                while used.contains(&candidate.to_lowercase()) {
                    let p = std::path::Path::new(&safe_name);
                    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("sticker");
                    let ext = p.extension().and_then(|s| s.to_str()).map(|e| format!(".{}", e)).unwrap_or_default();
                    candidate = format!("{}_{}{}", stem, n, ext);
                    n += 1;
                }
                used.insert(candidate.to_lowercase());
                match field.bytes().await {
                    Ok(bytes) => {
                        let dst = tmpdir.join(&candidate);
                        if fs::write(&dst, &bytes).is_ok() {
                            paths.push(dst);
                        }
                    }
                    Err(e) => {
                        let _ = fs::remove_dir_all(&tmpdir);
                        return err_json(StatusCode::BAD_REQUEST, &format!("读取上传文件失败: {}", e));
                    }
                }
            }
            Ok(None) => break,
            Err(e) => {
                let _ = fs::remove_dir_all(&tmpdir);
                return err_json(StatusCode::BAD_REQUEST, &format!("解析上传内容失败: {}", e));
            }
        }
    }
    let result = tokio::task::spawn_blocking(move || {
        let res = svc.stickers_upload(&paths);
        let _ = fs::remove_dir_all(&tmpdir);
        res
    })
    .await
    .unwrap_or_else(|e| json!({"added": 0, "errors": [e.to_string()], "message": e.to_string()}));
    ok_json(result)
}

async fn stickers_update(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    api_result(svc.stickers_update(&body))
}

async fn stickers_delete(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    api_result(svc.stickers_delete(&body_str(&body, "id")))
}

async fn stickers_file(Path(id): Path<String>) -> Response {
    let Some(path) = stickers::get_entry_file(&id) else {
        return err_json(StatusCode::NOT_FOUND, "未找到该表情文件");
    };
    match fs::read(&path) {
        Ok(bytes) => {
            let mut headers = axum::http::HeaderMap::new();
            if let Ok(v) = axum::http::HeaderValue::from_str(stickers::content_type_of(&path)) {
                headers.insert(axum::http::header::CONTENT_TYPE, v);
            }
            if let Ok(v) = axum::http::HeaderValue::from_str("no-cache") {
                headers.insert(axum::http::header::CACHE_CONTROL, v);
            }
            (headers, bytes).into_response()
        }
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn whitelist_mode(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let enabled = body_bool(&body, "enabled", true);
    api_result(svc.set_whitelist_mode(enabled))
}

async fn whitelist_config_save(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    api_result(svc.save_whitelist_config(&body))
}

async fn whitelist_add(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let name = body_str(&body, "name");
    let kind = body_str(&body, "kind");
    let username = body_str(&body, "username");
    api_result(svc.add_whitelist_target(&name, &kind, &username))
}

async fn lists_add(State(svc): State<Svc>, Path(kind): Path<String>, Json(body): Json<Value>) -> Response {
    api_result(svc.add_list_item(&kind, &body_str(&body, "value")))
}

async fn lists_remove(State(svc): State<Svc>, Path(kind): Path<String>, Json(body): Json<Value>) -> Response {
    api_result(svc.remove_list_item(&kind, &body_str(&body, "value")))
}

async fn profiles_get(State(svc): State<Svc>) -> Response {
    ok_json(svc.profiles_payload())
}

async fn self_profile_save(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let name = body_str(&body, "name");
    let profile = body.get("profile").cloned().unwrap_or(json!({}));
    api_result(svc.upsert_self_profile(&name, &profile))
}

async fn self_profile_delete(State(svc): State<Svc>, Path(name): Path<String>) -> Response {
    api_result(svc.delete_self_profile(&name))
}

async fn self_profile_default(State(svc): State<Svc>, Path(name): Path<String>) -> Response {
    api_result(svc.set_default_self_profile(&name))
}

async fn contact_profile_save(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let contact = body_str(&body, "contact");
    let profile = body.get("profile").cloned().unwrap_or(json!({}));
    api_result(svc.upsert_contact_profile(&contact, &profile))
}

async fn contact_profile_delete(State(svc): State<Svc>, Path(contact): Path<String>) -> Response {
    api_result(svc.delete_contact_profile(&contact))
}

async fn custom_replies_get(State(svc): State<Svc>) -> Response {
    ok_json(svc.custom_replies_payload())
}

async fn custom_reply_save(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let name = body_str(&body, "name");
    let content = body_str(&body, "content");
    let enabled = body_bool(&body, "enabled", true);
    api_result(svc.upsert_custom_reply(&name, &content, enabled))
}

async fn custom_reply_toggle(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let name = body_str(&body, "name");
    let enabled = body_bool(&body, "enabled", true);
    api_result(svc.toggle_custom_reply(&name, enabled))
}

async fn custom_reply_preview(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let message = body_str(&body, "message");
    let sender = body_str(&body, "sender");
    let history = body_str(&body, "history");
    api_result(svc.preview_custom_reply(&message, &sender, &history))
}

async fn custom_reply_delete(State(svc): State<Svc>, Path(name): Path<String>) -> Response {
    api_result(svc.delete_custom_reply(&name))
}

async fn analyze_get(State(svc): State<Svc>) -> Response {
    ok_json(svc.analyze_payload())
}

async fn analyze_start(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let friend = body_str(&body, "friend");
    let range = {
        let r = body_str(&body, "time_range");
        if r.is_empty() { "1y".to_string() } else { r }
    };
    let prompt = body_str(&body, "prompt");
    api_result(svc.start_chat_analyze(&friend, &range, &prompt, false).await)
}

async fn analyze_status(State(svc): State<Svc>) -> Response {
    ok_json(svc.analyze_status())
}

async fn analyze_batch_start(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let friends = body.get("friends").cloned().unwrap_or(json!([]));
    let range = {
        let r = body_str(&body, "time_range");
        if r.is_empty() { "1y".to_string() } else { r }
    };
    let prompt = body_str(&body, "prompt");
    api_result(svc.start_batch_analyze(&friends, &range, &prompt).await)
}

async fn analyze_batch_status(State(svc): State<Svc>) -> Response {
    ok_json(svc.analyze_batch_status())
}

async fn kb_get(State(svc): State<Svc>) -> Response {
    ok_json(svc.kb_payload())
}

async fn kb_config(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    if let Err(e) = svc.save_kb_params(&body, true) {
        return err_json(StatusCode::BAD_REQUEST, &e);
    }
    ok_json(svc.kb_payload())
}

async fn kb_upload(State(svc): State<Svc>, mut multipart: Multipart) -> Response {
    let tmpdir = std::env::temp_dir().join(format!("kb_upload_{}", uuid::Uuid::new_v4().simple()));
    if let Err(e) = fs::create_dir_all(&tmpdir) {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, &format!("创建临时目录失败: {}", e));
    }
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    let mut used = std::collections::HashSet::new();
    loop {
        match multipart.next_field().await {
            Ok(Some(field)) => {
                let raw_name = field.file_name().unwrap_or("file").to_string();
                let base = std::path::Path::new(&raw_name)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file")
                    .to_string();
                let safe_name = regex::Regex::new(r#"[\\/:*?"<>|]+"#).unwrap().replace_all(&base, "_").to_string();
                let safe_name = if safe_name.trim().is_empty() { "file".to_string() } else { safe_name };
                let mut candidate = safe_name.clone();
                let mut n = 1;
                while used.contains(&candidate.to_lowercase()) {
                    let p = std::path::Path::new(&safe_name);
                    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
                    let ext = p.extension().and_then(|s| s.to_str()).map(|e| format!(".{}", e)).unwrap_or_default();
                    candidate = format!("{}_{}{}", stem, n, ext);
                    n += 1;
                }
                used.insert(candidate.to_lowercase());
                match field.bytes().await {
                    Ok(bytes) => {
                        let dst = tmpdir.join(&candidate);
                        if fs::write(&dst, &bytes).is_ok() {
                            paths.push(dst);
                        }
                    }
                    Err(e) => {
                        let _ = fs::remove_dir_all(&tmpdir);
                        return err_json(StatusCode::BAD_REQUEST, &format!("读取上传文件失败: {}", e));
                    }
                }
            }
            Ok(None) => break,
            Err(e) => {
                let _ = fs::remove_dir_all(&tmpdir);
                return err_json(StatusCode::BAD_REQUEST, &format!("解析上传内容失败: {}", e));
            }
        }
    }
    let result = tokio::task::spawn_blocking(move || {
        let res = svc.kb_upload(&paths);
        let _ = fs::remove_dir_all(&tmpdir);
        res
    })
    .await
    .unwrap_or_else(|e| json!({"level": "error", "title": "导入失败", "content": e.to_string()}));
    ok_json(result)
}

async fn kb_note(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let title = body_str(&body, "title");
    let body_text = body_str(&body, "body");
    api_result(svc.kb_add_note(&title, &body_text))
}

async fn kb_toggle(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    api_result(svc.kb_toggle(&body_str(&body, "id")))
}

async fn kb_delete(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    api_result(svc.kb_delete(&body_str(&body, "id")))
}

async fn kb_doc(State(svc): State<Svc>, Path(doc_id): Path<String>) -> Response {
    api_result(svc.kb_preview(&doc_id))
}

async fn kb_open_folder(State(svc): State<Svc>) -> Response {
    svc.kb_open_folder();
    ok_json(json!({"ok": true}))
}

async fn kb_search(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let query = body_str(&body, "query");
    let mut params = body.clone();
    if let Some(obj) = params.as_object_mut() {
        obj.remove("query");
        obj.retain(|_, v| !v.is_null());
    }
    api_result(svc.kb_search(&query, &params))
}

async fn sandbox_inspect(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let cfg = svc.config_snapshot();
    let req = sandbox::SandboxRequest::inspect_request(&body);
    match tokio::task::spawn_blocking(move || sandbox::inspect(&cfg, &req)).await {
        Ok(v) => ok_json(v),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, &format!("沙盒诊断失败: {}", e)),
    }
}

async fn sandbox(State(svc): State<Svc>, mut multipart: Multipart) -> Response {
    let mut payload_raw = String::new();
    let mut legacy_sender = String::new();
    let mut legacy_message = String::new();
    let mut image_path: Option<std::path::PathBuf> = None;
    let mut tmpdir: Option<std::path::PathBuf> = None;
    loop {
        match multipart.next_field().await {
            Ok(Some(field)) => {
                let name = field.name().unwrap_or("").to_string();
                if name == "payload" {
                    if let Ok(bytes) = field.bytes().await {
                        payload_raw = String::from_utf8_lossy(&bytes).to_string();
                    }
                } else if name == "sender" {
                    if let Ok(bytes) = field.bytes().await {
                        legacy_sender = String::from_utf8_lossy(&bytes).to_string();
                    }
                } else if name == "message" {
                    if let Ok(bytes) = field.bytes().await {
                        legacy_message = String::from_utf8_lossy(&bytes).to_string();
                    }
                } else if name == "image" {
                    let file_name = field.file_name().unwrap_or("image.png").to_string();
                    if !file_name.is_empty() {
                        if let Ok(bytes) = field.bytes().await {
                            if !bytes.is_empty() {
                                let dir = std::env::temp_dir().join(format!("sandbox_{}", uuid::Uuid::new_v4().simple()));
                                let _ = fs::create_dir_all(&dir);
                                let safe = std::path::Path::new(&file_name)
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("image.png");
                                let p = dir.join(safe);
                                if fs::write(&p, &bytes).is_ok() {
                                    image_path = Some(p);
                                    tmpdir = Some(dir);
                                }
                            }
                        }
                    }
                }
            }
            Ok(None) => break,
            Err(e) => {
                if let Some(dir) = tmpdir {
                    let _ = fs::remove_dir_all(dir);
                }
                return err_json(StatusCode::BAD_REQUEST, &format!("解析测试请求失败: {}", e));
            }
        }
    }
    let req = if !payload_raw.trim().is_empty() {
        match serde_json::from_str::<Value>(&payload_raw) {
            Ok(v) => sandbox::SandboxRequest::from_json(&v),
            Err(e) => {
                if let Some(dir) = tmpdir {
                    let _ = fs::remove_dir_all(dir);
                }
                return err_json(StatusCode::BAD_REQUEST, &format!("解析测试请求失败: {}", e));
            }
        }
    } else {
        sandbox::SandboxRequest::legacy(&legacy_sender, &legacy_message)
    };
    let cfg = svc.config_snapshot();
    let cfg_prep = cfg.clone();
    let image_path_prep = image_path.clone();
    let prep = tokio::task::spawn_blocking(move || {
        sandbox::prepare_run(&cfg_prep, &req, image_path_prep.as_deref())
    })
    .await;
    let result = match prep {
        Ok(Ok(run)) => sandbox::complete_run(&cfg, run).await,
        Ok(Err(e)) => json!({
            "blocked": false,
            "blocked_reason": "",
            "error": e,
            "reply": "",
            "final_reply": "",
            "sticker": Value::Null,
        }),
        Err(e) => json!({
            "blocked": false,
            "blocked_reason": "",
            "error": format!("沙盒执行失败: {}", e),
            "reply": "",
            "final_reply": "",
            "sticker": Value::Null,
        }),
    };
    if let Some(dir) = tmpdir {
        let _ = fs::remove_dir_all(dir);
    }
    ok_json(result)
}

async fn proactive_get(State(svc): State<Svc>) -> Response {
    ok_json(svc.proactive_payload())
}

async fn proactive_settings(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let enabled = body.get("enabled").and_then(|v| v.as_bool());
    let quiet_hours = body.get("quiet_hours").and_then(|v| v.as_array()).map(|arr| {
        arr.iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect::<Vec<_>>()
    });
    api_result(svc.save_proactive_settings(enabled, quiet_hours))
}

async fn proactive_contact_save(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let name = body_str(&body, "name");
    let plan = body.get("plan").cloned().unwrap_or(json!({}));
    api_result(svc.save_proactive_contact(&name, &plan))
}

async fn proactive_contact_delete(State(svc): State<Svc>, Path(name): Path<String>) -> Response {
    api_result(svc.delete_proactive_contact(&name))
}

async fn proactive_draft_action(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let draft_id = body_str(&body, "draft_id");
    let action = body_str(&body, "action");
    let text = body_str(&body, "text");
    api_result(svc.proactive_draft_action(&draft_id, &action, &text))
}

async fn proactive_trigger(State(svc): State<Svc>, Json(body): Json<Value>) -> Response {
    let contact = body_str(&body, "contact");
    api_result(svc.trigger_proactive_generate(&contact))
}

async fn proactive_open_folder(State(svc): State<Svc>) -> Response {
    svc.proactive_open_folder();
    ok_json(json!({"ok": true}))
}
