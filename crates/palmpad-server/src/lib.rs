//! PalmPad server.
//!
//! M1 wires pairing (Noise `XX`/`IK` + 6-digit SAS), the control lane, and the
//! idempotent text pipeline. Media/bulk lanes and the platform input backends
//! arrive in later milestones.

pub mod apps;
pub mod asr;
pub mod attachments;
pub mod audit;
pub mod commands;
pub mod devices;
#[cfg(feature = "dfn")]
pub mod dfn_model;
pub mod diagnostics;
pub mod history;
pub mod media;
pub mod mic_lifecycle;
pub mod migrate;
pub mod net;
pub mod pairing;
pub mod rtc;
pub mod rtc_gate;
pub mod settings;
pub mod share;
pub mod state;
pub mod store;
pub mod text;
pub mod tls;
pub mod transfer;
pub mod video_idle;
pub mod ws;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

use axum::extract::connect_info::ConnectInfo;
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{routing::get, routing::post, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::services::ServeDir;

pub use apps::AppRegistry;
pub use asr::{
    engine_for_config, ApiAsr, AsrApiConfig, AsrEngine, AsrError, AsrStatus, AsrTranscript,
    DisabledAsr, ASR_UNCONFIGURED_DETAIL, MAX_ASR_AUDIO_MS, MAX_ASR_PCM_BYTES, MIN_ASR_PCM_BYTES,
};
pub use audit::AuditLog;
pub use commands::{CommandPipeline, CommandRunner, CommandTextSink};
pub use devices::{
    purge_revoked, revoked_cutoff, Device, DeviceStore, MemoryDeviceStore, ALLOWED_SCOPES,
};
pub use diagnostics::DiagnosticReport;
pub use history::{HistoryStore, MemoryHistoryStore, NewEntry, SqliteHistoryStore};
pub use media::ws_media;
pub use migrate::{read_legacy, write_imported, Fate, ImportNote, Imported};
pub use pairing::{AutoApprover, PairingApprover, PairingInfo};
pub use palmpad_crypto::Identity;
pub use settings::{
    ConsoleWindowSettings, DeviceSettings, HudMode, HudPosition, HudSettings, InputHudSettings,
    InsertMode, MagnifierSettings, MagnifierSize, QuickAction, SendMode, Settings, ShortcutBinding,
    ShortcutMods, WindowRect, REVOKED_RETENTION_DEFAULT_DAYS, REVOKED_RETENTION_OPTIONS,
    SHORTCUT_LABEL_MAX, SHORTCUT_MAX,
};
pub use share::ShareFolder;
pub use state::AppState;
pub use store::SqliteDeviceStore;
pub use text::{BackendTextSink, LoggingTextSink, RecordingTextSink, TextOutcome, TextSink};
pub use tls::{CaBundle, TlsError, TlsMaterial};
pub use transfer::TransferManager;

/// Build the HTTP/WebSocket router without static assets.
pub fn app(state: Arc<AppState>) -> Router {
    app_with_assets(state, None)
}

/// Build the router, optionally serving the built PWA from `web_dir`.
pub fn app_with_assets(state: Arc<AppState>, web_dir: Option<PathBuf>) -> Router {
    let router = Router::new()
        .route("/health", get(health))
        .route("/palm-pad-ca.crt", get(ca_cert))
        .route("/palm-pad-ca.pem", get(ca_cert_pem))
        .route("/palm-pad-ca.mobileconfig", get(ca_mobileconfig))
        .route("/ws/control", get(ws::ws_control))
        .route("/ws/media", get(media::ws_media))
        .route("/pairing/rotate", post(pairing_rotate))
        .route("/devices", get(devices_list))
        .route("/devices/{id}/scopes", post(device_scopes))
        .route("/devices/{id}/revoke", post(device_revoke))
        .route("/audit", get(audit_status))
        .route("/audit/export", get(audit_export))
        .route("/audit/rotate", post(audit_rotate))
        .route("/debug/audio", get(debug_audio));

    let router = match web_dir {
        Some(dir) => router
            .fallback_service(ServeDir::new(dir).append_index_html_on_directories(true))
            // The asset names are content-hashed, so index.html must always be
            // revalidated; otherwise an installed PWA keeps pointing at JS
            // files that the next build removed.
            .layer(middleware::from_fn(no_cache_index))
            .with_state(state),
        None => router.with_state(state),
    };
    router.layer(middleware::from_fn(log_request))
}

/// Record the requests that matter when a phone or browser cannot load the
/// page. Static assets are logged at debug level so an index load does not
/// flood the file; API/WebSocket requests and every error stay at info.
async fn log_request(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let response = next.run(request).await;
    let status = response.status();
    if path.starts_with("/assets/") && status.is_success() {
        tracing::debug!(%method, %path, %status, "http request");
    } else {
        tracing::info!(%method, %path, %status, "http request");
    }
    response
}

async fn no_cache_index(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let is_index = path == "/" || path.ends_with("/index.html");
    let mut response = next.run(request).await;
    if is_index {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache, must-revalidate"),
        );
    }
    response
}

