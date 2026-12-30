//! Who may open a file, on Windows. The counterpart of `0600` elsewhere: only the user, the system
//! and administrators. That is also exactly what Windows' own `ssh` asks of a private key.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation, INHERIT_ONLY_ACE,
    IsWellKnownSid, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SetKernelObjectSecurity, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid,
    WinCreatorOwnerRightsSid, WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_APPEND_DATA, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_DATA, FILE_WRITE_DATA, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_ALLOWED_CALLBACK_ACE_TYPE: u8 = 9;
/// Anything that lets someone read the file, change it, or give themselves the right to.
const TELLING: u32 = FILE_READ_DATA | FILE_WRITE_DATA | FILE_APPEND_DATA | WRITE_DAC | WRITE_OWNER | GENERIC_ALL | GENERIC_READ | GENERIC_WRITE;

/// Memory that Windows allocated and expects back.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: only ever holds a pointer that a Windows call returned for the caller to free.
        unsafe { LocalFree(self.0) };
    }
}

fn check(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

/// The signed-in user, as a `TOKEN_USER` whose SID lives in the same buffer.
struct Me(Vec<u64>);

impl Me {
    fn new() -> io::Result<Self> {
        let mut token: HANDLE = null_mut();
        // SAFETY: plain calls with valid out-pointers. The buffer is at least as long as Windows is
        // told, and `u64` keeps it aligned for the structure written into it.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut buffer = vec![0u64; 32];
            let mut used = 0;
            let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), (buffer.len() * 8) as u32, &mut used);
            let result = if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(Self(buffer)) };
            CloseHandle(token);
            result
        }
    }

    fn sid(&self) -> PSID {
        // SAFETY: `new` only succeeds once Windows has filled the buffer with a TOKEN_USER.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    fn text(&self) -> io::Result<String> {
        let mut out: *mut u16 = null_mut();
        // SAFETY: the SID is valid while `self` lives, and the result is a terminated string.
        unsafe {
            if ConvertSidToStringSidW(self.sid(), &mut out) == 0 {
                return Err(io::Error::last_os_error());
            }
            let _free = Local(out.cast());
            let len = (0..).take_while(|i| *out.add(*i) != 0).count();
            Ok(String::from_utf16_lossy(std::slice::from_raw_parts(out, len)))
        }
    }
}

fn descriptor(sddl: &str) -> io::Result<Local> {
    let wide: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
    let mut out: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: `wide` is terminated, and a valid result is handed to `Local` to free.
    match unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide.as_ptr(), SDDL_REVISION_1, &mut out, null_mut()) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(Local(out)),
    }
}

