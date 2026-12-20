use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use tokio::process::Command;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::mpv::snapshot::StatusSnapshot;

/// How long a new description's stream URLs take to start working. YouTube
/// answers them with 403 for about a second after resolving.
const STREAM_URL_WARMUP: Duration = Duration::from_secs(2);

/// What yt-dlp reports about a link.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(from = "Report")]
pub struct Description {
    pub title: Option<String>,
    /// The stream URLs to play together. Empty when yt-dlp gave a stream
    /// without a URL.
    pub streams: Vec<String>,
    /// The HTTP headers yt-dlp asks the streams to be fetched with.
    pub http_headers: BTreeMap<String, String>,
    /// When the site starts serving the streams, for sites that say.
    pub available_at: Option<SystemTime>,
    /// The most bytes to ask for in each HTTP request for a stream, for sites
    /// that say.
    pub request_size: Option<u64>,
}

impl Description {
    /// When the first of the stream URLs stops working, for URLs that say.
    pub fn expiry(&self) -> Option<SystemTime> {
        self.streams
            .iter()
            .filter_map(|url| expire_parameter(url))
            .min()
    }

    fn is_usable(&self) -> bool {
        self.expiry()
            .is_none_or(|expiry| expiry > SystemTime::now())
    }

    /// When the site starts serving the streams, on tokio's clock.
    fn available_instant(&self) -> Option<Instant> {
        let wait = self.available_at?.duration_since(SystemTime::now());
        Some(Instant::now() + wait.unwrap_or_default())
    }
}

/// The time in a URL's `expire` query parameter, which counts seconds since
/// the Unix epoch.
fn expire_parameter(url: &str) -> Option<SystemTime> {
    let (_, query) = url.split_once('?')?;
    let seconds = query
        .split('&')
        .find_map(|parameter| parameter.strip_prefix("expire="))?
        .parse()
        .ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(seconds))
}

/// The parts of yt-dlp's JSON output that make up a description.
#[derive(Deserialize)]
struct Report {
    title: Option<String>,
    // Present when the video and audio come as separate streams.
    requested_formats: Option<Vec<Format>>,
    #[serde(flatten)]
    format: Format,
}

#[derive(Deserialize)]
struct Format {
    url: Option<String>,
    http_headers: Option<BTreeMap<String, String>>,
    // Seconds since the Unix epoch. YouTube sets it after the ad a viewer
    // would sit through first.
    available_at: Option<u64>,
    downloader_options: Option<DownloaderOptions>,
}

#[derive(Deserialize)]
struct DownloaderOptions {
    // YouTube slows a request that runs to the end of a stream to about the
    // video's bitrate, and serves a request for a set size at full speed.
    http_chunk_size: Option<u64>,
}

impl From<Report> for Description {
    fn from(report: Report) -> Self {
        let formats = report
            .requested_formats
            .unwrap_or_else(|| vec![report.format]);
        let streams = formats
            .iter()
            .map(|format| format.url.clone())
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default();
        let available_at = formats
            .iter()
            .filter_map(|format| format.available_at)
            .max()
            .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds));
        // mpv fetches every stream with the same request size.
        let request_size = formats
            .iter()
            .filter_map(|format| format.downloader_options.as_ref()?.http_chunk_size)
            .min();
        // mpv fetches every stream with the same headers.
        let http_headers = formats
            .into_iter()
            .next()
            .and_then(|format| format.http_headers)
            .unwrap_or_default();
        Self {
            title: report.title,
            streams,
            http_headers,
            available_at,
            request_size,
        }
    }
}

/// The outcome of resolving a link with one format selector. A failure holds
/// yt-dlp's explanation.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolution {
    pub format: String,
    pub outcome: Result<Description, String>,
    /// When yt-dlp reported the outcome.
    pub resolved_at: Instant,
}

impl Resolution {
    /// A resolution that yt-dlp reported just now.
    pub fn new(format: impl Into<String>, outcome: Result<Description, String>) -> Self {
        Self {
            format: format.into(),
            outcome,
            resolved_at: Instant::now(),
        }
    }
}