/// Rotate the one-time pairing token. Only loopback callers may do this: the
/// desktop shell owns the QR, and a LAN client must not be able to mint pairing
/// credentials for itself.
async fn pairing_rotate(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
) -> impl IntoResponse {
    if !address.ip().is_loopback() {
        return StatusCode::FORBIDDEN.into_response();
    }

    let info = state.rotate_pairing_token();
    Json(json!({
        "uri": info.uri,
        "web_url": info.web_url,
        "web_url_tls": info.web_url_tls,
        "tls_port": info.tls_port,
        "fingerprint": info.fingerprint,
        "token": info.token,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct ScopesBody {
    scopes: Vec<String>,
}

/// One device as the admin UI sees it: the stored record plus the live state
/// only the server knows (an open session, the control lease).
///
/// Both the loopback HTTP API and the desktop shell render this, so the two
/// surfaces cannot drift apart.
pub fn device_summary(state: &AppState, device: &Device) -> Value {
    let controlling = state.control_owner().as_deref() == Some(device.id.as_str());
    json!({
        "id": device.id,
        "name": device.name,
        "scopes": device.scopes,
        "revoked": device.revoked,
        "revoked_at": device.revoked_at,
        "created_at": device.created_at,
        "last_seen": device.last_seen,
        "online": state.is_online(&device.id),
        "controlling": controlling && !device.revoked,
    })
}

fn loopback_only(address: SocketAddr) -> Result<(), Response> {
    if address.ip().is_loopback() {
        Ok(())
    } else {
        Err(StatusCode::FORBIDDEN.into_response())
    }
}

/// Loopback-only audio debug snapshot (never exposes device names or paths).
async fn debug_audio(
    State(state): State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
) -> Response {
    if let Err(response) = loopback_only(address) {
        return response;
    }
    Json(state.audio_debug_snapshot()).into_response()
}

/// List paired devices. Loopback only: the phone must not enumerate peers.
async fn devices_list(
    State(state): State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
) -> Response {
    if let Err(response) = loopback_only(address) {
        return response;
    }
    let devices: Vec<Value> = state
        .devices
        .all()
        .iter()
        .map(|device| device_summary(&state, device))
        .collect();
    Json(json!({ "devices": devices })).into_response()
}

/// Replace a device's scopes. Takes effect on the next connection.
async fn device_scopes(
    State(state): State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<ScopesBody>,
) -> Response {
    if let Err(response) = loopback_only(address) {
        return response;
    }
    let mut scopes: Vec<String> = Vec::new();
    for scope in body.scopes {
        if !ALLOWED_SCOPES.contains(&scope.as_str()) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("unknown scope: {scope}") })),
            )
                .into_response();
        }
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    match state.set_scopes(&id, &scopes) {
        Some(device) => Json(device_summary(&state, &device)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Revoke a device; an open session is dropped on its next frame.
async fn device_revoke(
    State(state): State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(response) = loopback_only(address) {
        return response;
    }
    if state.revoke_device(&id) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

/// Where the audit log is, how big it is and how it rotates. Loopback only: the
/// log names devices and the actions they took.
async fn audit_status(
    State(state): State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
) -> Response {
    if let Err(response) = loopback_only(address) {
        return response;
    }
    let Some(path) = state.audit_path() else {
        return Json(json!({ "enabled": false })).into_response();
    };
    let policy = state.audit_policy();
    let segments: Vec<Value> = state
        .audit_segments()
        .iter()
        .map(|segment| {
            json!({
                "path": segment.display().to_string(),
                "bytes": std::fs::metadata(segment).map(|meta| meta.len()).unwrap_or(0),
            })
        })
        .collect();
    Json(json!({
        "enabled": true,
        "path": path.display().to_string(),
        "max_bytes": policy.and_then(|policy| policy.max_bytes),
        "keep": policy.map(|policy| policy.keep),
        "segments": segments,
    }))
    .into_response()
}

/// Download the whole audit trail, oldest segment first, as JSON Lines.
async fn audit_export(
    State(state): State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
) -> Response {
    if let Err(response) = loopback_only(address) {
        return response;
    }
    match state.audit_text() {
        Ok(text) => (
            StatusCode::OK,
            [(
                axum::http::header::CONTENT_TYPE,
                "application/x-ndjson; charset=utf-8",
            )],
            text,
        )
            .into_response(),
        Err(error) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": error.to_string() })),
        )
            .into_response(),
    }
}

/// Move the live log aside now. Returns the new segment path, or `null` when
/// there was nothing to rotate (no log, or it is still empty).
async fn audit_rotate(
    State(state): State<Arc<AppState>>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
) -> Response {
    if let Err(response) = loopback_only(address) {
        return response;
    }
    match state.rotate_audit() {
        Ok(Some(path)) => Json(json!({ "rotated": path.display().to_string() })).into_response(),
        Ok(None) => Json(json!({ "rotated": null, "reason": "nothing to rotate" })).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
            .into_response(),
    }
}

fn download_response(content_type: &'static str, filename: &str, body: Vec<u8>) -> Response {
    let mut response = Response::new(axum::body::Body::from(body));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Ok(disposition) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
    {
        headers.insert(header::CONTENT_DISPOSITION, disposition);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

/// DER CA certificate, for iOS Safari / `openssl` trust stores.
async fn ca_cert(State(state): State<Arc<AppState>>) -> Response {
    let Some(ca) = state.tls_ca() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    download_response(
        "application/x-x509-ca-cert",
        "palm-pad-ca.crt",
        ca.der.clone(),
    )
}

/// PEM CA certificate, convenient for `curl --cacert`.
async fn ca_cert_pem(State(state): State<Arc<AppState>>) -> Response {
    let Some(ca) = state.tls_ca() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    download_response(
        "application/x-pem-file",
        "palm-pad-ca.pem",
        ca.pem.as_bytes().to_vec(),
    )
}

/// iOS configuration profile installing the CA as a trusted root.
async fn ca_mobileconfig(State(state): State<Arc<AppState>>) -> Response {
    let Some(ca) = state.tls_ca() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    download_response(
        "application/x-apple-aspen-config",
        "palm-pad-ca.mobileconfig",
        ca.mobileconfig.as_bytes().to_vec(),
    )
}

async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "protocol": palmpad_core::PROTOCOL_VERSION,
        "service": "palmpad",
        "name": state.server_name(),
        "fp": state.identity.short_fingerprint(),
        "pk": URL_SAFE_NO_PAD.encode(state.identity.public_key()),
        "port": state.port,
        "tls_port": state.tls_port(),
        "input": state.input_name(),
        "input_detail": state.input_detail(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::extract::connect_info::MockConnectInfo;
    use axum::http::{Request, StatusCode};
    use palmpad_input::UnsupportedBackend;
    use std::net::SocketAddr;
    use tower::ServiceExt;

    fn test_state() -> Arc<AppState> {
        AppState::new(
            "127.0.0.1",
            12000,
            Arc::new(MemoryDeviceStore::new()),
            Arc::new(UnsupportedBackend),
            Arc::new(RecordingTextSink::new()),
            Arc::new(AutoApprover),
        )
    }

    #[tokio::test]
    async fn health_reports_protocol_version() {
        let response = app(test_state())
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["status"], "ok");
        assert_eq!(value["protocol"], palmpad_core::PROTOCOL_VERSION);
        assert_eq!(value["input"], "unsupported");
        assert_eq!(value["name"], "PalmPad");
        assert_eq!(value["port"], 12000);
        let fp = value["fp"].as_str().expect("fingerprint");
        assert_eq!(fp.len(), 16);
        assert!(fp.chars().all(|ch| ch.is_ascii_hexdigit()));
        let pk = value["pk"].as_str().expect("public key");
        assert_eq!(
            URL_SAFE_NO_PAD.decode(pk).expect("base64url").len(),
            32,
            "health must expose the static key discovery matches on"
        );
    }

    fn router_from(ip: [u8; 4], state: Arc<AppState>) -> Router {
        app(state).layer(MockConnectInfo(SocketAddr::from((ip, 4242))))
    }

    #[tokio::test]
    async fn debug_audio_is_loopback_only() {
        let state = test_state();
        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/debug/audio")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["sample_rate"], 48000);
        assert_eq!(json["hop_samples"], 480);

        let response = router_from([10, 0, 0, 5], state)
            .oneshot(
                Request::builder()
                    .uri("/debug/audio")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn loopback_can_rotate_pairing_token() {
        let state = test_state();
        let old = state.rotate_pairing_token();

        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/pairing/rotate")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        let new_token = value["token"].as_str().unwrap();
        assert_ne!(new_token, old.token);
        assert!(value["web_url"].as_str().unwrap().contains("#token="));
        assert!(!state.check_pairing_token(&old.token));
        assert!(state.check_pairing_token(new_token));
        assert!(state.burn_pairing_token(new_token));
        assert!(!state.check_pairing_token(new_token));
    }

    #[tokio::test]
    async fn loopback_can_edit_scopes_and_revoke() {
        let state = test_state();
        let device = Device::new("Pixel", vec![11u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);

        let body = serde_json::json!({ "scopes": ["text", "audio"] });
        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/devices/{id}/scopes"))
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["scopes"], json!(["text", "audio"]));
        assert!(state.devices.find_by_id(&id).unwrap().has_scope("audio"));

        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/devices")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["devices"][0]["id"], id);

        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/devices/{id}/revoke"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert!(state.is_revoked(&id));

        let unknown_scope = serde_json::json!({ "scopes": ["root"] });
        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/devices/{id}/scopes"))
                    .header("content-type", "application/json")
                    .body(Body::from(unknown_scope.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let response = router_from([127, 0, 0, 1], state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/devices/nope/revoke")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn device_list_reports_presence_and_the_control_lease() {
        let state = test_state();
        let online = Device::new("Phone", vec![21u8; 32]);
        let online_id = online.id.clone();
        state.devices.insert(online);
        let offline = Device::new("Tablet", vec![22u8; 32]);
        let offline_id = offline.id.clone();
        state.devices.insert(offline);

        // A live session and the control lease: the two things a management UI
        // cannot derive from the stored device record.
        let (_rx, generation) = state.register_session(&online_id, &[9u8; 32]);
        assert!(state.claim_control(&online_id, generation));

        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/devices")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let devices = value["devices"].as_array().unwrap();
        assert_eq!(devices.len(), 2);
        let find = |id: &str| devices.iter().find(|d| d["id"] == id).unwrap().clone();
        assert_eq!(find(&online_id)["online"], json!(true));
        assert_eq!(find(&online_id)["controlling"], json!(true));
        assert_eq!(find(&offline_id)["online"], json!(false));
        assert_eq!(find(&offline_id)["controlling"], json!(false));

        // A revoked device must not be shown as controlling anything.
        assert!(state.revoke_device(&online_id));
        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/devices")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let revoked = value["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == online_id)
            .unwrap()
            .clone();
        assert_eq!(revoked["revoked"], json!(true));
        assert_eq!(revoked["controlling"], json!(false));

        // The scope endpoint answers with the same shape as the list entry.
        let body = serde_json::json!({ "scopes": ["text"] });
        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/devices/{offline_id}/scopes"))
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["scopes"], json!(["text"]));
        assert_eq!(value["online"], json!(false));
        assert_eq!(value["controlling"], json!(false));

        // Presence follows the session, not the device record.
        state.unregister_session(&online_id, generation);
        assert!(!state.is_online(&online_id));
        assert!(state.online_devices().is_empty());
    }

    #[tokio::test]
    async fn lan_client_cannot_manage_devices() {
        let state = test_state();
        let device = Device::new("Pixel", vec![12u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);

        for (method, uri, body) in [
            ("GET", "/devices".to_string(), Body::empty()),
            ("POST", format!("/devices/{id}/revoke"), Body::empty()),
            (
                "POST",
                format!("/devices/{id}/scopes"),
                Body::from(r#"{"scopes":["text"]}"#),
            ),
        ] {
            let response = router_from([192, 168, 1, 10], state.clone())
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header("content-type", "application/json")
                        .body(body)
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method}");
        }
        assert!(state.devices.find_by_id(&id).unwrap().has_scope("text"));
        assert!(!state.is_revoked(&id));
    }

    #[tokio::test]
    async fn lan_client_cannot_rotate_pairing_token() {
        let state = test_state();
        let old = state.rotate_pairing_token();

        let response = router_from([192, 168, 1, 10], state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/pairing/rotate")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(state.check_pairing_token(&old.token));
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "palmpad-http-audit-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn body_text(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[tokio::test]
    async fn loopback_can_status_export_and_rotate_the_audit_log() {
        let dir = temp_dir("loopback");
        let state = test_state();
        state
            .configure_audit_with_rotation(
                dir.join("audit.jsonl"),
                crate::audit::RotationPolicy::manual(3),
            )
            .unwrap();
        state.audit("pair", None, json!({}));
        state.audit("text_commit", None, json!({ "chars": 2 }));

        let status = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/audit")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(status.status(), StatusCode::OK);
        let value: Value = serde_json::from_str(&body_text(status).await).unwrap();
        assert_eq!(value["enabled"], true);
        assert_eq!(value["keep"], 3);
        assert!(value["max_bytes"].is_null());
        assert_eq!(value["segments"].as_array().unwrap().len(), 1);
        assert!(value["segments"][0]["bytes"].as_u64().unwrap() > 0);

        let export = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/audit/export")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(export.status(), StatusCode::OK);
        assert_eq!(
            export.headers().get("content-type").unwrap(),
            "application/x-ndjson; charset=utf-8"
        );
        let text = body_text(export).await;
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("\"event\":\"pair\""), "{text}");

        let rotate = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/audit/rotate")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rotate.status(), StatusCode::OK);
        let value: Value = serde_json::from_str(&body_text(rotate).await).unwrap();
        assert!(value["rotated"]
            .as_str()
            .unwrap()
            .ends_with("audit.1.jsonl"));

        // Nothing left in the live file, so a second rotate is a no-op, and the
        // export still returns the rotated entries.
        let rotate = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/audit/rotate")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rotate.status(), StatusCode::OK);
        let value: Value = serde_json::from_str(&body_text(rotate).await).unwrap();
        assert!(value["rotated"].is_null());

        let export = router_from([127, 0, 0, 1], state)
            .oneshot(
                Request::builder()
                    .uri("/audit/export")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(export.status(), StatusCode::OK);
        assert_eq!(body_text(export).await.lines().count(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_audit_endpoint_without_a_log_is_explicit() {
        let state = test_state();
        let status = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/audit")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(status.status(), StatusCode::OK);
        let value: Value = serde_json::from_str(&body_text(status).await).unwrap();
        assert_eq!(value["enabled"], false);

        let export = router_from([127, 0, 0, 1], state)
            .oneshot(
                Request::builder()
                    .uri("/audit/export")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(export.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn ca_certificate_and_mobileconfig_are_downloadable() {
        let state = test_state();
        // No TLS configured yet: the download endpoints are explicit 404s.
        let missing = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/palm-pad-ca.crt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        let dir = temp_dir("ca");
        let material =
            crate::tls::ensure_tls(&dir, &["localhost".to_owned(), "127.0.0.1".to_owned()])
                .unwrap();
        state.configure_tls_ca(material.ca.clone());
        state.set_tls_port(12443);

        let response = router_from([192, 168, 1, 10], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/palm-pad-ca.crt")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            "application/x-x509-ca-cert"
        );
        let disposition = response
            .headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(disposition.contains("attachment"));
        assert!(disposition.contains("palm-pad-ca.crt"));
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), material.ca.der.as_slice());

        let response = router_from([192, 168, 1, 10], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/palm-pad-ca.mobileconfig")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            "application/x-apple-aspen-config"
        );
        let text = body_text(response).await;
        assert!(text.contains("com.apple.security.root"));
        assert!(text.contains("PalmPad Local CA"));
        assert!(text.contains(&base64::engine::general_purpose::STANDARD.encode(&material.ca.der)));

        let response = router_from([127, 0, 0, 1], state.clone())
            .oneshot(
                Request::builder()
                    .uri("/palm-pad-ca.pem")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            "application/x-pem-file"
        );
        assert!(body_text(response).await.contains("BEGIN CERTIFICATE"));

        // Pairing links now advertise both HTTP and HTTPS entry points.
        let response = router_from([127, 0, 0, 1], state)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/pairing/rotate")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let value: Value = serde_json::from_str(&body_text(response).await).unwrap();
        let token = value["token"].as_str().unwrap();
        assert_eq!(value["tls_port"], 12443);
        assert_eq!(
            value["web_url_tls"].as_str().unwrap(),
            format!("https://127.0.0.1:12443/#token={token}")
        );
        assert_eq!(
            value["web_url"].as_str().unwrap(),
            format!("http://127.0.0.1:12000/#token={token}")
        );
        assert!(value["uri"]
            .as_str()
            .unwrap()
            .contains("&tls=1&tls_port=12443"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn lan_clients_cannot_read_or_rotate_the_audit_log() {
        let dir = temp_dir("lan");
        let state = test_state();
        state.configure_audit(dir.join("audit.jsonl")).unwrap();
        state.audit("pair", None, json!({}));

        for (method, uri) in [
            ("GET", "/audit"),
            ("GET", "/audit/export"),
            ("POST", "/audit/rotate"),
        ] {
            let response = router_from([192, 168, 1, 10], state.clone())
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {uri}");
        }
        // The log was not moved by the refused LAN call.
        assert!(dir.join("audit.jsonl").is_file());
        assert!(!dir.join("audit.1.jsonl").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
