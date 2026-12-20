//! [`MpvPlayer`]: the tuner's [`Player`], backed by libmpv.

use marathon_api::TrackPreferences;
use marathon_client::player::{LoadRequest, Player, PlayerError, PlayerEvent, SubtitleTrack};
use marathon_client::tracks::{Choice, TrackInfo, choose};
use marathon_mpv::{EndFileReason, Event, Mpv};

/// mpv options for the desktop client, set before mpv initializes.
pub fn mpv_options() -> Vec<(&'static str, &'static str)> {
    vec![
        // Render through the render API into our GL context.
        ("vo", "libmpv"),
        ("hwdec", "auto-safe"),
        // Stay alive with nothing loaded (between items, before tuning).
        ("idle", "yes"),
        // Marathon is the UI: no on-screen controller or bundled scripts.
        ("load-scripts", "no"),
        ("osd-level", "0"),
        // Sidecar subtitles come from the server (PLAN.md §2); mpv cannot
        // find them next to an HTTP URL anyway.
        ("sub-auto", "no"),
        ("network-timeout", "15"),
    ]
}

/// Options that only exist in some mpv builds, set when present. `ytdl`
/// (the youtube-dl hook) needs Lua, which the Flatpak runtime's mpv lacks;
/// there it is already off.
pub fn optional_mpv_options() -> Vec<(&'static str, &'static str)> {
    vec![("ytdl", "no")]
}

/// Makes mpv send `headers` with every HTTP request (streams and
/// subtitles), so the server's token and client ID reach it.
pub fn set_http_headers(mpv: &Mpv, headers: &[(String, String)]) -> marathon_mpv::Result<()> {
    for (name, value) in headers {
        // `append` adds one entry; setting the whole list would split
        // values on commas.
        mpv.command(&[
            "change-list",
            "http-header-fields",
            "append",
            &format!("{name}: {value}"),
        ])?;
    }
    Ok(())
}

/// Plays one item at a time in mpv, and turns mpv's events into the
/// tuner's [`PlayerEvent`]s.
///
/// Every load replaces mpv's playlist with a single entry. mpv numbers
/// entries with increasing IDs, so remembering the ID of the latest load
/// lets [`MpvPlayer::on_event`] ignore events from files that were
/// replaced (e.g. the end of the previous channel's item racing a channel
/// switch).
pub struct MpvPlayer {
    mpv: Mpv,
    /// Playlist entry ID of the latest load.
    entry: Option<i64>,
    /// Playlist entry ID mpv most recently started.
    started: Option<i64>,
    /// Subtitles to add once the latest load has opened.
    pending_subtitles: Vec<SubtitleTrack>,
    /// Track preferences to apply once the latest load has opened.
    pending_tracks: TrackPreferences,
}

impl MpvPlayer {
    pub fn new(mpv: Mpv) -> Self {
        Self {
            mpv,
            entry: None,
            started: None,
            pending_subtitles: Vec::new(),
            pending_tracks: TrackPreferences::default(),
        }
    }

    pub fn mpv(&self) -> &Mpv {
        &self.mpv
    }

    /// Handles an mpv event, returning what it means to the tuner, if
    /// anything.
    pub fn on_event(&mut self, event: &Event) -> Option<PlayerEvent> {
        match event {
            Event::StartFile { playlist_entry_id } => {
                self.started = Some(*playlist_entry_id);
                None
            }
            Event::FileLoaded => {
                // FILE_LOADED carries no entry ID; it belongs to the entry
                // that started last.
                if self.started.is_some() && self.started == self.entry {
                    self.add_subtitles();
                    self.apply_track_preferences();
                    Some(PlayerEvent::Started)
                } else {
                    None
                }
            }
            Event::EndFile {
                playlist_entry_id,
                reason,
            } => classify_end(self.entry, *playlist_entry_id, reason),
            _ => None,
        }
    }

    fn add_subtitles(&mut self) {
        for (i, sub) in std::mem::take(&mut self.pending_subtitles)
            .into_iter()
            .enumerate()
        {
            // Select the first sidecar track: having one is a sign the
            // viewer wants it.
            let flag = if i == 0 { "select" } else { "auto" };
            let lang = sub.language.as_deref().unwrap_or("");
            if let Err(err) = self
                .mpv
                .command(&["sub-add", &sub.url, flag, &sub.title, lang])
            {
                tracing::warn!(url = %sub.url, %err, "cannot add subtitle");
            }
        }
    }

