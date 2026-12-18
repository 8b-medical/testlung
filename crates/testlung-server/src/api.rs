//! HTTP and WebSocket routes.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, Request, State};
use axum::http::header::{CONTENT_TYPE, HOST, ORIGIN};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::connection::Connection;
use crate::engine::{Engine, Event, Refused, SettingsPatch, Status};

/// Who may call the API: requests must name the server by a loopback host (which stops
/// DNS rebinding), and browsers must come from an allowed origin.
#[derive(Clone)]
struct Guard {
    hosts: Arc<Vec<String>>,
    origins: Arc<Vec<String>>,
}

/// Build the router for a server listening on `port`. `origins` are the web origins
/// allowed to call it from a browser (the desktop app's, and any dev server's).
pub fn router(engine: Engine, port: u16, origins: &[String]) -> Router {
    let hosts = ["127.0.0.1", "localhost", "[::1]"].iter().map(|h| format!("{h}:{port}")).collect();
    let guard = Guard { hosts: Arc::new(hosts), origins: Arc::new(origins.to_vec()) };
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins.iter().filter_map(|o| HeaderValue::from_str(o).ok())))
        .allow_methods([Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE])
        .allow_headers([CONTENT_TYPE]);

    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/api", get(index))
        .route("/api/status", get(status))
        .route("/api/latest", get(latest))
        .route("/api/ports", get(ports))
        .route("/api/connect", post(connect))
        .route("/api/disconnect", post(disconnect))
        .route("/api/zero", post(zero))
        .route("/api/settings", patch(settings))
        .route("/api/pvl", put(set_pvl).delete(clear_pvl))
        .route("/api/stream", get(stream))
        .with_state(engine)
        .layer(cors)
        .layer(middleware::from_fn_with_state(guard, check))
}

async fn check(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    if let Some(refusal) = refuse(&guard, &request) {
        return (StatusCode::FORBIDDEN, refusal).into_response();
    }
    next.run(request).await
}

fn refuse(guard: &Guard, request: &Request) -> Option<&'static str> {
    let header = |name| request.headers().get(name).and_then(|v: &HeaderValue| v.to_str().ok());
    if !header(HOST).is_some_and(|h| guard.hosts.iter().any(|a| a.eq_ignore_ascii_case(h))) {
        return Some("use 127.0.0.1 or localhost as the host");
    }
    match header(ORIGIN) {
        Some(origin) if !guard.origins.iter().any(|o| o == origin) => Some("this origin may not call the testlung API"),
        _ => None,
    }
}

/// An error as JSON: `{"error": "..."}`.
struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<Refused> for ApiError {
    fn from(r: Refused) -> Self {
        match r {
            Refused::Invalid(m) => ApiError(StatusCode::UNPROCESSABLE_ENTITY, m),
            Refused::Conflict(m) => ApiError(StatusCode::CONFLICT, m),
            Refused::Failed(e) => ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
        }
    }
}

type Reply = Result<Json<Status>, ApiError>;

/// Run a blocking engine call off the async runtime.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn index() -> Json<serde_json::Value> {
    Json(json!({
        "name": "testlung",
        "version": env!("CARGO_PKG_VERSION"),
        "endpoints": {
            "GET /api/status": "link state, counters, and settings",
            "GET /api/latest": "the most recent frame, or null",
            "GET /api/ports": "serial ports on this machine",
            "POST /api/connect": "connect; body {\"kind\":\"serial\",\"port\":\"COM3\"}, {\"kind\":\"rfc2217\",\"address\":\"host:2217\"}, or {\"kind\":\"ssh\",\"destination\":\"user@host\",\"remote_port\":2217}; empty body reuses the saved connection",
            "POST /api/disconnect": "stop streaming and close the link",
            "POST /api/zero": "take new zero offsets (vent the lung first)",
            "PATCH /api/settings": "{\"check_code\": \"SL01234 40000 40000 28000 2500\" | null, \"compliance\": 0.10, \"lung_sensor\": \"v1\" | \"v2\", \"zero_frames\": 10}",
            "PUT /api/pvl?name=FILE.pvl": "the .pvl file as the request body",
            "DELETE /api/pvl": "forget the .pvl file",
            "GET /api/stream": "WebSocket: {\"type\":\"status\",...} on changes and every second, {\"type\":\"sample\",...} per frame (100 per second)"
        }
    }))
}

async fn status(State(engine): State<Engine>) -> Json<Status> {
    Json(engine.status())
}

async fn latest(State(engine): State<Engine>) -> impl IntoResponse {
    Json(engine.latest())
}

#[derive(Serialize)]
struct Port {
    name: String,
    description: Option<String>,
}

async fn ports() -> Result<Json<Vec<Port>>, ApiError> {
    let list = blocking(serialport::available_ports)
        .await?
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        list.into_iter()
            .map(|p| {
                let description = match p.port_type {
                    serialport::SerialPortType::UsbPort(u) => u.product.or(u.manufacturer),
                    serialport::SerialPortType::BluetoothPort => Some("Bluetooth".into()),
                    _ => None,
                };
                Port { name: p.port_name, description }
            })
            .collect(),
    ))
}

async fn connect(State(engine): State<Engine>, body: Bytes) -> Reply {
    let connection = if body.iter().all(u8::is_ascii_whitespace) {
        None
    } else {
        Some(
            serde_json::from_slice::<Connection>(&body)
                .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?,
        )
    };
    Ok(Json(blocking(move || engine.connect(connection)).await??))
}

async fn disconnect(State(engine): State<Engine>) -> Reply {
    Ok(Json(blocking(move || engine.disconnect()).await?))
}

async fn zero(State(engine): State<Engine>) -> Reply {
    Ok(Json(engine.rezero()?))
}

async fn settings(State(engine): State<Engine>, Json(patch): Json<SettingsPatch>) -> Reply {
    Ok(Json(blocking(move || engine.update(patch)).await??))
}

#[derive(Deserialize)]
struct PvlName {
    name: Option<String>,
}

async fn set_pvl(State(engine): State<Engine>, Query(q): Query<PvlName>, text: String) -> Reply {
    let name = q.name.unwrap_or_else(|| "calibration.pvl".into());
    Ok(Json(blocking(move || engine.set_pvl(name, text)).await??))
}

async fn clear_pvl(State(engine): State<Engine>) -> Reply {
    Ok(Json(blocking(move || engine.clear_pvl()).await??))
}

async fn stream(State(engine): State<Engine>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| pump(socket, engine))
}

async fn pump(mut socket: WebSocket, engine: Engine) {
    let mut events = engine.subscribe();
    if send(&mut socket, &Event::Status(engine.status())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Ok(event) => {
                    if send(&mut socket, &event).await.is_err() {
                        break;
                    }
                }
                // A slow client misses samples rather than stalling the others.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                Some(Ok(_)) => {}
            },
        }
    }
}

async fn send(socket: &mut WebSocket, event: &Event) -> Result<(), axum::Error> {
    let text = serde_json::to_string(event).expect("events serialize");
    socket.send(Message::Text(text.into())).await
}
