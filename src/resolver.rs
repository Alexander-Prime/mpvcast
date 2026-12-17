use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;

use serde::Deserialize;
use tokio::process::Command;
use tokio::sync::watch;

use crate::mpv::snapshot::StatusSnapshot;

/// What yt-dlp reports about a link.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Description {
    pub title: Option<String>,
}

/// The outcome of resolving a link with one format selector. A failure holds
/// yt-dlp's explanation.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolution {
    pub format: String,
    pub outcome: Result<Description, String>,
}

/// The latest resolution of each queued link, keyed by link.
pub type Resolutions = HashMap<String, Resolution>;

/// Resolves links by running yt-dlp, and publishes what it learns.
pub struct Resolver {
    program: PathBuf,
    arguments: Vec<OsString>,
    resolutions: watch::Sender<Resolutions>,
}

impl Resolver {
    /// A resolver that runs `command`, a program followed by any arguments
    /// to put before yt-dlp's own, as yt-dlp.
    ///
    /// Panics if `command` is empty.
    pub fn new<T: Into<OsString>>(command: impl IntoIterator<Item = T>) -> Self {
        let mut command = command.into_iter().map(Into::into);
        Self {
            program: command.next().expect("a command names its program").into(),
            arguments: command.collect(),
            resolutions: watch::Sender::new(Resolutions::new()),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<Resolutions> {
        self.resolutions.subscribe()
    }

    /// Publishes `resolution` as though yt-dlp had reported it for `link`.
    #[cfg(test)]
    pub fn record(&self, link: &str, resolution: Resolution) {
        self.resolutions.send_modify(|resolutions| {
            resolutions.insert(link.to_string(), resolution);
        });
    }

    /// Resolves each link in mpv's queue with mpv's current format selector,
    /// one at a time in queue order, and forgets links that leave the queue.
    /// A link is resolved again when the format selector changes. Returns
    /// once mpv's state is gone.
    pub async fn follow_queue(&self, mut status: watch::Receiver<StatusSnapshot>) {
        loop {
            let (links, format) = {
                let snapshot = status.borrow_and_update();
                let links: Vec<String> = snapshot.playlist.iter().map(|e| e.url.clone()).collect();
                (links, snapshot.ytdl_format.clone())
            };
            self.forget_all_but(&links);
            let unresolved = format.and_then(|format| {
                let link = links.into_iter().find(|link| self.needs(link, &format))?;
                Some((link, format))
            });
            match unresolved {
                // Checks the queue again before the next link, which may have
                // left it in the meantime.
                Some((link, format)) => self.resolve(link, format).await,
                None => {
                    if status.changed().await.is_err() {
                        return;
                    }
                }
            }
        }
    }

    fn forget_all_but(&self, links: &[String]) {
        self.resolutions.send_if_modified(|resolutions| {
            let before = resolutions.len();
            resolutions.retain(|link, _| links.contains(link));
            resolutions.len() != before
        });
    }

    fn needs(&self, link: &str, format: &str) -> bool {
        self.resolutions
            .borrow()
            .get(link)
            .is_none_or(|resolution| resolution.format != format)
    }

    async fn resolve(&self, link: String, format: String) {
        let outcome = self.describe(&link, &format).await;
        self.resolutions.send_modify(|resolutions| {
            resolutions.insert(link, Resolution { format, outcome });
        });
    }

    async fn describe(&self, link: &str, format: &str) -> Result<Description, String> {
        let output = Command::new(&self.program)
            .args(&self.arguments)
            .args([
                "--no-warnings",
                "-J",
                "--no-playlist",
                "--format",
                format,
                "--",
                link,
            ])
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|error| format!("couldn't run {}: {error}", self.program.display()))?;
        if !output.status.success() {
            let explanation = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(if explanation.is_empty() {
                format!("yt-dlp failed ({})", output.status)
            } else {
                explanation
            });
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("couldn't read yt-dlp's description: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mpv::snapshot::PlaylistEntry;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    /// A directory of its own for each test, removed when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static COUNT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "mpvcast-resolver-{}-{}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        /// The command for a stand-in for yt-dlp that runs `body` as a shell
        /// script and appends each command line it gets to `runs`, one per
        /// line.
        fn fake_yt_dlp(&self, body: &str) -> Vec<OsString> {
            let script = self.0.join("yt-dlp");
            let runs = self.runs_path();
            std::fs::write(
                &script,
                format!("echo \"$*\" >> '{}'\n{body}\n", runs.display()),
            )
            .unwrap();
            // Executing a file this process has just written can fail with
            // ETXTBSY while a concurrent test's fork still holds it open, so
            // the shell reads it instead.
            vec!["/bin/sh".into(), script.into()]
        }

        fn runs_path(&self) -> PathBuf {
            self.0.join("runs")
        }

        fn runs(&self) -> Vec<String> {
            std::fs::read_to_string(self.runs_path())
                .unwrap_or_default()
                .lines()
                .map(String::from)
                .collect()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Prints a description whose title is the link, the last argument.
    const TITLE_IS_LINK: &str = r#"for link; do :; done; printf '{"title": "%s"}' "$link""#;

    fn snapshot(links: &[&str], format: Option<&str>) -> StatusSnapshot {
        StatusSnapshot {
            playlist: links
                .iter()
                .map(|link| PlaylistEntry {
                    url: link.to_string(),
                    title: None,
                })
                .collect(),
            ytdl_format: format.map(String::from),
            ..StatusSnapshot::default()
        }
    }

    /// Starts a resolver following a queue that `mpv` controls.
    fn follow(
        command: Vec<OsString>,
        mpv: &watch::Sender<StatusSnapshot>,
    ) -> watch::Receiver<Resolutions> {
        let resolver = std::sync::Arc::new(Resolver::new(command));
        let resolutions = resolver.subscribe();
        let status = mpv.subscribe();
        tokio::spawn(async move { resolver.follow_queue(status).await });
        resolutions
    }

    async fn until(
        resolutions: &mut watch::Receiver<Resolutions>,
        condition: impl FnMut(&Resolutions) -> bool,
    ) -> Resolutions {
        tokio::time::timeout(Duration::from_secs(5), resolutions.wait_for(condition))
            .await
            .expect("timed out waiting for resolutions")
            .unwrap()
            .clone()
    }

    fn described(format: &str, title: &str) -> Resolution {
        Resolution {
            format: format.to_string(),
            outcome: Ok(Description {
                title: Some(title.to_string()),
            }),
        }
    }

    #[tokio::test]
    async fn each_queued_link_is_resolved_with_the_current_format() {
        let scratch = Scratch::new();
        let command = scratch.fake_yt_dlp(TITLE_IS_LINK);
        let mpv = watch::Sender::new(snapshot(&["https://a", "https://b"], Some("best")));
        let mut resolutions = follow(command, &mpv);

        let resolved = until(&mut resolutions, |r| r.len() == 2).await;

        assert_eq!(resolved["https://a"], described("best", "https://a"));
        assert_eq!(resolved["https://b"], described("best", "https://b"));
        assert_eq!(
            scratch.runs(),
            [
                "--no-warnings -J --no-playlist --format best -- https://a",
                "--no-warnings -J --no-playlist --format best -- https://b",
            ]
        );
    }

    #[tokio::test]
    async fn a_link_is_resolved_once_while_it_stays_queued() {
        let scratch = Scratch::new();
        let command = scratch.fake_yt_dlp(TITLE_IS_LINK);
        let mpv = watch::Sender::new(snapshot(&["https://a"], Some("best")));
        let mut resolutions = follow(command, &mpv);
        until(&mut resolutions, |r| r.len() == 1).await;

        mpv.send_modify(|snapshot| snapshot.time_pos = Some(1.0));
        mpv.send_modify(|snapshot| {
            snapshot.playlist.push(PlaylistEntry {
                url: "https://b".to_string(),
                title: None,
            })
        });
        until(&mut resolutions, |r| r.len() == 2).await;

        assert_eq!(scratch.runs().len(), 2);
    }

    #[tokio::test]
    async fn a_new_format_resolves_the_queue_again() {
        let scratch = Scratch::new();
        let command = scratch.fake_yt_dlp(TITLE_IS_LINK);
        let mpv = watch::Sender::new(snapshot(&["https://a"], Some("best")));
        let mut resolutions = follow(command, &mpv);
        until(&mut resolutions, |r| r.len() == 1).await;

        mpv.send_modify(|snapshot| snapshot.ytdl_format = Some("worst".to_string()));
        let resolved = until(&mut resolutions, |r| r["https://a"].format == "worst").await;

        assert_eq!(resolved["https://a"], described("worst", "https://a"));
    }

    #[tokio::test]
    async fn nothing_is_resolved_before_mpv_reports_its_format() {
        let scratch = Scratch::new();
        let command = scratch.fake_yt_dlp(TITLE_IS_LINK);
        let mpv = watch::Sender::new(snapshot(&["https://a"], None));
        let mut resolutions = follow(command, &mpv);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(scratch.runs().is_empty());

        mpv.send_modify(|snapshot| snapshot.ytdl_format = Some("best".to_string()));
        until(&mut resolutions, |r| r.len() == 1).await;
    }

    #[tokio::test]
    async fn a_link_that_leaves_the_queue_is_forgotten() {
        let scratch = Scratch::new();
        let command = scratch.fake_yt_dlp(TITLE_IS_LINK);
        let mpv = watch::Sender::new(snapshot(&["https://a", "https://b"], Some("best")));
        let mut resolutions = follow(command, &mpv);
        until(&mut resolutions, |r| r.len() == 2).await;

        mpv.send_modify(|snapshot| {
            snapshot.playlist.remove(0);
        });
        let resolved = until(&mut resolutions, |r| r.len() == 1).await;

        assert!(resolved.contains_key("https://b"));
    }

    #[tokio::test]
    async fn a_failure_holds_yt_dlps_explanation_and_is_not_retried() {
        let scratch = Scratch::new();
        let command =
            scratch.fake_yt_dlp("echo 'ERROR: [youtube] abc: Video unavailable' >&2; exit 1");
        let mpv = watch::Sender::new(snapshot(&["https://a"], Some("best")));
        let mut resolutions = follow(command, &mpv);

        let resolved = until(&mut resolutions, |r| r.len() == 1).await;
        mpv.send_modify(|snapshot| snapshot.time_pos = Some(1.0));
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert_eq!(
            resolved["https://a"].outcome,
            Err("ERROR: [youtube] abc: Video unavailable".to_string())
        );
        assert_eq!(scratch.runs().len(), 1);
    }

    #[tokio::test]
    async fn a_yt_dlp_that_cannot_run_is_a_failure() {
        let scratch = Scratch::new();
        let mpv = watch::Sender::new(snapshot(&["https://a"], Some("best")));
        let mut resolutions = follow(vec![scratch.0.join("missing").into()], &mpv);

        let resolved = until(&mut resolutions, |r| r.len() == 1).await;

        assert!(resolved["https://a"].outcome.is_err());
    }
}
