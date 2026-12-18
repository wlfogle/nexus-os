//! Bounded capture and lifetime ownership for local agent shell commands.
// SPDX-License-Identifier: AGPL-3.0-only
use std::{process::{Output, Stdio}, time::Duration};
use tokio::{io::AsyncReadExt, process::Command};

const OUTPUT_LIMIT: usize = 128 * 1024;

struct ProcessGroup(u32);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Ok(pid) = i32::try_from(self.0) {
            if pid > 1 {
                let _ = nix::sys::signal::killpg(
                    nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL
                );
            }
        }
    }
}

async fn drain(mut stream: impl tokio::io::AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut omitted = 0usize;
    loop {
        let n = stream.read(&mut buffer).await?;
        if n == 0 { break; }
        let retain = n.min(OUTPUT_LIMIT.saturating_sub(output.len()));
        output.extend_from_slice(&buffer[..retain]);
        omitted = omitted.saturating_add(n - retain);
    }
    if omitted > 0 {
        output.extend_from_slice(format!("\n[output truncated: {omitted} additional bytes]\n").as_bytes());
    }
    Ok(output)
}

pub async fn capture(mut command: Command, timeout: Duration) -> Result<Output, String> {
    command.env_remove("NEXUS_CLOUD_API_KEY");
    command.kill_on_drop(true).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let _group = ProcessGroup(child.id().ok_or("Command PID is unavailable")?);
    let stdout = child.stdout.take().ok_or("Command stdout is unavailable")?;
    let stderr = child.stderr.take().ok_or("Command stderr is unavailable")?;
    let result = tokio::time::timeout(timeout, async {
        let (status, stdout, stderr) = tokio::try_join!(child.wait(), drain(stdout), drain(stderr))?;
        Ok::<_, std::io::Error>(Output { status, stdout, stderr })
    }).await;
    match result {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(format!("Command timed out after {} seconds", timeout.as_secs())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn inference_credential_is_not_inherited_by_captured_commands() {
        let mut command = Command::new("sh");
        command.env("NEXUS_CLOUD_API_KEY", "fixture-only");
        command.args(["-c", "test -z \"${NEXUS_CLOUD_API_KEY+x}\""]);
        let output = capture(command, Duration::from_secs(2)).await.unwrap();
        assert!(output.status.success());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn captures_real_exit_status_and_both_output_streams() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf out; printf err >&2; exit 7"]);
        let output = capture(command, Duration::from_secs(2)).await.unwrap();
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, b"out");
        assert_eq!(output.stderr, b"err");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_does_not_wait_for_background_pipe_holders() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30 & wait"]);
        let result = capture(command, Duration::from_millis(100)).await;
        assert!(result.unwrap_err().contains("timed out"));
    }
}
