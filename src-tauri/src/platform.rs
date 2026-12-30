//! What the operating system does for the engine: dialogs, clipboard, sharing, other apps.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(not(windows))]
use std::sync::{Arc, OnceLock};

#[cfg(not(windows))]
use patchbay_core::core::Core;
use patchbay_core::core::{Later, Platform, TerminalApp};
#[cfg(not(windows))]
use patchbay_core::error::Code;
use patchbay_core::error::{AppError, Result};
#[cfg(windows)]
use patchbay_core::external::windows::{self, Shell};
use patchbay_core::updates;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::oneshot;

use crate::failed;
#[cfg(windows)]
use crate::win;

pub struct Desktop(pub AppHandle);

/// Terminal apps that open a `.command` file by running it.
#[cfg(not(windows))]
const TERMINALS: [(&str, &str); 4] =
    [("com.googlecode.iterm2", "iTerm"), ("com.apple.Terminal", "Terminal"), ("dev.warp.Warp-Stable", "Warp"), ("net.kovidgoyal.kitty", "kitty")];

/// The system's own curl, for fixed addresses at GitHub. It sends nothing but the request.
fn curl(args: &[&str]) -> Command {
    #[cfg(not(windows))]
    let mut c = Command::new("/usr/bin/curl");
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = Command::new(windows::system("curl.exe").unwrap_or_default());
        c.creation_flags(CREATE_NO_WINDOW);
        c
    };
    c.args(["-q", "-sS", "--proto", "=https", "--proto-redir", "=https"]).args(args).stdin(Stdio::null());
    c
}

#[cfg(not(windows))]
fn download(url: &str, to: &Path) -> Result<()> {
    let out = curl(&["-fL", "--max-redirs", "5", "--connect-timeout", "20", "--max-time", "600", "--max-filesize", "60000000", "-o"]).arg(to).arg(url).output();
    if out.is_ok_and(|o| o.status.success()) {
        return Ok(());
    }
    Err(AppError::new(Code::Unreachable, "The download did not arrive.").hint("Some networks block GitHub\u{2019}s downloads, so try another one. Patchbay is as it was."))
}

#[cfg(not(windows))]
fn trash(old: &Path) -> bool {
    #[cfg(target_os = "macos")]
    return mac::trash(old);
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg(not(windows))]
fn open(command: &mut Command) -> bool {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

impl Desktop {
    #[cfg(not(windows))]
    /// This app on disk, and what a newer version of it has to be signed with. It cannot change
    /// while the app runs, so it is looked up once.
    fn requirement(&self) -> Option<(PathBuf, String)> {
        static KNOWN: OnceLock<Option<(PathBuf, String)>> = OnceLock::new();
        KNOWN.get_or_init(|| {
            let app = updates::bundle_of(&std::env::current_exe().ok()?)?;
            let requirement = updates::own_requirement(&app)?;
            Some((app, requirement))
        })
        .clone()
    }

    /// The window that a system dialog belongs to.
    #[cfg(windows)]
    fn window(&self) -> win::Parent {
        self.0.get_webview_window("main").and_then(|w| w.hwnd().ok()).into()
    }

    /// A file dialog that belongs to the window.
    fn dialog(&self, title: &str) -> FileDialogBuilder<tauri::Wry> {
        let dialog = self.0.dialog().file().set_title(title);
        match self.0.get_webview_window("main") {
            Some(w) => dialog.set_parent(&w),
            None => dialog,
        }
    }
}

/// Runs a dialog that answers through a callback, and waits for the answer.
fn answer<T: Default + Send + 'static>(start: impl FnOnce(oneshot::Sender<T>)) -> Later<T> {
    let (tx, rx) = oneshot::channel();
    start(tx);
    Box::pin(async move { rx.await.unwrap_or_default() })
}

/// Runs a dialog that blocks until it is answered, on a thread of its own.
#[cfg(windows)]
fn aside(ask: impl FnOnce() -> bool + Send + 'static) -> Later<bool> {
    answer(|tx| drop(std::thread::spawn(move || tx.send(ask()))))
}

fn local(f: Option<FilePath>) -> Option<PathBuf> {
    f.and_then(|f| f.into_path().ok())
}

impl Platform for Desktop {
    fn pick_key_file(&self, start_in: &Path) -> Later<Option<PathBuf>> {
        answer(|tx| self.dialog("Choose an SSH key").set_directory(start_in).pick_file(move |f| drop(tx.send(local(f)))))
    }

    fn save_file(&self, title: &str, suggested: &str) -> Later<Option<PathBuf>> {
        answer(|tx| self.dialog(title).set_file_name(suggested).save_file(move |f| drop(tx.send(local(f)))))
    }