/// The latest resolution of each queued link, keyed by link.
pub type Resolutions = HashMap<String, Resolution>;

/// Resolves links by running yt-dlp, and publishes what it learns.
pub struct Resolver {
    program: PathBuf,
    arguments: Vec<OsString>,
    resolutions: watch::Sender<Resolutions>,
    /// The links being resolved, each with its format selector.
    under_way: Mutex<HashSet<(String, String)>>,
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
            under_way: Mutex::default(),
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
                let held = self.resolutions.borrow();
                let link = links.into_iter().find(|link| {
                    let resolved = held.get(link).is_some_and(|r| r.format == format);
                    !resolved && self.claim(link, &format)
                })?;
                Some((link, format))
            });
            match unresolved {
                // Checks the queue again before the next link, which may have
                // left it in the meantime.
                Some((link, format)) => {
                    let _ = self.resolve_claimed(link, format).await;
                }
                None => {
                    if status.changed().await.is_err() {
                        return;
                    }
                }
            }
        }
    }

    /// The description of `link` under `format`: the one held while its
    /// stream URLs still work, or else a new one from yt-dlp, recorded like
    /// any other resolution. A resolution of the link already under way is
    /// awaited rather than repeated. A description is returned once its
    /// streams are available, and no sooner than [`STREAM_URL_WARMUP`] after
    /// yt-dlp reported it.
    pub async fn description(&self, link: &str, format: &str) -> Result<Description, String> {
        let mut resolutions = self.resolutions.subscribe();
        let resolution = loop {
            let claimed = {
                // Held while claiming, so an outcome can't be published
                // between reading the resolutions and claiming the link.
                let held = resolutions.borrow_and_update();
                let usable = held.get(link).filter(|resolution| {
                    resolution.format == format
                        && resolution
                            .outcome
                            .as_ref()
                            .is_ok_and(Description::is_usable)
                });
                if let Some(resolution) = usable {
                    break resolution.clone();
                }
                self.claim(link, format)
            };
            if claimed {
                break self
                    .resolve_claimed(link.to_string(), format.to_string())
                    .await;
            }
            // The resolution under way wakes this when it publishes.
            let _ = resolutions.changed().await;
        };
        if let Ok(description) = &resolution.outcome {
            let warmed_up = resolution.resolved_at + STREAM_URL_WARMUP;
            let available = description.available_instant().unwrap_or(warmed_up);
            tokio::time::sleep_until(warmed_up.max(available)).await;
        }
        resolution.outcome
    }

    fn forget_all_but(&self, links: &[String]) {
        self.resolutions.send_if_modified(|resolutions| {
            let before = resolutions.len();
            resolutions.retain(|link, _| links.contains(link));
            resolutions.len() != before
        });
    }

    /// Marks `link` as being resolved under `format`, reporting whether it
    /// wasn't already.
    fn claim(&self, link: &str, format: &str) -> bool {
        let mut under_way = self.under_way.lock().unwrap();
        under_way.insert((link.to_string(), format.to_string()))
    }

    async fn resolve_claimed(&self, link: String, format: String) -> Resolution {
        let outcome = self.describe(&link, &format).await;
        let resolution = Resolution::new(format, outcome);
        self.resolutions.send_modify(|resolutions| {
            // Released along with publishing, so a waiter that finds the
            // claim still held is sure to see the outcome arrive.
            let claim = (link.clone(), resolution.format.clone());
            self.under_way.lock().unwrap().remove(&claim);
            resolutions.insert(link, resolution.clone());
        });
        resolution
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
        Resolution::new(
            format,
            Ok(Description {
                title: Some(title.to_string()),
                ..Description::default()
            }),
        )
    }

    /// The format of `resolution` and the title it found.
    fn summary(resolution: &Resolution) -> (&str, Option<&str>) {
        let title = resolution
            .outcome
            .as_ref()
            .ok()
            .and_then(|d| d.title.as_deref());
        (&resolution.format, title)
    }

    /// A resolution of `description` that yt-dlp reported `age` ago.
    fn aged(description: Description, age: Duration) -> Resolution {
        Resolution {
            resolved_at: Instant::now() - age,
            ..Resolution::new("best", Ok(description))
        }
    }

    fn streaming(url: &str) -> Description {
        Description {
            streams: vec![url.to_string()],
            ..Description::default()
        }
    }

    fn report(json: serde_json::Value) -> Description {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn separate_video_and_audio_are_both_streams_with_the_first_ones_headers() {
        let description = report(serde_json::json!({
            "title": "Video",
            "requested_formats": [
                {"url": "https://video", "http_headers": {"User-Agent": "Agent"}},
                {"url": "https://audio", "http_headers": {"User-Agent": "Other"}},
            ],
        }));
        assert_eq!(
            description,
            Description {
                title: Some("Video".to_string()),
                streams: vec!["https://video".to_string(), "https://audio".to_string()],
                http_headers: BTreeMap::from([("User-Agent".to_string(), "Agent".to_string())]),
                ..Description::default()
            }
        );
    }

    #[test]
    fn a_single_format_is_one_stream() {
        let description = report(serde_json::json!({
            "title": "Video",
            "url": "https://media",
            "http_headers": {"Referer": "https://page"},
        }));
        assert_eq!(description.streams, ["https://media"]);
        assert_eq!(
            description.http_headers,
            BTreeMap::from([("Referer".to_string(), "https://page".to_string())])
        );
    }

    #[test]
    fn a_format_without_a_url_leaves_no_streams() {
        let description = report(serde_json::json!({
            "title": "Video",
            "requested_formats": [{"url": "https://video"}, {"fragments": []}],
        }));
        assert_eq!(description.title.as_deref(), Some("Video"));
        assert!(description.streams.is_empty());
    }

    #[test]
    fn the_streams_are_available_once_the_last_of_them_is() {
        let separate = report(serde_json::json!({
            "requested_formats": [
                {"url": "https://video", "available_at": 2000},
                {"url": "https://audio", "available_at": 1000},
            ],
        }));
        assert_eq!(
            separate.available_at,
            Some(UNIX_EPOCH + Duration::from_secs(2000))
        );
        let unannounced = report(serde_json::json!({"url": "https://media"}));
        assert_eq!(unannounced.available_at, None);
    }

    #[test]
    fn the_streams_are_requested_in_the_smallest_chunk_size_asked_for() {
        let separate = report(serde_json::json!({
            "requested_formats": [
                {"url": "https://video", "downloader_options": {"http_chunk_size": 2000}},
                {"url": "https://audio", "downloader_options": {"http_chunk_size": 1000}},
            ],
        }));
        assert_eq!(separate.request_size, Some(1000));
        let unasked = report(serde_json::json!({"url": "https://media"}));
        assert_eq!(unasked.request_size, None);
    }

    #[test]
    fn the_first_expiring_stream_sets_the_expiry() {
        let description = Description {
            streams: vec![
                "https://video?id=1&expire=2000&sig=x".to_string(),
                "https://audio?expire=1000".to_string(),
            ],
            ..Description::default()
        };
        assert_eq!(
            description.expiry(),
            Some(UNIX_EPOCH + Duration::from_secs(1000))
        );
        assert_eq!(streaming("https://media").expiry(), None);
    }

    /// Prints a description with the link as its title and `$STREAM` as its
    /// one stream.
    const STREAM_TITLED_BY_LINK: &str =
        r#"for link; do :; done; printf '{"title": "%s", "url": "%s"}' "$link" "$STREAM""#;

    #[tokio::test]
    async fn a_held_description_is_used_without_running_yt_dlp() {
        let scratch = Scratch::new();
        let resolver = Resolver::new(scratch.fake_yt_dlp(TITLE_IS_LINK));
        let held = streaming("https://media");
        resolver.record("https://a", aged(held.clone(), Duration::from_secs(60)));

        assert_eq!(resolver.description("https://a", "best").await, Ok(held));
        assert!(scratch.runs().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_description_is_held_back_until_its_stream_urls_work() {
        let resolver = Resolver::new(["false"]);
        resolver.record(
            "https://a",
            aged(streaming("https://media"), Duration::from_millis(500)),
        );
        let start = Instant::now();

        let description = resolver.description("https://a", "best").await;

        assert_eq!(description, Ok(streaming("https://media")));
        assert_eq!(start.elapsed(), Duration::from_millis(1500));
    }

    #[tokio::test(start_paused = true)]
    async fn a_description_old_enough_is_used_at_once() {
        let resolver = Resolver::new(["false"]);
        resolver.record(
            "https://a",
            aged(streaming("https://media"), Duration::from_secs(2)),
        );
        let start = Instant::now();

        let description = resolver.description("https://a", "best").await;

        assert_eq!(description, Ok(streaming("https://media")));
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_description_is_held_back_until_its_streams_are_available() {
        let resolver = Resolver::new(["false"]);
        let unavailable = Description {
            available_at: Some(SystemTime::now() + Duration::from_secs(10)),
            ..streaming("https://media")
        };
        resolver.record(
            "https://a",
            aged(unavailable.clone(), Duration::from_secs(60)),
        );
        let start = Instant::now();

        let description = resolver.description("https://a", "best").await;

        assert_eq!(description, Ok(unavailable));
        assert!(
            (Duration::from_secs(9)..=Duration::from_secs(10)).contains(&start.elapsed()),
            "held back for {:?}",
            start.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_link_without_a_usable_description_is_resolved_and_recorded() {
        let held = [
            None,
            Some(described("worst", "https://a")),
            Some(Resolution::new(
                "best",
                Err("Video unavailable".to_string()),
            )),
            Some(Resolution::new(
                "best",
                Ok(streaming("https://media?expire=1")),
            )),
        ];
        for held in held {
            let scratch = Scratch::new();
            let resolver = Resolver::new(
                ["env".into(), "STREAM=https://fresh".into()]
                    .into_iter()
                    .chain(scratch.fake_yt_dlp(STREAM_TITLED_BY_LINK)),
            );
            if let Some(held) = held.clone() {
                resolver.record("https://a", held);
            }

            let description = resolver.description("https://a", "best").await;

            let fresh = Description {
                title: Some("https://a".to_string()),
                streams: vec!["https://fresh".to_string()],
                ..Description::default()
            };
            assert_eq!(description, Ok(fresh.clone()), "holding {held:?}");
            assert_eq!(scratch.runs().len(), 1, "holding {held:?}");
            let recorded = resolver.subscribe().borrow()["https://a"].clone();
            assert_eq!(recorded.format, "best");
            assert_eq!(recorded.outcome, Ok(fresh));
        }
    }

    #[tokio::test]
    async fn a_resolution_under_way_is_awaited() {
        let scratch = Scratch::new();
        let command = scratch.fake_yt_dlp(&format!("sleep 0.5; {TITLE_IS_LINK}"));
        let resolver = std::sync::Arc::new(Resolver::new(command));
        let mpv = watch::Sender::new(snapshot(&["https://a"], Some("best")));
        tokio::spawn({
            let resolver = std::sync::Arc::clone(&resolver);
            let status = mpv.subscribe();
            async move { resolver.follow_queue(status).await }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while scratch.runs().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("yt-dlp never ran");

        let description = resolver.description("https://a", "best").await;

        assert_eq!(description, described("best", "https://a").outcome);
        assert_eq!(scratch.runs().len(), 1);
    }

    #[tokio::test]
    async fn each_queued_link_is_resolved_with_the_current_format() {
        let scratch = Scratch::new();
        let command = scratch.fake_yt_dlp(TITLE_IS_LINK);
        let mpv = watch::Sender::new(snapshot(&["https://a", "https://b"], Some("best")));
        let mut resolutions = follow(command, &mpv);

        let resolved = until(&mut resolutions, |r| r.len() == 2).await;

        assert_eq!(summary(&resolved["https://a"]), ("best", Some("https://a")));
        assert_eq!(summary(&resolved["https://b"]), ("best", Some("https://b")));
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

        assert_eq!(
            summary(&resolved["https://a"]),
            ("worst", Some("https://a"))
        );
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
