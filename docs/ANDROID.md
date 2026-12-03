# Android client (M10) — design

PLAN.md §10 M10 asks for a Kotlin + Jetpack Compose Android client, using
Compose for TV for the 10-foot UI and libmpv from the mpv-android build, with an
API client generated from the server's `openapi.json`. It also asks for a planning
doc before implementation starts. This is that doc. PLAN.md stays the source
of truth for semantics (§1), the API (§8), and the client behaviour (§9). This
doc only covers how the Android client meets them.

The Android client is a **thin client** like the desktop one (PLAN.md §2
decision 3). It plays what the server says, reports what happened, draws the
overlay, and maps input to `Action`s. It does not embed the server. An embedded
server on Android via `cargo-ndk` is listed after the MVP.

---

## Toolchain

| What | Version | Notes |
|---|---|---|
| JDK | 25 (LTS) | Fedora 44 no longer packages 21. Gradle 9.1+ and AGP 9 run on 25. Bytecode targets 17 |
| Gradle | wrapper, pinned with `distributionSha256Sum` | `android/gradlew` |
| Android Gradle Plugin | 9.5 | AGP 9 has Kotlin support built in |
| Kotlin | 2.4 | Compose compiler plugin at the same version |
| compileSdk / targetSdk | 37 | |
| minSdk | 26 | The libmpv AAR's own minimum |
| libmpv | `dev.jdtech.mpv:libmpv` 1.0.0 (Maven Central, April 2026) | mpv-android's native libraries for all four ABIs plus a small `MPVLib` JNI wrapper. MIT wrapper; the bundled mpv/FFmpeg are GPL (see Licensing) |
| Compose | BOM 2026.09, Material 3 | One UI for phones and TVs; see "Why not Compose for TV" below |

Every version lives in `android/gradle/libs.versions.toml`. Check the current
release before bumping one, as CLAUDE.md asks for Rust crates.

### Setting up a Linux machine

The dev machine is Bazzite, an immutable Fedora variant, so the toolchain lives in
the `dev` distrobox. The SDK lives in the shared home directory, so the host can
use `adb` too.

```sh
# inside the distrobox
sudo dnf install java-25-openjdk-devel
# Download commandlinetools-linux-*_latest.zip from
# https://developer.android.com/studio#command-line-tools-only, check its
# SHA-256 against that page, and unpack it so that this path exists:
#   ~/Android/Sdk/cmdline-tools/latest/bin/sdkmanager
export ANDROID_HOME=$HOME/Android/Sdk   # e.g. in ~/.bashrc.d/android.sh
PATH=$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH
sdkmanager --licenses                    # read and accept them yourself
sdkmanager "platform-tools" "platforms;android-37.0" "build-tools;37.0.0"
```

`distrobox enter dev -- adb …` does not start a login shell, so `PATH` is not
set. Use `distrobox enter dev` and then run commands, or give the full path.

For emulators, add `"emulator"`, `"system-images;android-37.0;google_apis;x86_64"`,
and `"system-images;android-36;android-tv;x86_64"`, and create AVDs with
`avdmanager create avd`. **Known issue:** on the Bazzite dev machine (kernel 7.2,
emulator 37.2.13), the emulator's headless binary segfaults during boot, both
inside the distrobox and on the host. The windowed emulator hasn't been tested
from a desktop session yet. Real devices are the main target anyway.

To use a phone, turn on Developer options → Wireless debugging, then run
`adb pair <ip>:<pairing-port>` with the code it shows, and
`adb connect <ip>:<port>`. If pairing fails, connect once over USB on the host,
run `adb tcpip 5555`, then use `adb connect <ip>:5555`.

macOS: `brew install --cask temurin@25 android-commandlinetools`.

---

## Layout

```
android/                       Gradle project (Kotlin DSL, version catalog)
  settings.gradle.kts
  gradle/libs.versions.toml
  api/openapi.json             committed snapshot of the server's spec
  api/                         :api   JVM library, Kotlin client generated at build time
  core/                        :core  pure Kotlin/JVM: the marathon-client port
  app/                         :app   Android: mpv, Compose UI, input, lifecycle
scripts/gen-android-api.sh     refresh the snapshot and regenerate :api (one command)
scripts/check-tuner-parity.sh  every Rust Tuner scenario has a Kotlin twin
```

`:core` has no Android dependency, which mirrors `marathon-client`'s "no platform
code" rule. Its tests run on a plain JVM in seconds, with no device or
emulator. `:app` depends on both `:core` and `:api`.

---

## API client (`:api`)

