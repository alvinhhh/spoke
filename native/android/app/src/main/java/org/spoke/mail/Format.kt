package org.spoke.mail

import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.time.temporal.ChronoUnit
import java.time.temporal.TemporalAdjusters
import java.time.temporal.WeekFields
import java.util.Locale

/** Dates in the reader's own order and clock. [pattern] localizes a skeleton such as MMMd. */
internal class Clock(
    private val zone: ZoneId, private val locale: Locale, hours24: Boolean, private val pattern: (String) -> String,
) {
    private val year = DateTimeFormatter.ofLocalizedDate(FormatStyle.SHORT).withLocale(locale)
    private val time = localized(if (hours24) "Hm" else "hm", DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale))
    private val preciseTime by lazy {
        localized(if (hours24) "Hms" else "hms", DateTimeFormatter.ofPattern(if (hours24) "HH:mm:ss" else "h:mm:ss a", locale))
    }
    private val weekday = DateTimeFormatter.ofPattern("EEE", locale)
    private val day = localized("MMMd", year)
    private val long = localized("EEEMMMdyyyy", year)
    private val month = localized("LLLL", year)
    private val monthOfYear = localized("LLLLyyyy", year)
    // Some locales use pattern letters that older Android versions cannot format.
    private fun localized(skeleton: String, otherwise: DateTimeFormatter) =
        try { DateTimeFormatter.ofPattern(pattern(skeleton), locale) } catch (_: IllegalArgumentException) { otherwise }

    fun at(seconds: Long): ZonedDateTime = Instant.ofEpochSecond(seconds).atZone(zone)
    fun timeWithSeconds(seconds: Long): String = preciseTime.format(at(seconds))
    // A malformed server date must not keep the rest of the inbox from opening.
    fun mailDate(seconds: Long): ZonedDateTime? =
        if (seconds in -62_135_596_800L..253_402_300_799L) at(seconds).takeIf { it.year in 1..9999 } else null
    private fun ZonedDateTime.date(today: LocalDate) = (if (year == today.year) day else this@Clock.year).format(this)
    /** A search hit is dated relative to the newest message in its row. */
    fun earlier(at: Long, latest: Long, now: Long): String {
        val value = mailDate(at) ?: return "Unknown date"
        return if (value.toLocalDate() == mailDate(latest)?.toLocalDate()) time.format(value)
        else value.date(at(now).toLocalDate())
    }
    /** The least that still places a message: a time today, a weekday this week, otherwise a date. */
    fun brief(at: Long, now: Long): String {
        val value = mailDate(at) ?: return "Unknown date"
        return brief(value, at(now).toLocalDate())
    }
    private fun brief(value: ZonedDateTime, today: LocalDate): String {
        return when (ChronoUnit.DAYS.between(value.toLocalDate(), today)) {
            0L -> time.format(value)
            in 1..6 -> weekday.format(value)
            else -> value.date(today)
        }
    }
    /** As [brief], but always with the time. */
    fun sent(at: Long, now: Long): String {
        val value = mailDate(at) ?: return "Unknown date"
        val today = at(now).toLocalDate()
        return if (value.toLocalDate() == today) time.format(value) else "${brief(value, today)}, ${time.format(value)}"
    }
    fun full(at: Long): String = mailDate(at)?.let { "${long.format(it)}, ${time.format(it)}" } ?: "Unknown date"

    /** Finishing a later history import does not mean the Inbox was checked again. */
    fun lastSync(lastSyncedAt: Long?, now: Long, inboxCheckedAt: Long? = null): String? {
        fun valid(seconds: Long?) = seconds?.takeIf { it in 1L..now }?.let(::mailDate)
        val inbox = valid(inboxCheckedAt)
        val value = inbox ?: valid(lastSyncedAt) ?: return null
        val today = mailDate(now)?.toLocalDate() ?: return null
        val stamp = if (value.toLocalDate() == today) time.format(value)
            else "${value.date(today)}, ${time.format(value)}"
        return if (inbox != null) "Inbox checked $stamp" else "Last synced $stamp"
    }

    /** The heading a message belongs under, and what its own line still has to add. */
    fun place(at: Long, now: Long): Pair<String, String> {
        val value = mailDate(at) ?: return "Unknown date" to ""
        val sent = value.toLocalDate()
        val today = at(now).toLocalDate()
        val week = today.with(TemporalAdjusters.previousOrSame(WeekFields.of(locale).firstDayOfWeek))
        return when {
            sent > today -> "Today" to value.date(today)
            sent == today -> "Today" to time.format(value)
            sent == today.minusDays(1) -> "Yesterday" to time.format(value)
            sent >= week -> "Earlier this week" to weekday.format(value)
            sent >= week.minusWeeks(1) -> "Last week" to value.date(today)
            else -> (if (sent.year == today.year) month else monthOfYear).format(value) to value.date(today)
        }
    }
}

/** Who wrote a message and when. The marks keep a name in another script from pulling the time apart. */
internal fun Message.byline(clock: Clock, now: Long) = "\u2068$sender\u2069, ${clock.sent(at, now)}"

