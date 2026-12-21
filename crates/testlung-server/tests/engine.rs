//! The engine and API against a simulated lung behind a minimal RFC 2217 server.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::thread;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use testlung::Frame;
use testlung_server::engine::SettingsPatch;
use testlung_server::{Access, Connection, Engine, Event, State, Store, router};
use tower::ServiceExt;

const IAC: u8 = 255;

/// Serve one client: agree to COM-PORT-OPTION, ack the baud rate, then stream `frame`
/// every 10 ms after the start command until the client hangs up.
fn fake_lung(frame: Frame) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = [0u8; 256];
        let _ = s.read(&mut buf).unwrap();
        s.write_all(&[IAC, 253, 44, IAC, 250, 44, 101, 0, 0, 0x4B, 0, IAC, 240]).unwrap();
        let mut got = Vec::new();
        while !got.windows(4).any(|w| w == [0xDB, 0x02, 0xDB, 0x00]) {
            let n = s.read(&mut buf).unwrap();
            if n == 0 {
                return;
            }
            got.extend_from_slice(&buf[..n]);
        }
        let mut bytes = Vec::new();
        for b in frame.encode() {
            bytes.push(b);
            if b == IAC {
                bytes.push(IAC);
            }
        }
        while s.write_all(&bytes).is_ok() {
            thread::sleep(Duration::from_millis(10));
        }
    });
    addr
}