- `marathond --print-openapi` prints the OpenAPI document and exits. It needs no
  config and starts no server.
- `scripts/gen-android-api.sh` writes that output to `android/api/openapi.json`
  and runs `./gradlew :api:openApiGenerate`. **Regenerating after a server change
  is that one command** (M10 criterion).
- The Gradle `org.openapi.generator` plugin generates into `build/`, so generated
  code is never committed. Only the snapshot is.
- CI fails if the snapshot is stale, i.e. if it differs from what `marathond
  --print-openapi` prints.
- `Action` and `Event` are internally tagged enums, so in OpenAPI they are
  `oneOf` + discriminator. OpenAPI generators handle that unevenly. `:core` defines
  them by hand as `@Serializable sealed interface`s with a class discriminator.
  To guarantee they match the Rust shapes, `crates/marathon-api/tests/control_fixtures.rs`
  writes every `Action::examples()` and `Event::examples()` value to
  `crates/marathon-api/tests/fixtures/control.json`, and fails if that file is
  stale. A `:core` test decodes and re-encodes every fixture and compares the
  JSON exactly.

---

## Tuner port (`:core`)

A direct port of `crates/marathon-client`, keeping the same names so the two
can be read side by side:

| Rust (`marathon-client`) | Kotlin (`:core`, package `marathon.core`) |
|---|---|
| `tuner.rs`: `Tuner`, `TunerConfig`, `Clock`, `Flow`, `State` | same |
| `player.rs`: `Player`, `LoadRequest`, `SubtitleTrack`, `PlayerEvent` | same |
| `api.rs`: `Api` | `Api` interface; `HttpApi` over OkHttp |
| `navigation.rs`, `digits.rs`, `ui.rs` (`UiEvent`, `Banner`, `Guide`) | same |
| `bus.rs`: action bus, `InputSource` | same, over a blocking queue |
| `remote.rs`: `Backoff`, `RemoteSource`, replay on reconnect | same, over OkHttp's WebSocket |
| `marathon-api` request/response types used by the client | `marathon.core.model`, `@Serializable` |

**Threading.** The Tuner stays synchronous and has a single owner, exactly as
in Rust. One dedicated thread (`TunerLoop`) owns it. It takes the next input from
one queue (actions from every `InputSource`, and `PlayerEvent`s) and wakes for
`Tuner.nextDeadline()`. `Api` calls block that thread, as the desktop's blocking
reqwest calls block its tuner thread. That keeps the port line-for-line and the
tests free of coroutines.

**Same scenarios.** `crates/marathon-client/src/tuner/tests.rs` is ported to
`core/src/test/kotlin/marathon/core/TunerTest.kt` with the same mock
`Player`/`Api`/clock design and **the same snake_case test names**.
`scripts/check-tuner-parity.sh` fails if any Rust test is missing from the
Kotlin file, unless it appears in the script's allowlist with a reason. This
makes "passes the same scenarios as the Rust version" checkable by machine.

---

## Playback (`:app`, `MpvPlayer`)

`MpvPlayer` implements `Player` using `dev.jdtech.mpv.MPVLib`:

- Options: `vo=gpu`, `gpu-context=android`, `hwdec=mediacodec-copy`,
  `keep-open=yes`, `keep-open-pause=no`. With `keep-open`, mpv stays on the
  last frame instead of unloading. It must not also pause there: on
  network streams the unpause sent with the next load was often lost, so the
  next item loaded paused on its first frame while the app thought it played.
  `http-header-fields` carries `Authorization: Bearer <token>` when a token
  is set.
- Video draws into a `SurfaceView` hosted by Compose (`AndroidView`). It is
  attached with `attachSurface`, and detached when the surface is destroyed.
- `MPVLib`'s event callback passes only the event ID, not `end-file`'s
  reason or playlist entry. So the latest load's fate is read from
  properties instead:
  - `FILE_LOADED` while mpv's `path` is the URL last loaded → `Started`.
  - `eof-reached` becoming true (with `keep-open`) → `Ended`.
  - `idle-active` becoming true while the latest load is pending or
    playing → `Failed`. mpv only goes idle when a file couldn't be opened,
    broke mid-play, or was stopped. Replacing a file never goes idle.
  - Events for replaced files are ignored. That honours the `Player`
    contract that `Ended`/`Failed` only ever refer to the latest file
    loaded, even when channel flipping replaces a file before mpv starts it.
- Position, duration, and pause state are cached from observed properties, so
  `positionMs()` never blocks on mpv.
