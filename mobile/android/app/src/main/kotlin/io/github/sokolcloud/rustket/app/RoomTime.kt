package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.LocalizedText
import java.time.Instant
import java.time.ZoneId
import java.time.temporal.ChronoUnit

/**
 * The time of a room's last activity, as the desktop's `short_time` gives it: the time of day
 * today (in the device's 12- or 24-hour setting), "Yesterday", the weekday within a week, the
 * day and month this year, the full date before. In the device's time zone and locale.
 * [formatter] turns a skeleton (`Hm`, `hm`, `MMMd`, `yMMMd`) into a function that formats an
 * instant (epoch milliseconds) with the locale's pattern in [zone]: on Android ICU's
 * `DateFormat.getInstanceForSkeleton`, which understands every letter its own patterns use
 * (`java.time` before Android 14 does not know some, such as `B`); a fixed table in tests.
 */
class RoomTime(
    private val zone: ZoneId,
    is24Hour: Boolean,
    formatter: (skeleton: String) -> (Long) -> String,
) {
    private val time = formatter(if (is24Hour) "Hm" else "hm")
    private val dayMonth = formatter("MMMd")
    private val full = formatter("yMMMd")

    fun format(atMs: Long, nowMs: Long): LocalizedText {
        val at = Instant.ofEpochMilli(atMs).atZone(zone)
        val now = Instant.ofEpochMilli(nowMs).atZone(zone)
        val days = ChronoUnit.DAYS.between(at.toLocalDate(), now.toLocalDate())
        return when {
            days <= 0 -> verbatim(time(atMs))
            days == 1L -> text("app.yesterday")
            days < 7 -> text("app.weekday_${at.dayOfWeek.value - 1}")
            at.year == now.year -> verbatim(dayMonth(atMs))
            else -> verbatim(full(atMs))
        }
    }

    private fun verbatim(s: String) = text("mobile.text", "text" to s)
}
