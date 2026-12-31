package org.spoke.mail

import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Locale
import org.junit.Assert.*
import org.junit.Test

/** Times offered for a message that is already in the outbox, and what a picked day and time stand for. */
class SendTimesTest {
    private val zone = ZoneId.of("America/New_York")
    private fun at(text: String) = ZonedDateTime.parse("$text[America/New_York]")
    private fun seconds(text: String) = at(text).toEpochSecond()
    // A Tuesday morning.
    private val now = at("2026-12-15T10:05:00-05:00")

    @Test fun returningAtEightFifteenKeepsTheOriginalEightOClockDeadline() {
        val clock = Clock(zone, Locale.US, false) { if (it == "hm") "h:mm a" else "EEE, MMM d, yyyy" }
        val due = seconds("2026-12-15T08:00:00-05:00")
        val reply = Outbox("work", "proof", "Print proof", due, "queued", "send-1", "quote")
        assertEquals("Sends Tue, Dec 15, 2026, 8:00 AM", reply.status(due - 60, clock, false))
        assertEquals("Waiting to send · Due Tue, Dec 15, 2026, 8:00 AM", reply.status(due + 59, clock, false))
        assertEquals("Overdue · Tue, Dec 15, 2026, 8:00 AM", reply.status(due + 15 * 60, clock, false))
    }

    @Test fun anOffMinuteDeadlineGetsAFullMinuteBeforeItIsOverdue() {
        val clock = Clock(zone, Locale.US, true) { if (it == "Hm") "HH:mm" else "MMM d" }
        val due = seconds("2026-12-15T08:00:59-05:00")
        val reply = Outbox("work", "proof", "Print proof", due, "queued", "send-1", "quote")
        val stamp = clock.full(due)
        assertEquals(listOf("Waiting to send · Due $stamp", "Waiting to send · Due $stamp", "Overdue · $stamp"),
            listOf(1L, 59L, 60L).map { elapsed -> reply.status(due + elapsed, clock, false) })
    }

    @Test fun aMessageStillAheadMovesOnFromItsOwnTime() {
        val due = at("2026-12-18T14:20:30-05:00")
        val times = queuedTimes(due, now)
        assertEquals(listOf("+1 hour", "+1 day", "This evening", "Tomorrow morning", "Monday morning"), times.map { it.title })
        assertEquals(seconds("2026-12-18T15:20:30-05:00"), times[0].at)
        assertEquals(seconds("2026-12-19T14:20:30-05:00"), times[1].at)
        assertEquals(laterTimes(now), times.drop(2))
    }

    @Test fun aMessageDueWithinTheHourStillCountsFromItsOwnTime() {
        val due = now.plusMinutes(10)
        val times = queuedTimes(due, now)
        assertEquals(TimeOption("+1 hour", due.toEpochSecond() + 3600), times[0])
        assertEquals(TimeOption("+1 day", due.toEpochSecond() + 86_400), times[1])
    }

    @Test fun relativeTimesStayWithinSupportedDates() {
        assertEquals(laterTimes(now), queuedTimes(at("9999-12-31T23:45:00-05:00"), now))
    }

    @Test fun anOverdueOrUndatedMessageCountsFromNow() {
        for (due in listOf(now.minusHours(2), now, null)) {
            val times = queuedTimes(due, now)
            assertEquals(TimeOption("In an hour", now.toEpochSecond() + 3600), times[0])
            assertEquals(TimeOption("This time tomorrow", now.toEpochSecond() + 86_400), times[1])
            assertEquals(laterTimes(now), times.drop(2))
        }
    }

    @Test fun everyOfferedTimeIsDistinctAheadAndNotTheOneAlreadySet() {
        for (hour in 0..23) for (day in 14..20) {
            val start = ZonedDateTime.of(2026, 12, day, hour, 30, 0, 0, zone)
            for (due in listOf(start.minusDays(1), start.plusSeconds(1), start.plusMinutes(45), start.plusDays(1).withHour(8).withMinute(0))) {
                val times = queuedTimes(due, start).map { it.at }
                assertTrue(times.all { it >= start.toEpochSecond() + SEND_LEAD && it != due.toEpochSecond() })
                assertEquals(times.size, times.toSet().size)
            }
        }
    }