- Sidecar subtitles are added with `sub-add <url> auto <title> <lang>` after
  `FILE_LOADED`. Bitmap subtitles (PGS) render inside mpv, which is the reason
  to use mpv instead of ExoPlayer.
- mpv callbacks only post to the tuner's queue. They never call into the Tuner.

---

## UI (`:app`)

One `ComponentActivity`, fullscreen and immersive, with the screen kept on
while it is in front.
The Watch screen is landscape (`sensorLandscape`, so either way up); Setup
follows the device, since typing a URL is easier in portrait. Android 16+
ignores orientation requests on large screens, which is fine there.
In split screen or a free-form window the Watch screen drops the landscape
lock, so the window can be any shape the user drags it to; picture-in-picture
keeps it.

- **Setup screen:** server URL and optional token, stored in private
  `SharedPreferences`, with a Test button that calls `/health`. It shows on first launch, or when the
  server can't be reached at start. Discovery (mDNS) is listed after the MVP.
- **Watch screen:** the video, with the overlay on top:
  - **Channel banner:** number, name, `S03E14 · Title`, and a progress bar. It
    fades in over 150 ms, holds for 4 s, and fades out over 300 ms, eased. The
    timing is a pure function (`Fade`), ported from the desktop and unit tested
    (M5).
  - **Guide:** a vertical list of channels with what each is on, with the
    Tuner's highlight. It is driven entirely by `UiEvent`s, as on desktop, so
    the remote, keys, touch, and the HTTP API all move the same highlight.
  - Text is sized to be readable from across a room on a TV and from arm's
    length on a phone. Like the desktop, the overlay lays out in "points"
    that are 1/540 of the screen's height.
  - Error messages (`Event::Error`, unreachable server) show as a toast for
    6 s, as on desktop.

**Why not Compose for TV.** PLAN.md names Compose for TV (`androidx.tv`)
for the 10-foot UI. Its value is D-pad focus handling for interactive
TV screens. Marathon's overlay is display-only, like the desktop's egui
overlay: every key becomes an `Action` at the activity level, and the
Tuner moves the guide's highlight. So there's no focus to manage, and
plain Compose draws the same overlay on phones and TVs. The only focusable
screen is Setup, where standard Compose text fields work with a D-pad.

### Keys → `Action` (`KeyMapping`, unit tested)

| Key | Action |
|---|---|
| D-pad | `Navigate` (the Tuner resolves it in context, as on desktop) |
| D-pad centre, Enter | `Select` |
| Back, Escape | `Back` |
| Channel up/down, Page up/down | `ChannelUp` / `ChannelDown` |
| 0–9 | digit entry (shared `Digits`, commits on Enter/OK or after 1.5 s) |
| Play/pause, Space | `TogglePause` |
| Play / Pause / Stop | `Play` / `Pause` / `Pause` |
| Rewind / Fast-forward | `SeekRelative(∓10)` (repeats when held) |
| Next / Previous track, N / P | `NextItem` / `PreviousItem` |
| Info, I, Menu | `ShowInfo` |
| Guide, G | `ToggleGuide` |
| Captions, S | `ToggleSubtitles` |
| Game controller | As on desktop: A select, B back, shoulders channel, triggers next/previous item, Start pause, Y guide, X subtitles, Select info |

Only seeking repeats when held, as on desktop. Colour buttons are left
unmapped, and keys Marathon doesn't use (volume, Home) go to the system.

### Touch → `Action` (phone)

| Gesture | Action |
|---|---|
| Swipe up / down | `ChannelUp` / `ChannelDown`, unless it starts in the system's gesture strip at the top or bottom edge (going home, recent apps, notifications) |
| Double-tap right / left third | `SeekRelative(+10)` / `SeekRelative(-10)` |
| Double-tap the middle | `TogglePause` |
| Drag along the banner's progress bar | Scrubs: `SeekRelative` to where the finger lifts (see "Seeking") |
| Single tap | `ShowInfo`, and reveals a control strip for 4 s |
| Control strip | Guide, previous item, pause/play, next item, subtitles, sleep timer, server settings |
| System back | Clears a half-typed channel number, then `Back` (closes the guide or banner), then leaves the app |

Back reaches apps through the back dispatcher, not `onKeyDown` (the
default from Android 16), so `MainActivity` handles it with an
`OnBackPressedCallback`.

Together with the remote API, this covers every §9 action that means anything on
Android. `ToggleFullscreen` is ignored (the app is always fullscreen).
`Quit` saves progress and finishes the activity.

### Seeking

