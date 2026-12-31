//! The app shell: one window, the menu bar, and a thin bridge from the UI to `patchbay-core`.

#[cfg(not(windows))]
mod menu;
mod platform;
#[cfg(windows)]
mod win;

use std::sync::Arc;

use patchbay_core::agent::Agent;
use patchbay_core::core::{Core, OpenRequest, Paths, TestRequest};
use patchbay_core::error::{AppError, Result};
use patchbay_core::rpc;
use patchbay_core::secrets::Keychain;
use patchbay_core::session::{ConnectionInfo, Event, Sink};
use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::window::Color;
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, State, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_window_state::StateFlags;

type Engine<'a> = State<'a, Arc<Core>>;

#[tauri::command]
async fn rpc(app: AppHandle, core: Engine<'_>, name: String, args: Value) -> Result<Value> {
    let done = rpc::call(&core, &name, args).await;
    if name == "save_settings" {
        match_title_bar(&app, &core);
    }
    done
}

/// Windows draws the title bar, so it has to be told when the app does not follow the system's theme.
fn match_title_bar(app: &AppHandle, core: &Core) {
    #[cfg(windows)]
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_theme(match core.store.read(|db| db.settings.theme.clone()).as_str() {
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        });
    }
    #[cfg(not(windows))]
    let _ = (app, core);
}

#[tauri::command]
async fn open_session(core: Engine<'_>, request: OpenRequest, channel: Channel<InvokeResponseBody>) -> Result<()> {
    core.open_session(request, Arc::new(ToWindow(channel)))
}

#[tauri::command]
async fn test_connection(core: Engine<'_>, request: TestRequest, channel: Channel<InvokeResponseBody>) -> Result<ConnectionInfo> {
    core.test_connection(request, Arc::new(ToWindow(channel))).await
}

#[tauri::command]
async fn write_session(core: Engine<'_>, id: String, data: String) -> Result<()> {
    core.write(&id, data.into_bytes().into()).await
}

#[tauri::command]
async fn quit(app: AppHandle) {
    leave(app).await;
}

/// Says goodbye to every server, then ends the app.
async fn leave(app: AppHandle) {
    app.state::<Arc<Core>>().close_all().await;
    app.exit(0);
}

struct ToWindow(Channel<InvokeResponseBody>);

impl Sink for ToWindow {
    fn event(&self, event: Event) {
        if let Ok(json) = serde_json::to_string(&event) {
            let _ = self.0.send(InvokeResponseBody::Json(json));
        }
    }
    fn data(&self, bytes: bytes::Bytes) {
        let _ = self.0.send(InvokeResponseBody::Raw(bytes.into()));
    }
}

/// With sessions open, the window asks first. Without any, there is nothing to lose.
pub(crate) fn ask_to_quit(app: &AppHandle) {
    if app.state::<Arc<Core>>().open_sessions() == 0 {
        let app = app.clone();
        tauri::async_runtime::spawn(leave(app));
    } else {
        show(app);
        let _ = app.emit("close-requested", ());
    }
}

pub(crate) fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// `--bg` in app.css, behind the page, so opening and resizing never flash another colour.
const fn ground(dark: bool) -> Color {
    let v = if dark { 15 } else { 255 };
    Color(v, v, v, 255)
}

fn open_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("Patchbay")
        .inner_size(1240.0, 780.0)
        .min_inner_size(820.0, 520.0)
        .visible(false)
        // Otherwise macOS puts the page to sleep once it has been out of sight for some minutes, and
        // nobody is told that a command is done.
        .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
        // Nothing in the app is a web page, so nothing may navigate to one.
        .on_navigation(|url| matches!(url.scheme(), "tauri") || matches!(url.host_str(), Some("tauri.localhost" | "127.0.0.1")))
        .on_page_load(|w, _| {
            let _ = w.show();
        });
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(19.0, 26.0));
    // Reload, print and the rest of the browser's shortcuts. Reloading would drop every session.
    #[cfg(windows)]
    let builder = builder.browser_accelerator_keys(false);
    let window = builder.build()?;
    match_title_bar(app, &app.state::<Arc<Core>>());
    let theme = app.state::<Arc<Core>>().store.read(|db| db.settings.theme.clone());
    let dark = theme == "dark" || (theme != "light" && window.theme()? == Theme::Dark);
    window.set_background_color(Some(ground(dark)))?;
    Ok(window)
}

pub fn run() {
    let builder = tauri::Builder::default();
    // On Windows the menu bar would sit inside the window, and its Ctrl shortcuts would take keys
    // from the shell. Everything in it is also in the window or on a Ctrl+Shift shortcut.
    #[cfg(not(windows))]
    let builder = builder.menu(menu::build).on_menu_event(|app, e| menu::chosen(app, e.id().as_ref()));
    builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_window_state::Builder::default().with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED).build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .invoke_handler(tauri::generate_handler![rpc, open_session, test_connection, write_session, quit])
        .setup(|app| {
            let handle = app.handle().clone();
            // On Windows the usual folder is one that a work account copies to other computers.
            let data = if cfg!(windows) { app.path().app_local_data_dir()? } else { app.path().app_data_dir()? };
            let paths = Paths::standard(data).map_err(|e| e.message)?;
            let secrets = Arc::new(Keychain { service: "Patchbay".into() });
            let core = Core::new(paths, secrets, Agent::from_env(), Arc::new(platform::Desktop(handle.clone()))).map_err(|e| e.message)?;
            app.manage(core);
            platform::listen_for_clicks(&handle);
            open_window(&handle)?;
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                ask_to_quit(window.app_handle());
            }
            WindowEvent::DragDrop(e) => {
                let app = window.app_handle();
                // On a Mac the position is already in the page's own units.
                let at = |p: &tauri::PhysicalPosition<f64>| {
                    let scale = if cfg!(target_os = "macos") { 1.0 } else { window.scale_factor().unwrap_or(1.0) };
                    serde_json::json!({ "x": p.x / scale, "y": p.y / scale })
                };
                let _ = match e {
                    DragDropEvent::Enter { position, .. } | DragDropEvent::Over { position } => app.emit("dragging", at(position)),
                    DragDropEvent::Leave => app.emit("dragging", ()),
                    DragDropEvent::Drop { paths, position } => {
                        let mut dropped = app.state::<Arc<Core>>().dropped(paths.clone());
                        dropped["at"] = at(position);
                        app.emit("dropped", dropped)
                    }
                    _ => Ok(()),
                };
            }
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("start Patchbay");
}

pub(crate) fn failed(what: &str) -> AppError {
    AppError::new(patchbay_core::error::Code::Io, format!("{what} did not work."))
}