/// Replaces the access list, and stops the folder above from adding to it.
fn set(file: &File, sddl: &str) -> io::Result<()> {
    let d = descriptor(sddl)?;
    let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    // SAFETY: both the handle and the descriptor are valid for the length of the call.
    match unsafe { SetKernelObjectSecurity(file.as_raw_handle(), what, d.0) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn restrict(file: &File, folder: bool) -> io::Result<()> {
    let me = Me::new()?.text()?;
    // Whatever is put in a private folder starts out private too.
    let reach = if folder { "OICI" } else { "" };
    set(file, &format!("D:P(A;{reach};FA;;;SY)(A;{reach};FA;;;BA)(A;{reach};FA;;;{me})"))
}

/// Creates a file that must not exist yet. Nobody else can open it until its access list is set.
pub fn create_private(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().write(true).create_new(true).access_mode(GENERIC_WRITE | READ_CONTROL | WRITE_DAC).share_mode(0).open(path)?;
    if let Err(e) = restrict(&file, false) {
        drop(file);
        // Only ever removes the empty file this call created.
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    Ok(file)
}

pub fn make_private(path: &Path) -> io::Result<()> {
    // The flag is what lets Windows open a folder.
    let file = OpenOptions::new().access_mode(READ_CONTROL | WRITE_DAC).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)?;
    restrict(&file, path.is_dir())
}

/// Whether other accounts are kept out.
pub fn is_private(path: &Path) -> io::Result<bool> {
    let file = OpenOptions::new().access_mode(READ_CONTROL).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)?;
    let me = Me::new()?;
    let (mut list, mut descriptor) = (null_mut::<ACL>(), null_mut());
    // SAFETY: `list` points into `descriptor`, which is kept until the end.
    unsafe {
        check(GetSecurityInfo(file.as_raw_handle(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), &mut list, null_mut(), &mut descriptor))?;
        let _free = Local(descriptor);
        keeps_others_out(list, &me)
    }
}

/// SAFETY: `list` must be null or a valid access list.
unsafe fn keeps_others_out(list: *const ACL, me: &Me) -> io::Result<bool> {
    if list.is_null() {
        // No list at all, as on a FAT disk, means everyone may do everything.
        return Ok(false);
    }
    // SAFETY: every entry is read through the header Windows returned, and its SID only for the
    // types that have one there.
    unsafe {
        for i in 0..u32::from((*list).AceCount) {
            let mut entry: *mut c_void = null_mut();
            if GetAce(list, i, &mut entry) == 0 {
                return Err(io::Error::last_os_error());
            }
            let head = &*entry.cast::<ACE_HEADER>();
            let allows = matches!(head.AceType, ACCESS_ALLOWED_ACE_TYPE | ACCESS_ALLOWED_CALLBACK_ACE_TYPE);
            if !allows || u32::from(head.AceFlags) & INHERIT_ONLY_ACE != 0 {
                continue;
            }
            let allowed = entry.cast::<ACCESS_ALLOWED_ACE>();
            let who: PSID = (&raw mut (*allowed).SidStart).cast();
            let ours = EqualSid(who, me.sid()) != 0
                || [WinLocalSystemSid, WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid].iter().any(|k| IsWellKnownSid(who, *k) != 0);
            if !ours && (*allowed).Mask & TELLING != 0 {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::GetSecurityDescriptorDacl;

    #[test]
    fn tells_who_is_let_in() {
        let me = Me::new().unwrap();
        let judge = |list: &str| {
            let d = descriptor(&format!("D:{}", list.replace("ME", &me.text().unwrap()))).unwrap();
            let (mut present, mut defaulted, mut acl) = (0, 0, null_mut());
            // SAFETY: `acl` points into `d`, which lives until the end.
            unsafe {
                assert_ne!(GetSecurityDescriptorDacl(d.0, &mut present, &mut acl, &mut defaulted), 0);
                keeps_others_out(acl, &me).unwrap()
            }
        };
        for private in ["(A;;FA;;;ME)", "(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;ME)", "(D;;FA;;;WD)(A;;FA;;;ME)", "(A;OICIIO;FA;;;WD)(A;;FA;;;ME)", "(A;;RC;;;WD)(A;;FR;;;ME)"] {
            assert!(judge(private), "{private}");
        }
        // Everyone, Users, Authenticated Users, and some other account.
        for open in ["(A;;FA;;;ME)(A;;FR;;;WD)", "(A;;FR;;;BU)", "(A;;FA;;;AU)", "(A;;WD;;;BU)", "(A;ID;FR;;;S-1-5-21-1-2-3-1234)"] {
            assert!(!judge(open), "{open}");
        }
        // SAFETY: null is allowed.
        assert!(!unsafe { keeps_others_out(null_mut(), &me) }.unwrap(), "no list means everyone");
    }

    #[test]
    fn private_files_keep_others_out() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("k");
        std::io::Write::write_all(&mut create_private(&p).unwrap(), b"x").unwrap();
        assert!(is_private(&p).unwrap());
        assert_eq!(std::fs::read(&p).unwrap(), b"x", "its owner can still read it");
        assert_eq!(create_private(&p).unwrap_err().kind(), io::ErrorKind::AlreadyExists);

        let f = OpenOptions::new().access_mode(READ_CONTROL | WRITE_DAC).open(&p).unwrap();
        set(&f, &format!("D:P(A;;FA;;;{})(A;;FR;;;WD)", Me::new().unwrap().text().unwrap())).unwrap();
        drop(f);
        assert!(!is_private(&p).unwrap(), "everyone can read it");
        make_private(&p).unwrap();
        assert!(is_private(&p).unwrap());
    }

    #[test]
    fn private_folders_pass_it_on() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("ssh");
        std::fs::create_dir(&dir).unwrap();
        make_private(&dir).unwrap();
        assert!(is_private(&dir).unwrap());
        std::fs::write(dir.join("new"), "x").unwrap();
        assert!(is_private(&dir.join("new")).unwrap());
    }
}
