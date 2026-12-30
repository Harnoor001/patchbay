//! What the operating system does for the engine: dialogs, clipboard, sharing, other apps.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use patchbay_core::core::{Later, Platform, TerminalApp};
use patchbay_core::error::{AppError, Result};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::oneshot;

use crate::failed;

pub struct Desktop(pub AppHandle);

/// Terminal apps that open a `.command` file by running it.
const TERMINALS: [(&str, &str); 4] =
    [("com.googlecode.iterm2", "iTerm"), ("com.apple.Terminal", "Terminal"), ("dev.warp.Warp-Stable", "Warp"), ("net.kovidgoyal.kitty", "kitty")];

impl Platform for Desktop {
    fn pick_key_file(&self, start_in: &Path) -> Later<Option<PathBuf>> {
        let (tx, rx) = oneshot::channel();
        let mut dialog = self.0.dialog().file().set_title("Choose an SSH key").set_directory(start_in);
        if let Some(w) = self.0.get_webview_window("main") {
            dialog = dialog.set_parent(&w);
        }
        dialog.pick_file(move |f| drop(tx.send(f.and_then(|f| f.into_path().ok()))));
        Box::pin(async move { rx.await.ok().flatten() })
    }

    fn save_file(&self, suggested: &str) -> Later<Option<PathBuf>> {
        let (tx, rx) = oneshot::channel();
        let mut dialog = self.0.dialog().file().set_title("Export public key").set_file_name(suggested);
        if let Some(w) = self.0.get_webview_window("main") {
            dialog = dialog.set_parent(&w);
        }
        dialog.save_file(move |f| drop(tx.send(f.and_then(|f| f.into_path().ok()))));
        Box::pin(async move { rx.await.ok().flatten() })
    }

    fn copy_text(&self, text: &str) -> Result<()> {
        self.0.clipboard().write_text(text).map_err(|_| failed("Copying"))
    }

    fn read_text(&self) -> Result<String> {
        // An empty clipboard, or one with a picture on it, is simply nothing to paste.
        Ok(self.0.clipboard().read_text().unwrap_or_default())
    }

    fn share_text(&self, text: &str, at: (f64, f64)) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            let window = self.0.get_webview_window("main").ok_or_else(|| failed("Sharing"))?;
            let text = text.to_owned();
            return self.0.run_on_main_thread(move || mac::share(&window, &text, at)).map_err(|_| failed("Sharing"));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (text, at);
            Err(failed("Sharing"))
        }
    }

    fn can_share(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn reveal(&self, path: &Path) -> Result<()> {
        self.0.opener().reveal_item_in_dir(path).map_err(|_| failed("Showing the file"))
    }

    fn open_url(&self, url: &str) -> Result<()> {
        // The engine has already checked that this is a plain web address.
        self.0.opener().open_url(url, None::<&str>).map_err(|_| failed("Opening the link"))
    }

    fn terminals(&self) -> Vec<TerminalApp> {
        #[cfg(target_os = "macos")]
        return TERMINALS.iter().filter(|(id, _)| mac::installed(id)).map(|(id, name)| TerminalApp { id: (*id).into(), name: (*name).into() }).collect();
        #[cfg(not(target_os = "macos"))]
        vec![]
    }

    fn open_in_terminal(&self, app: &str, launch: &Path) -> Result<()> {
        let (id, name) = TERMINALS.iter().find(|(id, _)| *id == app).ok_or_else(|| AppError::not_found("terminal app"))?;
        // Arguments, never a shell line. The file itself was written and checked by the engine.
        let done = Command::new("/usr/bin/open")
            .args(["-b", id])
            .arg(launch)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| failed(&format!("Opening {name}")))?;
        if done.success() { Ok(()) } else { Err(failed(&format!("Opening {name}")).hint("Check that it is still installed.")) }
    }

    fn changed(&self) {
        let _ = self.0.emit("changed", ());
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSSharingServicePicker, NSView, NSWorkspace};
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString};
    use tauri::WebviewWindow;

    thread_local! {
        /// The picker must outlive the call that shows it.
        static SHOWING: RefCell<Option<Retained<NSSharingServicePicker>>> = const { RefCell::new(None) };
    }

    pub fn installed(bundle_id: &str) -> bool {
        NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id)).is_some()
    }

    /// Opens the share sheet under the button that was pressed.
    pub fn share(window: &WebviewWindow, text: &str, (x, y): (f64, f64)) {
        let (Some(_), Ok(view)) = (MainThreadMarker::new(), window.ns_view()) else { return };
        // SAFETY: Tauri returns the window's live content view, and this runs on the main thread.
        let view: &NSView = unsafe { &*view.cast() };
        let text: Retained<AnyObject> = Retained::into_super(Retained::into_super(NSString::from_str(text)));
        let items = NSArray::from_retained_slice(&[text]);
        // SAFETY: strings are one of the documented item types.
        let picker = unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
        let y = if view.isFlipped() { y } else { view.bounds().size.height - y };
        let edge = if view.isFlipped() { NSRectEdge::MaxY } else { NSRectEdge::MinY };
        picker.showRelativeToRect_ofView_preferredEdge(NSRect::new(NSPoint::new(x, y), NSSize::new(1.0, 1.0)), view, edge);
        SHOWING.with(|s| *s.borrow_mut() = Some(picker));
    }
}