    fn pick_files(&self, folders: bool) -> Later<Vec<PathBuf>> {
        let paths = |f: Option<Vec<FilePath>>| f.unwrap_or_default().into_iter().filter_map(|f| local(Some(f))).collect();
        answer(|tx| {
            if folders {
                self.dialog("Choose folders to upload").pick_folders(move |f| drop(tx.send(paths(f))));
            } else {
                self.dialog("Choose files to upload").pick_files(move |f| drop(tx.send(paths(f))));
            }
        })
    }

    fn pick_folder(&self) -> Later<Option<PathBuf>> {
        answer(|tx| self.dialog("Choose where to save").pick_folder(move |f| drop(tx.send(local(f)))))
    }

    fn pick_backup(&self) -> Later<Option<PathBuf>> {
        answer(|tx| self.dialog("Choose a Patchbay backup").add_filter("Patchbay backup", &["patchbay"]).pick_file(move |f| drop(tx.send(local(f)))))
    }

    fn confirm(&self, title: &str, message: &str, yes: &str) -> Later<bool> {
        #[cfg(target_os = "macos")]
        {
            let (window, title, message, yes) = (self.0.get_webview_window("main"), title.to_owned(), message.to_owned(), yes.to_owned());
            answer(|tx| {
                let _ = self.0.run_on_main_thread(move || {
                    if let Some(w) = window {
                        mac::confirm(&w, &title, &message, &yes, tx);
                    }
                });
            })
        }
        #[cfg(windows)]
        {
            let (window, title, message, yes) = (self.window(), title.to_owned(), message.to_owned(), yes.to_owned());
            aside(move || win::confirm(window, &title, &message, &yes))
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (title, message, yes);
            Box::pin(async { false })
        }
    }

    fn can_prove_owner(&self) -> bool {
        #[cfg(target_os = "macos")]
        return mac::can_prove_owner();
        #[cfg(windows)]
        return win::can_prove_owner();
        #[cfg(not(any(target_os = "macos", windows)))]
        false
    }

    fn prove_owner(&self, reason: &str) -> Later<bool> {
        #[cfg(target_os = "macos")]
        return answer(|tx| mac::prove_owner(reason, tx));
        #[cfg(windows)]
        {
            let (window, reason) = (self.window(), format!("Patchbay wants to {reason}."));
            aside(move || win::prove_owner(window, &reason))
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = reason;
            Box::pin(async { false })
        }
    }

