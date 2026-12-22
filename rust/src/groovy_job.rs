//! The Windows java.exe on PATH may be a launcher. A private, unnamed job
//! keeps the launcher and its JVM together even on early cancellation.
use anyhow::{Result, ensure};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::Child,
    ptr::null,
};
use windows_sys::Win32::System::{
    JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    },
    Threading::{OpenProcess, PROCESS_QUERY_INFORMATION},
};

#[derive(Debug)]
pub(super) struct Job(OwnedHandle);

impl Job {
    pub(super) fn new() -> Result<Self> {
        // SAFETY: no inherited handles or name, and only a successful call
        // transfers ownership of a new handle to OwnedHandle.
        let raw = unsafe { CreateJobObjectW(null(), null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: raw is the unique handle just returned by CreateJobObjectW.
        let job = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the class, structure and byte count agree. The API copies
        // the limits before returning and the job is owned by this function.
        let ok = unsafe {
            SetInformationJobObject(
                job.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(job)
    }

    pub(super) fn assign(&self, child: &Child) -> Result<()> {
        // SAFETY: both handles remain open and belong to this operation.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    /// Reject a launcher which started its JVM before assignment. The
    /// reported PID is used only for a read-only membership check. Never
    /// add, terminate or otherwise modify a process by a supplied PID.
    pub(super) fn verify(&self, pid: u32) -> Result<()> {
        // SAFETY: this call requests query rights only and has no pointer inputs.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid) };
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: the newly opened process handle is owned by this scope.
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut member = 0;
        // SAFETY: both handles and the output BOOL live through the call.
        if unsafe { IsProcessInJob(process.as_raw_handle(), self.0.as_raw_handle(), &mut member) }
            == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(
            member != 0,
            "Java runtime outside the script job. Set JAVA_HOME to a JDK."
        );
        Ok(())
    }

    pub(super) fn stop(&self) {
        // SAFETY: this handle is private to the current operation.
        unsafe {
            TerminateJobObject(self.0.as_raw_handle(), 1);
        }
    }
}
