use std::ffi::c_void;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;

#[cfg(windows)]
#[repr(C)]
#[allow(non_snake_case)]
struct ProcessMemoryCountersEx {
    cb: u32,
    PageFaultCount: u32,
    PeakWorkingSetSize: usize,
    WorkingSetSize: usize,
    QuotaPeakPagedPoolUsage: usize,
    QuotaPagedPoolUsage: usize,
    QuotaPeakNonPagedPoolUsage: usize,
    QuotaNonPagedPoolUsage: usize,
    PagefileUsage: usize,
    PeakPagefileUsage: usize,
    PrivateUsage: usize,
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32GetProcessMemoryInfo(
        process: *mut c_void,
        ppsmem_counters: *mut ProcessMemoryCountersEx,
        cb: u32,
    ) -> i32;
}

#[derive(Debug, Clone)]
pub struct ProcRun {
    pub exit_code: i32,
    pub wall_ms: f64,
    pub peak_working_set_bytes: u64,
    pub peak_pagefile_bytes: u64,
    pub stdout: String,
    pub stderr: String,
}

pub fn run_measured(exe: &Path, args: &[String], cwd: Option<&Path>) -> Result<ProcRun, String> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }

    let start = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", exe.display()))?;

    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();

    let out_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut p) = out_pipe {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut p) = err_pipe {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });

    let status = child
        .wait()
        .map_err(|e| format!("failed waiting on {}: {e}", exe.display()))?;
    let wall_ms = start.elapsed().as_secs_f64() * 1000.0;

    let (peak_working_set_bytes, peak_pagefile_bytes) = query_peak_memory(&child);

    drop(child);

    let stdout = String::from_utf8_lossy(&out_thread.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_thread.join().unwrap_or_default()).into_owned();
    let exit_code = status.code().unwrap_or(-1);

    Ok(ProcRun {
        exit_code,
        wall_ms,
        peak_working_set_bytes,
        peak_pagefile_bytes,
        stdout,
        stderr,
    })
}

#[cfg(windows)]
fn query_peak_memory(child: &std::process::Child) -> (u64, u64) {
    let handle = child.as_raw_handle();
    let mut counters = ProcessMemoryCountersEx {
        cb: std::mem::size_of::<ProcessMemoryCountersEx>() as u32,
        PageFaultCount: 0,
        PeakWorkingSetSize: 0,
        WorkingSetSize: 0,
        QuotaPeakPagedPoolUsage: 0,
        QuotaPagedPoolUsage: 0,
        QuotaPeakNonPagedPoolUsage: 0,
        QuotaNonPagedPoolUsage: 0,
        PagefileUsage: 0,
        PeakPagefileUsage: 0,
        PrivateUsage: 0,
    };
    let ok = unsafe { K32GetProcessMemoryInfo(handle, &mut counters, counters.cb) };
    if ok != 0 {
        (
            counters.PeakWorkingSetSize as u64,
            counters.PeakPagefileUsage as u64,
        )
    } else {
        (0, 0)
    }
}

#[cfg(not(windows))]
fn query_peak_memory(_child: &std::process::Child) -> (u64, u64) {
    (0, 0)
}
