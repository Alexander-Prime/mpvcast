use std::io::Write;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::time::Instant;

use crate::mpv::client::{MpvClient, MpvError};
use crate::mpv::ytdl;

const DEFAULT_MAX_HEIGHT: NonZeroU32 = NonZeroU32::new(1080).unwrap();

/// An mpv script that holds each load until mpvcast has said what to open.
const LOAD_HOOK: &str = include_str!("load_hook.lua");

#[derive(Debug, thiserror::Error)]
pub enum MpvProcessError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("timed out waiting for mpv socket at {0}")]
    SocketTimeout(PathBuf),

    #[error("mpv client error: {0}")]
    Mpv(#[from] MpvError),
}

/// Has the kernel send mpv SIGTERM when this process dies, even if it is
/// killed outright.
fn bind_lifetime_to_parent(command: &mut Command) {
    // PR_SET_PDEATHSIG is armed against the spawning thread rather than the
    // process. tokio's workers live as long as the runtime, so no thread that
    // could spawn mpv here dies before the process does.
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: the closure runs in the forked child before exec, so it may
    // only call async-signal-safe functions. prctl, getppid and _exit are.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // The parent can die between the fork and the call above, which
            // leaves the signal unarmed and mpv reparented to init.
            if libc::getppid() != parent {
                libc::_exit(1);
            }
            Ok(())
        });
    }
}

pub struct MpvProcess {
    child: Child,
    socket_path: PathBuf,
    load_hook_path: PathBuf,
    client: Arc<MpvClient>,
}

impl MpvProcess {
    pub async fn spawn() -> Result<Self, MpvProcessError> {
        let ytdl_format = format!("--ytdl-format={}", ytdl::format(DEFAULT_MAX_HEIGHT));
        Self::spawn_inner(&[
            "--idle=yes",
            "--force-window=immediate",
            "--fullscreen",
            &ytdl_format,
            "--auto-window-resize=no",
        ])
        .await
    }

    async fn spawn_inner(extra_args: &[&str]) -> Result<Self, MpvProcessError> {
        static SPAWNS: AtomicU32 = AtomicU32::new(0);
        let stem = format!(
            "/tmp/mpvcast-{}-{}",
            std::process::id(),
            SPAWNS.fetch_add(1, Ordering::Relaxed)
        );
        let socket_path = PathBuf::from(format!("{stem}.sock"));
        let _ = std::fs::remove_file(&socket_path);
        let load_hook_path = PathBuf::from(format!("{stem}.lua"));
        let _ = std::fs::remove_file(&load_hook_path);
        std::fs::File::create_new(&load_hook_path)?.write_all(LOAD_HOOK.as_bytes())?;

        let mut command = Command::new("mpv");
        command
            .arg(format!("--input-ipc-server={}", socket_path.display()))
            // mpvcast resolves links with yt-dlp itself, and the load hook
            // lets it tell mpv what to open for each one.
            .arg("--ytdl=no")
            .arg(format!("--script={}", load_hook_path.display()))
            // The status line repeats every frame, and mpvcast reads mpv's
            // state over the socket. Errors still reach stderr.
            .arg("--quiet")
            // mpv never picks a V4L2 request decoder on its own, so it has to
            // be named. Where there isn't one, mpv moves on to auto-safe.
            .arg("--hwdec=v4l2request,auto-safe")
            .args(extra_args)
            // Covers a tidy exit. A process killed outright runs no
            // destructors, which is what bind_lifetime_to_parent is for.
            .kill_on_drop(true);
        bind_lifetime_to_parent(&mut command);
        let child = command.spawn()?;

        let stream = Self::connect_with_retry(&socket_path, Duration::from_secs(5)).await?;
        let client = Arc::new(MpvClient::new(stream));
        client.observe_status_properties().await?;

        Ok(Self {
            child,
            socket_path,
            load_hook_path,
            client,
        })
    }

    pub fn client(&self) -> Arc<MpvClient> {
        Arc::clone(&self.client)
    }

    /// Resolves once mpv has exited, however it came to.
    pub async fn exited(&mut self) -> std::io::Result<ExitStatus> {
        self.child.wait().await
    }

