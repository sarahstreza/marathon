# Marathon — Project Plan

Marathon recreates the lean-back experience of television from a personal video
collection. The user defines **channels**, each a list of **items** (episodes,
films, essays) plus a **programming rule** that decides what plays next. Flip to a
channel and it resumes exactly where you left off; let it run and it keeps going.

This document is the build plan for the MVP: a Rust server and a Rust desktop
client for Linux and macOS, with an Android client to follow.

---

## Product principle: Marathon is HDMI input 4

The user's Apple TV or PS5 is on input 1. It is their media hub: polished,
powerful, the main thing they do on the TV. Marathon is not trying to replace
it. Marathon is the thing on input 4, the PC app on a second monitor, the phone
propped up while you eat: background television you can glance up at while
cleaning the kitchen. Because it has to fit into the user's life rather than
be the centre of it, it must be **extensible**. When in doubt, decisions follow
from this:

- **Bendable over polished.** Every way to control or observe Marathon is a
  pluggable adapter (keyboard, gamepad, CEC, HTTP, home automation, AI agents,
  things we haven't thought of). The network API is a first-class interface,
  not an afterthought.
- **Polite.** Marathon never takes over the TV or the house uninvited. It does
  not switch the TV's input on boot, does not power the TV on or off unless
  configured to, and coexists with whatever is on input 1.
- **Glanceable.** UI must be readable from across a room. Nothing blocks
  playback waiting for a response; there is no "are you still watching?".
- **Keeps going.** The default state is "playing something". Interruptions
  (errors, missing files, unreachable sources) skip ahead and log rather than
  stopping the channel.

---

## 1. Core semantics

Get these right before anything else; every component depends on them.

- **Channels resume; they do not broadcast.** A channel is frozen while nobody is
  watching it. Tuning in returns the item that was playing and its position.
  There is no wall clock, no EPG with start times.
- **Item**: one playable video. Has a stable server-assigned ID, a source, a path
  within that source, parsed metadata (show / season / episode / title), and a
  duration once known.
- **Programming rule**: a pure function `(rule, items, cursor) -> (next item, new cursor)`.
  The cursor is opaque serialized state owned by the rule (permutation seed,
  index, group position, etc.).
- **Position**: per channel, the current item and the playback offset within it.
- **Finished**: an item counts as finished when the player reaches end of file,
  or when tuning in finds the saved position within `max(30s, 2% of duration)` of
  the end. Finished items advance the channel.
- **Resume rewind**: on tune-in, start a few seconds (default 5s) before the saved
  position so the viewer regains context.
- **One server is the source of truth.** Clients hold no durable playback state.
  Multiple clients may watch the same channel; last write wins, and advancing is
  idempotent (see `advance` in the API).

---

## 2. Architecture

```
┌───────────────────────────────┐        ┌────────────────────────────────────┐
│ Client (per platform)         │  HTTP  │ Server (marathond, or in-process)  │
│  • libmpv playback            │◄──────►│  • Config + channel definitions    │
│  • Overlay UI, input          │  JSON  │  • Catalog: scan sources → items   │
│  • Tuner state machine        │        │  • Rules engine (marathon-rules)   │
│  • Reports progress           │◄───────│  • Playback state + event log      │
└───────────────────────────────┘ stream │  • Media streaming (HTTP + Range)  │
                                         │  • Sources: filesystem, Jellyfin…  │
                                         └────────────────────────────────────┘
```

### Key decisions

1. **Everything playable is an HTTP URL served by the Marathon server**, with
   full `Range` support. Players never see SMB, NFS, Jellyfin, or anything else.
   This means libmpv (and any future player) only ever needs to open an HTTP URL;
   no custom stream callbacks are required. Sources are a server-side concern.
2. **Embedded mode uses the same HTTP path.** The desktop client can start the
   server in-process on a Tokio runtime, bound to `127.0.0.1:0` (OS-assigned
   port). There is exactly one code path for clients. (Loopback TCP rather than a
   Unix socket, because libmpv must be able to fetch the stream URLs.)
3. **The server owns all logic.** Scheduling, rules, state, history. Clients are
   thin: play what they're told, report what happened, render UI, map input.
   This keeps the Android client small and avoids sharing Rust code across a
   language boundary for the client side.
4. **The API contract is OpenAPI.** Shared Rust types live in `marathon-api`;
   the server publishes an OpenAPI document (via `utoipa`) from which the
   Android/Kotlin client is generated later.
5. **Event log plus derived state.** Every playback event is appended to an
   `events` table. Current position lives in `channel_state` for fast reads, but
   history, stats, and search are derived from `events`.
6. **Control is pluggable in both directions.** Inputs are adapters that emit
   `Action`s; observers subscribe to state events. Local adapters run in the
   client; remote adapters reach the client through the server. See §9,
   "Input and control".
7. **Platform edges stay at the edges.** Windowing and input libraries (`winit`,
   `glutin`, `gilrs`) never leak into the renderer, Tuner, or overlay UI, so a
   bare-metal DRM/KMS backend can be added later for an appliance build (§13).

### Consequences to remember

- A client that cannot reach its server has no channels. For remote use, the
  expected answer is the user's own VPN (Tailscale etc.). Offline-first sync is a
  non-goal.
- **Sidecar subtitles do not auto-load over HTTP.** mpv only discovers
  `Episode.en.srt` next to `Episode.mkv` for local paths. The server must detect
  sidecar subtitle files during scan, expose them on the item, and serve them;
  the client adds them with mpv's `sub-add` command. Embedded subtitles work
  without any of this.
- Durations come from the client (mpv reports them) or from catalog providers
  that know them (Jellyfin). The MVP does not run ffprobe on the server; from
  M13 on, a server with transcoding enabled probes a filesystem item's media
  (duration, codecs, streams) once, when it first builds a `now` for it,
  because a transcoded stream's profile depends on it and an HLS playlist
  needs the duration up front.

---

## 3. Stack

| Concern | Choice | Notes |
|---|---|---|
| Language | Rust stable, edition 2024 | Cargo workspace |
| Async runtime | `tokio` | |
| HTTP server | `axum` + `tower-http` | `ServeFile` handles `Range` for local files |
| HTTP client | `reqwest` (rustls) | Client API calls; Jellyfin proxying |
| Database | SQLite via `sqlx` | Runtime-checked queries (`query_as`), not compile-time macros; `sqlx` migrations |
| Serialization | `serde`, `serde_json`, `toml` | |
| IDs | `uuid` v7 | Time-sortable |
| OpenAPI | `utoipa` | Spec served at `/api/v1/openapi.json` |
| Logging | `tracing`, `tracing-subscriber` | |
| Errors | `thiserror` in libraries, `anyhow` in binaries | |
| Windowing / GL | `winit` + `glutin` + `glow` | One window, one GL context |
| Video | libmpv, OpenGL render API | Thin hand-written bindings in `marathon-mpv`, linked via `pkg-config` (chosen over `libmpv2` in M3; see §12) |
| Overlay UI | `egui` via `egui_glow` | Drawn over the video each frame; isolated behind a module so it can be replaced. `egui_glow` without its `winit` feature, so the overlay needs no windowing library; egui 0.37 needs Rust 1.95 and its `default_fonts` feature |
| Gamepad | `gilrs` | |
| HDMI-CEC | libcec via a small C shim in `marathon-input-cec` (chosen over `cec-rs` in M7; see §12) | Covers Raspberry Pi, the Linux kernel CEC framework, and Pulse-Eight USB adapters. libcec is GPL-2.0-or-later, so `input-cec` builds are GPL |
| Remote control / events | axum WebSocket + Server-Sent Events | Client control channel and event stream |
| Transcoding | `ffmpeg` / `ffprobe` as external processes | Never linked, which keeps the server's licensing clean (M12 audio, M13 video) |
| Testing | `proptest`, `tempfile`, `tokio::test` | |

**Version alignment warning:** `egui-winit`/`egui_glow` pin specific `winit`
versions. Choose `egui` first, then use the `winit`/`glutin` versions it expects.
`winit` 0.30+ uses the `ApplicationHandler` trait API; write against that.

**Licensing:** Desktop and Android builds may link a standard (GPL) libmpv. If
an Apple App Store build ever happens, it will need mpv built with
`-Dgpl=false` and an LGPL-only FFmpeg; avoid depending on GPL-only mpv features
so that path stays open. Marathon's own code should use a GPL-compatible license.

---

## 4. Workspace layout

```
marathon/
  Cargo.toml                 # workspace
  CLAUDE.md
  PLAN.md
  config/
    example.toml
  scripts/
    make-test-library.sh     # generates a fake library of tiny ffmpeg clips
  crates/
    marathon-api/            # request/response types, Action and Event enums, OpenAPI derive
    marathon-rules/          # pure programming-rules engine; no I/O
    marathon-server/         # library: config, catalog, sources, db, routes, streaming, client relay
    marathon-client/         # library: API client, Tuner state machine, Player and InputSource traits, action bus
    marathon-input-cec/      # CEC InputSource (libcec), behind a cargo feature
    marathon-mpv/            # safe wrapper over libmpv incl. render API
  apps/
    marathond/               # server binary
    marathon-desktop/        # desktop client; optional --embedded server
```

Dependency direction: `marathon-rules` and `marathon-api` depend on nothing
internal. `marathon-server` uses both. `marathon-client` uses `marathon-api`.
`marathon-desktop` uses `marathon-client`, `marathon-mpv`, and (for embedded mode)
`marathon-server`.

---

## 5. Configuration

Channels are defined in TOML for the MVP. A UI for editing them comes later.

```toml
[server]
bind = "127.0.0.1:7878"
data_dir = "~/.local/share/marathon"   # SQLite lives here
# token = "change-me"                  # required if bind is not loopback

[[source]]
id = "nas"
kind = "filesystem"
root = "/mnt/nas/video"

[[channel]]
id = "office"
number = 1
name = "The Office"
items = [{ source = "nas", path = "TV/The Office (US)" }]
rule = { kind = "ordered" }

[[channel]]
id = "taskmaster"
number = 6
name = "Taskmaster"
items = [{ source = "nas", path = "TV/Taskmaster" }]
rule = { kind = "grouped", by = "season", groups = "shuffled", within = "ordered" }

[[channel]]
id = "essays"
number = 3
name = "Game Design Essays"
items = [
  { source = "nas", path = "YouTube/Game Design", recursive = true },
  { source = "nas", path = "YouTube/Level Design", recursive = true },
]
rule = { kind = "shuffled" }
```

A channel can also pick exactly which files it plays, and in what order.
`files` (relative to `path`) selects those paths instead of `path` itself,
each in its own place in the list; `exclude` (also relative to `path`) leaves
out files, or folders and everything in them. The `listed` rule (§6) plays
items in the order the config lists them; other rules ignore list order:

```toml
[[channel]]
id = "doctor-who"
number = 9
name = "Doctor Who: The Good Ones"
items = [
  { source = "nas", path = "TV/Doctor Who", files = [
      "Season 3/Doctor Who - S03E10 - Blink.mkv",
      "Season 1/Doctor Who - S01E06 - Dalek.mkv",
  ] },
  { source = "nas", path = "TV/Doctor Who/Specials", exclude = ["The Infinite Quest.mkv"] },
]
rule = { kind = "listed" }
```

**Track preferences.** Files often default to the wrong audio or subtitle
track (a dub, or a signs-only subtitle). `[playback]` lists which tracks to
select, and a channel's own `audio` / `subtitles` replace those lists
(a child channel's beat its parents'). Each list is tried in order; an entry
is a `lang` (`en` and `eng` match alike) and/or a `title` substring (ignoring
case), so `{ lang = "eng", title = "CC" }` picks the closed captions among
several English tracks. Subtitles may end with `{ off = true }`. If no entry
matches, the player's own choice stands. The server resolves the lists into
`Now.tracks` (and `NextItem.tracks`); clients match them against the file's
tracks (`marathon_client::tracks`) once it has loaded. Preferences are per
channel, so watching one show two ways takes two channels.

Filesystem sources treat mounted SMB/NFS shares as ordinary paths, which covers
networked storage on desktop servers for the MVP.

Jellyfin sources (M8) look like this; each library appears as a top-level
folder named after it, holding the library's own folder layout, so selectors
work as for a filesystem source:

```toml
[[source]]
id = "jellyfin"
kind = "jellyfin"
url = "http://jellyfin.lan:8096"
api_key = "…"                      # never logged or returned by the API
libraries = ["Shows", "Films"]     # optional; default all

[[channel]]
id = "office"
number = 1
name = "The Office"
items = [{ source = "jellyfin", path = "Shows/The Office (US)" }]
rule = { kind = "ordered" }
```

---

## 6. Programming rules (`marathon-rules`)

Rules are data, composed from a small set of primitives:

- `ordered` — natural order (by season/episode when parsed, else natural sort of
  path). Loops at the end.
- `listed` — the order the channel's config lists its items in: each
  selector's `path`, or each of its `files`, and each child channel (M11), in
  turn, with the contents of a listed folder in natural order. Loops at the end. Items carry their list
  position in `ItemKey::position`; if the current item moves in the list,
  playback carries on from its new place.
- `shuffled` — bag shuffle: every item plays once per cycle before any repeats.
  Reshuffle with a new seed per cycle, and avoid the last item of one cycle
  being the first of the next.
- `grouped { by, groups, within }` — partition items (`by = "season" | "folder"`),
  order the groups with `groups` (`ordered` | `shuffled`), and order items within
  each group with `within`. Taskmaster is `grouped(season, shuffled, ordered)`.
- `weighted { by }` (M11) — pick at random in proportion to caller-supplied
  weights, never the same item twice in a row. `by` (`manual` | `item_count` |
  `duration`) only tells the server how to compute weights; the engine takes
  them through `next_weighted`.

API shape (illustrative):

```rust
pub fn next(rule: &Rule, items: &[ItemKey], cursor: Option<&Cursor>) -> Step;
pub fn previous(rule: &Rule, items: &[ItemKey], cursor: &Cursor) -> Option<Step>;
pub struct Step { pub item: ItemKey, pub cursor: Cursor }
```

- `Cursor` is serde-serializable and stored as JSON in `channel_state`.
- Items may be added or removed between calls (library rescans). Rules must
  tolerate this: a missing current item advances gracefully; new items join the
  next cycle (for shuffles) or slot into order (for ordered).
- Randomness comes from a seed in the cursor (e.g. `rand_chacha`), never from
  global state, so behavior is reproducible in tests.

**Property tests required:** shuffled visits every item exactly once per cycle;
grouped never interleaves groups and preserves within-group order; ordered is
stable across rescans that do not change the item set; all rules handle 0 and 1
items.

---

## 7. Data model (SQLite)

```sql
sources       (id TEXT PK, kind TEXT, config_json TEXT)
items         (id TEXT PK, source_id TEXT, path TEXT, size INTEGER, mtime INTEGER,
               show TEXT, season INTEGER, episode INTEGER, title TEXT,
               duration_ms INTEGER NULL, subtitles_json TEXT,
               missing INTEGER DEFAULT 0, external_id TEXT NULL,
               media_json TEXT NULL,  -- M13: one ffprobe result, cleared when size/mtime change
               UNIQUE(source_id, path))
               -- external_id: the source's own ID (Jellyfin's), for streaming
channels      (id TEXT PK, number INTEGER, name TEXT, rule_json TEXT, selectors_json TEXT)
channel_items (channel_id TEXT, item_id TEXT, position INTEGER,
               PRIMARY KEY(channel_id, item_id))
               -- position: where the config lists the item, for `listed`
channel_state (channel_id TEXT PK, item_id TEXT, position_ms INTEGER,
               cursor_json TEXT, updated_at INTEGER,
               children_json TEXT)  -- M11: an independent parent's states for its children
client_playback (client_id TEXT PK, capabilities_json TEXT, profile TEXT,
               measured_kbps INTEGER NULL, updated_at INTEGER)  -- M13
events        (id TEXT PK, ts INTEGER, client_id TEXT, channel_id TEXT,
               item_id TEXT, kind TEXT, position_ms INTEGER,
               resolved_channel_id TEXT, resolution_path_json TEXT)  -- M11
               -- kind: tuned | progress | ended | skipped | previous | paused | resumed
               -- channel_id: the channel tuned to; resolved_channel_id: the one the item came from
```

- Channels in config are upserted into `channels` on startup; config is
  authoritative for definitions, DB is authoritative for state.
- Files that disappear on rescan are marked `missing`, not deleted, so history
  survives temporary unmounts.
- `progress` events are throttled (client reports every ~5s); consider
  compacting old progress events later.

**Filename parsing** for show/season/episode: support `S01E02`, `s1e2`, `1x02`,
and a `Season N` parent folder. Fall back to natural sort by path.

---

## 8. HTTP API (v1)

All JSON. Prefix `/api/v1`. If a token is configured, require
`Authorization: Bearer <token>` on every route including streams (mpv sends it
via `http-header-fields`).

| Method | Path | Purpose |
|---|---|---|
| GET | `/health`, `/version` | Liveness, API version |
| GET | `/channels` | List channels with current item summary, in guide order. Hidden channels (M11) only with `?include_hidden=true` |
| GET | `/channels/{id}/now` | Current item, resume position, stream URL, subtitle URLs, and the **next** item's stream URL for prefetch. From M12, also `audio_url`s when audio streaming is enabled |
| POST | `/channels/{id}/progress` | `{item_id, position_ms, duration_ms?, paused}` |
| POST | `/channels/{id}/advance` | `{from_item_id, reason: "ended" \| "skipped"}` → new `now`. **Idempotent:** if `from_item_id` is not the channel's current item, return the current `now` without advancing |
| POST | `/channels/{id}/previous` | `{from_item_id}` → new `now`. Step back via the rule's `previous`; idempotent like `advance` |
| GET | `/channels/{id}/plan?items=&hours=` | M11: what the channel will play from its current item on, by stepping copies of its state (and its children's) exactly as playback would |
| GET | `/items/{id}` | Item metadata |
| GET | `/stream/{item_id}` | Media bytes with `Range` support |
| GET | `/audio/{item_id}?start_ms=` | M12: the item's audio only, transcoded to Opus in Ogg as it is sent, starting `start_ms` in. No `Range`; seek by requesting a new `start_ms`. `503 unavailable` when the server has no working ffmpeg. **Removed in M13** (replaced by the `audio` profile below) |
| GET | `/thumbnail/{item_id}?at_ms=&width=` | One frame as a JPEG (default 480 px wide), made by ffmpeg on request, for clients not showing the video (audio-only mode, Android Auto). Offered exactly when audio streams are |
| GET | `/transcode/{item_id}/{profile}/index.m3u8` | M13: HLS VOD playlist for the whole item. `503` when transcoding is off, `404` for an unknown item or profile |
| GET | `/transcode/{item_id}/{profile}/{n}.ts?s=` | M13: segment `n` of a session, encoding it (or restarting the encoder there) if needed |
| GET | `/bandwidth?bytes=N` | M13: N incompressible bytes, `no-store`, for a client's throughput test |
| POST | `/playback/profiles` | M13: `{capabilities, measured_kbps?}` → the profile options with a recommendation |
| GET, PUT | `/clients/{id}/playback` | M13: a client's capabilities, chosen profile and measured bandwidth |
| GET | `/subtitles/{item_id}/{n}` | Sidecar subtitle file |
| GET | `/history?limit=` | Recent events, newest first |
| POST | `/library/rescan` | Rescan all sources |
| GET | `/clients` | Connected clients, most recently active first, with what each is playing |
| GET (WebSocket) | `/clients/connect` | A client's control channel: server pushes relayed `Action`s, client pushes `Event`s, each a JSON text message. Needs `X-Marathon-Client`; reconnecting replaces the old connection |
| POST | `/clients/{id}/actions` | Relay an `Action` to a client → `202 {client_id}`. `{id}` may be `default` (the most recently active client: last to connect or send an event; reserved, so no client may use it as its ID). The body is JSON whatever its `Content-Type`, so a bare `curl -d` works |
| GET | `/events` | Server-Sent Events stream of all client events: `event:` is the event's name, `data:` a `RelayedEvent` (the event's fields plus `client_id` and `ts_ms`) |
| GET | `/openapi.json` | OpenAPI document |

Clients identify themselves with an `X-Marathon-Client` header (a UUID generated
once and stored locally).

---

## 9. Desktop client (`marathon-desktop`)

### Render loop

- One `winit` window, one `glutin` GL context. mpv created with `vo=libmpv` and
  `hwdec=auto-safe`; render context via the OpenGL render API.
- Each frame: if mpv signalled a new frame, `mpv_render_context_render` into the
  default framebuffer; draw the egui overlay on top; swap; call
  `mpv_render_context_report_swap`.
- mpv's update callback wakes the event loop through an `EventLoopProxy`. Never
  call mpv render functions from the callback itself.
- Use `ControlFlow::Wait` when nothing is animating and no frame is pending, so
  the app does not spin. Request redraws continuously only while an overlay
  animation is running.
- On macOS the event loop and GL context must stay on the main thread.
- **Keep winit at the edge.** The renderer takes a `Surface` abstraction (GL
  function loader, drawable size, scale factor, present) and nothing
  winit-specific. All `winit`/`glutin` code lives in one platform module of
  `marathon-desktop`. A future appliance backend supplies a `Surface` from
  GBM/EGL/KMS and input from libinput, without touching the renderer, Tuner,
  or overlay.

### Tuner state machine (`marathon-client`)

Player-agnostic and unit-testable against a mock `Player`:

```
Idle → Tuning(channel) → Playing(channel, item) ─ended→ Advancing → Playing
                              │
                              └─user switches channel→ (report progress) → Tuning(other)
```

- On tune: `GET now`, `loadfile <url> replace start=<position>`, add subtitles.
- While playing: report progress every 5s, plus immediately on pause, channel
  change, and quit.
- On end of file: `POST advance {from_item_id, reason: "ended"}`, load the
  returned item. Use the prefetched next URL so the gap between episodes is
  minimal.
- Show the channel banner the instant a switch begins, before the video loads,
  so switching feels immediate even when the stream takes a moment to open.
- Channel up/down can wait for the viewer to stop flipping (`flip_delay`; the
  desktop uses 350 ms): each press moves the banner at once while the old
  channel keeps playing, and only the channel landed on is tuned. Any other
  action tunes it first; choosing a channel, Back, standby, and quit drop it.

### Input and control

Every way of controlling Marathon is an **adapter** that emits `Action`s, and
every way of observing it subscribes to **`Event`s**. Extensibility in both
directions is a core requirement (see the product principle): users will wire
Marathon into setups nobody can predict.

```
 Local adapters (in the client)        Remote adapters (through the server)
   keyboard, mouse, gamepad, CEC,        HTTP/curl, home automation,
   libinput (appliance, later)           AI agents (MCP), phone remotes
              │                                       │
              │                          POST /clients/{id}/actions
              ▼                                       ▼
        ┌──────────── Action bus (client) ◄── WebSocket relay (server)
        ▼
   Tuner + overlay UI ──► Events ──► server ──► GET /events (SSE) ──► observers
```

**Actions.** `Action` and `Event` live in `marathon-api` because the server
relays them. Both serialize as tagged JSON with snake_case names, e.g.
`{"action": "go_to_channel", "number": 4}`. Initial set:

```
ChannelUp, ChannelDown, GoToChannel(u32), GoToChannelId(String),
TogglePause, Play, Pause, SeekRelative(i32), NextItem, PreviousItem,
Navigate(Up | Down | Left | Right), Select, Back,
ShowInfo, ToggleGuide, ToggleSubtitles, ToggleFullscreen, Standby, Wake, Quit
```

(`ToggleSubtitles` and `ToggleFullscreen` came from M3, whose manual checks
need them. Variants with data are struct variants on the wire, e.g.
`{"action": "seek_relative", "seconds": -10}`.)

Actions are semantic, not device-shaped. The UI resolves `Navigate` by context:
with no overlay open, Up/Down change channel and Left/Right seek; with the
guide open, they move the selection. This makes a TV remote's D-pad, a gamepad
D-pad, and arrow keys behave identically without per-device logic.

**Events (initial set).** `NowPlaying {channel, item, position}`,
`ChannelChanged`, `Paused`, `Resumed`, `ItemEnded`, `Standby`, `Wake`,
`Error {message}`.

**Local adapters** implement an `InputSource` trait: started with a sender
into the action bus, run on their own task or thread, and stopped cleanly.
Any number run at once. Each lives behind a cargo feature (`input-keyboard`,
`input-gamepad`, `input-cec`, ...) so builds include only what a platform needs.

**Remote adapters** go through the server, since it's the network-facing
process. Each client keeps a WebSocket to the server (reconnecting with
backoff: 0.5s doubling to 30s); `POST /clients/{id}/actions` relays an
`Action` to it, and the client publishes its `Event`s back up the same socket
for `GET /events`. On the client, the socket is just another `InputSource`
(`remote`, behind the `remote` feature). Events are not queued while
disconnected; instead, on every (re)connect the client re-sends the events
describing its current state (`NowPlaying`, then `Paused` or `Standby` if
so), so `GET /clients` is right again after a server restart. The relay is
in-memory; shutting the server down closes control channels and event
streams rather than waiting out the shutdown grace period.

**No in-process plugin ABI.** Rust has no stable ABI, and dynamically loaded
plugins are a maintenance trap. Third-party extensions are separate programs
that speak the HTTP API. A Home Assistant integration, an MQTT bridge, an MCP
server for AI agents, or a phone remote page is each a small standalone program
over that API. The API's completeness is what makes Marathon extensible, so
anything the UI can do must also be possible through it.

**Conflicts.** Last action wins. No input source can lock out another, and
there is no modal state that an adapter could leave stuck.

**MVP bindings.** Keyboard: arrows navigate (per the context rule above),
PgUp/PgDn change channel, digits for direct entry (committed on Enter or after
1.5s), Enter select, Space pause, N/P next/previous item, I info, G guide,
S subtitles, F fullscreen, Esc back, Q quit. Mouse: wheel changes
channel, click selects, movement shows the cursor. Gamepad: shoulders change
channel, D-pad navigates, A select/info, B back, Start pause; and, so a
controller can do everything the keyboard can (M5), Y guide, X subtitles,
triggers next/previous item, Select info, left-stick click fullscreen, Mode
quit. Only seeking (Left/Right) repeats when held. CEC: see M7.

### Overlay UI (MVP)

- **Channel banner** on tune and on `ShowInfo`: number, channel name, item title
  (e.g. `S03E14 · The Injury`), progress bar. Fade in ~150ms, hold ~4s, fade out
  ~300ms, eased, driven by frame time at the display's refresh rate.
- **Guide**: vertical list of channels with what each is currently on. Selecting
  one tunes to it.
- Hide the mouse cursor after inactivity. Fullscreen by default; `--windowed`
  flag for development.

### Embedded mode

`marathon-desktop --embedded --config path/to/config.toml` starts
`marathon-server` in-process on `127.0.0.1:0` and connects to it.
`marathon-desktop --server http://host:7878` connects to a remote server.

---

## 10. Milestones

Work the milestones in order. A milestone is complete only when **every**
criterion below it is met. Criteria are tagged:

- **[auto]** — verified by a test or command that runs in CI.
- **[manual]** — needs a human to run the app and look. Claude Code should list
  these at the end of the milestone with exact steps to check, and must not
  mark them done itself.

Every milestone also inherits these baseline criteria:

- [auto] `cargo fmt --all --check` passes.
- [auto] `cargo clippy --workspace --all-targets -- -D warnings` passes.
- [auto] `cargo test --workspace` passes.
- [auto] CI is green on every platform it covers at that milestone.
- No `TODO`s left in code without a matching entry in `docs/TODO.md` or an issue.

---

### M0 — Scaffold

Workspace, empty crates, CI (GitHub Actions on Linux and macOS),
`config/example.toml`, and `scripts/make-test-library.sh`, which uses ffmpeg's
`testsrc` to generate a small fake library. Clips are a few seconds long with
the filename burned into the frame.

**Complete when:**
- [auto] All crates and apps from §4 exist and `cargo build --workspace` succeeds
  on Linux and macOS in CI.
- [auto] The internal dependency graph matches §4 (no crate depends on one it
  shouldn't; `marathon-rules` and `marathon-api` have no internal deps).
- [auto] `config/example.toml` parses into the config types (a test loads it).
- [manual] `scripts/make-test-library.sh <dir>` produces: a show with 3 seasons
  of 4 episodes each named `Show Name - SxxExx - Title.mkv` inside
  `Season N` folders; a folder of 6 loosely named "essay" clips; one episode
  with a sidecar `.en.srt`; and one clip whose name contains spaces, unicode,
  and an apostrophe.
- [manual] Each generated clip plays in plain `mpv` and shows its own filename
  on screen.
- [auto] Generated media is ignored by `.gitignore`.

### M1 — Rules engine

`marathon-rules` with `ordered`, `shuffled`, `grouped`, `next`/`previous`,
and serializable cursors.

**Complete when:**
- [auto] `ordered`: walks items in season/episode order, then loops to the
  first item.
- [auto] `shuffled` (property test): over any item set of size 0–200, every item
  appears exactly once per cycle; the last item of a cycle is never the first
  of the next (for sets of 2+).
- [auto] `grouped` (property test): groups never interleave; within-group order
  matches `within`; every group plays once before any group repeats when
  `groups = "shuffled"`.
- [auto] Same seed and same inputs produce the same sequence (determinism test).
- [auto] Cursors round-trip through JSON, and resuming from a deserialized cursor
  continues the identical sequence.
- [auto] Rescan tolerance: removing the current item advances to a valid item
  without panicking; adding items includes them no later than the next cycle;
  an unchanged item set leaves the sequence unchanged.
- [auto] `previous` after `next` returns the prior item for every rule.
- [auto] Edge cases: 0 items returns `None`/empty step without panicking; 1 item
  repeats itself.
- [auto] The crate has no dependencies on I/O, time, or global RNG (enforced by
  its `Cargo.toml` dependency list; review in PR).

### M2 — Server

Config loading, filesystem source and scanner, filename parsing, sidecar
subtitle detection, SQLite schema and migrations, the API in §8, and range
streaming. Binary: `marathond --config ...`.

**Complete when:**
- [auto] Filename parser unit tests cover `S01E02`, `s1e2`, `1x02`, `Season N`
  folders, and fallback to natural sort (`Ep 2` sorts before `Ep 10`).
- [auto] Scanner integration test against a temp library: the right number of
  items is created with correct show/season/episode; sidecar subtitles are
  attached to their video; a deleted file is marked `missing`, not removed; a
  restored file is unmarked.
- [auto] Migrations run cleanly on an empty database and are idempotent on
  restart.
- [auto] Config channels are upserted on startup; editing a channel's rule in
  config and restarting changes the rule but preserves `channel_state`.
- [auto] Every route in §8 has at least one integration test (via
  `tower::ServiceExt::oneshot` or a real bound port).
- [auto] `GET /stream/{id}` returns `200` with full body, `206` with correct
  `Content-Range` for a range request, and `416` for an unsatisfiable range.
- [auto] `advance` idempotency: two calls with the same `from_item_id` advance
  the channel exactly once.
- [auto] `progress` updates `channel_state` and appends an event; `history`
  returns events newest first.
- [auto] With a token configured, requests without it get `401`; with
  `bind = 127.0.0.1` and no token, requests succeed. Startup fails with a clear
  error if bind is non-loopback and no token is set.
- [auto] `GET /openapi.json` returns a valid OpenAPI 3 document covering every
  route.
- [manual] `mpv http://127.0.0.1:7878/api/v1/stream/<id>` plays from the test
  library, and seeking forward and backward works without stalls.
- [manual] Calling `advance` repeatedly with `curl` walks each test channel in
  the order its rule dictates.

### M3 — Desktop client, minimal

`marathon-mpv` wrapper, window + GL + mpv render API, Tuner state machine,
keyboard input. No overlay; channel changes are logged to the console.

**Complete when:**
- [auto] Tuner state machine tests against a mock `Player` cover: tune →
  play at saved position minus rewind; end of file → `advance` → next item;
  channel switch reports progress before tuning away; progress reported on the
  5s interval, on pause, and on quit.
- [auto] A tune-in where the saved position is within the finished threshold
  advances instead of resuming.
- [auto] `Action` mapping test: every keyboard binding in §9 produces the
  expected `Action`.
- [manual] Channel up/down switches channels; each channel resumes within a
  few seconds of where it was left.
- [manual] An episode reaching its end advances to the next item with no user
  input, and the gap between items is under ~1 second on local files.
- [manual] Quit, relaunch, and the last-watched channel resumes at the right
  item and position.
- [manual] An episode with a sidecar `.srt` shows subtitles; toggling
  subtitles works.
- [manual] Pause, seek ±10s, next item, and previous item all behave as
  described in §9.
- [manual] Window resize and fullscreen toggling don't corrupt or stretch the
  video.
- [manual] Hardware decode is active on the dev machine (confirm via mpv's
  `hwdec-current` property in the log).

### M3.5 — Seams (refactor of the existing M3 code)

M0–M3 were built before the input/control architecture and the appliance
direction were added to this plan. This milestone brings the existing code in
line with §2 decisions 6–7, §9 "Input and control", and the product principle,
without adding user-facing features. Do it before M4 so later milestones
build on the right shape.

Changes:
- Move `Action` from `marathon-client` to `marathon-api`, expand it to the full
  set in §9, add `Event`, and make both serialize as tagged snake_case JSON.
- Introduce the `InputSource` trait and the client action bus; port keyboard
  input to an `InputSource` behind the `input-keyboard` feature.
- Implement context resolution for `Navigate` and update keyboard bindings to
  §9 (arrows navigate, PgUp/PgDn change channel, Enter selects).
- Introduce the `Surface` abstraction and confine all `winit`/`glutin` code to
  one platform module in `marathon-desktop`.
- "Keeps going": an item that fails to load or play is skipped with an
  `Error` event, rather than stopping the channel.

**Complete when:**
- [auto] `Action` and `Event` live in `marathon-api`; a round-trip serialization
  test covers every variant and asserts the JSON shape for at least
  `channel_up`, `go_to_channel`, and `navigate`.
- [auto] Variants the client doesn't handle yet (e.g. `Standby`, `Wake`) are
  logged and ignored, never panic.
- [auto] Two mock `InputSource`s running concurrently both deliver actions to
  the bus, and stopping one leaves the other working.
- [auto] `Navigate` resolution is unit tested: with no overlay, Up/Down change
  channel and Left/Right seek; with the guide state open, they move the
  selection.
- [auto] Keyboard mapping test updated to the §9 bindings.
- [auto] A CI check confirms `marathon-client` has no `winit`, `glutin`, or
  `gilrs` dependency (`cargo tree`), and that `winit`/`glutin` are referenced
  only inside `marathon-desktop`'s platform module (a grep script).
- [auto] Tuner test with a mock `Player` that fails to load: the channel skips
  to the next item and emits `Error`. After a configurable number of
  consecutive failures (default 5) it stops retrying and surfaces a message
  instead of looping forever.
- [manual] Every M3 manual criterion still passes (regression check).
- [manual] Renaming or deleting a file in the test library mid-channel causes a
  skip, not a stall.

### M4 — Embedded mode

`marathon-desktop --embedded --config <path>` runs the server in-process.

**Complete when:**
- [auto] An integration test starts the embedded server, resolves its
  OS-assigned port, and makes a successful API call.
- [auto] Embedded server binds only to `127.0.0.1`.
- [manual] Every M3 manual criterion passes with no separate `marathond`
  running.
- [manual] Quitting the app shuts the embedded server down cleanly (no orphan
  process, no lingering port, SQLite not left locked).
- [manual] `--server http://host:7878` still works against a standalone
  `marathond`, and the two modes share no state unless pointed at the same
  `data_dir`.

### M5 — Overlay and gamepad

egui overlay with channel banner and guide, eased fades, cursor hiding,
`gilrs` input.

**Complete when:**
- [auto] `Action` mapping test covers every gamepad binding in §9.
- [auto] Fade timing logic (opacity as a function of elapsed time) is unit
  tested independent of rendering.
- [manual] The channel banner appears the instant a switch begins, before the
  new video loads, and shows number, channel name, item title, and progress.
- [manual] Fades are visibly smooth at the display's full refresh rate
  (check on a 120Hz+ display) with no hitching while video plays underneath.
- [manual] Video playback does not stutter or drop frames while the overlay
  animates (check mpv's dropped-frame count in the log).
- [manual] With video playing and no overlay visible, the app's CPU usage is
  close to plain `mpv` playing the same file (the UI is not redrawing
  needlessly).
- [manual] The guide lists every channel with its current item, and selecting
  one tunes to it.
- [manual] A controller can perform every action the keyboard can; plugging
  and unplugging the controller mid-session works without restart.
- [manual] The mouse cursor hides after inactivity and reappears on movement.

### M6 — Remote control and events

Client WebSocket control channel, action relay, and event stream, as in §8 and
§9 "Input and control". This is the extension surface everything else
(home automation, AI agents, phone remotes) will build on.

**Complete when:**
- [auto] A client registers over `/clients/connect` and reconnects with backoff
  after a server restart, without user intervention.
- [auto] `POST /clients/{id}/actions` delivers the `Action` to that client's
  action bus (integration test with a headless client and a mock `Player`).
- [auto] `default` targets the most recently active client; an unknown client
  id returns `404`; a malformed action returns `400` with a useful message.
- [auto] `GET /events` delivers `ChannelChanged` and `NowPlaying` within one
  second of the change.
- [auto] Action and event routes require the bearer token when one is
  configured.
- [auto] Every `Action` and `Event` variant appears in `openapi.json` with its
  JSON shape, and a round-trip serialization test covers each variant.
- [auto] Every action the keyboard can trigger is also reachable via the API
  (a test enumerates `Action` variants against the relay).
- [manual] `curl -X POST .../clients/default/actions -d '{"action":"channel_up"}'`
  changes channel on a running desktop client.
- [manual] Interleaving keyboard and HTTP actions rapidly never leaves the UI
  or Tuner in a stuck state.
- [manual] `examples/` contains a working shell script that sends actions and
  one that tails `/events`.

### M7 — HDMI-CEC input

`marathon-input-cec` via libcec, behind the `input-cec` feature, and enabled
at runtime with `marathon-desktop --cec`. Develop on a Raspberry Pi (native
CEC) or a desktop with a Pulse-Eight USB adapter.

Behavior follows the product principle: Marathon is a polite guest on input 4.

- Registers as a playback device with OSD name "Marathon" (`--cec-name`).
- **Never requests active source on its own** at startup or wake
  (`--cec-claim-on-start` is off by default), so it never pulls the TV away
  from input 1.
- When the TV switches to Marathon's input, resume playback (on by default;
  `--cec-no-resume` turns it off). When the TV switches away or enters
  standby, pause, report progress, and emit `Standby`. These reach the
  client as `Action::Standby`/`Action::Wake`; `Wake` resumes only if
  `Standby` was what paused it, and anything that starts playback (play,
  tune, skip) also ends standby.
- Never sends standby or power-on to the TV unless configured to (only
  `--cec-claim-on-start` can turn it on). libcec's own defaults (waking the
  TV, powering devices off, holding Stop back as a combo key) are switched
  off.
- Remote keys map to `Action`s: D-pad → `Navigate`, OK → `Select`,
  Back/Return/Exit → `Back`, Channel up/down, digits (shared channel-number
  entry with the keyboard), play/pause (stop pauses), rewind/fast forward
  seek ∓10s, skip forward/back → next/previous item, and Info/Guide (also
  Menu and Channel list) where the TV forwards them. Colour buttons are
  user-mappable (`--cec-button red=ACTION`). Only seeking repeats when held.
- If the adapter is missing or the connection is lost, playback carries on
  and the adapter is retried every 5s.

**Complete when:**
- [auto] CEC key code → `Action` mapping is unit tested without hardware.
- [auto] Lifecycle logic (switched to us, switched away, TV standby) is tested
  against a mock CEC adapter.
- [auto] The crate builds and its tests run in CI without libcec hardware;
  `marathon-desktop` builds with and without the `input-cec` feature.
- [manual] Marathon appears as "Marathon" in the TV's input or device list.
- [manual] Turning the TV on with Marathon running does **not** switch the TV
  away from whatever input it was on.
- [manual] Switching the TV to Marathon's input resumes playback, and switching
  away pauses it, on any TV that reports the routing change.
- [manual] TV standby pauses playback and the channel resumes at the right
  position afterward.
- [manual] The TV remote's D-pad, OK, Back, channel, and play/pause buttons all
  control Marathon, including navigating the guide.
- [manual] Unplugging the HDMI cable or CEC adapter does not crash the client,
  and CEC recovers when it's reconnected.

### M8 — Jellyfin source

Catalog from the Jellyfin API (shows, seasons, episodes, durations); the
server proxies streams with `Range` pass-through.

As built: libraries come from `/Library/VirtualFolders` and their videos from
paged `/Items` (episodes, movies, videos, music videos; not virtual
"missing" episodes). Item paths are `<library name>/<path within the
library's folder>` (or `Series/Season N/Name` when Jellyfin reports no
file), and show/season/episode/title come from Jellyfin's metadata, not file
names. Jellyfin's durations are authoritative over client reports. Streams
proxy `/Videos/{id}/stream?static=true` (the original file), passing range
and conditional headers both ways; an unreachable Jellyfin is a `502` with
error code `upstream`. The API key travels only in the `Authorization`
header. Jellyfin's external subtitle files are not imported (embedded
subtitles play as usual).

