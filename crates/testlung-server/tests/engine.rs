//! The engine and API against a simulated lung behind a minimal RFC 2217 server.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::thread;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use testlung::Frame;
use testlung_server::engine::SettingsPatch;
use testlung_server::{Connection, Engine, State, Store, router};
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

async fn call(host: &str, origin: Option<&str>) -> StatusCode {
    let engine = Engine::new(Store::memory()).unwrap();
    let app = router(engine, 7217, &["http://tauri.localhost".into()]);
    let mut req = Request::get("/api/status").header("host", host);
    if let Some(o) = origin {
        req = req.header("origin", o);
    }
    let res = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let status = res.status();
    let _ = res.into_body().collect().await.unwrap();
    status
}

#[tokio::test]
async fn only_loopback_hosts_and_allowed_origins() {
    assert_eq!(call("127.0.0.1:7217", None).await, StatusCode::OK);
    assert_eq!(call("localhost:7217", Some("http://tauri.localhost")).await, StatusCode::OK);
    assert_eq!(call("evil.example:7217", None).await, StatusCode::FORBIDDEN);
    assert_eq!(call("127.0.0.1:7217", Some("https://evil.example")).await, StatusCode::FORBIDDEN);
}