    async fn connect_with_retry(
        path: &Path,
        timeout: Duration,
    ) -> Result<UnixStream, MpvProcessError> {
        let start = Instant::now();
        let mut last_err = None;
        while start.elapsed() < timeout {
            match UnixStream::connect(path).await {
                Ok(stream) => return Ok(stream),
                Err(e) => {
                    last_err = Some(e);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
        Err(last_err
            .map(MpvProcessError::Io)
            .unwrap_or_else(|| MpvProcessError::SocketTimeout(path.to_path_buf())))
    }
}

impl Drop for MpvProcess {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
        let _ = std::fs::remove_file(&self.load_hook_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mpv_available() -> bool {
        std::process::Command::new("mpv")
            .arg("--version")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    async fn spawn_headless_for_test() -> Result<MpvProcess, MpvProcessError> {
        MpvProcess::spawn_inner(&["--idle=yes", "--vo=null", "--ao=null"]).await
    }

    #[tokio::test]
    async fn connect_with_retry_times_out_when_socket_never_appears() {
        let path = std::env::temp_dir().join("mpvcast-test-nonexistent.sock");
        let _ = std::fs::remove_file(&path);
        let result = MpvProcess::connect_with_retry(&path, Duration::from_millis(200)).await;
        assert!(result.is_err(), "expected timeout, got {:?}", result);
    }

    #[tokio::test]
    async fn spawn_connects_and_serves_get_property() {
        if !mpv_available() {
            eprintln!("skipping: mpv not on PATH");
            return;
        }
        let mpv = spawn_headless_for_test().await.unwrap();
        let version = mpv.client().get_property("mpv-version").await.unwrap();
        assert!(
            version.is_string(),
            "expected string version, got {:?}",
            version
        );
    }

    #[tokio::test]
    async fn mpv_runs_without_its_status_line() {
        if !mpv_available() {
            eprintln!("skipping: mpv not on PATH");
            return;
        }
        let mpv = spawn_headless_for_test().await.unwrap();
        assert_eq!(
            mpv.client().get_property("quiet").await.unwrap(),
            serde_json::json!(true)
        );
    }

    #[tokio::test]
    async fn mpv_prefers_v4l2request_decoding() {
        if !mpv_available() {
            eprintln!("skipping: mpv not on PATH");
            return;
        }
        let mpv = spawn_headless_for_test().await.unwrap();
        assert_eq!(
            mpv.client().get_property("hwdec").await.unwrap(),
            serde_json::json!(["v4l2request", "auto-safe"])
        );
    }

    #[tokio::test]
    async fn each_load_waits_for_mpvcast_to_say_what_to_open() {
        if !mpv_available() {
            eprintln!("skipping: mpv not on PATH");
            return;
        }
        let mpv = spawn_headless_for_test().await.unwrap();
        let client = mpv.client();
        let mut messages = client.script_messages();
        let mut status = client.subscribe();
        assert_eq!(
            client.get_property("ytdl").await.unwrap(),
            serde_json::json!(false)
        );

        client
            .loadfile("https://example.invalid/video")
            .await
            .unwrap();
        let message = tokio::time::timeout(Duration::from_secs(5), messages.recv())
            .await
            .expect("the load was never announced")
            .unwrap();
        assert_eq!(message, ["mpvcast-load", "https://example.invalid/video"]);
        client
            .set_property("stream-open-filename", "av://lavfi:anullsrc")
            .await
            .unwrap();
        client
            .set_property("file-local-options/force-media-title", "Opened")
            .await
            .unwrap();
        client
            .script_message(&["mpvcast-continue-load"])
            .await
            .unwrap();

        tokio::time::timeout(
            Duration::from_secs(5),
            status.wait_for(|status| {
                status.restarts > 0 && status.media_title.as_deref() == Some("Opened")
            }),
        )
        .await
        .expect("mpv never played what it was told to open")
        .unwrap();
    }

    #[tokio::test]
    async fn exited_resolves_when_mpv_dies() {
        if !mpv_available() {
            eprintln!("skipping: mpv not on PATH");
            return;
        }
        let mut mpv = spawn_headless_for_test().await.unwrap();
        let pid = mpv.child.id().expect("mpv is running") as libc::pid_t;
        // SAFETY: kill only sends a signal to the mpv this test spawned.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);

        tokio::time::timeout(Duration::from_secs(1), mpv.exited())
            .await
            .expect("mpvcast never noticed mpv exit")
            .unwrap();
    }
}
