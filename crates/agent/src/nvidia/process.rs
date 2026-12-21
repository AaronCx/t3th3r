use super::{MAX_REPLY, decode, receive};
use std::ffi::c_void;
use std::io::{self, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, ExitCode, Stdio};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use t3th3r_collect_windows::nvidia::{collect_in_worker, worker_command};
use t3th3r_proto::nvidia::{Readings, Reason, report};
use t3th3r_proto::v1::unix_ms;

const BUDGET: Duration = Duration::from_secs(5);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const EXTENDED_LIMITS: i32 = 9;
const ONE_PROCESS: u32 = 0x0008;
const KILL_ON_CLOSE: u32 = 0x2000;

type Handle = *mut c_void;

// JOBOBJECT_EXTENDED_LIMIT_INFORMATION on x64. Only the process limit and
// flags are used. Field offsets and size are checked against the Windows SDK.
#[repr(C)]
#[derive(Default)]
struct Limits {
    times: [i64; 2],
    flags: u32,
    working_set: [usize; 2],
    active: u32,
    affinity: usize,
    priority: u32,
    scheduling: u32,
    io_counters: [u64; 6],
    memory: [usize; 4],
}

const _: () = {
    assert!(size_of::<Limits>() == 144);
    assert!(std::mem::offset_of!(Limits, flags) == 16);
    assert!(std::mem::offset_of!(Limits, active) == 40);
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(security: Handle, name: *const u16) -> Handle;
    fn SetInformationJobObject(job: Handle, class: i32, data: *const Limits, size: u32) -> i32;
    fn QueryInformationJobObject(
        job: Handle,
        class: i32,
        data: *mut Limits,
        size: u32,
        returned: *mut u32,
    ) -> i32;
    fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
    fn GetFileType(file: Handle) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
}

// This unnamed kernel object exists only while the parent holds its handle.
// On parent exit or cancellation Windows also terminates a stuck worker.
struct Lifetime(Handle);

impl Drop for Lifetime {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

impl Lifetime {
    fn new() -> Result<Self, Reason> {
        let job = unsafe { CreateJobObjectW(null_mut(), null()) };
        if job.is_null() {
            return Err(Reason::WorkerError);
        }
        let lifetime = Self(job);
        let limits = Limits {
            flags: ONE_PROCESS | KILL_ON_CLOSE,
            active: 1,
            ..Limits::default()
        };
        if unsafe {
            SetInformationJobObject(job, EXTENDED_LIMITS, &limits, size_of::<Limits>() as u32)
        } == 0
        {
            return Err(Reason::WorkerError);
        }
        Ok(lifetime)
    }

    fn attach(&self, child: &Child) -> Result<(), Reason> {
        if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) } == 0 {
            return Err(Reason::WorkerError);
        }
        Ok(())
    }
}

fn ready() -> bool {
    let started = Instant::now();
    let stdin = io::stdin();
    if unsafe {
        GetFileType(stdin.as_raw_handle()) != 3 || GetFileType(io::stdout().as_raw_handle()) != 3
    } {
        return false;
    }
    // The parent sends this byte and closes the pipe only after assignment.
    if !matches!(receive(stdin, 1, started, BUDGET), Ok(bytes) if bytes == b"N") {
        return false;
    }
    let mut limits = Limits::default();
    let mut returned = 0;
    let size = size_of::<Limits>() as u32;
    let ok = unsafe {
        QueryInformationJobObject(
            null_mut(),
            EXTENDED_LIMITS,
            &mut limits,
            size,
            &mut returned,
        )
    };
    ok != 0
        && returned == size
        && limits.active == 1
        && limits.flags & (ONE_PROCESS | KILL_ON_CLOSE) == ONE_PROCESS | KILL_ON_CLOSE
        && started.elapsed() < BUDGET
}

pub(crate) fn worker() -> ExitCode {
    if !ready() {
        return ExitCode::FAILURE;
    }
    let readings = collect_in_worker();
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &readings).is_ok() && out.flush().is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn exchange(mut command: Command, started: Instant, budget: Duration) -> Result<Vec<u8>, Reason> {
    let lifetime = Lifetime::new()?;
    let mut child = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Reason::WorkerError)?;
    let result = (|| {
        lifetime.attach(&child)?;
        if started.elapsed() >= budget {
            return Err(Reason::Timeout);
        }
        child
            .stdin
            .take()
            .ok_or(Reason::WorkerError)?
            .write_all(b"N")
            .map_err(|_| Reason::WorkerError)?;
        let pipe = child.stdout.take().ok_or(Reason::WorkerError)?;
        let bytes = receive(pipe, MAX_REPLY, started, budget)?;
        // EOF alone is insufficient. Require a clean exit within the same
        // budget, even if output was written just before a shutdown failure.
        loop {
            if started.elapsed() >= budget {
                return Err(Reason::Timeout);
            }
            if let Some(status) = child.try_wait().map_err(|_| Reason::WorkerError)? {
                return if status.success() {
                    Ok(bytes)
                } else {
                    Err(Reason::WorkerError)
                };
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    })();
    if result.is_err() {
        // Also cover failure to assign the waiting child. No unbounded wait
        // in the parent if a driver call is stuck in the kernel.
        let _ = child.kill();
    }
    result
}

pub(crate) fn once() -> Option<serde_json::Value> {
    let started = Instant::now();
    let start = unix_ms();
    if !(1..=9_007_199_254_740_991).contains(&start) {
        return None;
    }
    let readings = (|| {
        let mut command = worker_command()?;
        command.arg("--nvidia-worker");
        let reply = exchange(command, started, BUDGET)?;
        decode(&reply, start, unix_ms(), started.elapsed())
    })()
    .unwrap_or_else(Readings::failed);
    Some(report(start, readings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_worker_and_timeout_without_driver_access() {
        // Run just this test again in the same harness. Exercise assignment,
        // trigger, pipe closure and cancellation without opening NVML.
        const ROLE: &str = "T3TH3R_TEST_WORKER";
        if let Some(role) = std::env::var_os(ROLE) {
            assert!(ready());
            if role == "stall" {
                std::thread::sleep(Duration::from_secs(20));
            }
            print!("guard confirmed");
            return;
        }
        let run = |role, budget| {
            let mut cmd = worker_command().unwrap();
            cmd.args([
                "--exact",
                "nvidia::process::tests::guarded_worker_and_timeout_without_driver_access",
                "--nocapture",
            ])
            .env(ROLE, role);
            exchange(cmd, Instant::now(), budget)
        };
        let bytes = run("finish", BUDGET).unwrap();
        assert!(bytes.windows(15).any(|b| b == b"guard confirmed"));
        let started = Instant::now();
        assert_eq!(
            run("stall", Duration::from_secs(1)).err(),
            Some(Reason::Timeout)
        );
        assert!(started.elapsed() < BUDGET);
    }
}