Every seek, from any input (double tap, keys, the remote API, a scrub),
shows the banner at once, with its progress bar and time already at the
seek's target. Over the network mpv can take a moment to get there, so
until playback reaches the target (`PendingSeek`, unit tested),
`MpvPlayer.positionMs()` reports the target, and a second quick seek
starts from it. `MpvPlayer` turns `SeekRelative` into an absolute mpv seek
to that target, so what the bar shows and where mpv lands agree. Targets
stay inside the item, short of its last second, as audio streams already
did; a seek that never lands stops standing in after 10 s.

While the banner shows, a drag that starts on (or within 24 dp of) its
progress bar scrubs (`Scrub`, unit tested). Dragging the bar's full width
crosses the whole item. Sliding the finger up off the bar makes the same
drag move less, for fine positioning: half speed from 48 dp above the bar,
a quarter from 96 dp, an eighth from 144 dp, and the time says which. Moves
are relative, so changing speed never makes the target jump. While dragging,
the bar thickens and shows the target, and the banner stays up; the seek is
sent once, when the finger lifts (in audio-only mode each seek reopens the
stream, so seeking as the finger moves would be costly). Because a scrub
claims the drag from where it starts, moving up during it never changes
channel. On touch screens the banner sits above the system's bottom gesture
strip, so the bar can be reached without going home instead.

### Manifest

- Launcher intents for both `LAUNCHER` and `LEANBACK_LAUNCHER`, with a TV banner.
- `android.software.leanback` and `android.hardware.touchscreen` are both
  `required="false"`, so one APK installs on phones and TVs.
- `INTERNET`, plus a network security config that allows cleartext HTTP.
  marathond on a LAN or a Tailscale address is plain HTTP, and PLAN.md leaves
  TLS to the user's VPN.
- `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MEDIA_PLAYBACK`, and
  `POST_NOTIFICATIONS`, for listening in the background (see "Audio only").
  The notification permission is requested the first time audio only is
  turned on; without it, playback works but shows no notification.
- `PlaybackService` is exported with a `MediaBrowserService` intent
  filter, and `MainActivity` takes `MEDIA_PLAY_FROM_SEARCH`, for Android
  Auto and voice search (see "Android Auto").

### Sleep timer

The control strip's Sleep button steps through 15, 30, 45, 60, 90, and
120 minutes and back to off, restarting from now on each press (a toast
confirms the choice, and the button shows the minutes left). A minute
before the end a toast warns; at the end Marathon sends `Pause` (input
`sleep-timer`), which reports progress, and stops keeping the screen on,
so the phone or TV can turn its screen off as usual. Pausing, not
standby, so that unlocking the phone later doesn't resume by itself.
The screen is kept on again once playback resumes.

In the background (audio only), firing also stops listening there, like
the notification's "Stop listening" (see "Audio only").

The timer lives in `SessionHolder` (`SleepTimer`, unit tested), so it
outlives the activity, but only touch can set it. There is no `Action` for it, so neither a TV remote nor
the HTTP API can; PLAN.md lists a sleep timer after the MVP, and a
cross-client one would belong in the Tuner.

### Audio only

PLAN.md M12. The control strip's **Audio only** button (it reads
**Video** while on) stops the video and plays just the sound. It uses a
fraction of the data, and keeps playing in the background with the
screen off. The choice is saved (`Settings.audioOnly`).

- **Stream.** `now` carries an `audio_url` when the server has ffmpeg:
  the item's first audio track as stereo Opus, made on the fly
  (`GET /audio/{id}?start_ms=`). The Tuner passes it, and the server's
  duration, to the player in `LoadRequest`. `MpvPlayer` plays it with
  `vid=no`. Positions are offset by where the stream started
  (`AudioStream`, unit tested), and seeking or switching modes reopens the
  stream at the current position. A stream cut off early (a long pause
  can drop the connection) is reopened once where it stopped rather than
  reported as ended or failed. Read-ahead is capped at two minutes, so
  flipping channels doesn't download a burst each time. A server without
  ffmpeg has no `audio_url`: turning audio only on is then refused with a
  toast, and a saved choice plays the video stream with video off.
- **Screen.** The Watch screen shows the channel and title on black.
  Picture-in-picture is off, and the screen may turn off as usual.
- **Background.** While audio only is on, `PlaybackService` runs. It is a
  foreground `mediaPlayback` service with a MediaSession and a media
  notification: channel down, play/pause, channel up, and Stop listening,
  also on the lock screen, headset buttons, and Bluetooth controls, all
  as Actions from the input `media-session`. Leaving the app therefore
  isn't standby, and swiping Marathon out of recent apps keeps it playing.
  The service starts while the app is visible, because Android 12+ won't
  start one from the background. That is also why it runs in front too.