internal data class TimeOption(val title: String, val at: Long)
private fun LocalDate.hour(hour: Int, zone: ZoneId) = atTime(hour, 0).atZone(zone).toEpochSecond()
internal fun followUpTimes(now: ZonedDateTime) = listOf(
    TimeOption("In an hour", now.plusHours(1).toEpochSecond()),
    TimeOption("Tomorrow morning", now.toLocalDate().plusDays(1).hour(8, now.zone)),
)
/** Suggested times for sending later and for snoozing. */
internal fun laterTimes(now: ZonedDateTime): List<TimeOption> = buildList {
    val today = now.toLocalDate()
    val tomorrow = today.plusDays(1)
    if (now.hour < 16) add(TimeOption("This evening", today.hour(18, now.zone)))
    add(TimeOption("Tomorrow morning", tomorrow.hour(8, now.zone)))
    if (tomorrow.dayOfWeek != DayOfWeek.MONDAY)
        add(TimeOption("Monday morning", tomorrow.with(TemporalAdjusters.next(DayOfWeek.MONDAY)).hour(8, now.zone)))
}
/** The engine refuses to move a queued message to a time nearer than this many seconds. */
internal const val SEND_LEAD = 10L
/** Whether [zone] has this local time exactly once. A clock change can skip it or repeat it. */
internal fun LocalDateTime.happensOnce(zone: ZoneId) = zone.rules.getValidOffsets(this).size == 1
/**
 * Times for a message already in the outbox. One that is still ahead moves on from [due] itself.
 * An overdue or undated one counts from [now]. A time that a clock change skips or repeats is left out.
 */
internal fun queuedTimes(due: ZonedDateTime?, now: ZonedDateTime): List<TimeOption> {
    val ahead = due?.takeIf { it.isAfter(now) }
    val from = ahead ?: now
    val hour = from.plusHours(1)
    val day = from.toLocalDateTime().plusDays(1)
    val later = listOfNotNull(
        TimeOption(if (ahead == null) "In an hour" else "+1 hour", hour.toEpochSecond())
            .takeIf { hour.year <= 9999 && hour.toLocalDateTime().happensOnce(from.zone) },
        TimeOption(if (ahead == null) "This time tomorrow" else "+1 day", day.atZone(from.zone).toEpochSecond())
            .takeIf { day.year <= 9999 && day.happensOnce(from.zone) },
    )
    return (later + laterTimes(now)).filter { it.at != due?.toEpochSecond() }.distinctBy { it.at }
}
/**
 * The moment a picked day and time stand for, or null where a clock change skips or repeats it.
 * The minute that [current] is already in keeps [current] to the second, so it never moves back.
 */
internal fun pickedTime(day: LocalDate, time: LocalTime, zone: ZoneId, current: Long? = null): Long? {
    val local = day.atTime(time.truncatedTo(ChronoUnit.MINUTES))
    if (current != null && Instant.ofEpochSecond(current).atZone(zone).toLocalDateTime().truncatedTo(ChronoUnit.MINUTES) == local) return current
    return zone.rules.getValidOffsets(local).singleOrNull()?.let { local.toEpochSecond(it) }
}
/** Reminder times count from when the message goes out. */
internal fun reminderTimes(sent: ZonedDateTime): List<TimeOption> =
    listOf("1 day" to 1L, "3 days" to 3L, "1 week" to 7L).map { (title, days) ->
        TimeOption("$title after sending", sent.plusDays(days).toEpochSecond())
    }

/** A short name per mailbox. Mailboxes that would share one show the whole address. */
internal fun accountLabels(accounts: List<Account>): Map<String, String> {
    val names = accounts.associate { account ->
        val parts = account.email.substringAfterLast('@').split('.')
        account.id to parts.dropLast(1).ifEmpty { parts }.maxBy { it.length }.replaceFirstChar(Char::uppercase)
    }
    val aliases = accounts.associate { account ->
        account.id to when {
            account.sample && account.id == "work" -> "Work"
            account.sample && account.id == "personal" -> "Personal"
            else -> names.getValue(account.id)
        }
    }
    // Keep addresses visible for shared domains, even when a sample alias would mask that.
    val domains = names.values.groupingBy { it.lowercase() }.eachCount()
    val labels = aliases.values.groupingBy { it.lowercase() }.eachCount()
    return accounts.associate { account ->
        val label = aliases.getValue(account.id)
        val unique = domains[names.getValue(account.id).lowercase()] == 1 && labels[label.lowercase()] == 1
        account.id to if (unique) label else account.email
    }
}

private val GMAIL_SYSTEM = setOf("INBOX", "UNREAD", "STARRED", "SENT", "DRAFT", "TRASH", "SPAM", "IMPORTANT", "CHAT")
/** Labels a person gave. Gmail also reports system states and opaque IDs, which mean nothing on screen. */
internal fun visibleLabels(labels: Collection<String>) = labels.filterNot {
    it in GMAIL_SYSTEM || it.startsWith("CATEGORY_") || it.startsWith("spoke:") || it.matches(Regex("Label_\\d+"))
}.distinct()

/** Keywords that mail programs set by themselves. The engine does not treat them as labels. */
private val RESERVED = setOf("junk", "nonjunk", "notjunk", "forwarded", "redirected", "mdnsent")
/** Longest label an IMAP account accepts. */
internal const val IMAP_LABEL = 100
/** Why an IMAP account refuses [label], which its server stores as a keyword. The engine checks the same rules. */
internal fun labelProblem(label: String) = when {
    label.startsWith('$') || label.any { it !in '!'..'~' || it in "(){%*\"\\]" } ->
        "On IMAP accounts, use only letters A–Z, digits, hyphens and underscores."
    label.lowercase() in RESERVED || label.startsWith("spoke:") -> "Mail programs use this name themselves. Choose another."
    else -> null
}

// Filters the engine refuses, or that match nothing, until their value is typed.
private val UNFINISHED = Regex("""(?:from|sender|to|recipient|subject|file|filename|in|folder|label|has|is):"*""" +
    """|(?:after|since|before|date):[\d-]{0,9}""", RegexOption.IGNORE_CASE)
/** The part of a query that can be searched while its last filter is still being typed. */
internal fun searchable(query: String): String {
    val text = query.trim()
    val last = text.substringAfterLast(' ')
    return if (UNFINISHED.matches(last)) text.dropLast(last.length).trimEnd() else text
}
