#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod model;
mod text;

use model::{Preferences, Service, last_line};
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, LogicalSize, Manager, WebviewWindow, WindowEvent, include_image};
use text::{Translation, text};
use uniman::control::{Request, request};

const TRAY: &str = "uniman";
const PANEL_WIDTH: f64 = 352.0;

#[derive(Serialize)]
struct Snapshot {
    service: Service,
    status: Option<Value>,
    is_paired: bool,
}

#[tauri::command(async)]
fn snapshot(app: AppHandle) -> Snapshot {
    let answer = request(&socket(), &Request::Status);
    let service = Service::from_answer(&answer, bundled_build().as_deref());
    let status = answer.ok();
    let state = status.as_ref().and_then(|status| status["state"].as_str());
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_icon(Some(icon(state)));
    }
    Snapshot { service, status, is_paired: session().is_some_and(|path| path.exists()) }
}

#[tauri::command]
fn translation() -> &'static Translation {
    text::current()
}

#[tauri::command(async)]
fn pair(invite: String) -> Result<(), String> {
    launch(Command::new(command_line_tool()?).arg("pair").arg(invite.trim()))
}

#[tauri::command(async)]
fn connect(preferences: Preferences) -> Result<(), String> {
    launch(Command::new(command_line_tool()?).args(preferences.arguments().ok_or(text("no_network"))?))
}

#[tauri::command(async)]
fn disconnect() -> Result<(), String> {
    request(&socket(), &Request::Down).map(drop).map_err(|error| error.to_string())
}

#[tauri::command(async)]
fn install_service() -> Result<(), String> {
    let installed = launch(Command::new("pkexec").arg(command_line_tool()?).arg("install"));
    // The app may have been replaced while it ran, so the service now has the build on disk.
    *BUILD.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    installed?;
    std::thread::sleep(Duration::from_secs(1));
    Ok(())
}

#[tauri::command(async)]
fn forget_pairing() -> Result<(), String> {
    let path = session().ok_or(text("no_home"))?;
    std::fs::remove_file(path).map_err(|error| error.to_string())
}

#[tauri::command]
fn fit(window: WebviewWindow, height: f64) -> Result<(), String> {
    resize(&window, LogicalSize::new(PANEL_WIDTH, height)).map_err(|error| error.to_string())
}

/// GTK ignores new sizes of windows marked as not resizable, so equal limits keep the size fixed instead.
fn resize(window: &WebviewWindow, size: LogicalSize<f64>) -> tauri::Result<()> {
    window.set_min_size(Some(size))?;
    window.set_max_size(Some(size))?;
    window.set_size(size)
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

fn launch(command: &mut Command) -> Result<(), String> {
    let output = command.stdin(Stdio::null()).output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(last_line(&output.stderr).unwrap_or_else(|| text("command_failed").to_owned()))
    }
}

fn command_line_tool() -> Result<PathBuf, String> {
    let application = std::env::current_exe().map_err(|error| error.to_string())?;
    Ok(application.with_file_name(format!("uniman{}", std::env::consts::EXE_SUFFIX)))
}

/// The fingerprint of the bundled uniman, read on first use and again after each install.
static BUILD: Mutex<Option<Option<String>>> = Mutex::new(None);

fn bundled_build() -> Option<String> {
    let mut build = BUILD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    build.get_or_insert_with(|| uniman::fingerprint(&command_line_tool().ok()?)).clone()
}

fn session() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join(".config/uniman/session.json"))
}

fn socket() -> PathBuf {
    std::env::var_os("UNIMAN_SOCKET").map_or_else(|| "/var/run/uniman.sock".into(), PathBuf::from)
}

fn icon(state: Option<&str>) -> Image<'static> {
    match state {
        Some("connected") => include_image!("icons/connected.png"),
        Some("failed") => include_image!("icons/failed.png"),
        None | Some("stopped") => include_image!("icons/stopped.png"),
        Some(_) => include_image!("icons/busy.png"),
    }
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn add_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", text("open"), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", text("quit"), true, None::<&str>)?;
    TrayIconBuilder::with_id(TRAY)
        .icon(icon(None))
        .tooltip("Uniman")
        .menu(&Menu::with_items(app, &[&open, &quit])?)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .invoke_handler(tauri::generate_handler![
            snapshot,
            translation,
            pair,
            connect,
            disconnect,
            install_service,
            forget_pairing,
            fit,
            quit
        ])
        .setup(|app| Ok(add_tray(app.handle())?))
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("the window system is available");
}