- **Stopping.** Stop listening (or the sleep timer, when out of sight)
  stops the service and sends `Standby`, so coming back resumes as after
  any standby. Audio only stays on, and the service starts again the next
  time the app is in front. Turning audio only off stops it too.
- **Ownership.** The Session, audio focus, and the sleep timer live in
  `SessionHolder` (a process-wide object), not the activity: the activity
  creates and shows the session, and the service keeps the process alive.
  The session is closed when neither needs it.
- **Seek bar and artwork.** The media session publishes the item's
  duration and position, so the lock screen (Android 13+) and cars show a
  seek bar; a scrub becomes `SeekRelative` from where playback is. While
  listening in the background, the artwork is a thumbnail of what's
  playing (`GET /thumbnail/{id}?at_ms=&width=480`), fetched when an item
  starts and every 30 s while it plays on (`ThumbnailSchedule`), not
  while paused. A server without ffmpeg makes none: the artwork stays
  empty.

### Android Auto

`PlaybackService` is also a `MediaBrowserService`, and the manifest
marks Marathon as an Auto media app (`res/xml/automotive_app_desc.xml`).
It needs no extra library: the framework's `MediaSession` and
`MediaBrowserService` are what Auto speaks.

- **Browsing.** Only Android Auto and Android Automotive's media app
  (`CarMedia.CAR_BROWSERS`) get a browse root; anything else (System UI's
  media resumption, other apps) gets none. The root has one tab,
  *Channels*: every channel as the guide lists it, with what it's on.
  Picking one sends `GoToChannelId` and `Play`. With no server set up,
  the car shows "Open Marathon to choose a server."
- **Audio only.** When a car connects (it asks for the browse root), a
  session playing video switches to audio only. That isn't saved, so the
  app opens as before next time. If the app has no session (it was never
  opened, or was closed), playing from the car starts one from the saved
  server, in audio-only mode, without an activity
  (`SessionHolder.startForCar`). Either way it listens in the background
  as above; Android lets a media session's command start a foreground
  service from the background.
- **Controls.** While a car is connected, the skip buttons are
  `NextItem` / `PreviousItem` (switching videos) and channel down/up are
  custom actions beside them. Elsewhere (lock screen, headsets) skip
  stays channel down/up, as before. Scrubbing works as on the lock
  screen. Voice search ("play The Office on Marathon") matches a channel
  by number, then name, then part of a name (`CarMedia.searchChannel`);
  `MainActivity` handles the same search intent on the phone.
- **Disconnecting.** When the car unbinds, the controls go back to the
  phone's layout. Playback carries on in the background, as if you'd
  left the app in audio-only mode.

The notification's buttons go through a broadcast receiver only
Marathon can send to, because the service itself is exported for cars.

**Testing without a car.** Auto only lists apps from the Play Store
unless you turn on *Unknown sources* in Android Auto's developer
settings (tap its version number ten times to reveal them). The Desktop
Head Unit (DHU, in the SDK's *Android Auto Desktop Head Unit Emulator*
package) shows Auto on a computer over `adb forward tcp:5277 tcp:5277`.

### Widgets

Two home-screen widgets, drawn with plain `RemoteViews` (package
`marathon.android.widget`):

- **Channels** (`ChannelListWidget`): every channel as the guide lists
  it (hidden ones left out, in number order), with what each is on.
  Tapping a channel opens Marathon tuned to it; tapping the title opens
  Marathon as it was. The scrolling list uses `RemoteViewsCompat` from
  `androidx.core:core-remoteviews`, which works back to API 26 without a
  `RemoteViewsService` of our own.
- **Channel** (`ChannelWidget`): one channel's number, name, and what
  it's on; tapping it opens Marathon tuned to it. Adding one opens
  `ChannelWidgetConfigActivity` to pick the channel, which is saved in
  `Settings` under the widget's ID (and forgotten when the widget is
  removed). On Android 12+ a long press can pick another
  (`reconfigurable`). If the channel disappears from the server, the
  widget says so and tapping it picks another.

