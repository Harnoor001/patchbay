//! What only Windows has: its dialogs, Windows Hello, the Recycle Bin, notifications, a clipboard
//! that can keep a secret, and the choice of a text editor.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use patchbay_core::core::Note;
use patchbay_core::external::windows::system;
use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
use windows::Win32::UI::Controls::{TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON, TDF_POSITION_RELATIVE_TO_WINDOW, TDF_SIZE_TO_CONTENT, TaskDialogIndirect};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem, SEE_MASK_CLASSNAME,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHCreateItemFromParsingName, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, Result, factory, w};
use windows_future::IAsyncOperation;

/// The window a dialog belongs to, as a number, so that it can go to another thread. Windows
/// allows that, and does nothing worse than fail if the window is gone by then.
#[derive(Clone, Copy)]
pub struct Parent(isize);

impl From<Option<HWND>> for Parent {
    fn from(h: Option<HWND>) -> Self {
        Self(h.map_or(0, |h| h.0 as isize))
    }
}

impl Parent {
    fn handle(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

/// Asks in a system dialog. Cancel has the focus, because a Return may be on its way to a terminal.
pub fn confirm(parent: Parent, title: &str, message: &str, yes: &str) -> bool {
    const YES: i32 = 100;
    let [app, title, message, yes] = ["Patchbay", title, message, yes].map(HSTRING::from);
    let buttons = [TASKDIALOG_BUTTON { nButtonID: YES, pszButtonText: PCWSTR(yes.as_ptr()) }];
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: parent.handle(),
        dwFlags: TDF_POSITION_RELATIVE_TO_WINDOW | TDF_SIZE_TO_CONTENT,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: PCWSTR(app.as_ptr()),
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(message.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDCANCEL.0,
        ..Default::default()
    };
    let mut chosen = 0;
    // SAFETY: every text and the button list outlive the call, which returns once it is answered.
    unsafe { TaskDialogIndirect(&config, Some(&mut chosen), None, None) }.is_ok() && chosen == YES
}

/// Whether Windows Hello is set up: a face, a fingerprint or a PIN.
pub fn can_prove_owner() -> bool {
    UserConsentVerifier::CheckAvailabilityAsync().and_then(|a| a.join()).is_ok_and(|a| a == UserConsentVerifierAvailability::Available)
}

pub fn prove_owner(parent: Parent, reason: &str) -> bool {
    let ask = || {
        let hello = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
        // SAFETY: the type is the one this call is documented to return.
        let answer: IAsyncOperation<UserConsentVerificationResult> = unsafe { hello.RequestVerificationForWindowAsync(parent.handle(), &HSTRING::from(reason)) }?;
        answer.join()
    };
    ask().is_ok_and(|a| a == UserConsentVerificationResult::Verified)
}

/// Runs something on a thread of its own, so that how COM is set up there is nobody else's business.
fn with_com<T: Send>(work: impl FnOnce() -> T + Send) -> Option<T> {
    let run = || {
        // SAFETY: the thread is new, and what `work` makes is gone before COM is shut down again.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let done = work();
            if com.is_ok() {
                CoUninitialize();
            }
            done
        }
    };
    std::thread::scope(|s| s.spawn(run).join().ok())
}

pub enum Recycled {
    Yes,
    Cancelled,
    No,
}

/// Moves files to the Recycle Bin. What does not fit in there, or is on a network drive that has
/// none, would be gone for good, so Windows asks the user first.
pub fn recycle(parent: Parent, paths: &[PathBuf]) -> Recycled {
    let work = || -> Result<bool> {
        // SAFETY: COM is set up on this thread, and every text outlives the call it is used in.
        unsafe {
            let all: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            all.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE)?;
            all.SetOwnerWindow(parent.handle())?;
            for p in paths {
                let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(p.as_os_str()), None)?;
                all.DeleteItem(&item, None)?;
            }
            all.PerformOperations()?;
            Ok(!all.GetAnyOperationsAborted()?.as_bool())
        }
    };
    match with_com(work) {
        Some(Ok(true)) => Recycled::Yes,
        Some(Ok(false)) => Recycled::Cancelled,
        _ => Recycled::No,
    }
}

// ---- a secret on the clipboard ----

/// Closes the clipboard again, whatever happens in between.
struct Open;

