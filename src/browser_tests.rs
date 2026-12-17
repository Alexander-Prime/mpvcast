//! Drives the client page in headless Firefox against a fake mpv.

use std::num::NonZeroU32;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use fantoccini::actions::{InputSource, MOUSE_BUTTON_LEFT, MouseActions, PointerAction};
use fantoccini::{Client, ClientBuilder, Locator, elements::Element, key::Key};
use hyper_util::client::legacy::connect::HttpConnector;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Semaphore, SemaphorePermit, mpsc};

use crate::mpv::client::MpvClient;
use crate::mpv::ytdl;

const PATIENCE: Duration = Duration::from_secs(5);
const BROWSER_START_LIMIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(50);

/// Stands in for mpv: sends whatever events a test asks for, and answers
/// every command with success while recording it.
struct FakeMpv {
    outgoing: mpsc::UnboundedSender<Value>,
    commands: mpsc::UnboundedReceiver<Value>,
}

impl FakeMpv {
    fn start() -> (Arc<MpvClient>, Self) {
        Self::start_answering_after(Duration::ZERO)
    }

    /// A fake mpv that takes `delay` to answer each command.
    fn start_answering_after(delay: Duration) -> (Arc<MpvClient>, Self) {
        let (client_socket, mpv_socket) = tokio::io::duplex(64 * 1024);
        let (read_half, mut write_half) = tokio::io::split(mpv_socket);
        let (outgoing, mut to_send) = mpsc::unbounded_channel::<Value>();
        let (seen, commands) = mpsc::unbounded_channel();

        tokio::spawn(async move {
            while let Some(message) = to_send.recv().await {
                let line = format!("{message}\n");
                if write_half.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });

        let replies = outgoing.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let request: Value = serde_json::from_str(&line).unwrap();
                let _ = seen.send(request["command"].clone());
                tokio::time::sleep(delay).await;
                let reply = json!({"error": "success", "request_id": request["request_id"]});
                let _ = replies.send(reply);
            }
        });

        let client = Arc::new(MpvClient::new(client_socket));
        (client, Self { outgoing, commands })
    }

    fn report(&self, property: &str, data: Value) {
        self.send(json!({"event": "property-change", "id": 0, "name": property, "data": data}));
    }

    fn send(&self, event: Value) {
        self.outgoing.send(event).unwrap();
    }

    /// Two items queued, the first playing from ten seconds in.
    fn report_playing(&self) {
        self.report(
            "playlist",
            json!([
                {"filename": "https://example.com/a", "title": "First"},
                {"filename": "https://example.com/b"},
            ]),
        );
        self.report("playlist-pos", json!(0));
        self.report("media-title", json!("First"));
        self.report("pause", json!(false));
        self.report("duration", json!(100.0));
        self.report("time-pos", json!(10.0));
        self.report("volume", json!(50.0));
        self.report("mute", json!(false));
    }

    async fn next_command(&mut self) -> Value {
        tokio::time::timeout(PATIENCE, self.commands.recv())
            .await
            .expect("mpv received no command")
            .expect("the fake mpv stopped")
    }

    /// Skips commands until `expected` arrives, returning how many arrived in all.
    async fn wait_for_command(&mut self, expected: Value) -> usize {
        let mut count = 1;
        while self.next_command().await != expected {
            count += 1;
        }
        count
    }
}

/// A geckodriver and the Firefox it starts, killed together on drop.
struct Geckodriver {
    process: Child,
}

impl Drop for Geckodriver {
    fn drop(&mut self) {
        if let Some(pid) = self.process.id() {
            // geckodriver leads its own process group, so this reaches Firefox too.
            unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
        }
    }
}

/// How many tests may have a Firefox running at once.
static BROWSER_SLOTS: Semaphore = Semaphore::const_new(4);

struct Page {
    browser: Client,
    _driver: Geckodriver,
    _slot: SemaphorePermit<'static>,
}