    /// Selects the audio and subtitle tracks the server prefers. Runs after
    /// the sidecar subtitles are added, so they can be chosen (or passed
    /// over) like embedded ones.
    fn apply_track_preferences(&mut self) {
        let prefs = std::mem::take(&mut self.pending_tracks);
        let tracks = self.track_list();
        for (kind, property, list) in [
            ("audio", "aid", &prefs.audio),
            ("sub", "sid", &prefs.subtitles),
        ] {
            let of_kind: Vec<TrackInfo> = tracks
                .iter()
                .filter(|(k, _)| k == kind)
                .map(|(_, t)| t.clone())
                .collect();
            let value = match choose(list, &of_kind) {
                Some(Choice::Track(id)) => id.to_string(),
                Some(Choice::Off) => "no".to_owned(),
                None => continue,
            };
            tracing::debug!(property, %value, "selecting track by preference");
            if let Err(err) = self.mpv.set_property_string(property, &value) {
                tracing::warn!(property, %value, %err, "cannot select track");
            }
        }
    }

    /// The loaded file's tracks, each with its mpv type (`audio`, `video`,
    /// `sub`).
    fn track_list(&self) -> Vec<(String, TrackInfo)> {
        let count = self.mpv.get_property_i64("track-list/count").unwrap_or(0);
        (0..count)
            .filter_map(|i| {
                let get = |field: &str| {
                    self.mpv
                        .get_property_string(&format!("track-list/{i}/{field}"))
                        .ok()
                        .filter(|v| !v.is_empty())
                };
                Some((
                    get("type")?,
                    TrackInfo {
                        id: get("id")?.parse().ok()?,
                        lang: get("lang"),
                        title: get("title"),
                    },
                ))
            })
            .collect()
    }

    fn property_ms(&self, name: &str) -> Option<u64> {
        let seconds = self.mpv.get_property_double(name).ok()?;
        (seconds.is_finite() && seconds >= 0.0).then(|| (seconds * 1000.0).round() as u64)
    }
}

/// Decides what an `END_FILE` means: only the latest load's end counts.
fn classify_end(latest: Option<i64>, ended: i64, reason: &EndFileReason) -> Option<PlayerEvent> {
    if latest != Some(ended) {
        return None;
    }
    match reason {
        EndFileReason::Eof => Some(PlayerEvent::Ended),
        EndFileReason::Error(err) => Some(PlayerEvent::Failed(err.to_string())),
        // Stopped or replaced by us, quitting, or a redirect (whose entries
        // mpv plays next): nothing for the tuner to do.
        _ => None,
    }
}

impl Player for MpvPlayer {
    fn load(&mut self, request: &LoadRequest) -> Result<(), PlayerError> {
        let err = |e: marathon_mpv::Error| PlayerError(e.to_string());
        // `start` is a global option that applies to the next file loaded;
        // it is set before every load, so it never leaks between items.
        let start = format!("{:.3}", request.start_ms as f64 / 1000.0);
        self.mpv.set_property_string("start", &start).map_err(err)?;
        self.mpv.set_property_flag("pause", false).map_err(err)?;
        self.mpv
            .command(&["loadfile", &request.url, "replace"])
            .map_err(err)?;
        // `loadfile replace` has replaced the playlist with this one entry
        // by the time it returns, and only this thread changes the
        // playlist, so entry 0 is ours.
        self.entry = Some(self.mpv.get_property_i64("playlist/0/id").map_err(err)?);
        self.pending_subtitles = request.subtitles.clone();
        self.pending_tracks = request.tracks.clone();
        tracing::debug!(url = %request.url, start, entry = ?self.entry, "loading");
        Ok(())
    }

    fn stop(&mut self) {
        self.entry = None;
        if let Err(err) = self.mpv.command(&["stop"]) {
            tracing::warn!(%err, "cannot stop playback");
        }
    }

    fn set_paused(&mut self, paused: bool) {
        if let Err(err) = self.mpv.set_property_flag("pause", paused) {
            tracing::warn!(%err, "cannot set pause");
        }
    }