    @Test fun theSameResultIsOfferedOnceUnderItsFirstName() {
        val early = at("2026-12-15T07:00:00-05:00")
        val times = queuedTimes(at("2026-12-15T08:00:00-05:00"), early)
        assertEquals(listOf("+1 hour", "+1 day", "This evening", "Monday morning"), times.map { it.title })
        assertEquals(seconds("2026-12-16T08:00:00-05:00"), times[1].at)
        // Tomorrow morning is the time that is set, so choosing it would change nothing.
        assertEquals(listOf("+1 hour", "+1 day", "This evening", "Monday morning"),
            queuedTimes(at("2026-12-16T08:00:00-05:00"), now).map { it.title })
    }

    @Test fun aDayLaterKeepsTheLocalTimeAcrossAClockChange() {
        val times = queuedTimes(at("2026-03-07T09:00:00-05:00"), at("2026-03-06T12:00:00-05:00"))
        assertEquals(TimeOption("+1 day", seconds("2026-03-08T09:00:00-04:00")), times[1])
        assertEquals(23 * 3600L, times[1].at - seconds("2026-03-07T09:00:00-05:00"))
    }

    @Test fun timesThatAClockChangeSkipsOrRepeatsAreNotOffered() {
        // 02:30 does not exist on 8 March.
        val skipped = queuedTimes(at("2026-03-07T02:30:00-05:00"), at("2026-03-06T12:00:00-05:00"))
        assertEquals(TimeOption("+1 hour", seconds("2026-03-07T03:30:00-05:00")), skipped[0])
        assertFalse(skipped.any { it.title == "+1 day" })
        // 01:30 happens twice on 1 November.
        val saturday = at("2026-10-31T12:00:00-04:00")
        val repeatedHour = queuedTimes(at("2026-11-01T00:30:00-04:00"), saturday)
        assertEquals(listOf("+1 day", "This evening", "Tomorrow morning", "Monday morning"), repeatedHour.map { it.title })
        assertEquals(seconds("2026-11-02T00:30:00-05:00"), repeatedHour[0].at)
        val repeatedDay = queuedTimes(at("2026-10-31T01:30:00-04:00"), at("2026-10-30T12:00:00-04:00"))
        assertEquals(TimeOption("+1 hour", seconds("2026-10-31T02:30:00-04:00")), repeatedDay[0])
        assertFalse(repeatedDay.any { it.title == "+1 day" })
    }

    @Test fun aPickedTimeIsExactOrRefusedAtAClockChange() {
        assertEquals(seconds("2026-12-16T09:15:00-05:00"), pickedTime(LocalDate.of(2026, 12, 16), LocalTime.of(9, 15), zone))
        assertEquals(seconds("2026-03-08T03:00:00-04:00"), pickedTime(LocalDate.of(2026, 3, 8), LocalTime.of(3, 0), zone))
        assertNull(pickedTime(LocalDate.of(2026, 3, 8), LocalTime.of(2, 30), zone))
        assertNull(pickedTime(LocalDate.of(2026, 11, 1), LocalTime.of(1, 30), zone))
        assertEquals(seconds("2026-11-01T02:00:00-05:00"), pickedTime(LocalDate.of(2026, 11, 1), LocalTime.of(2, 0), zone))
        assertFalse(LocalDate.of(2026, 3, 8).atTime(2, 0).happensOnce(zone))
        assertTrue(LocalDate.of(2026, 3, 8).atTime(1, 59).happensOnce(zone))
    }

    @Test fun pickingTheMinuteThatIsSetKeepsItToTheSecond() {
        val current = seconds("2026-12-15T10:40:45-05:00")
        val day = LocalDate.of(2026, 12, 15)
        assertEquals(current, pickedTime(day, LocalTime.of(10, 40), zone, current))
        assertEquals(seconds("2026-12-15T10:41:00-05:00"), pickedTime(day, LocalTime.of(10, 41), zone, current))
        assertEquals(seconds("2026-12-16T10:40:00-05:00"), pickedTime(day.plusDays(1), LocalTime.of(10, 40), zone, current))
        // A time set elsewhere in a repeated hour stays the same moment.
        val second = seconds("2026-11-01T01:30:00-05:00")
        assertEquals(second, pickedTime(LocalDate.of(2026, 11, 1), LocalTime.of(1, 30), zone, second))
        assertNull(pickedTime(LocalDate.of(2026, 11, 1), LocalTime.of(1, 31), zone, second))
    }
}