fn wait_for(engine: &Engine, what: &str, done: impl Fn(&Engine) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(engine) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {:?}", engine.status());
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn streams_zeroes_and_converts() {
    let addr = fake_lung(Frame { raw: [600, 850, 0, 70, 80] });
    let engine = Engine::new(Store::memory()).unwrap();
    engine
        .update(SettingsPatch { check_code: Some(Some("40000 40000 28000 2500".into())), ..Default::default() })
        .unwrap();
    engine.connect(Some(Connection::Rfc2217 { address: addr.to_string() })).unwrap();
    wait_for(&engine, "streaming", |e| e.status().state == State::Streaming);
    // The fake never changes, so everything zeros to 0.
    let zero = engine.status().zero.unwrap();
    assert_eq!((zero.proximal, zero.lung, zero.high, zero.user), (600, 850, 70, 80));
    wait_for(&engine, "a converted sample", |e| e.latest().is_some_and(|s| s.reading.is_some()));
    let sample = engine.latest().unwrap();
    assert_eq!(sample.raw, [600, 850, 0, 70, 80]);
    assert_eq!(sample.reading.unwrap().lung_cmh2o, 0.0);
    assert_eq!(sample.volume_ml, None);
    assert_eq!(engine.disconnect().state, State::Disconnected);
}

#[test]
fn history_continues_into_live_samples() {
    let addr = fake_lung(Frame { raw: [600, 850, 0, 70, 80] });
    let engine = Engine::new(Store::memory()).unwrap();
    engine.connect(Some(Connection::Rfc2217 { address: addr.to_string() })).unwrap();
    wait_for(&engine, "some history", |e| e.latest().is_some_and(|s| s.seq >= 30));
    let ([status, history], mut events) = engine.subscribe();
    assert!(matches!(status, Event::Status(_)));
    let Event::History { t: Some(t), mut samples } = history else { panic!("{history:?}") };
    assert!((t - samples.last().unwrap().t).abs() < 0.1);
    while samples.len() < 60 {
        if let Event::Sample(s) = events.blocking_recv().unwrap() {
            samples.push(s);
        }
    }
    for (i, s) in samples.iter().enumerate() {
        assert_eq!(s.seq, i as u64);
        assert!(i == 0 || s.t > samples[i - 1].t);
    }
    engine.disconnect();
    let ([_, history], _) = engine.subscribe();
    assert!(matches!(history, Event::History { samples, .. } if samples.is_empty()));
}

#[test]
fn bad_connection_is_an_error_state() {
    // Nothing listens on a port we just released.
    let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let engine = Engine::new(Store::memory()).unwrap();
    engine.connect(Some(Connection::Rfc2217 { address: addr.to_string() })).unwrap();
    wait_for(&engine, "the error", |e| e.status().state == State::Error);
    assert!(engine.status().error.unwrap().contains("rfc2217://"));
}

#[test]
fn rejects_bad_settings() {
    let engine = Engine::new(Store::memory()).unwrap();
    for patch in [
        SettingsPatch { check_code: Some(Some("SL01234 1 2".into())), ..Default::default() },
        SettingsPatch { compliance: Some(0.11), ..Default::default() },
        SettingsPatch { zero_frames: Some(0), ..Default::default() },
    ] {
        assert!(engine.update(patch).is_err());
    }
    assert!(engine.set_pvl("x.pvl".into(), "1 2 3".into()).is_err());
}

#[test]
fn fixed_connection_refuses_others() {
    let ours = Connection::Rfc2217 { address: "127.0.0.1:1".into() };
    let engine = Engine::new(Store::memory()).unwrap();
    engine.fix_connection(ours.clone());
    assert_eq!(engine.status().state, State::Disconnected);
    assert!(engine.connect(Some(Connection::Serial { port: "COM1".into() })).is_err());
    assert_eq!(engine.status().connection, Some(ours.clone()));
    assert!(engine.connect(Some(ours)).is_ok());
    assert!(engine.connect(None).is_ok());
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, String) {
    let res = app.clone().oneshot(request).await.unwrap();
    let (parts, body) = res.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    (parts.status, parts.headers, String::from_utf8_lossy(&body).into_owned())
}

fn app(access: &Access) -> Router {
    router(Engine::new(Store::memory()).unwrap(), access)
}

fn get(path: &str, headers: &[(&str, &str)]) -> Request<Body> {
    let mut req = Request::get(path);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.body(Body::empty()).unwrap()
}

#[tokio::test]
async fn only_known_hosts_and_origins() {
    let app = app(&Access {
        hosts: vec!["bench-pi.local".into()],
        origins: vec!["http://tauri.localhost".into()],
        ..Default::default()
    });
    for (host, origin, want) in [
        ("127.0.0.1:7217", None, StatusCode::OK),
        ("[::1]:7217", None, StatusCode::OK),
        ("Bench-Pi.local:7217", Some("http://bench-pi.local:7217"), StatusCode::OK),
        ("localhost:7217", Some("http://tauri.localhost"), StatusCode::OK),
        ("evil.example:7217", None, StatusCode::FORBIDDEN),
        ("evil.example:7217", Some("http://evil.example:7217"), StatusCode::FORBIDDEN),
        ("127.0.0.1:7217", Some("https://evil.example"), StatusCode::FORBIDDEN),
        ("127.0.0.1:7217", Some("http://127.0.0.1:8080"), StatusCode::FORBIDDEN),
        ("127.0.0.1:7217", Some("null"), StatusCode::FORBIDDEN),
    ] {
        let mut headers = vec![("host", host)];
        headers.extend(origin.map(|o| ("origin", o)));
        assert_eq!(send(&app, get("/api/status", &headers)).await.0, want, "{host} {origin:?}");
    }
}

#[tokio::test]
async fn serves_the_web_app() {
    let dir = std::env::temp_dir().join(format!("testlung-web-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), "<title>testlung</title>").unwrap();
    let app = app(&Access { web: Some(dir.clone()), ..Default::default() });
    let host = ("host", "10.0.0.5:7217");
    let (status, headers, body) = send(&app, get("/", &[host])).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "<title>testlung</title>"));
    assert_eq!(headers["cache-control"], "no-cache");
    assert_eq!(send(&app, get("/missing.js", &[host])).await.0, StatusCode::NOT_FOUND);
    assert_eq!(send(&app, get("/api/status", &[host])).await.0, StatusCode::OK);
    assert_eq!(send(&app, get("/", &[("host", "evil.example")])).await.0, StatusCode::FORBIDDEN);
    std::fs::remove_file(dir.join("index.html")).unwrap();
    std::fs::remove_dir(&dir).unwrap();
}
