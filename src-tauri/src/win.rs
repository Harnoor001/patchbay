//! What only Windows has: its dialogs, Windows Hello, and the choice of a text editor.

use std::path::Path;

use patchbay_core::external::windows::system;
use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize};
use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
use windows::Win32::UI::Controls::{TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON, TDF_POSITION_RELATIVE_TO_WINDOW, TDF_SIZE_TO_CONTENT, TaskDialogIndirect};
use windows::Win32::UI::Shell::{SEE_MASK_CLASSNAME, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, factory};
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
        // SAFETY: both texts outlive the call. The thread is new, so how COM is set up on it is
        // nobody else's business.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let opened = ShellExecuteExW(&mut info).is_ok();
            if com.is_ok() {
                CoUninitialize();
            }
            opened
        }
    };
    let notepad = || system("notepad.exe").is_some_and(|n| std::process::Command::new(n).arg(path).spawn().is_ok());
    std::thread::spawn(open).join().unwrap_or(false) || notepad()
}
