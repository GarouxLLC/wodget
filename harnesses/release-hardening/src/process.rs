//! Bounded subprocesses. Timeout/error cleanup retires the verifier/solver tree.
use std::{
    fs,
    path::Path,
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn run(
    command: &mut Command,
    out: &Path,
    name: &str,
    timeout: Duration,
) -> Result<ExitStatus, Box<dyn std::error::Error>> {
    command
        .stdout(Stdio::from(fs::File::create(
            out.join(format!("{name}.stdout")),
        )?))
        .stderr(Stdio::from(fs::File::create(
            out.join(format!("{name}.stderr")),
        )?));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(100)),
            result => {
                #[cfg(windows)]
                let cleanup = Command::new("taskkill")
                    .args(["/PID", &child.id().to_string(), "/T", "/F"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                #[cfg(unix)]
                let cleanup = Command::new("kill")
                    .args(["-KILL", "--", &format!("-{}", child.id())])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                let _ = child.kill();
                let _ = child.wait();
                if !cleanup.is_ok_and(|status| status.success()) {
                    return Err(
                        format!("{name}: process-tree cleanup failed; no gate success").into(),
                    );
                }
                return Err(
                    format!("{name}: timeout or subprocess polling failure: {result:?}").into(),
                );
            }
        }
    }
}
