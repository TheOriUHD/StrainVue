//! Gmsh runs as a separate program. If StrainVue ends abruptly (force-quit, crash), a
//! running Gmsh must not live on: on Windows each run joins a job that the system kills
//! when StrainVue's process ends; elsewhere a small watcher stops it once StrainVue is gone.

use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Run `program` with `args` and collect its output, tied to this process's life.
pub fn run(program: &Path, args: &[&std::ffi::OsStr]) -> std::io::Result<Output> {
    #[cfg(windows)]
    {
        let child = Command::new(program).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        job::adopt(&child);
        child.wait_with_output()
    }
    #[cfg(unix)]
    {
        // sh runs the program in the background and polls: when this process is gone (its
        // pid no longer answers), it stops the program; otherwise it passes the exit status on.
        const WATCH: &str = r#""$@" &
c=$!
while kill -0 "$SV_PARENT" 2>/dev/null; do
  if ! kill -0 "$c" 2>/dev/null; then wait "$c"; exit $?; fi
  sleep 0.1
done
kill "$c" 2>/dev/null
exit 1"#;
        Command::new("/bin/sh")
            .arg("-c")
            .arg(WATCH)
            .arg("sh")
            .arg(program)
            .args(args)
            .env("SV_PARENT", std::process::id().to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
    }
    #[cfg(not(any(windows, unix)))]
    {
        Command::new(program).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).output()
    }
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    struct Job(HANDLE);
    // The handle is only used to add processes; Windows synchronises that.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    /// One job for StrainVue's helper programs. Its handle stays open for the life of
    /// this process; when the process ends the handle closes and Windows kills the job.
    fn job() -> Option<&'static Job> {
        static JOB: OnceLock<Option<Job>> = OnceLock::new();
        JOB.get_or_init(|| unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            (ok != 0).then_some(Job(h))
        })
        .as_ref()
    }

    pub fn adopt(child: &std::process::Child) {
        if let Some(j) = job() {
            unsafe {
                AssignProcessToJobObject(j.0, child.as_raw_handle() as HANDLE);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn output_and_exit_status_pass_through() {
        let out = run(Path::new("/bin/sh"), &["-c".as_ref(), "echo hi; exit 3".as_ref()]).unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");
        assert_eq!(out.status.code(), Some(3));
    }
}