**Complete when:**
- [auto] Jellyfin client tests run against recorded or mocked API responses
  (no live server required in CI).
- [auto] Proxied streams return correct `206`/`Content-Range` responses for
  range requests, verified against a mock upstream.
- [auto] Durations from Jellyfin populate `items.duration_ms` without waiting
  for a client report.
- [auto] Jellyfin credentials come from config and never appear in logs or API
  responses.
- [manual] A channel built from a real Jellyfin library plays, seeks, resumes,
  and advances exactly like a filesystem channel.
- [manual] Jellyfin being unreachable produces a clear error in the client
  rather than a hang, and filesystem channels keep working.
- [manual] Rescanning picks up episodes added in Jellyfin.

### M9 — macOS

Desktop client builds and runs on macOS against Homebrew libmpv.

**Complete when:**
- [auto] CI builds and tests the workspace on macOS (Apple Silicon runner).
- [auto] A script produces a `.app` bundle with libmpv and its dependencies
  bundled and their paths rewritten, so it runs on a Mac without Homebrew.
- [manual] Every M3, M4, M5, and M6 manual criterion passes on macOS.
- [manual] HiDPI: video and overlay render at native resolution on a Retina
  display, not upscaled or quarter-sized.
- [manual] Fullscreen uses native macOS fullscreen and behaves correctly
  across Spaces and a second display.