Both read `GET /channels` from the saved server, on a background thread
under `goAsync`. They refresh when added, every 30 minutes (the shortest
period Android allows), when the app goes to the background (so they're
up to date when you're back on the home screen), and after the server is
changed in Setup. If the server can't be reached they say so, and
tapping still opens the app.

A widget's channel reaches the app as an extra on the intent
(`Widgets.EXTRA_CHANNEL_ID`). `MainActivity` turns it into
`GoToChannelId` from the input `widget`, in `onNewIntent` when it is
already running. On a cold start the Tuner first tunes the channel it
would anyway, then switches, because the action queues behind its start.

---

## Control channel and lifecycle

- **`RemoteSource`** connects to `/clients/connect` over a WebSocket with
  `X-Marathon-Client`. The client ID is a UUID generated on first launch and
  stored, like `client_id.rs`. It reconnects with 0.5 s backoff doubling to 30 s,
  and on every (re)connect it replays `NowPlaying` (then `Paused` or `Standby`).
  Events from the Tuner's event sink go up the socket. This is the same protocol
  as desktop, so `POST /clients/{id}/actions` and `GET /events` work unchanged.
- **Backgrounding is standby.** `onStop` sends `Action.Standby`, which pauses,
  reports progress, and hides the overlay. The exception is audio only,
  which keeps playing in the background (see "Audio only"). `onStart` sends `Action.Wake`, which
  resumes only if standby was what paused it. This reuses Tuner behaviour that
  is already tested, instead of adding new states.
- **Picture-in-picture.** Leaving the Watch screen for Home or recent apps
  shrinks the video into a floating window instead (`Pip`). Android 12+
  does this by itself (`setAutoEnterEnabled`); before that the activity
  asks from `onUserLeaveHint`. The activity is only paused in the window,
  never stopped, so playback carries on and nothing is sent to the Tuner.
  Closing the window stops the activity, which is standby as above;
  expanding it brings back the full Watch screen. The window follows the
  video's aspect ratio (mpv's `video-params/aspect`, clamped to Android's
  2.39:1 limit) and shows only the video, with three buttons: channel
  down, play/pause, and channel up. They reach the Tuner as Actions from
  the input `pip`, through a broadcast receiver that only Marathon can
  send to. Setup never goes into picture-in-picture.
- **Audio focus.** If another app takes audio focus, Marathon pauses, staying
  polite. It doesn't resume on its own when focus comes back. Unplugging
  headphones (`ACTION_AUDIO_BECOMING_NOISY`) pauses too. Focus is held
  while the app is in front or listening in the background.

---

## CI

A job named `android` in `.github/workflows/ci.yml` runs on ubuntu-latest:

1. `scripts/check-tuner-parity.sh`.
2. Temurin 25 and `gradle/actions/setup-gradle`.
3. Decodes the signing key, if the repository has one (see "Signing").
4. Sets the build number to the commit count, as a release does.
5. `./gradlew check :app:assembleDebug`, which covers `:core` tests, `:api`
   generation, and app unit tests and lint.
6. Uploads `app-debug.apk` as a build artifact (`marathon-debug-apk`).

To try a pull request on a phone, download that artifact from its CI run
and install it over the release. It is signed with Marathon's key (for
branches of this repository, not forks), and its build number is above the
latest release's, since a pull request's merge commit counts past main's.

## Signing

Android only installs a build over an existing install if both are signed
with the same key. Gradle signs debug builds with a per-machine debug key
(`~/.android/debug.keystore`), and every CI run makes a new one, so each
new build had to be uninstalled and reinstalled, losing the server
settings. So Marathon has a key of its own, kept out of this public
repository (anyone holding it can sign a build that installs over yours).
When it is configured, `app/build.gradle.kts` signs debug builds with it;
when it isn't, builds get the machine's debug key as before. Giving only
one of the two settings stops the build with an error.

