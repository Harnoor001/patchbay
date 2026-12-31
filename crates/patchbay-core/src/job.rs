//! A Windows job: a group of programs that ends together. Ending a program there leaves the ones
//! it started running, unless they are in a job with it.

use std::io::{Error, Result};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr::null;

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

/// Ends everything in it when dropped.
pub struct Job(#[allow(dead_code)] OwnedHandle);

impl Job {
    /// Puts a running program in a job of its own, along with all it starts from here on.
    pub fn around(process: RawHandle) -> Result<Self> {
        let check = |ok: i32| if ok == 0 { Err(Error::last_os_error()) } else { Ok(()) };
        // SAFETY: a new job, owned from here on, and a plain struct of the size that is passed.
        // The process handle belongs to the caller, who still has the program.
        unsafe {
            let job = CreateJobObjectW(null(), null());
            check(i32::from(!job.is_null()))?;
            let job = OwnedHandle::from_raw_handle(job);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            check(SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32))?;
            check(AssignProcessToJobObject(job.as_raw_handle(), process))?;
            Ok(Self(job))
        }
    }
}