- [manual] Hardware decode is active (VideoToolbox, confirmed via
  `hwdec-current`).
- [manual] The bundle launches from Finder (after the usual unsigned-app
  approval) with no terminal.

### M10 — Android client

Kotlin + Jetpack Compose (Compose for TV for the 10-foot UI), libmpv from the
mpv-android build, API client generated from `openapi.json`. Gets its own
planning doc before implementation starts: [`docs/ANDROID.md`](docs/ANDROID.md).

As built: `android/` is a Gradle project with three modules. `:api` is
generated from `android/api/openapi.json` (a snapshot of `marathond
--print-openapi`), except `Action`/`Event`. The generator flattens their
`oneOf`, so they're hand-written in `:core` and checked against JSON
fixtures the Rust side writes. `:core` is a pure-JVM port of
`marathon-client` (Tuner, navigation, digits, overlay cues and fades, the
control channel), and its Tuner tests are the Rust ones by name
(`scripts/check-tuner-parity.sh`). `:app` plays through libmpv from
`dev.jdtech.mpv:libmpv` (a Maven Central build of mpv-android's
libraries). Its overlay is plain Compose rather than Compose for TV,
because it's display-only, like the desktop's. Going to the background is
`Standby`, and coming back is `Wake`. JDK 25, compileSdk 37, minSdk 26.

