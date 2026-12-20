//! Choosing audio and subtitle tracks from the server's preferences
//! ([`TrackPreferences`](marathon_api::TrackPreferences)).
//!
//! Pure matching, so it is tested without a player: a player lists the
//! tracks of the file it just loaded as [`TrackInfo`]s, and [`choose`] says
//! which to select.

use marathon_api::TrackPreference;

/// A track of the loaded file, as the player reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    /// The player's ID for the track (mpv's `aid`/`sid`).
    pub id: i64,
    /// The language tag in the file (`eng`, `en`), if any.
    pub lang: Option<String>,
    /// The track's title (`English (CC)`), if any.
    pub title: Option<String>,
}

/// What to do about a track kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Select the track with this ID.
    Track(i64),
    /// Show none (subtitles only).
    Off,
}

/// The first preference that matches decides; `None` if none does, which
/// leaves the player's own default alone. Within one preference, the
/// file's first matching track wins.
pub fn choose(prefs: &[TrackPreference], tracks: &[TrackInfo]) -> Option<Choice> {
    prefs.iter().find_map(|pref| {
        if pref.off {
            return Some(Choice::Off);
        }
        tracks
            .iter()
            .find(|track| matches(pref, track))
            .map(|track| Choice::Track(track.id))
    })
}

fn matches(pref: &TrackPreference, track: &TrackInfo) -> bool {
    let lang_ok = pref.lang.as_deref().is_none_or(|want| {
        track
            .lang
            .as_deref()
            .is_some_and(|have| same_language(want, have))
    });
    let title_ok = pref.title.as_deref().is_none_or(|want| {
        track
            .title
            .as_deref()
            .is_some_and(|have| have.to_lowercase().contains(&want.to_lowercase()))
    });
    lang_ok && title_ok
}

/// Language groups: every code that means the same language, so `en` in a
/// sidecar file name matches `eng` in a Matroska track. Covers both ISO
/// 639-2 variants (`fre`/`fra`). Codes not listed match only themselves.
const LANGUAGES: &[&[&str]] = &[
    &["en", "eng"],
    &["ja", "jpn"],
    &["fr", "fre", "fra"],
    &["de", "ger", "deu"],
    &["es", "spa"],
    &["it", "ita"],
    &["pt", "por"],
    &["ru", "rus"],
    &["zh", "chi", "zho"],
    &["ko", "kor"],
    &["nl", "dut", "nld"],
    &["sv", "swe"],
    &["pl", "pol"],
    &["ar", "ara"],
    &["hi", "hin"],
    &["tr", "tur"],
];

fn same_language(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim().to_lowercase(), b.trim().to_lowercase());
    // A region suffix (`en-US`, `pt_BR`) does not change the language.
    let base = |s: &str| s.split(['-', '_']).next().unwrap_or(s).to_owned();
    let (a, b) = (base(&a), base(&b));
    a == b
        || LANGUAGES
            .iter()
            .any(|group| group.contains(&a.as_str()) && group.contains(&b.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pref(lang: Option<&str>, title: Option<&str>) -> TrackPreference {
        TrackPreference {
            lang: lang.map(str::to_owned),
            title: title.map(str::to_owned),
            off: false,
        }
    }

    fn track(id: i64, lang: &str, title: &str) -> TrackInfo {
        TrackInfo {
            id,
            lang: Some(lang.to_owned()),
            title: Some(title.to_owned()),
        }
    }

    /// The dual-audio release from the feature request.
    fn subtitles() -> Vec<TrackInfo> {
        vec![
            track(1, "eng", "English (Full Subtitle)"),
            track(2, "eng", "English (Signs)"),
            track(3, "eng", "English (CC)"),
        ]
    }

    #[test]
    fn title_tells_same_language_tracks_apart() {
        let tracks = subtitles();
        for (title, id) in [("Full", 1), ("signs", 2), ("cc", 3)] {
            let prefs = [pref(Some("eng"), Some(title))];
            assert_eq!(choose(&prefs, &tracks), Some(Choice::Track(id)), "{title}");
        }
    }

    #[test]
    fn language_alone_takes_the_first_track() {
        assert_eq!(
            choose(&[pref(Some("en"), None)], &subtitles()),
            Some(Choice::Track(1))
        );
    }

    #[test]
    fn earlier_preferences_win_and_unmatched_ones_fall_through() {
        let tracks = vec![track(1, "jpn", "Japanese"), track(2, "eng", "English")];
        let prefs = [pref(Some("fra"), None), pref(Some("eng"), None)];
        assert_eq!(choose(&prefs, &tracks), Some(Choice::Track(2)));
        let prefs = [pref(Some("eng"), None), pref(Some("jpn"), None)];
        assert_eq!(choose(&prefs, &tracks), Some(Choice::Track(2)));
    }

    #[test]
    fn no_match_leaves_the_default_alone() {
        assert_eq!(choose(&[pref(Some("deu"), None)], &subtitles()), None);
        assert_eq!(choose(&[], &subtitles()), None);
        // A title needs a track that has one.
        let untitled = [TrackInfo {
            id: 1,
            lang: Some("eng".to_owned()),
            title: None,
        }];
        assert_eq!(choose(&[pref(None, Some("CC"))], &untitled), None);
    }

    #[test]
    fn off_applies_only_when_nothing_before_it_matched() {
        let off = TrackPreference {
            off: true,
            ..TrackPreference::default()
        };
        let prefs = [pref(Some("deu"), None), off.clone()];
        assert_eq!(choose(&prefs, &subtitles()), Some(Choice::Off));
        let prefs = [pref(Some("eng"), Some("CC")), off];
        assert_eq!(choose(&prefs, &subtitles()), Some(Choice::Track(3)));
    }

    #[test]
    fn language_codes_match_across_forms() {
        assert!(same_language("en", "eng"));
        assert!(same_language("ENG", "en-US"));
        assert!(same_language("fra", "fre"));
        assert!(same_language("pt_BR", "por"));
        assert!(!same_language("en", "jpn"));
        assert!(same_language("tlh", "tlh"));
    }
}
