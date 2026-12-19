//! The testlung desktop app: the local API server, plus a window that uses it.
//!
//! The API listens on 127.0.0.1:7217 (or `TESTLUNG_API_PORT`), so scripts and agents can
//! use the lung while the app is open. Settings, including the last connection, are saved
//! in the app's config folder. The app doesn't connect on its own: connecting zeros every
//! channel, so the user does it once the lung is vented.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tauri::{Manager, RunEvent};
use testlung_server::{APP_ORIGINS, Access, DEFAULT_PORT, Engine, Store};

/// The API's base URL, or why it didn't start.
struct Api(Result<String, String>);

#[tauri::command]
fn api_base(api: tauri::State<'_, Api>) -> Result<String, String> {
    api.0.clone()
}

fn main() {
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![api_base])
        .setup(|app| {
            let settings = app.path().app_config_dir()?.join("settings.json");
            let engine = Engine::new(Store::file(settings))?;
            let port = match std::env::var("TESTLUNG_API_PORT") {
                Ok(p) => p.parse()?,
                Err(_) => DEFAULT_PORT,
            };
            let mut origins: Vec<String> = APP_ORIGINS.iter().map(|o| (*o).to_owned()).collect();
            if cfg!(debug_assertions) {
                // `cargo tauri dev` serves the window from Vite.
                origins.push("http://localhost:1420".into());
            }
            let bound = tauri::async_runtime::block_on(tokio::net::TcpListener::bind(("127.0.0.1", port)));
            let api = match bound {
                Ok(listener) => {
                    let engine = engine.clone();
                    let access = Access { origins, ..Default::default() };
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = testlung_server::serve(listener, engine, &access, std::future::pending()).await
                        {
                            eprintln!("testlung API stopped: {e:#}");
                        }
                    });
                    Ok(format!("http://127.0.0.1:{port}"))
                }
                Err(e) => Err(format!("Couldn't listen on 127.0.0.1:{port} ({e}). Is testlung already running?")),
            };
            app.manage(Api(api));
            app.manage(engine);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("building the app");
    app.run(|app, event| {
        if let RunEvent::Exit = event {
            // Send the lung its stop command.
            app.state::<Engine>().disconnect();
        }
    });
}