**Complete when:**
- [auto] The Kotlin API client is generated from the server's `openapi.json` by
  a script, and regenerating it after a server change is one command.
- [auto] The ported Tuner state machine passes the same scenarios as the Rust
  version (tune, resume rewind, advance on end, report-before-switch, finished
  threshold).
- [auto] A Gradle build produces an installable APK in CI.
- [manual] On an Android TV device, a remote's D-pad and channel buttons drive
  every action in §9.
- [manual] On an Android phone, touch controls provide the same actions.
- [manual] Channel switching, resume, and auto-advance pass the M3 manual
  criteria against a networked `marathond`.
- [manual] The Android client registers over `/clients/connect` and responds
  to relayed actions exactly as the desktop client does (M6 criteria).
- [manual] A file Android's native player can't decode (e.g. 10-bit HEVC with
  PGS subtitles) plays correctly with subtitles.
- [manual] Watching a channel on desktop, then tuning to it on Android, resumes
  at the same item and position (and vice versa).
- [manual] Backgrounding the app pauses playback and reports progress; returning
  resumes.

### M11 — Nested channels

Channels can contain other channels as entries, alongside ordinary path
selectors. A parent channel's rule picks an entry; if the entry is a child
channel, the server resolves it to that child's current item. Example: a
"Video Essayists" channel that rotates between the "Hbomberguy",
"Contrapoints", and "Folding Ideas" channels plus a misc-essays folder.

