// A port of the tests in crates/marathon-client/src/tracks.rs.
@file:Suppress("ktlint:standard:function-naming", "FunctionName", "TestFunctionName")

package marathon.core

import marathon.api.models.TrackPreference
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class TracksTest {
    private fun track(id: Long, lang: String, title: String) = TrackInfo(id, lang, title)

    /** The dual-audio release from the feature request. */
    private val subtitles = listOf(
        track(1, "eng", "English (Full Subtitle)"),
        track(2, "eng", "English (Signs)"),
        track(3, "eng", "English (CC)"),
    )

    @Test
    fun title_tells_same_language_tracks_apart() {
        for ((title, id) in listOf("Full" to 1L, "signs" to 2L, "cc" to 3L)) {
            val prefs = listOf(TrackPreference(lang = "eng", title = title))
            assertEquals(TrackChoice.Track(id), chooseTrack(prefs, subtitles), title)
        }
    }

    @Test
    fun language_alone_takes_the_first_track() {
        assertEquals(TrackChoice.Track(1), chooseTrack(listOf(TrackPreference(lang = "en")), subtitles))
    }

    @Test
    fun earlier_preferences_win_and_unmatched_ones_fall_through() {
        val tracks = listOf(track(1, "jpn", "Japanese"), track(2, "eng", "English"))
        assertEquals(
            TrackChoice.Track(2),
            chooseTrack(listOf(TrackPreference(lang = "fra"), TrackPreference(lang = "eng")), tracks),
        )
        assertEquals(
            TrackChoice.Track(2),
            chooseTrack(listOf(TrackPreference(lang = "eng"), TrackPreference(lang = "jpn")), tracks),
        )
    }

    @Test
    fun no_match_leaves_the_default_alone() {
        assertNull(chooseTrack(listOf(TrackPreference(lang = "deu")), subtitles))
        assertNull(chooseTrack(emptyList(), subtitles))
        // A title needs a track that has one.
        assertNull(chooseTrack(listOf(TrackPreference(title = "CC")), listOf(TrackInfo(1, "eng", null))))
    }

    @Test
    fun off_applies_only_when_nothing_before_it_matched() {
        val off = TrackPreference(off = true)
        assertEquals(TrackChoice.Off, chooseTrack(listOf(TrackPreference(lang = "deu"), off), subtitles))
        assertEquals(
            TrackChoice.Track(3),
            chooseTrack(listOf(TrackPreference(lang = "eng", title = "CC"), off), subtitles),
        )
    }

    @Test
    fun language_codes_match_across_forms() {
        assertTrue(sameLanguage("en", "eng"))
        assertTrue(sameLanguage("ENG", "en-US"))
        assertTrue(sameLanguage("fra", "fre"))
        assertTrue(sameLanguage("pt_BR", "por"))
        assertFalse(sameLanguage("en", "jpn"))
        assertTrue(sameLanguage("tlh", "tlh"))
    }
}
