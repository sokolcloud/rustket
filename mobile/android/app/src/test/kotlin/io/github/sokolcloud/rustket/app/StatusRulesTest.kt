package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ClearAfter
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.PresenceStatus
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.StatusClear
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.ZonedDateTime
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The own status's pure rules (`StatusRules`): labels, "Clear after", the text's limit, each outcome's sentence. */
class StatusRulesTest {
    private fun ms(zone: String, y: Int, mo: Int, d: Int, h: Int = 12, mi: Int = 0): Long =
        ZonedDateTime.of(y, mo, d, h, mi, 0, 0, ZoneId.of(zone)).toInstant().toEpochMilli()

    @Test
    fun offlineIsCalledInvisibleInTheSheet() {
        assertEquals("status_menu.online", StatusRules.labelKey(PresenceStatus.ONLINE).key)
        assertEquals("status_menu.away", StatusRules.labelKey(PresenceStatus.AWAY).key)
        assertEquals("status_menu.busy", StatusRules.labelKey(PresenceStatus.BUSY).key)
        assertEquals("status_menu.invisible", StatusRules.labelKey(PresenceStatus.OFFLINE).key)
        PresenceStatus.entries.forEach { assertResolvable(StatusRules.labelKey(it)) }
    }

    @Test
    fun aStatusPickDefaultsToNeverATextChangeToCurrent() {
        assertEquals(StatusClear.Never, StatusRules.defaultClear(forText = false, hasExpiry = false))
        // A status pick does not inherit the expiry.
        assertEquals(StatusClear.Never, StatusRules.defaultClear(forText = false, hasExpiry = true))
        assertEquals(StatusClear.Current, StatusRules.defaultClear(forText = true, hasExpiry = true))
        assertEquals(StatusClear.Never, StatusRules.defaultClear(forText = true, hasExpiry = false))
    }

    @Test
    fun aPresetCarriesTheDeviceOffsetAndACustomTimeMustBeAhead() {
        val now = ms("Asia/Bangkok", 2026, 12, 17)
        val bangkok = ZoneId.of("Asia/Bangkok")
        assertEquals(StatusClear.Never, StatusRules.clearOf(ClearPick.Never, now, bangkok))
        assertEquals(StatusClear.After(ClearAfter.TODAY, 420), StatusRules.clearOf(ClearPick.After(ClearAfter.TODAY), now, bangkok))
        assertEquals(StatusClear.After(ClearAfter.MIN30, -300), StatusRules.clearOf(ClearPick.After(ClearAfter.MIN30), now, ZoneId.of("America/New_York")))
        // The offset of the moment of the call: New York in summer is UTC-4.
        val summer = ms("America/New_York", 2026, 7, 15)
        assertEquals(StatusClear.After(ClearAfter.MIN30, -240), StatusRules.clearOf(ClearPick.After(ClearAfter.MIN30), summer, ZoneId.of("America/New_York")))
        assertEquals(StatusClear.At(now + 1), StatusRules.clearOf(ClearPick.At(now + 1), now, bangkok))
        assertNull(StatusRules.clearOf(ClearPick.At(now), now, bangkok))
        assertNull(StatusRules.clearOf(ClearPick.At(now - 60_000), now, bangkok))
    }

    @Test
    fun theOffsetEastWestAndWithMinutes() {
        val winter = ms("UTC", 2026, 1, 15)
        val summer = ms("UTC", 2026, 7, 15)
        assertEquals(0, StatusRules.utcOffsetMin(winter, ZoneOffset.UTC))
        assertEquals(420, StatusRules.utcOffsetMin(winter, ZoneId.of("Asia/Bangkok")))
        assertEquals(-300, StatusRules.utcOffsetMin(winter, ZoneId.of("America/New_York")))
        // Daylight saving: the offset of the moment, not of the zone's standard time.
        assertEquals(-240, StatusRules.utcOffsetMin(summer, ZoneId.of("America/New_York")))
        assertEquals(330, StatusRules.utcOffsetMin(winter, ZoneId.of("Asia/Kolkata")))
        assertEquals(345, StatusRules.utcOffsetMin(winter, ZoneId.of("Asia/Kathmandu")))
        assertEquals(-210, StatusRules.utcOffsetMin(winter, ZoneId.of("America/St_Johns")))
        assertEquals(-570, StatusRules.utcOffsetMin(winter, ZoneId.of("Pacific/Marquesas")))
    }

