# 7. mpvcast resolves links through yt-dlp

Date: 2026-12-17

## Status

Proposed

## Context

[ADR 0003](0003-mpv-as-a-child-process.md) left resolving a link to mpv. Its
`ytdl_hook` script runs yt-dlp when an entry starts loading. yt-dlp answers
with a description of the link: its title, duration and other metadata, and
the stream URLs that play it. `ytdl_hook` turns that description into
something mpv can open, and keeps nothing once the entry ends.

Resolving at load time means every video waits for yt-dlp when it is
reached, which takes seconds on a small machine. Until a video is reached,
the server knows nothing about its link: its title, its duration, or whether
it can be played at all.

YouTube's stream URLs expire about six hours after they are resolved. A
stream that plays longer than that, such as the recording of an all-day live
stream, fails partway through, because mpv resolves a link only once, when
it loads.

`ytdl_hook` can be configured only in which yt-dlp program it runs and which
arguments it passes. It caches nothing, and it publishes the description
only while that entry plays. mpv's load hooks are open to clients inside
mpv's process, such as Lua scripts, and not to JSON IPC clients like
mpvcast.

Moving resolution into mpvcast pulls against
[ADR 0002](0002-stateless-interface-to-mpv.md), which keeps state out of the
server, and against ADR 0003's account of mpvcast as a client of mpv's
commands and properties alone.

This decision supersedes the part of ADR 0003 that leaves resolving URLs to
mpv.

## Decision

We will divide the work so that yt-dlp fetches and decodes media, mpv plays
it, and mpvcast coordinates the two under the user's direction. Every request
to a site, and the decoding of its responses, stays inside yt-dlp. The
controller page sits outside this division and stays separable from the
server, as [ADR 0006](0006-client-page-in-preact.md) describes.

mpvcast will run yt-dlp itself, as the `yt-dlp` command on `PATH`, the same
way it finds mpv. It will ask yt-dlp for a link's description when the link
is queued, with the format selector currently in effect.

mpvcast will keep each description in memory, keyed by link and format
selector, until its stream URLs come close to expiring.

mpv's playlist will go on holding the links the user queued. We will switch
`ytdl_hook` off, and mpvcast will ship a small Lua script that pauses each
load and announces it. mpvcast will answer by telling mpv which stream URLs
to open for that entry and by setting the entry's title and other options,
all taken from the link's description, and then let the load continue. If
it holds no description of the link whose stream URLs are still valid, it
will resolve the link before answering.

Before a queued link's stream URLs expire, mpvcast will resolve it again, so
a link left in the queue for hours still starts without waiting. Before the
playing entry's URLs expire, mpvcast will also reload it at its current
position. When a stream fails partway through, mpvcast will resolve it again
and resume from where it stopped.

## Consequences

A queued video starts without waiting on the site, provided it was resolved
before it was reached. Titles and durations are known once a link is
resolved, and a link that cannot be played is reported when it is queued.

Media that plays for longer than its stream URLs stay valid, such as the
recording of an all-day live stream, keeps playing past their expiry, with a
brief rebuffer when the entry reloads.

A link that stays in the queue sends a request to its site each time its
stream URLs come close to expiring, about every six hours for YouTube.

mpvcast holds state of its own. The descriptions it keeps are about links,
and the queue, the playing entry and the position remain mpv's. A missing or
expired description means resolving again, so there is nothing to reconcile. ADR 0002's
consequence that titles arrive late no longer holds.

Turning yt-dlp's description into something mpv can open becomes mpvcast's
job: pairing separate video and audio streams, passing on the HTTP headers
yt-dlp says a stream needs, and adding subtitles and chapters. `ytdl_hook`
also handled descriptions that YouTube's links don't produce, such as
formats split into fragments and links that resolve to playlists. mpvcast takes those on
when a site it is used with needs them.

mpvcast's reach extends to a Lua script that mpv loads at spawn. Each load
waits until mpvcast answers. mpv already exits along with mpvcast, so a load
is never left waiting on a server that has gone.

Resolving links as they are queued sends a request to the site for every
queued link, including links removed before they are played.