impl Page {
    async fn open(client: Arc<MpvClient>) -> Self {
        let slot = BROWSER_SLOTS.acquire().await.unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, crate::router(client.into())).await });

        let driver_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let driver = Geckodriver {
            process: Command::new("geckodriver")
                .args(["--port", &driver_port.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
                .expect("geckodriver is on PATH"),
        };

        let mut capabilities = serde_json::Map::new();
        capabilities.insert("moz:firefoxOptions".into(), json!({"args": ["-headless"]}));
        let mut builder = ClientBuilder::new(HttpConnector::new());
        builder.capabilities(capabilities);
        let webdriver = format!("http://127.0.0.1:{driver_port}");
        let browser = tokio::time::timeout(BROWSER_START_LIMIT, async {
            loop {
                match builder.connect(&webdriver).await {
                    Ok(browser) => break browser,
                    Err(_) => tokio::time::sleep(POLL).await,
                }
            }
        })
        .await
        .expect("geckodriver never accepted a session");

        browser.goto(&format!("http://{address}/")).await.unwrap();
        Self {
            browser,
            _driver: driver,
            _slot: slot,
        }
    }

    /// The button whose accessible name is `name`, once it exists.
    async fn button(&self, name: &str) -> Element {
        self.find(&format!(
            r#"//button[@aria-label="{name}" or (not(@aria-label) and normalize-space()="{name}")]"#
        ))
        .await
    }

    async fn field(&self, label: &str) -> Element {
        self.find(&format!(
            r#"//*[@aria-label="{label}"] | //label[normalize-space(text())="{label}"]/*[self::input or self::select]"#
        ))
        .await
    }

    async fn find(&self, xpath: &str) -> Element {
        self.browser
            .wait()
            .at_most(PATIENCE)
            .for_element(Locator::XPath(xpath))
            .await
            .unwrap_or_else(|_| panic!("nothing matched {xpath}"))
    }

    async fn wait_for_text(&self, text: &str) {
        self.find(&format!(r#"//*[normalize-space(text())="{text}"]"#))
            .await;
    }

    /// Drags the volume slider from its centre to just past its right end in
    /// `steps` movements, then releases it.
    async fn drag_volume_to_the_top(&self, steps: usize) {
        let slider = self.field("Volume").await;
        let (_, _, slider_width, _) = slider.rectangle().await.unwrap();
        let step = (slider_width / 2.0 + 10.0) / steps as f64;
        let drag = (0..steps)
            .fold(press(slider), |actions, _| actions.then(move_right(step)))
            .then(PointerAction::Up {
                button: MOUSE_BUTTON_LEFT,
            });
        self.browser.perform_actions(drag).await.unwrap();
    }

    async fn wait_for_queue(&self, expected: &[&str]) {
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while tokio::time::Instant::now() < deadline {
            seen.clear();
            for item in self.browser.find_all(Locator::Css("li")).await.unwrap() {
                seen.push(item.text().await.unwrap());
            }
            if seen == expected {
                return;
            }
            tokio::time::sleep(POLL).await;
        }
        panic!("the queue showed {seen:?}, expected {expected:?}");
    }
}

#[tokio::test]
async fn the_page_shows_what_mpv_is_playing() {
    let (client, mpv) = FakeMpv::start();
    mpv.report_playing();
    let page = Page::open(client).await;

    page.wait_for_text("First").await;
    page.wait_for_text("0:10 / 1:40").await;
    page.wait_for_queue(&["First", "https://example.com/b"])
        .await;
    page.button("Pause").await;
}

#[tokio::test]
async fn the_page_follows_changes_in_mpv() {
    let (client, mpv) = FakeMpv::start();
    mpv.report_playing();
    let page = Page::open(client).await;
    page.button("Pause").await;

    mpv.report("pause", json!(true));
    page.button("Play").await;
}

#[tokio::test]
async fn the_page_shows_playback_errors() {
    let (client, mpv) = FakeMpv::start();
    let page = Page::open(client).await;
    page.wait_for_text("Nothing playing").await;

    mpv.send(
        json!({"event": "end-file", "reason": "error", "file_error": "unrecognized file format"}),
    );
    page.wait_for_text("unrecognized file format").await;
}

#[tokio::test]
async fn the_play_button_resumes_playback() {
    let (client, mut mpv) = FakeMpv::start();
    mpv.report_playing();
    mpv.report("pause", json!(true));
    let page = Page::open(client).await;

    page.button("Play").await.click().await.unwrap();
    assert_eq!(
        mpv.next_command().await,
        json!(["set_property", "pause", false])
    );
}

#[tokio::test]
async fn the_transport_buttons_reach_mpv() {
    let (client, mut mpv) = FakeMpv::start();
    mpv.report_playing();
    let page = Page::open(client).await;

    page.button("Pause").await.click().await.unwrap();
    assert_eq!(
        mpv.next_command().await,
        json!(["set_property", "pause", true])
    );
    page.button("Next").await.click().await.unwrap();
    assert_eq!(mpv.next_command().await, json!(["playlist-next"]));
    page.button("Previous").await.click().await.unwrap();
    assert_eq!(mpv.next_command().await, json!(["playlist-prev"]));
    page.button("Back 10 seconds").await.click().await.unwrap();
    assert_eq!(
        mpv.next_command().await,
        json!(["seek", -10.0, "relative+exact"])
    );
    page.button("Forward 10 seconds")
        .await
        .click()
        .await
        .unwrap();
    assert_eq!(
        mpv.next_command().await,
        json!(["seek", 10.0, "relative+exact"])
    );
}

#[tokio::test]
async fn tapping_a_queue_item_plays_it() {
    let (client, mut mpv) = FakeMpv::start();
    mpv.report_playing();
    let page = Page::open(client).await;

    page.button("https://example.com/b")
        .await
        .click()
        .await
        .unwrap();
    assert_eq!(
        mpv.next_command().await,
        json!(["set_property", "playlist-pos", 1])
    );
    assert_eq!(
        mpv.next_command().await,
        json!(["set_property", "pause", false])
    );
}

#[tokio::test]
async fn clearing_the_queue_stops_mpv() {
    let (client, mut mpv) = FakeMpv::start();
    mpv.report_playing();
    let page = Page::open(client).await;

    page.button("Clear queue").await.click().await.unwrap();
    assert_eq!(mpv.next_command().await, json!(["stop"]));
}

#[tokio::test]
async fn a_link_can_be_added_to_the_queue() {
    let (client, mut mpv) = FakeMpv::start();
    let page = Page::open(client).await;

    page.button("Add link").await.click().await.unwrap();
    let link = page.field("Link").await;
    link.send_keys("https://example.com/new").await.unwrap();
    page.button("Add to queue").await.click().await.unwrap();

    assert_eq!(
        mpv.next_command().await,
        json!(["loadfile", "https://example.com/new", "append-play"])
    );
    assert!(!link.is_displayed().await.unwrap());
}

#[tokio::test]
async fn a_link_can_be_played_now() {
    let (client, mut mpv) = FakeMpv::start();
    mpv.report_playing();
    let page = Page::open(client).await;
    page.wait_for_text("First").await;

    page.button("Add link").await.click().await.unwrap();
    let link = page.field("Link").await;
    link.send_keys("https://example.com/new").await.unwrap();
    page.button("Play now").await.click().await.unwrap();

    assert_eq!(
        mpv.next_command().await,
        json!(["loadfile", "https://example.com/new", "insert-at", 1])
    );
    assert_eq!(
        mpv.next_command().await,
        json!(["set_property", "playlist-pos", 1])
    );
    assert_eq!(
        mpv.next_command().await,
        json!(["set_property", "pause", false])
    );
}

#[tokio::test]
async fn cancelling_the_link_dialog_discards_the_link() {
    let (client, mut mpv) = FakeMpv::start();
    let page = Page::open(client).await;

    page.button("Add link").await.click().await.unwrap();
    page.field("Link")
        .await
        .send_keys("https://example.com/new")
        .await
        .unwrap();
    page.button("Cancel").await.click().await.unwrap();

    page.button("Add link").await.click().await.unwrap();
    assert_eq!(
        page.field("Link")
            .await
            .prop("value")
            .await
            .unwrap()
            .as_deref(),
        Some("")
    );
    page.button("Cancel").await.click().await.unwrap();

    // The first command mpv sees comes after the cancel, so nothing was queued.
    page.button("Next").await.click().await.unwrap();
    assert_eq!(mpv.next_command().await, json!(["playlist-next"]));
}

#[tokio::test]
async fn the_mute_button_mutes_mpv() {
    let (client, mut mpv) = FakeMpv::start();
    mpv.report_playing();
    let page = Page::open(client).await;

    page.button("Mute").await.click().await.unwrap();
    assert_eq!(
        mpv.next_command().await,
        json!(["set_property", "mute", true])
    );
}

#[tokio::test]
async fn the_volume_slider_sets_the_volume() {
    let (client, mut mpv) = FakeMpv::start();
    mpv.report_playing();
    let page = Page::open(client).await;
    page.wait_for_text("First").await;

    page.field("Volume")
        .await
        .send_keys(&char::from(Key::Right).to_string())
        .await
        .unwrap();
    assert_eq!(
        mpv.next_command().await,
        json!(["set_property", "volume", 51])
    );
}

#[tokio::test]
async fn dragging_the_volume_slider_changes_the_volume_before_release() {
    let (client, mut mpv) = FakeMpv::start();
    mpv.report_playing();
    let page = Page::open(client).await;
    page.wait_for_text("First").await;

    let slider = page.field("Volume").await;
    let press_and_drag = press(slider).then(move_right(40.0));
    page.browser.perform_actions(press_and_drag).await.unwrap();

    let command = mpv.next_command().await;
    assert_eq!(command[0], "set_property");
    assert_eq!(command[1], "volume");
    page.browser.release_actions().await.unwrap();
}

#[tokio::test]
async fn a_dragged_volume_settles_where_the_slider_is_released() {
    let (client, mut mpv) = FakeMpv::start_answering_after(Duration::from_millis(200));
    mpv.report_playing();
    let page = Page::open(client).await;
    page.wait_for_text("First").await;

    page.drag_volume_to_the_top(10).await;
    mpv.wait_for_command(json!(["set_property", "volume", 100]))
        .await;
}

#[tokio::test]
async fn a_fast_volume_drag_waits_for_mpv_between_changes() {
    let (client, mut mpv) = FakeMpv::start_answering_after(Duration::from_millis(200));
    mpv.report_playing();
    let page = Page::open(client).await;
    page.wait_for_text("First").await;

    let steps = 10;
    page.drag_volume_to_the_top(steps).await;
    let commands = mpv
        .wait_for_command(json!(["set_property", "volume", 100]))
        .await;
    assert!(
        commands < steps / 2,
        "mpv saw {commands} commands for a {steps}-step drag"
    );
}

/// Presses the left mouse button at the centre of `element`.
fn press(element: Element) -> MouseActions {
    MouseActions::new("mouse".into())
        .then(PointerAction::MoveToElement {
            element,
            duration: None,
            x: 0.0,
            y: 0.0,
        })
        .then(PointerAction::Down {
            button: MOUSE_BUTTON_LEFT,
        })
}

fn move_right(pixels: f64) -> PointerAction {
    PointerAction::MoveBy {
        duration: None,
        x: pixels,
        y: 0.0,
    }
}

#[tokio::test]
async fn choosing_a_quality_caps_the_next_video() {
    let (client, mut mpv) = FakeMpv::start();
    let page = Page::open(client).await;

    page.field("Quality")
        .await
        .select_by_label("720p")
        .await
        .unwrap();
    let format = ytdl::format(NonZeroU32::new(720).unwrap());
    assert_eq!(
        mpv.next_command().await,
        json!(["set_property", "ytdl-format", format])
    );
}