    @Test
    fun aCustomTimeIsFutureOnlyInTheDeviceZone() {
        val zone = ZoneId.of("Asia/Kolkata")
        val now = ms("Asia/Kolkata", 2026, 12, 17, 15, 30)
        val today = LocalDate.of(2026, 12, 17)
        assertEquals(ms("Asia/Kolkata", 2026, 12, 17, 18, 0), StatusRules.customAt(today, LocalTime.of(18, 0), zone, now))
        assertNull(StatusRules.customAt(today, LocalTime.of(15, 30), zone, now))
        assertNull(StatusRules.customAt(today, LocalTime.of(9, 0), zone, now))
        assertNull(StatusRules.customAt(today.minusDays(1), LocalTime.of(23, 59), zone, now))
        assertEquals(ms("Asia/Kolkata", 2026, 12, 18, 0, 5), StatusRules.customAt(today.plusDays(1), LocalTime.of(0, 5), zone, now))
    }

    @Test
    fun aTextIsSentOnlyWhenItChangedAndIsNotCut() {
        assertTrue(StatusRules.canSubmit("lunch", null, cut = false, max = 120))
        assertTrue(StatusRules.canSubmit("lunch", "meeting", cut = false, max = 120))
        assertFalse(StatusRules.canSubmit("meeting", "meeting", cut = false, max = 120))
        // As the facade trims.
        assertFalse(StatusRules.canSubmit("  meeting ", "meeting", cut = false, max = 120))
        assertFalse(StatusRules.canSubmit("", null, cut = false, max = 120))
        // Emptied: clears the text.
        assertTrue(StatusRules.canSubmit("", "meeting", cut = false, max = 120))
        // A cut text is shown, never edited.
        assertFalse(StatusRules.canSubmit("other", "long…", cut = true, max = 120))
        assertFalse(StatusRules.canSubmit("x".repeat(121), null, cut = false, max = 120))
        assertTrue(StatusRules.canSubmit("x".repeat(120), null, cut = false, max = 120))
    }

    @Test
    fun theFieldCountsUtf16UnitsAndNeverSplitsAPair() {
        // An emoji is two units of `String.length`, as the server counts.
        val face = "😀"
        assertEquals(2, face.length)
        assertEquals("abc", StatusRules.fitText("", "abc", 3))
        assertEquals("abc", StatusRules.fitText("abc", "abcd", 3))
        // One unit left: the pair does not fit, and is not split.
        assertEquals("ab", StatusRules.fitText("ab", "ab$face", 3))
        assertEquals("a$face", StatusRules.fitText("a", "a$face", 3))
        // Typed in the middle: the rest of the text stays whole.
        assertEquals("aXbc", StatusRules.fitText("abc", "aXYbc", 4))
        assertEquals("a${face}d", StatusRules.cut("a${face}def", 4))
        assertEquals("a", StatusRules.cut("a${face}def", 2))
        val long = "y".repeat(200)
        assertEquals(120, StatusRules.fitText("", long, 120).length)
    }

    @Test
    fun clearsShowsTheTimeTodayAndTheDateOtherwise() {
        val zone = ZoneId.of("Asia/Bangkok")
        val now = ms("Asia/Bangkok", 2026, 12, 17, 10)
        val today = LocalDate.of(2026, 12, 17)
        val later = ms("Asia/Bangkok", 2026, 12, 17, 23, 59)
        val tomorrow = ms("Asia/Bangkok", 2026, 12, 18, 0, 0)
        val t = StatusRules.clearsAtText(later, today, zone, { "time" }, { "stamp" })
        assertEquals("quiet.clears_at", t.key)
        assertEquals("time", (t.args.single().value as io.github.sokolcloud.rustket.ffi.TextValue.Text).value)
        val s = StatusRules.clearsAtText(tomorrow, today, zone, { "time" }, { "stamp" })
        assertEquals("stamp", (s.args.single().value as io.github.sokolcloud.rustket.ffi.TextValue.Text).value)
        assertResolvable(t)
        assertTrue(StatusRules.expiryAhead(later, now))
        // A time already past has passed; none, none.
        assertFalse(StatusRules.expiryAhead(now, now))
        assertFalse(StatusRules.expiryAhead(now - 1, now))
        assertFalse(StatusRules.expiryAhead(null, now))
    }