impl Open {
    /// Another program may have it open for a moment.
    fn new(owner: Option<HWND>) -> Option<Self> {
        (0..10).find_map(|i| {
            std::thread::sleep(std::time::Duration::from_millis(if i == 0 { 0 } else { 20 }));
            // SAFETY: the window belongs to this app, and closing follows in `drop`.
            unsafe { OpenClipboard(owner) }.is_ok().then_some(Self)
        })
    }

    fn put(&self, format: u32, bytes: &[u8]) -> Result<()> {
        // SAFETY: the memory is as long as what is copied into it. Once the clipboard has it, it
        // belongs to the system, and until then it is freed here.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
            let at = GlobalLock(memory).cast::<u8>();
            if !at.is_null() {
                at.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
                let _ = GlobalUnlock(memory);
            }
            if at.is_null() || SetClipboardData(format, Some(HANDLE(memory.0))).is_err() {
                let _ = GlobalFree(Some(memory));
                return Err(windows::core::Error::from_thread());
            }
        }
        Ok(())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: it is open, because this exists.
        let _ = unsafe { CloseClipboard() };
    }
}

/// Copies a password, and asks Windows and clipboard managers to keep it out of the clipboard
/// history and off other devices. Returns what [`forget_copy`] needs.
pub fn copy_secret(owner: Parent, text: &str) -> Option<u32> {
    let wide: zeroize::Zeroizing<Vec<u8>> = zeroize::Zeroizing::new(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect());
    let board = Open::new(Some(owner.handle()))?;
    // SAFETY: the clipboard is open. The names are constant.
    unsafe {
        EmptyClipboard().ok()?;
        // First, so that the text is never there without them.
        for mark in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")] {
            board.put(RegisterClipboardFormatW(mark), &0u32.to_le_bytes()).ok()?;
        }
    }
    board.put(CF_UNICODETEXT.0.into(), &wide).ok()?;
    drop(board);
    // SAFETY: only returns a number.
    Some(unsafe { GetClipboardSequenceNumber() })
}

/// Empties the clipboard, unless something else has been copied since.
pub fn forget_copy(copy: u32) {
    let Some(_open) = Open::new(None) else { return };
    // SAFETY: the clipboard is open, so nothing can change between looking and emptying.
    unsafe {
        if GetClipboardSequenceNumber() == copy {
            let _ = EmptyClipboard();
        }
    }
}

// ---- notifications ----

/// Windows knows the app by the shortcut that the installer puts in the Start menu, which carries
/// this name. Without one, there are no notifications.
fn notifier() -> Result<ToastNotifier> {
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from("app.patchbay.desktop"))
}

pub fn notifications() -> &'static str {
    match notifier().and_then(|n| n.Setting()) {
        Ok(NotificationSetting::Enabled) => "on",
        Ok(_) => "off",
        Err(_) => "none",
    }
}

fn toast(note: &Note) -> Result<ToastNotification> {
    let plain = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let page = format!("<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>", plain(&note.title), plain(&note.body));
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(page))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    // A later note about the same thing takes the place of this one. There is room for only a few letters.
    let mut same = DefaultHasher::new();
    (&note.about, &note.title).hash(&mut same);
    toast.SetTag(&HSTRING::from(format!("{:x}", same.finish())))?;
    Ok(toast)
}

pub fn notify(note: &Note, clicked: impl Fn() + Send + 'static) -> bool {
    let show = || {
        let (notifier, toast) = (notifier()?, toast(note)?);
        if notifier.Setting()? != NotificationSetting::Enabled {
            return Ok(false);
        }
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            clicked();
            Ok(())
        }))?;
        notifier.Show(&toast).map(|()| true)
    };
    show().unwrap_or(false)
}

/// Opens a file in whatever opens `.txt` files. Its own name has no say, or a script would run.
pub fn edit_text(path: &Path) -> bool {
    let file = HSTRING::from(path.as_os_str());
    let open = move || {
        let class = HSTRING::from(".txt");
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_CLASSNAME | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpFile: PCWSTR(file.as_ptr()),
            lpClass: PCWSTR(class.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: both texts outlive the call.
        unsafe { ShellExecuteExW(&mut info) }.is_ok()
    };
    let notepad = || system("notepad.exe").is_some_and(|n| std::process::Command::new(n).arg(path).spawn().is_ok());
    with_com(open).unwrap_or(false) || notepad()
}