| Setting | Gradle property | Environment (CI) |
|---|---|---|
| Keystore (PKCS12) | `marathon.signing.storeFile` | `MARATHON_SIGNING_STORE_FILE` |
| Its password | `marathon.signing.storePassword` | `MARATHON_SIGNING_STORE_PASSWORD` |
| Key alias (default `marathon`) | `marathon.signing.keyAlias` | `MARATHON_SIGNING_KEY_ALIAS` |
| Key password (default: the store's) | `marathon.signing.keyPassword` | `MARATHON_SIGNING_KEY_PASSWORD` |

**Making the key** (once; back it up, since losing it means one more
uninstall):

```sh
keytool -genkeypair -storetype PKCS12 -keystore ~/.android/marathon-signing.p12 \
  -alias marathon -keyalg RSA -keysize 4096 -validity 10000 -dname "CN=Marathon"
```

**Building with it locally:** in `~/.gradle/gradle.properties` (not the
project's), readable only by you:

```properties
marathon.signing.storeFile=/home/you/.android/marathon-signing.p12
marathon.signing.storePassword=...
```

**In CI:** add two repository secrets: `MARATHON_SIGNING_KEYSTORE`, the
keystore in base64 (`base64 -w0 ~/.android/marathon-signing.p12`), and
`MARATHON_SIGNING_PASSWORD`. The `android` job decodes the keystore into
the runner's temporary directory, but only for pushes and for pull requests
from this repository's own branches. A pull request from a fork runs its
author's code, so it never gets the key: GitHub withholds secrets from fork
pull requests on the `pull_request` trigger, and the step's own check keeps
it that way should the trigger change (never move this job to
`pull_request_target`).

**Checking an APK's key:** `apksigner verify --print-certs app-debug.apk`
should print `CN=Marathon`. The first install signed with this key still
needs the old app uninstalled; after that, builds install over each other.

## Releases and Obtainium

Every push to `main` (so every merged pull request) runs
`.github/workflows/release.yml`, which publishes a release named `v0.1.<n>`,
where `<n>` is the number of commits on `main`. That is also the APK's
`versionCode`, so each build is newer than the last. The release holds:

- `Marathon-0.1.<n>.apk`, the signed Android app (the only `.apk`, so
  Obtainium needs no filter);
- `marathond-0.1.<n>-x86_64-linux.tar.gz`, the server;
- on GitHub only, the player's `.flatpak` and `.AppImage` (see
  PACKAGING.md), and the server's container image, pushed to
  `ghcr.io/sarahstreza/marathon` as `latest` and `0.1.<n>`;
- `SHA256SUMS` for the files.

The same workflow runs on GitHub Actions and on the Gitea instance, so each
repository has its own releases, and either can be added to
[Obtainium](https://obtainium.imranr.dev/) as an app source:

- GitHub: `https://github.com/sarahstreza/marathon`
- Gitea: `https://git.home.sarahstreza.com/sarahstreza/Marathon`

Both need the `MARATHON_SIGNING_KEYSTORE` and `MARATHON_SIGNING_PASSWORD`
secrets (see Signing); the release job fails rather than publish an APK
signed with a throwaway key, because Android would refuse it as an update.
The build number is the commit count of the forge's own `main`, so the two
forges' numbers can differ, but each only ever goes up. Releases run one at a
time, and GitHub's "latest" is set to the highest build number, which is what
Obtainium follows.

`ci.yml` runs on both too. Jobs that need macOS, Docker with buildx, or
privileges (the Docker image, Flatpak, AppImage, Nix) run only on GitHub;
the Gitea runner is a Linux container runner. If a release job fails, the
release is not published, so a build that does not pass is never offered.

The Rust `check` job also checks that `android/api/openapi.json` matches
`marathond --print-openapi`, because it already has the Rust toolchain and libmpv.

---

## Licensing

The libmpv AAR bundles mpv and FFmpeg built with GPL components. PLAN.md §3
already accepts GPL libmpv on Android, so an APK built from this repo is
distributed under the GPL. Marathon's own code stays MIT OR Apache-2.0.

---

## Manual checks (M10)

These need a person and a device. They are restated here with steps:

1. Run `marathond` on the LAN with a token (`bind = "0.0.0.0:7878"`) against
   `scripts/make-test-library.sh` output. Install with
   `adb install android/app/build/outputs/apk/debug/app-debug.apk`. Enter the
   server URL and token.
2. **Phone, touch:** swipe up and down to change channel, double-tap to seek,
   tap for info and the controls, use the guide. Double-tap to seek: the
   banner appears with the bar and time already moved, before the picture
   catches up; double-tap three times quickly and it moves 30 s. Tap, then
   drag along the progress bar: the bar thickens and the time follows the
   finger, and lifting seeks there. Mid-drag, slide up: the time reads
   "Half speed", then "Quarter speed", then "Fine", and the same sideways
   movement moves less; sliding up never changes channel. With gesture
   navigation, the bar sits clear of the bottom edge, and dragging it
   never goes home. Check that every action in §9 that
   applies on a phone is reachable.
   With the phone held upright, the Watch screen turns to landscape (either
   way up), and Setup (the controls' Server button) follows the phone again.
   With gesture navigation, swiping up from the bottom edge goes home (or
   to picture-in-picture) and swiping down from the top edge shows the
   status bar, without changing channel; the same swipes from mid-screen
   still change channel. Repeat with three-button navigation.
3. **Phone, M3 criteria:** each channel resumes within a few seconds of where it
   was left, and an episode ending advances on its own with a gap under about 1 s.
   Force-stopping and relaunching resumes the last channel. The sidecar `.srt`
   shows, and subtitles toggle.
4. **Remote control:** `examples/send-action.sh channel_up` changes channel on
   the phone, and `examples/tail-events.sh` shows its events.
5. **Hand-off:** watch a channel on desktop, quit, and tune to it on the phone.
   It should be on the same item and position. Then check the other direction.
6. **Background:** with picture-in-picture turned off for Marathon (system
   settings → Apps → Marathon → Picture-in-picture), pressing Home pauses
   playback and reports progress. Returning resumes playback.
7. **Picture-in-picture:** on the Watch screen, go Home (button, or swipe up
   on gesture navigation). The video shrinks into a window and keeps
   playing, with no banner or guide. The window's shape matches the video
   (try a 4:3 item). Its buttons change channel and pause/resume, and the
   play/pause icon follows the state (including after pausing from
   `examples/send-action.sh pause`). Expanding the window returns to
   fullscreen, still playing. Dismissing the window pauses and reports
   progress (`examples/tail-events.sh` shows `standby`). From the Setup
   screen, Home does not open a window. On Android 8–11, repeat with the
   Home button.
8. **Sleep timer:** tap, then tap Sleep: a toast says 15 min and the
   button reads `Sleep 15m`. Tap it again a few times to step through the
   durations and back to off. Set 15 minutes and wait (or temporarily
   shorten `DURATIONS_MIN`): a minute before, a toast warns; at the end
   playback pauses, `examples/tail-events.sh` shows `paused`, and the
   screen turns off after the device's screen timeout. Wake and unlock:
   still paused. Press play: the screen stays on again.
9. **Widgets:** add the Channels widget: it lists the channels with what
   each is on, scrolls, and resizes. Tap a channel with Marathon closed,
   then again while it's playing another channel (and while it's in
   picture-in-picture): each opens Marathon on that channel. Add a Channel
   widget: the picker lists the channels, and backing out of it cancels
   adding the widget. Pick one; the widget shows it, and tapping it tunes
   there. Add a second Channel widget for another channel and check that
   each opens its own. Watch something, go Home: both widgets show the
   new item within a few seconds. Stop marathond and force a refresh (go
   Home again): the widgets say they can't reach the server. On Android
   12+, long-press a Channel widget and reconfigure it.
10. **Codec:** a 10-bit HEVC file with PGS subtitles plays with subtitles. The
    test library doesn't generate one, so supply it.
11. **Android TV:** a remote's D-pad, OK, Back, and channel buttons drive every
    §9 action, including the guide. This needs TV hardware, or a working TV
    emulator (see the known issue above).

## Manual checks (M12, audio only)

Run `marathond` with ffmpeg on its PATH (its log says "audio streams are
on"), against a test library made with `DURATION=600` so items are long
enough to pause in.

1. **Switching:** tap, then Audio only. On Android 13+ it asks for
   notification permission the first time. The video stops, the card
   shows the channel and title, and the sound carries on from the same
   point. A media notification appears. On the phone's network-usage
   screen (or the server's traffic), data drops to roughly 100 kbit/s.
   Double-tap to seek: the position moves, and the sound picks up there
   after a moment. Tap Video: the picture comes back at the current
   position.
2. **Background:** with audio only on, lock the phone. It keeps playing,
   and the lock screen shows the channel and title. Its buttons change
   channel and pause/resume. Repeat with Home, and with a Bluetooth
   headset's buttons.
3. **Auto-advance:** let an item end with the screen off. The next one
   plays, and `examples/tail-events.sh` shows `item_ended` and
   `now_playing`.
4. **Long pause:** pause from the lock screen for over 5 minutes, then
   play. It continues from the same spot, without skipping to the next
   item. adb logcat may show "reconnecting".
5. **Headphones:** unplug wired headphones (or switch off a Bluetooth
   headset) while listening. Playback pauses.
6. **Stop listening:** tap it in the notification. The notification goes,
   playback pauses, and `tail-events.sh` shows `standby`. Open Marathon:
   it resumes, still audio only, and the notification is back.
7. **Swipe away:** with audio only playing, swipe Marathon out of recent
   apps. It keeps playing. Stop listening then reports progress.
8. **Sleep timer:** set it, lock the phone, and wait. At the end, playback
   pauses and the notification goes away.
9. **No ffmpeg:** against a server without ffmpeg, Audio only shows a toast
   and stays off.
10. **Hand-off:** listen on the phone, then tune the same channel on
    desktop. It resumes at the phone's position.