    fn is_paused(&self) -> bool {
        self.mpv.get_property_flag("pause").unwrap_or(false)
    }

    fn seek_relative(&mut self, seconds: i32) {
        if let Err(err) = self
            .mpv
            .command(&["seek", &seconds.to_string(), "relative"])
        {
            // Fails harmlessly when nothing is loaded yet.
            tracing::debug!(%err, "cannot seek");
        }
    }

    fn position_ms(&self) -> Option<u64> {
        self.property_ms("time-pos")
    }

    fn duration_ms(&self) -> Option<u64> {
        self.property_ms("duration")
    }

    fn toggle_subtitles(&mut self) {
        // Cycles through the subtitle tracks and "off"; with one track
        // (the usual sidecar case) that is a toggle.
        match self.mpv.command(&["cycle", "sub"]) {
            Ok(()) => {
                let sid = self.mpv.get_property_string("sid").unwrap_or_default();
                tracing::info!(track = %sid, "subtitles");
            }
            Err(err) => tracing::debug!(%err, "cannot cycle subtitles"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_load_reports_its_end() {
        let eof = EndFileReason::Eof;
        assert_eq!(classify_end(Some(3), 3, &eof), Some(PlayerEvent::Ended));
        // The previous item ending (or being replaced) after a new load.
        assert_eq!(classify_end(Some(3), 2, &eof), None);
        assert_eq!(classify_end(None, 3, &eof), None);
    }

    #[test]
    fn end_reasons() {
        assert_eq!(classify_end(Some(1), 1, &EndFileReason::Stop), None);
        assert_eq!(classify_end(Some(1), 1, &EndFileReason::Quit), None);
        assert_eq!(classify_end(Some(1), 1, &EndFileReason::Redirect), None);
        let failed = EndFileReason::Error(marathon_mpv::Error::Create);
        assert!(matches!(
            classify_end(Some(1), 1, &failed),
            Some(PlayerEvent::Failed(_))
        ));
    }

    #[test]
    fn headers_are_appended_whole() {
        let (mpv, _events) = Mpv::new([("vo", "null"), ("ao", "null")]).unwrap();
        let headers = [
            ("X-Marathon-Client".to_owned(), "abc".to_owned()),
            ("authorization".to_owned(), "Bearer a,b".to_owned()),
        ];
        set_http_headers(&mpv, &headers).unwrap();
        // The string form joins entries with commas, so it cannot show
        // that "Bearer a,b" stayed one entry, but it does show both were
        // added after the (empty) default.
        assert_eq!(
            mpv.get_property_string("http-header-fields").unwrap(),
            "X-Marathon-Client: abc,authorization: Bearer a,b"
        );
    }

    #[test]
    fn options_are_accepted_by_mpv() {
        Mpv::with_optional_options(
            mpv_options().into_iter().filter(|(k, _)| *k != "vo"),
            optional_mpv_options(),
        )
        .unwrap();
    }

    /// Drives a real (headless) mpv through the Player trait: a load at a
    /// start position plays to the end, and a replaced load is ignored.
    #[test]
    fn plays_through_mpv_and_reports_only_the_latest_end() {
        let (mpv, mut events) =
            Mpv::new([("vo", "null"), ("ao", "null"), ("idle", "yes")]).unwrap();
        let mut player = MpvPlayer::new(mpv);
        let clip = |d: &str| LoadRequest {
            url: format!("av://lavfi:testsrc=duration={d}:size=32x32:rate=25"),
            start_ms: 0,
            subtitles: Vec::new(),
            tracks: Default::default(),
        };
        player.load(&clip("30")).unwrap();
        // Replace it before it ends; then play a short clip from 0.5s.
        player
            .load(&LoadRequest {
                start_ms: 500,
                ..clip("1")
            })
            .unwrap();
        assert!(!player.is_paused());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut reported = Vec::new();
        let mut saw_position = None;
        while std::time::Instant::now() < deadline {
            let Some(event) = events.wait(0.5) else {
                continue;
            };
            if event == Event::PlaybackRestart {
                saw_position = player.position_ms();
            }
            if let Some(e) = player.on_event(&event) {
                let done = e != PlayerEvent::Started;
                reported.push(e);
                if done {
                    break;
                }
            }
        }
        assert_eq!(reported, vec![PlayerEvent::Started, PlayerEvent::Ended]);
        let position = saw_position.expect("playback started");
        assert!((480..=1000).contains(&position), "{position}");
    }

    /// Builds the dual-audio example: Japanese and English audio, and three
    /// English subtitle tracks (full, signs, CC). `None` without ffmpeg.
    fn dual_audio_file(dir: &std::path::Path) -> Option<std::path::PathBuf> {
        let srt = dir.join("s.srt");
        std::fs::write(&srt, "1\n00:00:00,000 --> 00:00:01,000\nhi\n").ok()?;
        let out = dir.join("dual.mkv");
        let mut args: Vec<String> = ["-v", "error", "-y", "-f", "lavfi", "-i"]
            .map(String::from)
            .into();
        args.push("testsrc=duration=30:size=32x32:rate=25".into());
        for _ in 0..2 {
            args.extend(["-f", "lavfi", "-i", "sine=duration=30"].map(String::from));
        }
        for _ in 0..3 {
            args.extend(["-i".into(), srt.display().to_string()]);
        }
        // Inputs: 0 video, 1-2 audio, 3-5 subtitles.
        for input in 0..6 {
            args.extend(["-map".into(), input.to_string()]);
        }
        args.extend(["-c:v", "mpeg4", "-c:a", "aac", "-c:s", "srt"].map(String::from));
        for (stream, lang, title) in [
            ("a:0", "jpn", "Japanese"),
            ("a:1", "eng", "English"),
            ("s:0", "eng", "English (Full Subtitle)"),
            ("s:1", "eng", "English (Signs)"),
            ("s:2", "eng", "English (CC)"),
        ] {
            args.extend([
                format!("-metadata:s:{stream}"),
                format!("language={lang}"),
                format!("-metadata:s:{stream}"),
                format!("title={title}"),
            ]);
        }
        args.push(out.display().to_string());
        let status = std::process::Command::new("ffmpeg")
            .args(&args)
            .status()
            .ok()?;
        status.success().then_some(out)
    }

    /// Plays the file with `prefs` and returns mpv's (`aid`, `sid`) once it
    /// has started.
    fn selected_tracks(file: &std::path::Path, prefs: TrackPreferences) -> (String, String) {
        let (mpv, mut events) =
            Mpv::new([("vo", "null"), ("ao", "null"), ("idle", "yes")]).unwrap();
        let mut player = MpvPlayer::new(mpv);
        player
            .load(&LoadRequest {
                url: file.display().to_string(),
                start_ms: 0,
                subtitles: Vec::new(),
                tracks: prefs,
            })
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            let Some(event) = events.wait(0.5) else {
                continue;
            };
            if player.on_event(&event) == Some(PlayerEvent::Started) {
                let get = |p: &str| player.mpv().get_property_string(p).unwrap();
                return (get("aid"), get("sid"));
            }
        }
        panic!("the file never started");
    }

    /// Needs ffmpeg to build the test file; does nothing without it.
    #[test]
    fn track_preferences_pick_among_same_language_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let Some(file) = dual_audio_file(dir.path()) else {
            eprintln!("skipping: no ffmpeg");
            return;
        };
        let lang = |lang: &str, title: Option<&str>| marathon_api::TrackPreference {
            lang: Some(lang.to_owned()),
            title: title.map(str::to_owned),
            off: false,
        };
        // Stream order: video is track 1, audio 2-3, subtitles 4-6, but
        // mpv numbers each kind from 1.
        for (audio, subtitle, want) in [
            (lang("jpn", None), lang("eng", Some("Full")), ("1", "1")),
            (lang("eng", None), lang("eng", Some("Signs")), ("2", "2")),
            (lang("eng", None), lang("eng", Some("CC")), ("2", "3")),
        ] {
            let prefs = TrackPreferences {
                audio: vec![audio],
                subtitles: vec![subtitle],
            };
            let got = selected_tracks(&file, prefs);
            assert_eq!((got.0.as_str(), got.1.as_str()), want);
        }
        let off = TrackPreferences {
            audio: Vec::new(),
            subtitles: vec![marathon_api::TrackPreference {
                off: true,
                ..Default::default()
            }],
        };
        assert_eq!(selected_tracks(&file, off).1, "no");
    }
}
