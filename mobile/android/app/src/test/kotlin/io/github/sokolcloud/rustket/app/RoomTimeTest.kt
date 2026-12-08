package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.TextValue
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Test

/** The time of a room's last activity with a fixed clock, zone, locale and both hour settings. */
class RoomTimeTest {
    private val zone = ZoneId.of("Europe/Moscow")

    /** What `DateFormat.getBestDateTimePattern` gives for these skeletons (en-US and ru-RU). */
    private val patterns = mapOf(
        Locale.US to mapOf("Hm" to "HH:mm", "hm" to "h:mm a", "MMMd" to "MMM d", "yMMMd" to "MMM d, y"),
        Locale.forLanguageTag("ru-RU") to mapOf("Hm" to "HH:mm", "hm" to "h:mm a", "MMMd" to "d MMM", "yMMMd" to "d MMM y 'г'."),
    )

    private fun time(locale: Locale, is24: Boolean) = RoomTime(zone, is24) { skeleton ->
        val f = DateTimeFormatter.ofPattern(patterns.getValue(locale).getValue(skeleton), locale).withZone(zone)
        return@RoomTime { ms: Long -> f.format(Instant.ofEpochMilli(ms)) }
    }

    private fun at(y: Int, mo: Int, d: Int, h: Int, mi: Int) = ZonedDateTime.of(y, mo, d, h, mi, 0, 0, zone).toInstant().toEpochMilli()

    // Wednesday 2 December 2026, 10:00 in Moscow.
    private val now = at(2026, 12, 2, 10, 0)

    private fun LocalizedText.verbatim(): String {
        assertEquals("mobile.text", key)
        return (args.single().value as TextValue.Text).value
    }

    @Test
    fun todayIsTheTimeInTheDevicesHourSetting() {
        val t = at(2026, 12, 2, 0, 5)
        assertEquals("00:05", time(Locale.US, true).format(t, now).verbatim())
        assertEquals("12:05 AM", time(Locale.US, false).format(t, now).verbatim().replace(' ', ' '))
        assertEquals("15:40", time(Locale.US, true).format(at(2026, 12, 2, 15, 40), now).verbatim())
        assertEquals("3:40 PM", time(Locale.US, false).format(at(2026, 12, 2, 15, 40), now).verbatim().replace(' ', ' '))
        assertResolvable(time(Locale.US, true).format(t, now))
    }

    @Test
    fun theDayIsTheDeviceZonesDay() {
        // 23:30 UTC on 1 December is 02:30 on 2 December in Moscow: today.
        val t = ZonedDateTime.of(2026, 12, 1, 23, 30, 0, 0, ZoneId.of("UTC")).toInstant().toEpochMilli()
        assertEquals("02:30", time(Locale.US, true).format(t, now).verbatim())
    }

    @Test
    fun yesterdayAndTheWeekdayWithinAWeek() {
        assertEquals(text("app.yesterday"), time(Locale.US, true).format(at(2026, 12, 1, 23, 59), now))
        // Monday 30 November, Thursday 26 November (six days back).
        assertEquals(text("app.weekday_0"), time(Locale.US, true).format(at(2026, 11, 30, 8, 0), now))
        assertEquals(text("app.weekday_3"), time(Locale.US, true).format(at(2026, 11, 26, 8, 0), now))
        (0..6).forEach { assertResolvable(text("app.weekday_$it")) }
        assertResolvable(text("app.yesterday"))
    }

    @Test
    fun olderIsTheDateWithTheYearOnlyForAnotherYear() {
        // Seven days back: the date.
        assertEquals("Nov 25", time(Locale.US, true).format(at(2026, 11, 25, 8, 0), now).verbatim())
        assertEquals("25 нояб.", time(Locale.forLanguageTag("ru-RU"), true).format(at(2026, 11, 25, 8, 0), now).verbatim())
        assertEquals("Dec 31, 2025", time(Locale.US, true).format(at(2025, 12, 31, 8, 0), now).verbatim())
    }

    @Test
    fun aTimeInTheFutureIsShownAsToday() {
        assertEquals("10:01", time(Locale.US, true).format(at(2026, 12, 2, 10, 1), now).verbatim())
    }
}
