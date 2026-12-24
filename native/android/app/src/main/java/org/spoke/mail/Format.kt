package org.spoke.mail

import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.time.temporal.ChronoUnit
import java.time.temporal.TemporalAdjusters
import java.util.Locale

/** Dates in the reader's own order and clock. [pattern] localizes a skeleton such as MMMd. */
internal class Clock(
    private val zone: ZoneId, private val locale: Locale, hours24: Boolean, private val pattern: (String) -> String,
) {
    private val year = DateTimeFormatter.ofLocalizedDate(FormatStyle.SHORT).withLocale(locale)
    private val time = localized(if (hours24) "Hm" else "hm", DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale))
    private val weekday = DateTimeFormatter.ofPattern("EEE", locale)
    private val day = localized("MMMd", year)
    private val long = localized("EEEMMMdyyyy", year)
    // Some locales use pattern letters that older Android versions cannot format.
    private fun localized(skeleton: String, otherwise: DateTimeFormatter) =
        try { DateTimeFormatter.ofPattern(pattern(skeleton), locale) } catch (_: IllegalArgumentException) { otherwise }

    fun at(seconds: Long): ZonedDateTime = Instant.ofEpochSecond(seconds).atZone(zone)
    /** The least that still places a message: a time today, a weekday this week, otherwise a date. */
    fun brief(at: Long, now: Long): String {
        val value = at(at)
        val today = at(now).toLocalDate()
        return when (ChronoUnit.DAYS.between(value.toLocalDate(), today)) {
            0L -> time.format(value)
            in 1..6 -> weekday.format(value)
            else -> (if (value.year == today.year) day else year).format(value)
        }
    }
    /** As [brief], but always with the time. */
    fun sent(at: Long, now: Long): String =
        if (at(at).toLocalDate() == at(now).toLocalDate()) brief(at, now) else "${brief(at, now)}, ${time.format(at(at))}"
    fun full(at: Long): String = at(at).let { "${long.format(it)}, ${time.format(it)}" }
}

internal data class TimeOption(val title: String, val at: Long)
private fun LocalDate.hour(hour: Int, zone: ZoneId) = atTime(hour, 0).atZone(zone).toEpochSecond()
/** Suggested times for sending later and for snoozing. */
internal fun laterTimes(now: ZonedDateTime): List<TimeOption> = buildList {
    val today = now.toLocalDate()
    val tomorrow = today.plusDays(1)
    if (now.hour < 16) add(TimeOption("This evening", today.hour(18, now.zone)))
    add(TimeOption("Tomorrow morning", tomorrow.hour(8, now.zone)))
    if (tomorrow.dayOfWeek != DayOfWeek.MONDAY)
        add(TimeOption("Monday morning", tomorrow.with(TemporalAdjusters.next(DayOfWeek.MONDAY)).hour(8, now.zone)))
}
/** Reminder times count from when the message goes out. */
internal fun reminderTimes(sent: ZonedDateTime): List<TimeOption> =
    listOf("1 day" to 1L, "3 days" to 3L, "1 week" to 7L).map { (title, days) ->
        TimeOption("$title after sending", sent.plusDays(days).toEpochSecond())
    }

private fun String.first(): String = if (isEmpty()) "" else String(Character.toChars(codePointAt(0)))
/** Up to two letters for a sender's avatar. */
internal fun initials(sender: String): String {
    val words = sender.substringBefore('@').split(Regex("""[\s._-]+""")).filter { it.first().any(Char::isLetterOrDigit) || it.first().length == 2 }
    if (words.isEmpty()) return "?"
    return (words.first().first() + if (words.size > 1) words.last().first() else "").uppercase()
}

/** A short name per mailbox. Mailboxes that would share one show the whole address. */
internal fun accountLabels(accounts: List<Account>): Map<String, String> {
    val short = accounts.associate { account ->
        val parts = account.email.substringAfterLast('@').split('.')
        account.id to parts.dropLast(1).ifEmpty { parts }.maxBy { it.length }.replaceFirstChar(Char::uppercase)
    }
    return accounts.associate { account ->
        val label = short.getValue(account.id)
        account.id to if (short.values.count { it.equals(label, true) } == 1) label else account.email
    }
}

private val GMAIL_SYSTEM = setOf("INBOX", "UNREAD", "STARRED", "SENT", "DRAFT", "TRASH", "SPAM", "IMPORTANT", "CHAT")
/** Labels a person gave. Gmail also reports system states and opaque IDs, which mean nothing on screen. */
internal fun visibleLabels(labels: Collection<String>) = labels.filterNot {
    it in GMAIL_SYSTEM || it.startsWith("CATEGORY_") || it.startsWith("spoke:") || it.matches(Regex("Label_\\d+"))
}.distinct()
