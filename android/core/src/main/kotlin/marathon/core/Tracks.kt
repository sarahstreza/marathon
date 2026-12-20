// Choosing audio and subtitle tracks from the server's preferences
// (`Now.tracks`). A port of crates/marathon-client/src/tracks.rs: pure
// matching, so it is tested without a player. The player lists the loaded
// file's tracks as [TrackInfo]s, and [chooseTrack] says which to select.
package marathon.core

import marathon.api.models.TrackPreference
import java.util.Locale

/** A track of the loaded file, as the player reports it. */
data class TrackInfo(
    /** The player's ID for the track (mpv's `aid`/`sid`). */
    val id: Long,
    /** The language tag in the file (`eng`, `en`), if any. */
    val lang: String?,
    /** The track's title (`English (CC)`), if any. */
    val title: String?,
)

/** What to do about a track kind. */
sealed interface TrackChoice {
    /** Select the track with this ID. */
    data class Track(val id: Long) : TrackChoice

    /** Show none (subtitles only). */
    data object Off : TrackChoice
}

/**
 * The first preference that matches decides; null if none does, which
 * leaves the player's own default alone. Within one preference, the file's
 * first matching track wins.
 */
fun chooseTrack(prefs: List<TrackPreference>, tracks: List<TrackInfo>): TrackChoice? {
    for (pref in prefs) {
        if (pref.off == true) return TrackChoice.Off
        val track = tracks.firstOrNull { matches(pref, it) } ?: continue
        return TrackChoice.Track(track.id)
    }
    return null
}

private fun matches(pref: TrackPreference, track: TrackInfo): Boolean {
    val langOk = pref.lang?.let { want -> track.lang?.let { sameLanguage(want, it) } == true } ?: true
    val titleOk = pref.title?.let { want -> track.title?.lowercase(Locale.ROOT)?.contains(want.lowercase(Locale.ROOT)) == true } ?: true
    return langOk && titleOk
}

/**
 * Language groups: every code that means the same language, so `en` in a
 * sidecar file name matches `eng` in a Matroska track. Covers both ISO
 * 639-2 variants (`fre`/`fra`). Codes not listed match only themselves.
 */
private val LANGUAGES = listOf(
    setOf("en", "eng"),
    setOf("ja", "jpn"),
    setOf("fr", "fre", "fra"),
    setOf("de", "ger", "deu"),
    setOf("es", "spa"),
    setOf("it", "ita"),
    setOf("pt", "por"),
    setOf("ru", "rus"),
    setOf("zh", "chi", "zho"),
    setOf("ko", "kor"),
    setOf("nl", "dut", "nld"),
    setOf("sv", "swe"),
    setOf("pl", "pol"),
    setOf("ar", "ara"),
    setOf("hi", "hin"),
    setOf("tr", "tur"),
)

internal fun sameLanguage(a: String, b: String): Boolean {
    // A region suffix (`en-US`, `pt_BR`) does not change the language.
    fun base(s: String) = s.trim().lowercase(Locale.ROOT).split('-', '_').first()
    val (x, y) = base(a) to base(b)
    return x == y || LANGUAGES.any { x in it && y in it }
}