Config:

    [[channel]]
    id = "essayists"
    number = 10
    name = "Video Essayists"
    items = [
      { channel = "hbomberguy" },
      { channel = "contrapoints" },
      { channel = "folding-ideas" },
      { source = "nas", path = "YouTube/Misc Essays", recursive = true },
    ]
    rule = { kind = "shuffled" }
    state = "shared"   # or "independent"

    [[channel]]
    id = "contrapoints"
    name = "Contrapoints"
    hidden = true      # excluded from guide and channel up/down; still a valid child
    items = [{ source = "nas", path = "YouTube/Contrapoints" }]
    rule = { kind = "ordered" }

Semantics:
- **Entries.** A channel's entries are items and/or child channel references.
  `marathon-rules` stays generic: it picks an entry and returns a cursor, and
  does not know whether an entry is an item or a channel. Resolution of child
  channels to items happens in `marathon-server`.
- **`state = "shared"` (default).** The parent delegates to the child: the
  parent's `now` is the child's `now`, progress updates the child's
  `channel_state`, and when the item ends or is skipped the child advances and
  the parent's rule then picks the next entry. Watching through the parent or
  directly on the child is the same playback position. Resuming a child that
  was left mid-item resumes mid-item.
- **`state = "independent"`.** The parent keeps its own cursor and position per
  child (stored in the parent's state). The child channel's own state is never
  read or written.
- **`weighted` rule.** New rule kind for choosing among entries:
  `{ kind = "weighted", by = "manual" | "item_count" | "duration" }`, with
  optional per-entry `weight = N` for `manual`. Selection is seeded and
  deterministic like the other rules, and avoids picking the same entry twice
  in a row when there are 2+ entries.
- **Validation.** Config load rejects cycles (a channel that contains itself
  directly or transitively), references to unknown channel ids, and nesting
  deeper than a fixed limit (default 8), each with a clear error naming the
  channels involved.
- **Keeps going.** A child with no playable items is skipped and an `Error`
  event emitted; the M3.5 consecutive-failure cap applies across the whole
  resolution chain, so a parent whose children are all empty stops rather
  than looping.
- **Hidden channels.** `hidden = true` channels are excluded from the guide,
  `ChannelUp`/`ChannelDown`, and `GoToChannel(number)`, but remain reachable by
  `GoToChannelId` and the API.
- **Visibility of the chain.** `now`, `NowPlaying`, and `ChannelChanged`
  include the resolution path (e.g. `["essayists", "contrapoints"]`). The
  banner and guide show it as "Video Essayists · Contrapoints: Envy". Events
  record both the channel that resolved the item and the channel the viewer
  was tuned to.
- **Offline planning.** Planning N items or N hours ahead for a parent steps
  copies of the parent's and children's cursors together, producing the same
  sequence live playback would.

**Complete when:**
- [auto] `marathon-rules` has no knowledge of channels; existing rule property
  tests pass unchanged with entries that represent child channels.
- [auto] `weighted` property tests: over many picks, selection frequency is
  within tolerance of the configured weights; no immediate repeats with 2+
  entries; same seed gives the same sequence; cursor round-trips through JSON.
- [auto] Config validation tests: direct cycle, indirect cycle (A→B→C→A),
  unknown child id, and over-depth nesting are each rejected with an error
  naming the offending channels; a valid diamond (two parents sharing a child)
  is accepted.
- [auto] Shared-state test: playing an item through the parent advances the
  child's `channel_state`; then tuning directly to the child shows the same
  item and position, and vice versa.
- [auto] Shared-state skip test: `NextItem` on the parent advances the child
  past the skipped item and lets the parent's rule pick the next entry.
- [auto] Independent-state test: playing through the parent never changes the
  child's `channel_state`; the parent's per-child positions survive restart.
- [auto] Mixed entries: a parent with child channels and a path selector picks
  from both according to its rule.
- [auto] Empty-child test: a child with zero playable items is skipped with an
  `Error` event; a parent whose children are all empty stops after the failure
  cap.
- [auto] Hidden channels are absent from `GET /channels` guide ordering and
  `ChannelUp`/`ChannelDown`/`GoToChannel`, but `GoToChannelId` reaches them.
- [auto] `now`, `NowPlaying`, `ChannelChanged`, and history include the
  resolution path; OpenAPI documents the new fields.
- [auto] Offline plan test: planning a parent ahead and then playing it live
  produces the identical item sequence.
- [auto] `idempotent advance` still holds through the parent: two `advance`
  calls with the same `from_item_id` on a parent advance once.
- [manual] A "Video Essayists"-style channel in the test library rotates
  between child channels as its rule dictates, and the banner shows
  "Parent · Child: Title".
- [manual] Watching a child through the parent, quitting, and tuning to the
  child directly resumes at the right item and position (shared state).
- [manual] Hidden child channels don't appear in the guide or when flipping
  channels.
- [manual] An invalid config (e.g. a cycle) fails at startup with a message a
  user can act on, rather than a panic or a hang.

As built: child channel entries reach the rules engine as items with ID
`channel:<id>` and path `channels/<id>`, so `ordered` plays children in
order of channel ID (`listed` plays them where the config lists them), and
grouping by folder puts them in one group. A path
selector's entries are its individual items (its `weight` applies to each);
to weigh a folder as one entry, make it a hidden child channel. `previous`
undoes `advance`: the parent steps back, and if it lands on a child, the
child steps back too. Resolution lives in `marathon-server`'s `nested`
module, over preloaded data with no database access, so `now`'s `next`,
plans, and live requests all run the same code; a state created while
resolving a parent gets a seed derived from the parent's, so plans predict
it. Independent parents store their children's states by address
(`child`, `child>grandchild`) in `channel_state.children_json`. The server
skips at most 5 empty children per request (the client's failure cap) and
reports each skip in `Now.warnings`, which clients emit as `Error` events.
A hidden channel may omit `number`; the API reports it as `0`.

### M12 — Audio-only mode

Background radio on Android: listen to a channel with the phone in a pocket
and the screen off, using a fraction of the data video needs.

The server gains an optional `[audio]` table (`ffmpeg`, `ffprobe`,
`bitrate_kbps` default 96, `max_streams` default 4). At startup it checks
that ffmpeg runs; if not, audio is disabled with a warning and the server
starts anyway. `GET /audio/{item_id}?start_ms=N` runs ffmpeg on the item
(the file, or the Jellyfin stream URL) from `N`, keeping only the first
audio track, downmixed to stereo Opus in Ogg, and streams ffmpeg's output.
The process is killed when the client disconnects; more than `max_streams`
at once get `503`. `now` and its `next` gain `audio_url` (absent when audio
is disabled), and filesystem items with no duration are probed with ffprobe
once (§2), because the client cannot learn one from a pipe.

The Android client gets an "Audio only" toggle. In audio mode the player
loads `audio_url` with `vid=no`, offsets positions by the start it asked
for, seeks by reloading, and reconnects once if a long pause dropped the
stream. With audio-only on, leaving the app does not mean standby: a
foreground `mediaPlayback` service keeps the session alive, with a
MediaSession and notification whose buttons are channel down, play/pause,
and channel up. Unplugging headphones pauses. The Tuner is unchanged apart
from passing `audio_url` through.

**Complete when:**
- [auto] `GET /audio/{id}` returns `200 audio/ogg` with an Ogg Opus body for
  a test-library item; `start_ms` gives a shorter stream; an unknown item is
  `404`; disabled audio and exceeding `max_streams` are `503`.
- [auto] Dropping an audio response kills its ffmpeg process.
- [auto] With audio enabled, `now` for an item without a duration fills it
  in by probing, and probes each item only once.
- [auto] `now` and `next` carry `audio_url` exactly when audio is enabled;
  OpenAPI documents the field and the Kotlin client is regenerated.
- [auto] The Android player's offset and seek arithmetic is unit tested.
- [manual] Turning audio-only on while watching continues the audio from the
  same point, at roughly the configured bitrate.
- [manual] With the phone locked, audio continues; the lock screen shows the
  channel and title, and its buttons change channel and pause.
- [manual] An item that ends in the background advances the channel.
- [manual] Pausing for several minutes and resuming continues from the same
  spot without skipping the item.
- [manual] Unplugging headphones pauses.
- [manual] Turning audio-only off brings the video back at the current
  position.

### M13 — Live transcoding

Quality profiles for every client. A client says what it can decode, measures
its link, and picks a profile; the server either streams the original file
(as today) or transcodes it live. Audio-only mode (M12) moves onto the same
pipeline. M14 reuses the pipeline for offline downloads, and a web/iPad client
can use the HLS output unchanged.

**Output: HLS with a full-timeline VOD playlist.**
`GET /transcode/{item_id}/{profile}/index.m3u8` is generated without running
ffmpeg: `#EXT-X-PLAYLIST-TYPE:VOD`, fixed 6 s segments covering the item's
whole probed duration, then `#EXT-X-ENDLIST`. Segment URIs carry a session ID
(`?s=`) minted with the playlist. `GET /transcode/{item_id}/{profile}/{n}.ts?s=`
serves segment `n`: if the session's ffmpeg has written it, serve it; if it is
about to be (within ~30 s of encoding), wait; otherwise restart ffmpeg at
`n × 6 s` with `-start_number n` and keyframes forced every 6 s, so segment
boundaries are identical across restarts.

The player therefore sees the item's real timeline and duration. `start_ms`,
positions, the finished threshold and `seek_relative` behave as with
`/stream`, and neither the Tuner, the `Player` trait, nor progress reporting
changes (§2, decision 3: the server owns the complexity). A session that
expires while paused costs nothing: the next segment request starts a new
encoder. Segments are MPEG-TS because M13 emits only H.264 + AAC and TS has no
init segment to keep consistent across restarts (§12).

Sessions: ffmpeg is throttled with its own `-readrate 1
-readrate_initial_burst 60` (ffmpeg 6.1 or newer, checked at startup) rather
than SIGSTOP. A session is killed after `idle_timeout_s` (default 120) with no
requests, and segments more than 5 minutes behind the newest one requested are
deleted. `data_dir/transcode/` is wiped at startup. At most `max_sessions`
(default 3) run at once; when that is full, `now` falls back to the direct
stream and adds a `warnings` entry instead of handing out a URL that would
fail.

**Media probing.** `items.media_json` (§7) holds one ffprobe result: container,
duration, overall bitrate, the video stream (codec, profile, bit depth, size,
fps, HDR transfer), audio tracks (codec, channels, language, default flag) and
subtitle tracks (codec, language, text or image). It is probed lazily, when a
`now` or `next` needs a decision (as M12 does for durations), cached, and
cleared when a scan sees a new size or mtime. Jellyfin items are probed
through the proxied stream URL. This replaces M12's duration-only probe, and
durations come from it.

**Encoders.** At startup, like M12's ffmpeg check, `[transcode] hardware =
"auto"` tries each encoder with a one-second `lavfi` test encode, in this
order: `h264_nvenc`, `h264_qsv`, `h264_vaapi`, `h264_videotoolbox`, `libx264`,
`libopenh264`. The first that works is used and logged; `hardware` can also
name one. **Software x264 is a first-class path, not a fallback:** a server's
GPU may be too old for its ffmpeg's hardware encoder (a Kepler-era NVIDIA
card, say), and a modern many-core CPU encodes several 1080p streams in
real time. Hardware encoders only encode: decoding and scaling stay on the
CPU, with frames uploaded to the encoder (`hwupload` for VAAPI/QSV), because
GPU filters (`scale_cuda`, `scale_vaapi`) vary too much between GPUs and
drivers to rely on. HDR (PQ/HLG) sources going to 8-bit H.264 are tone-mapped
**after downscaling**, so the costly float conversion runs on the output's
pixels rather than a 4K source's, with the first of `tonemap_opencl`,
`libplacebo`, or software `zscale`+`tonemap` that works; if none does, HDR
items are transcoded unmapped and the server warns. Packaging: the Docker
image needs the NVIDIA container toolkit for NVENC; Fedora's `ffmpeg-free`
may lack NVENC (check `ffmpeg -encoders`; RPM Fusion's build has it); the Nix
module takes an ffmpeg with NVENC.

**Falling behind.** A session reads ffmpeg's `-progress` output; if the
encode runs slower than real time for a while the server logs a warning, and
`auto` plans the next item one rung lower. Software encoders use `-preset
veryfast` with a bounded thread count, so one session cannot take the whole
CPU.

**Profiles.** The default ladder (overridable with `[[transcode.profile]]`) is
`original`, `auto`, `1080p` (8 Mbit/s), `720p` (4), `720p-low` (2), `480p`
(1), `360p` (0.5), and `audio` (AAC stereo, 128 kbit/s, which replaces M12's
Opus). `original` is today's `/stream`.

**Capabilities.** A client reports `{video: [{codec, max_height, ten_bit}],
audio_codecs, containers, max_audio_channels, hls, screen_height}`. Desktop
reports a broad list (libmpv decodes nearly anything). Android reads hardware
decode limits from `MediaCodecList` and caps software decoding at 1080p.

**Bandwidth test.** `GET /bandwidth?bytes=N` returns N incompressible bytes
with `Cache-Control: no-store`. The client doubles N from 256 KiB until one
transfer takes at least 1 s (capped at 32 MiB) and reports that throughput.
The algorithm lives in `marathon-client` and in `:core`, tested with a fake
clock and transport.

**Per-client settings.** `PUT /clients/{id}/playback {capabilities, profile,
measured_kbps}` and `GET` for the same, stored in `client_playback` (§7) so
they survive restarts. `now`, `advance` and `previous` already know the
caller's client ID, so the calls the Tuner makes do not change. A client with
no stored settings gets `original`: M12 behaviour. `POST /playback/profiles
{capabilities, measured_kbps?}` returns `[ProfileOption {id, name, kind,
video_kbps, max_height, fits_bandwidth, recommended}]` for a picker; `auto`
is recommended when there is a measurement.

**Decision.** A pure function, `decide(media, caps, profile, budget) -> Direct
| Transcode(rung)`, with table-driven tests:
- `original` is always direct.
- `auto` sets the budget to `measured × auto_headroom` (0.6). It is direct if
  the item's codecs fit the client and its bitrate fits the budget; otherwise
  it transcodes to the highest rung that fits the budget and is no taller than
  the source or the screen.
- A fixed rung is direct when the source is already compatible and smaller. It
  never upscales.
- If transcoding is unavailable, the item is direct and `warnings` says why.

`now` and `next` gain `stream: StreamInfo {kind, profile, summary}`, e.g.
"Transcoding · 720p · 4 Mbps", for the info overlay. `stream_url` points at
`/stream` or the playlist.

**Subtitles.** Sidecar subtitles are unchanged. When an item is transcoded,
embedded text tracks are listed in `now.subtitles` as
`/subtitles/{item}/embedded/{n}`, extracted to WebVTT on first request and
cached in `data_dir`. Embedded image subtitles (PGS, VobSub) are not carried
when transcoding (`docs/TODO.md`; burn-in comes later); Original keeps them.
Audio is the default-flagged track, else the first, as stereo AAC.

**Audio-only.** `audio_url` becomes `/transcode/{item}/audio/index.m3u8`: full
timeline, AAC in TS. `GET /audio/{id}` and the piped path in `audio.rs` are
removed. `[audio]` stays for one release as a deprecated alias (`enabled`,
`ffmpeg`, `ffprobe` map to `[transcode]`, `bitrate_kbps` to the `audio`
profile) and logs a warning. Android's audio mode drops `AudioStream.kt`'s
offset and seek-by-reload arithmetic (the player now seeks and reports
positions natively) and keeps the foreground service, MediaSession, and
headphone pause.

**Clients.** Desktop gets `--quality auto|original|<id>` (and a config key):
it runs the bandwidth test at startup unless the profile is `original`, `PUT`s
its settings, and shows `StreamInfo.summary` in the info overlay. Android gets
a Quality screen listing the server's options with a "Recommended" badge, a
separate choice for Wi-Fi and cellular (default Auto on both), and re-measures
and `PUT`s on a network change. The Kotlin client is regenerated.

```toml
[transcode]
# enabled = true          # default: on if ffmpeg works
# ffmpeg = "ffmpeg"
# ffprobe = "ffprobe"
# hardware = "auto"       # nvenc | qsv | vaapi | videotoolbox | software
# vaapi_device = "/dev/dri/renderD128"
# max_sessions = 3
# segment_seconds = 6
# idle_timeout_s = 120
# auto_headroom_percent = 60
# cache_dir = "<data_dir>/transcode"   # a tmpfs works well for this
```

**Build order** (each step its own commit or PR):
0. **Spike.** Hand-written ffmpeg commands behind a throwaway route. Check
   that desktop mpv, Android mpv and iPad Safari play the VOD playlist from an
   offset, seek into segments not yet encoded (a restart), and send the
   `Authorization` header on segment requests (mpv `http-header-fields`).
   *Fallback if mpv's HLS seeking misbehaves:* start-offset sessions like M12,
   with the client adding the offset. Record the result here.
1. Media probe and `media_json`, replacing duration probing.
2. Encoder and tone-mapping detection; `[transcode]` config with the `[audio]`
   alias.
3. Profiles, `decide`, `/playback/profiles`, `/bandwidth`.
4. Sessions and the HLS routes.
5. `client_playback`, the `playback` routes, `now` integration, `StreamInfo`,
   OpenAPI, Kotlin regeneration.
6. Embedded text subtitle extraction.
7. Audio-only migration (server, then Android).
8. Desktop quality flag and bandwidth test; Android Quality screen and
   network-change handling.

**Status.** Build steps 1–5 are done: media probing, encoder detection,
profiles and `decide`, `/bandwidth` and `/playback/profiles`, the HLS sessions
and `/transcode` routes, stored client settings, and `now`/`advance`/`previous`
choosing a stream with `stream` and `warnings`. Not yet: the spike's Android and
iPad checks (desktop mpv, including a mid-file start and live seeking, has been
checked by hand), embedded text subtitles (step 6; **until then a transcoded
stream drops the file's embedded subtitles**), moving audio-only onto the
pipeline (7), and the desktop and Android quality UI (8). Two things changed
from the text above while building: a session is created by the first segment
request that carries its ID, not by the playlist (mpv's youtube-dl hook fetches
a playlist twice, which used up `max_sessions` before any video played), and
transcoding is off unless ffprobe runs as well as ffmpeg.

**Complete when:**
- [auto] The playlist has the right segment count and durations for a probed
  item; an unknown item or profile is `404`; disabled transcoding is `503`.
- [auto] Segment `0` of a test-library item is MPEG-TS with H.264 + AAC
  (checked with ffprobe). A request far ahead restarts the encoder and returns
  segment `n` with timestamps near `n × 6 s`.
- [auto] Dropping a session, or idling past `idle_timeout_s`, kills ffmpeg and
  removes its directory. `max_sessions` is enforced and `now` falls back to
  direct with a warning.
- [auto] `decide` passes a table covering: original, auto under and over
  budget, incompatible codec, 10-bit, HDR, no upscaling, transcoding
  unavailable.
- [auto] The bandwidth algorithm is tested in Rust and Kotlin against a fake
  transport.
- [auto] `client_playback` round-trips. A client without settings gets
  `/stream` URLs (M12 regression). `now` and `next` carry `StreamInfo`.
  OpenAPI documents it and the Kotlin client is regenerated.
- [auto] The media probe runs once per item and is invalidated by a changed
  size or mtime.
- [auto] Encoder detection falls back to software when hardware fails, and
  turns transcoding off, with the server still starting, when ffmpeg is
  missing.
- [auto] The `audio` profile yields AAC TS segments; the `[audio]` alias maps
  and warns.
- [manual] On the real server, `auto` over a throttled link (`tc`, or Android
  on cellular) picks a lower rung and plays without stalling; the log shows
  which encoder was chosen.
- [manual] On the real server, a 1080p software transcode runs at 1× speed or
  better with three sessions at once, and a 4K HDR item transcoded to 720p
  keeps up (the `-progress` speed stays at or above 1.0).
- [manual] Tune-in resumes at the right spot under transcoding; channel
  up/down, ±30 s seeks and auto-advance behave as with Original.
- [manual] An HDR10 item transcoded to 720p looks right, not washed out.
- [manual] Switching Android between Wi-Fi and cellular changes the profile for
  the next item.
- [manual] Embedded text subtitles show under transcoding.
- [manual] M12's manual audio criteria all pass on the new audio path.
- [manual] iPad Safari plays the playlist URL (with a token query parameter
  or open auth).

### M14 — Offline downloads (outline only; designed in detail later)

`POST /downloads {item_id, profile}` queues a job that renders through the same
ffmpeg argument builder as M13's sessions into `data_dir/downloads/*.mp4`
(faststart). Jobs run one at a time, below live sessions in priority, with a
disk quota and expiry. `GET /downloads/{id}` reports status and
`GET /downloads/{id}/file` serves the file with `Range`. Clients offer
"download N hours of this channel" from `/channels/{id}/plan`, play downloads
with the Tuner over a local queue, and queue progress and advance events to
replay on reconnect (`advance` is already idempotent). This turns §2's
"offline-first sync is a non-goal" into a limited offline mode for downloaded
channels only. **M13 constraint:** one ffmpeg argument builder serves both HLS
sessions and file jobs.

### M15 — Windows

Desktop client builds and runs on Windows 10+ (x86_64, MSVC) against a bundled
libmpv, shipped as a portable zip. No rewrite: the same winit/glutin/egui
code, plus a Windows way to link libmpv, console handling, and packaging.
HDMI-CEC is not built for Windows.

**Complete when:**
- [auto] CI builds, lints, and tests the workspace on Windows (GitHub only).
- [auto] CI builds the portable zip (`packaging/windows/build.ps1`) and starts
  the unpacked `marathon-desktop.exe --version`, and every release carries it.
- [manual] Every M3, M4, M5, and M6 manual criterion passes on Windows.
- [manual] Hardware decode is active (`hwdec-current` is a D3D11/DXVA/NVDEC
  decoder, not `no`).
- [manual] HiDPI: video and overlay render at native resolution at 150% and
  200% scaling.
- [manual] Double-clicking the exe opens no console; with no reachable server
  the reason is in `%LOCALAPPDATA%\marathon\marathon-desktop.log`. Started
  from a terminal, logs and `--help` appear there.
- [manual] The exe shows Marathon's icon; an Xbox controller drives the guide.

### After the MVP (not now)

Example adapters over the M6 API, each a separate small program: a phone
remote web page, an MCP server for AI agents, a Home Assistant integration,
an MQTT bridge. Also: native SMB/NFS sources (for servers that cannot mount
shares, e.g. the appliance), embedded server on Android via `cargo-ndk`, a
libinput `InputSource` and DRM/KMS `Surface` for the appliance (§13), optional
loudness normalization across items (background TV should not jump in volume
between episodes), a sleep timer, mDNS discovery, stats views, search, a
channel editor UI, multiple profiles, content fingerprinting to survive file
moves, HEVC output, a multi-variant master playlist (adaptive bitrate), remuxing
without re-encoding (for a web client), burning in PGS subtitles, and reading
Jellyfin's own stream metadata instead of running ffprobe.

---

## 11. Non-goals for the MVP

No video transcoding until M13 (M12's audio-only streams are the one exception). No multi-user or accounts (a single bearer token at most). No
native SMB/NFS. No YouTube integration. No EPG with times. No phone remote UI
(the action API exists; front-ends for it come later). No in-process plugin
system. Windows support waits until M15 (keep code portable until then).

---

## 12. Open decisions (defaults chosen)

| Decision | Default | Revisit when |
|---|---|---|
| Overlay UI toolkit | egui | If the 10-foot look needs more than egui gives easily; the overlay is isolated so it can be swapped for a custom GL renderer or another toolkit |
| libmpv bindings | Decided in M3: hand-written declarations in `marathon-mpv` (no `bindgen`, so no libclang). `libmpv2` was LGPL-2.1, panicked inside FFI callbacks, and allocated per frame; the needed surface is ~20 functions | If the needed surface grows a lot |
| Progress report interval | 5s | If DB growth matters |
| Finished threshold | `max(30s, 2%)` from end | After living with it; credits vary |
| Resume rewind | 5s | Personal taste |
| libcec bindings | Decided in M7: a C shim compiled against the installed libcec headers, so any libcec from 4.x works (Ubuntu 24.04 has 6, Fedora 44 has 7, Homebrew has 8). `cec-rs` is deprecated; Pulse-Eight's official `libcec` crate requires libcec 8, which distros and Raspberry Pi OS don't ship yet | When distros ship libcec 8: the official crate could replace the shim |
| CEC claims active source on start | Off | Never by default; it's input 4 |
| CEC resumes when TV switches to Marathon | On | If some TVs report routing changes unreliably |
| Transcode segment format | MPEG-TS, 6 s, H.264 + AAC only | Moving to fMP4 when HEVC output, or remuxing for a web client, arrives |
| Auto profile headroom | Use 60% of measured bandwidth (`auto_headroom_percent`; a whole percent because the config derives `Eq`) | After living with it on real links |
| Concurrent transcode sessions | 3 | When more than one household client transcodes at once |
| Project license | MIT OR Apache-2.0 | Before publishing |

---

## 13. Appliance direction (not in scope; shapes today's design)

The long-term goal is a small box that plugs into a TV and is controlled
entirely by the TV remote over HDMI-CEC. Planned path, modelled on LibreELEC:

1. **Kiosk recipe.** Stock minimal Debian, a systemd unit running the `cage`
   kiosk compositor with `marathon-desktop --embedded` inside it. No custom
   distro; documentation plus a setup script.
2. **Image builder.** A Buildroot-based build producing per-board images
   (generic x86_64 and Raspberry Pi first): systemd, read-only squashfs root,
   separate data partition, A/B updates (e.g. RAUC), boot splash from
   bootloader to first frame, no visible Linux.
3. **Bare-metal display.** A DRM/KMS `Surface` (GBM + EGL) and libinput
   `InputSource` replace cage, enabling refresh-rate matching, HDR output, and
   faster boot. Audio goes straight to HDMI via ALSA for bitstream passthrough.

What this requires of the MVP is already in the plan: pluggable input
(§9), winit kept at the edge (§9 render loop), CEC as an ordinary
`InputSource` (M7), and the "polite input 4" CEC defaults.