    @Test
    fun eachOutcomeHasItsSentence() {
        val pick = StatusWrite.Presence(PresenceStatus.BUSY)
        val typed = StatusWrite.Text("secret words")
        assertNull(StatusRules.errorText(pick, null))
        fun key(w: StatusWrite, e: Throwable) = StatusRules.errorText(w, e)!!.text.key
        assertEquals("status_menu.not_allowed", key(pick, FfiException.Refused(Refusal.NOT_ALLOWED)))
        assertEquals("status_menu.not_allowed", key(StatusWrite.Custom("c1"), FfiException.Refused(Refusal.NOT_ALLOWED)))
        assertEquals("admin.not_allowed", key(typed, FfiException.Refused(Refusal.NOT_ALLOWED)))
        assertEquals("mobile.refusal.other", key(pick, FfiException.Refused(Refusal.OTHER)))
        assertEquals("mobile.error.rate_limited_seconds", key(pick, FfiException.RateLimited(12_000u)))
        assertEquals("errors.rate_limited", key(pick, FfiException.RateLimited(null)))
        assertEquals("mobile.admin.not_connected", key(pick, FfiException.NotConnected()))
        assertEquals("mobile.error.not_signed_in", key(pick, FfiException.NotSignedIn()))
        assertEquals("mobile.error.account_stopped", key(pick, FfiException.AccountStopped()))
        assertEquals("mobile.add_server.https_only", key(pick, FfiException.CleartextNotAllowed("x")))
        assertEquals("mobile.status.unsupported", key(StatusWrite.Keep, FfiException.Unsupported("this server does not clear statuses")))
        assertEquals("mobile.status.invalid", key(pick, FfiException.InvalidArgument("x")))
        // Nothing was done: not "maybe".
        for (e in listOf(FfiException.Refused(Refusal.OTHER), FfiException.NotConnected(), FfiException.RateLimited(1u), FfiException.InvalidArgument("x"))) {
            val said = StatusRules.errorText(pick, e)!!
            assertTrue(said.error)
            assertFalse(said.unsure)
            assertEquals("mobile.status.failed_why", StatusRules.notice(said).key)
            assertResolvable(said.text)
            assertResolvable(StatusRules.notice(said))
        }
        // Not known: the "may have been set" line, as it is when the sheet is closed.
        for (e in listOf(FfiException.Network("down"), FfiException.Timeout(), FfiException.Server("HTTP 502"), FfiException.Internal("x"), IllegalStateException())) {
            val said = StatusRules.errorText(typed, e)!!
            assertEquals("mobile.status.maybe_set", said.text.key)
            assertTrue(said.unsure)
            assertEquals(said.text, StatusRules.notice(said))
            assertResolvable(said.text)
        }
    }

    @Test
    fun theTypedTextIsNeverWrittenOut() {
        val w = StatusWrite.Text("my secret status")
        assertFalse(w.toString().contains("secret"))
        val s = OwnStatusState(open = true, typed = "my secret status", busy = w, about = w)
        assertFalse(s.toString().contains("secret"))
        assertFalse(StatusWrite.Custom("custom-id").toString().contains("custom-id"))
    }

    @Test
    fun theSheetLivesOverItsAccountScreen() {
        assertTrue(StatusSheetRules.onScreen(NavState(selected = "s1", accountScreen = "s1"), "s1"))
        assertFalse(StatusSheetRules.onScreen(NavState(selected = "s1", accountScreen = "s1"), "s2"))
        assertFalse(StatusSheetRules.onScreen(NavState(selected = "s1"), "s1"))
        assertFalse(StatusSheetRules.onScreen(NavState(selected = "s1", accountScreen = "s1", notices = "s1"), "s1"))
        assertFalse(StatusSheetRules.onScreen(NavState(selected = "s1", accountScreen = "s1", diagnostics = true), "s1"))
    }

    @Test
    fun theOwnAvatarIsNamedByTheNoticeOfTheOwnUser() {
        // `Me.avatar_url` is `/avatar/<username>?size=…`; the core's notice for a user always names them.
        val own = "https://chat.example.com/avatar/alice.b?size=128"
        assertTrue(AvatarUrls.names(own, "alice.b", "U1", null))
        assertFalse(AvatarUrls.names(own, "bob", "U2", null))
        assertTrue(AvatarUrls.names("https://chat.example.com/sub/avatar/j%C3%BCrgen?size=128", "jürgen", "U3", null))
    }
}
