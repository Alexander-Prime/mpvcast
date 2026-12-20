use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::mpv::client::MpvClient;
use crate::resolver::{Description, Resolver};

/// Answers each load that mpv's load hook announces in `messages`: tells mpv
/// what to open for the link from yt-dlp's description of it, then lets the
/// load go on. A link yt-dlp can't describe loads as it is. Returns once
/// mpv's connection is gone.
pub async fn answer_loads(
    mut messages: broadcast::Receiver<Vec<String>>,
    mpv: &MpvClient,
    resolver: &Resolver,
) {
    loop {
        let message = match messages.recv().await {
            Ok(message) => message,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        if let [name, link] = message.as_slice()
            && name == "mpvcast-load"
        {
            answer(mpv, resolver, link).await;
        }
    }
}

async fn answer(mpv: &MpvClient, resolver: &Resolver, link: &str) {
    let format = mpv.status_snapshot().ytdl_format;
    let description = match format {
        Some(format) => resolver.description(link, &format).await.ok(),
        None => None,
    };
    for (name, value) in description.iter().flat_map(properties) {
        if let Err(error) = mpv.set_property(name, value).await {
            tracing::warn!("couldn't set {name} for {link}: {error}");
        }
    }
    if let Err(error) = mpv.script_message(&["mpvcast-continue-load"]).await {
        tracing::error!("couldn't continue loading {link}: {error}");
    }
}

/// The mpv properties that have mpv play what `description` describes.
fn properties(description: &Description) -> Vec<(&'static str, Value)> {
    let mut properties = Vec::new();
    if let Some(stream) = open_filename(&description.streams) {
        properties.push(("stream-open-filename", json!(stream)));
    }
    if let Some(size) = description.request_size {
        properties.push(("file-local-options/curl-max-request-size", json!(size)));
    }
    if let Some(title) = &description.title {
        properties.push(("file-local-options/force-media-title", json!(title)));
    }
    let mut header_fields = Vec::new();
    for (name, value) in &description.http_headers {
        match name.as_str() {
            // mpv sends a User-Agent of its own unless told which to use.
            "User-Agent" => properties.push(("file-local-options/user-agent", json!(value))),
            _ => header_fields.push(format!("{name}: {value}")),
        }
    }
    if !header_fields.is_empty() {
        properties.push((
            "file-local-options/http-header-fields",
            json!(header_fields),
        ));
    }
    properties
}

/// What mpv opens to play `streams` together: the stream itself when there's
/// one, or an EDL document that joins them.
fn open_filename(streams: &[String]) -> Option<String> {
    match streams {
        [] => None,
        [stream] => Some(stream.clone()),
        streams => {
            let joined: Vec<String> = streams
                .iter()
                // Each stream gets a track of its own, and its length in bytes
                // lets the URL hold EDL's separators.
                .map(|url| format!("!new_stream;!no_clip;!no_chapters;%{}%{url}", url.len()))
                .collect();
            Some(format!("edl://{}", joined.join(";")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolver::Resolution;
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// Plays mpv for one load of `link` with the format selector "best", and
    /// returns the commands mpvcast sends up to the one that continues the
    /// load.
    async fn load(link: &str, resolver: Resolver) -> Vec<Value> {
        let (client_side, mpv_side) = tokio::io::duplex(4096);
        let mpv = Arc::new(MpvClient::new(client_side));
        let messages = mpv.script_messages();
        tokio::spawn({
            let mpv = Arc::clone(&mpv);
            async move { answer_loads(messages, &mpv, &resolver).await }
        });

        let (read_half, mut write_half) = tokio::io::split(mpv_side);
        let mut reader = BufReader::new(read_half);
        let events = [
            json!({"event": "property-change", "id": 9, "name": "ytdl-format", "data": "best"}),
            json!({"event": "client-message", "args": ["mpvcast-load", link]}),
        ];
        for event in events {
            write_half
                .write_all(format!("{event}\n").as_bytes())
                .await
                .unwrap();
        }

        let mut commands = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let command: Value = serde_json::from_str(&line).unwrap();
                let id = &command["request_id"];
                let reply = json!({"error": "success", "request_id": id});
                write_half
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
                commands.push(command["command"].clone());
                if command["command"][0] == "script-message" {
                    return;
                }
            }
        })
        .await
        .expect("the load was never continued");
        commands
    }

    /// A resolver holding a description of `link` that yt-dlp reported a
    /// minute ago.
    fn holding(link: &str, description: Description) -> Resolver {
        let resolver = Resolver::new(["false"]);
        resolver.record(
            link,
            Resolution {
                resolved_at: tokio::time::Instant::now() - Duration::from_secs(60),
                ..Resolution::new("best", Ok(description))
            },
        );
        resolver
    }

    #[tokio::test]
    async fn separate_streams_open_together_with_the_title_and_headers() {
        let description = Description {
            title: Some("Video".to_string()),
            streams: vec!["https://v?a=1".to_string(), "https://a;b".to_string()],
            http_headers: BTreeMap::from([
                ("User-Agent".to_string(), "Agent".to_string()),
                ("Referer".to_string(), "https://page".to_string()),
            ]),
            ..Description::default()
        };

        let commands = load("https://link", holding("https://link", description)).await;

        assert_eq!(
            commands,
            [
                json!([
                    "set_property",
                    "stream-open-filename",
                    "edl://!new_stream;!no_clip;!no_chapters;%13%https://v?a=1;\
                     !new_stream;!no_clip;!no_chapters;%11%https://a;b"
                ]),
                json!([
                    "set_property",
                    "file-local-options/force-media-title",
                    "Video"
                ]),
                json!(["set_property", "file-local-options/user-agent", "Agent"]),
                json!([
                    "set_property",
                    "file-local-options/http-header-fields",
                    ["Referer: https://page"]
                ]),
                json!(["script-message", "mpvcast-continue-load"]),
            ]
        );
    }

    #[tokio::test]
    async fn a_single_stream_is_opened_as_it_is() {
        let description = Description {
            streams: vec!["https://media".to_string()],
            ..Description::default()
        };

        let commands = load("https://link", holding("https://link", description)).await;

        assert_eq!(
            commands,
            [
                json!(["set_property", "stream-open-filename", "https://media"]),
                json!(["script-message", "mpvcast-continue-load"]),
            ]
        );
    }

    #[tokio::test]
    async fn the_streams_are_fetched_in_the_request_size_asked_for() {
        let description = Description {
            streams: vec!["https://media".to_string()],
            request_size: Some(10485760),
            ..Description::default()
        };

        let commands = load("https://link", holding("https://link", description)).await;

        assert_eq!(
            commands,
            [
                json!(["set_property", "stream-open-filename", "https://media"]),
                json!([
                    "set_property",
                    "file-local-options/curl-max-request-size",
                    10485760
                ]),
                json!(["script-message", "mpvcast-continue-load"]),
            ]
        );
    }

    #[tokio::test]
    async fn a_link_yt_dlp_cannot_describe_loads_as_it_is() {
        let commands = load("https://link", Resolver::new(["false"])).await;

        assert_eq!(
            commands,
            [json!(["script-message", "mpvcast-continue-load"])]
        );
    }
}