    fn edit_text(&self, path: &Path) -> Result<()> {
        #[cfg(windows)]
        let opened = win::edit_text(path);
        // -t is the default text editor. Without it, the name would choose what opens the file.
        #[cfg(not(windows))]
        let opened = open(Command::new("/usr/bin/open").arg("-t").arg(path));
        if opened { Ok(()) } else { Err(failed("Opening the text editor")) }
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

    fn fetch_release(&self) -> Later<Option<String>> {
        Box::pin(async {
            // The redirect says it all, so it is read and not followed.
            let ask = || curl(&["-o", if cfg!(windows) { "NUL" } else { "/dev/null" }, "-w", "%{redirect_url}", "--max-time", "15", updates::LATEST]).output();
            let out = tauri::async_runtime::spawn_blocking(ask).await.ok()?.ok()?;
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        })
    }

    #[cfg(not(windows))]
    fn can_update(&self) -> bool {
        self.requirement().is_some()
    }

    #[cfg(not(windows))]
    fn update(&self, version: String) -> Later<Result<()>> {
        let (app, requirement) = (self.0.clone(), self.requirement());
        Box::pin(async move {
            let (bundle, requirement) = requirement.ok_or_else(|| AppError::not_found("installed app"))?;
            let at = bundle.clone();
            let work = move || {
                updates::install(&updates::Update {
                    version: &version,
                    running: env!("CARGO_PKG_VERSION"),
                    installed: &at,
                    requirement: &requirement,
                    apple_silicon: Command::new("/usr/sbin/sysctl").args(["-n", "hw.optional.arm64"]).output().is_ok_and(|o| o.stdout.starts_with(b"1")),
                    fetch: &download,
                    trash: &trash,
                })
            };
            tauri::async_runtime::spawn_blocking(work).await.map_err(|_| failed("The update"))??;
            app.state::<Arc<Core>>().close_all().await;
            // The new copy must not find this one, or it would hand over to it and leave.
            tauri_plugin_single_instance::destroy(&app);
            open(Command::new("/usr/bin/open").arg("-n").arg(&bundle));
            app.exit(0);
            Ok(())
        })
    }

    fn terminals(&self) -> Vec<TerminalApp> {
        #[cfg(target_os = "macos")]
        return TERMINALS.iter().filter(|(id, _)| mac::installed(id)).map(|(id, name)| TerminalApp { id: (*id).into(), name: (*name).into() }).collect();
        #[cfg(windows)]
        {
            // Without ssh there is nothing for them to run.
            let usable = Shell::ALL.iter().filter(|s| windows::ssh().is_some() && s.program().is_some());
            usable.map(|s| TerminalApp { id: s.id().into(), name: s.name().into() }).collect()
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        vec![]
    }

    #[cfg(windows)]
    fn open_in_terminal(&self, app: &str, launch: &Path) -> Result<()> {
        let shell = Shell::ALL.into_iter().find(|s| s.id() == app).ok_or_else(|| AppError::not_found("terminal app"))?;
        let failed = || failed(&format!("Opening {}", shell.name())).hint("Check that it is still installed.");
        let (program, ssh) = shell.program().zip(windows::ssh()).ok_or_else(failed)?;
        // It runs on its own from here, in its own window.
        windows::command(shell, &program, &ssh, launch).spawn().map(drop).map_err(|_| failed())
    }

    #[cfg(not(windows))]
    fn open_in_terminal(&self, app: &str, launch: &Path) -> Result<()> {
        let (id, name) = TERMINALS.iter().find(|(id, _)| *id == app).ok_or_else(|| AppError::not_found("terminal app"))?;
        // Arguments, never a shell line. The file itself was written and checked by the engine.
        if open(Command::new("/usr/bin/open").args(["-b", id]).arg(launch)) { Ok(()) } else { Err(failed(&format!("Opening {name}")).hint("Check that it is still installed.")) }
    }

    fn changed(&self) {
        let _ = self.0.emit("changed", ());
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::{Cell, RefCell};
    use std::sync::Mutex;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSModalResponse, NSSharingServicePicker, NSView, NSWindow, NSWorkspace};
    use objc2_foundation::{NSArray, NSError, NSFileManager, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURL};
    use objc2_local_authentication::{LAContext, LAPolicy};
    use tauri::WebviewWindow;
    use tokio::sync::oneshot::Sender;

    thread_local! {
        /// The picker must outlive the call that shows it.
        static SHOWING: RefCell<Option<Retained<NSSharingServicePicker>>> = const { RefCell::new(None) };
    }

    pub fn installed(bundle_id: &str) -> bool {
        NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id)).is_some()
    }

    /// A sheet on the window. Return does nothing, because it may be on its way to a terminal.
    pub fn confirm(window: &WebviewWindow, title: &str, message: &str, yes: &str, tx: Sender<bool>) {
        let (Some(main), Ok(ns)) = (MainThreadMarker::new(), window.ns_window()) else { return };
        // SAFETY: Tauri returns the live window, and this runs on the main thread.
        let ns: &NSWindow = unsafe { &*ns.cast() };
        let alert = NSAlert::new(main);
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(&NSString::from_str(message));
        alert.addButtonWithTitle(&NSString::from_str(yes)).setKeyEquivalent(&NSString::new());
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        let tx = Cell::new(Some(tx));
        let done = RcBlock::new(move |r: NSModalResponse| {
            if let Some(tx) = tx.take() {
                let _ = tx.send(r == NSAlertFirstButtonReturn);
            }
        });
        alert.beginSheetModalForWindow_completionHandler(ns, Some(&done));
    }

    // Touch ID, or the login password where there is no sensor.
    const OWNER: LAPolicy = LAPolicy::DeviceOwnerAuthentication;

    pub fn can_prove_owner() -> bool {
        // SAFETY: a fresh context has no requirements.
        unsafe { LAContext::new().canEvaluatePolicy_error(OWNER) }.is_ok()
    }

    pub fn prove_owner(reason: &str, tx: Sender<bool>) {
        // SAFETY: a fresh context has no requirements. The block may run on any thread, once,
        // and holds the context until then.
        unsafe {
            let context = LAContext::new();
            let state = Mutex::new(Some((tx, context.clone())));
            let done = RcBlock::new(move |ok: Bool, _: *mut NSError| {
                if let Some((tx, _)) = state.lock().ok().and_then(|mut s| s.take()) {
                    let _ = tx.send(ok.as_bool());
                }
            });
            context.evaluatePolicy_localizedReason_reply(OWNER, &NSString::from_str(reason), &done);
        }
    }

    pub fn trash(path: &std::path::Path) -> bool {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).is_ok()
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
