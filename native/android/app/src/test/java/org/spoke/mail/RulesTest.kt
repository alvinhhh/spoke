package org.spoke.mail

import android.app.Application
import android.database.MatrixCursor
import android.net.Uri
import android.provider.OpenableColumns
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import java.io.ByteArrayInputStream
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Locale
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** Files, addresses, dates and colors: rules that need no screen. */
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class)
class RulesTest {
    private val account = Account("work", Provider.gmail, "alex@northwind.example", "Alex", emptyList(), "", false)
    private fun file(base64: Int) = Attachment("a", "text/plain", "A".repeat(base64))

    // Files

    @Test fun allFilesShareTheEnginesBase64Total() {
        val half = file(16 * 1024 * 1024)
        assertTrue(listOf(half, half).fits(account.fileBudget))
        assertFalse(listOf(half, half, file(4)).fits(account.fileBudget))
        assertEquals(12L * 1024 * 1024, listOf(half).room(account.fileBudget))
        assertEquals(0, listOf(half, half).room(account.fileBudget))
        assertEquals(0, List(100) { file(4) }.room(account.fileBudget))
        // Every size that is offered as room fits once it is encoded.
        for (used in listOf(0, 4, 1000, 33_554_428)) {
            val room = listOf(file(used)).room(account.fileBudget)
            assertTrue(used + (room + 2) / 3 * 4 <= account.fileBudget)
        }
    }

    @Test fun microsoftAccountsGetTheirSmallerLimitExceptInSampleMail() {
        val graph = account.copy(provider = Provider.graph)
        assertTrue(graph.fileBudget < account.fileBudget)
        assertEquals("graphLimit", graph.fileLimit.code)
        assertEquals(account.fileBudget, graph.copy(sample = true).fileBudget)
        assertEquals(listOf(graph.fileLimit.description),
            Draft("d", "work", to = "a@b.example", attachments = listOf(file(2_800_004))).problems(graph, NOW))
    }

    @Test fun readingAFileStopsAtTheLimit() {
        assertEquals("AAAA", ByteArrayInputStream(ByteArray(3)).encode(3))
        assertEquals("attachmentLimit", runCatching { ByteArrayInputStream(ByteArray(4)).encode(3) }.exceptionOrNull()?.code)
        assertEquals(listOf(0L, 1L, 2L, 3L), (0..3).map { Attachment("a", "a/b", ByteArrayInputStream(ByteArray(it)).encode(9)).bytes })
    }

    @Test fun pickedFilesAreNamedTypedAndMeasured() = runBlocking {
        val resolver = RuntimeEnvironment.getApplication().contentResolver
        fun offer(name: String, size: Long): Uri = Uri.parse("content://files/$name").also { uri ->
            shadowOf(resolver).registerInputStreamSupplier(uri) { ByteArrayInputStream(ByteArray(5)) }
            org.robolectric.shadows.ShadowContentResolver.registerProviderInternal("files", object : android.content.ContentProvider() {
                override fun onCreate() = true
                override fun query(uri: Uri, columns: Array<String>?, a: String?, b: Array<String>?, c: String?) =
                    MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)).apply { addRow(arrayOf<Any>(name, size)) }
                override fun getType(uri: Uri) = "Text/Plain; charset=utf-8"
                override fun insert(uri: Uri, values: android.content.ContentValues?) = null
                override fun delete(uri: Uri, a: String?, b: Array<String>?) = 0
                override fun update(uri: Uri, values: android.content.ContentValues?, a: String?, b: Array<String>?) = 0
            })
        }
        assertEquals(Attachment("notes.txt", "text/plain", "AAAAAAA="), resolver.pick(offer("notes.txt", 5), 5))
        // Neither a stated size nor a wrong one gets past the limit.
        for (stated in listOf(5L, 1L)) assertEquals("attachmentLimit", runCatching { resolver.pick(offer("notes.txt", stated), 4) }.exceptionOrNull()?.code)
        assertEquals("attachment", runCatching { resolver.pick(Uri.parse("file:///data/data/org.spoke.mail/key"), 9) }.exceptionOrNull()?.code)
    }

    // Drafts

    @Test fun recipientsKeepQuotedNamesTogether() {
        assertEquals(listOf("\"Patel, Maya\" <maya@paper.example>", "lena@northwind.example"),
            recipients("\"Patel, Maya\" <maya@paper.example>; lena@northwind.example, "))
        for (valid in listOf("a@b.example", "Maya <maya@paper.example>", "o'neil+list@b.example")) assertTrue(valid, validRecipient(valid))
        for (wrong in listOf("maya", "a@", "@b", "a b@c.example", "a@b@c.example", "Maya <maya>", "a@b.example <c@d.example>")) assertFalse(wrong, validRecipient(wrong))
    }

    @Test fun remindersAndSendTimesMustBeAhead() {
        val draft = Draft("d", "work", to = "a@b.example")
        assertTrue(draft.copy(sendAt = NOW + 60, remindAt = NOW + 120).problems(account, NOW).isEmpty())
        assertEquals(listOf("The send time has passed. Choose another time."), draft.copy(sendAt = NOW).problems(account, NOW))
        assertEquals(listOf("Set the reminder after the send time."), draft.copy(sendAt = NOW + 60, remindAt = NOW + 60).problems(account, NOW))
        assertEquals(listOf("Add a recipient in To."), draft.copy(to = " , ").problems(account, NOW))
    }

    @Test fun onlyDoubtfulMessagesAreQuestioned() {
        val draft = Draft("d", "work", subject = "Proofs", body = "The proofs are attached.\n\n-- \nAlex")
        assertEquals(listOf("The message mentions an attachment, but no file is added."), draft.cautions())
        assertTrue(draft.copy(attachments = listOf(file(4))).cautions().isEmpty())
        assertTrue(draft.copy(body = "Yes, Thursday works.\n\n> the attached proofs").cautions().isEmpty())
        assertEquals(listOf("No subject.", "The message is empty."), draft.copy(subject = "", body = "\n\n-- \nAlex").cautions())
    }

    @Test fun signatureAndForwardedMailStayBelowTheMessage() {
        for (rest in listOf("\n\n-- \nBest,\nAlex", "\n\n---------- Forwarded message ----------\nFrom: Maya", "")) {
            val parts = BodyParts("Old text$rest")
            assertEquals("Old text", parts.message)
            assertEquals("New text$rest", parts.with("New text"))
        }
        assertEquals("New\n\n-- \nAlex", BodyParts("-- \nAlex").with("New"))
    }

    private fun WordMarks.marked() = ranges.map(text::substring)

    @Test fun eachRevisionKeepsItsOwnWordsAndSpacing() {
        val first = "Could you hold the quote until Friday?"
        val second = "Could you hold the corrected quote until Monday?"
        val diff = changes(first, second)
        assertEquals(first, diff.draft.text)
        assertEquals(second, diff.suggestion.text)
        assertEquals(listOf("Friday?"), diff.draft.marked())
        assertEquals(listOf("corrected", "Monday?"), diff.suggestion.marked())
        val repeated = changes("  Please  send 👩🏽‍💻\nFriday\n", "  Please  send 🚲\nFriday\n")
        assertEquals(listOf("👩🏽‍💻"), repeated.draft.marked())
        assertEquals(listOf("🚲"), repeated.suggestion.marked())
        val spaces = changes("Yes\n\nplease. ", "Yes please.")
        assertEquals(listOf("\n\n", " "), spaces.draft.marked())
        assertEquals(listOf(" "), spaces.suggestion.marked())
        assertTrue(changes(first, first).unchanged)
        assertEquals(emptyList<IntRange>(), changes(first, "").suggestion.ranges)
        assertEquals(listOf(first), changes(first, "").draft.marked())
        assertEquals(listOf("Yes"), changes("", "Yes").suggestion.marked())
    }

    @Test fun largeOrUnbalancedPastesMarkTheWholeReplacement() {
        val long = "a ".repeat(500_000)
        val short = "a"
        val pair = changes(long, short)
        assertEquals(listOf(long.indices), pair.draft.ranges)
        assertEquals(listOf(short.indices), pair.suggestion.ranges)
        assertTrue(changes(long, long).unchanged)
        val dense = "a ".repeat(500)
        assertEquals(listOf(dense.indices), changes(dense, dense + "b").draft.ranges)
    }

    @Test fun quotedHistoryIsSetApart() {
        assertEquals("Yes." to "On Monday, Maya wrote:\n> Does this work?", splitQuote("Yes.\n\nOn Monday, Maya wrote:\n> Does this work?\n"))
        assertEquals("> only a quote in the middle\nand an answer" to "", splitQuote("> only a quote in the middle\nand an answer"))
    }

    // Names and dates

    private val zone = ZoneId.of("Europe/Berlin")
    private fun at(day: Int, month: Int = 12, year: Int = 2026) = ZonedDateTime.of(year, month, day, 9, 5, 0, 0, zone).toEpochSecond()
    private fun clock(locale: Locale) = Clock(zone, locale, true) {
        mapOf("Hm" to "HH:mm", "MMMd" to "d MMM", "EEEMMMdyyyy" to "EEE, d MMM yyyy", "LLLL" to "LLLL", "LLLLyyyy" to "LLLL yyyy").getValue(it)
    }

    @Test fun rowsAddOnlyWhatTheirHeadingLeavesOut() {
        val thursday = at(17) + 3600
        assertEquals(listOf("Today" to "09:05", "Yesterday" to "09:05", "Earlier this week" to "Tue", "Last week" to "13 Dec",
            "December" to "6 Dec", "March" to "3 Mar", "December 2025" to "15/12/2025"),
            listOf(at(17), at(16), at(15), at(13), at(6), at(3, 3), at(15, year = 2025)).map { clock(Locale.UK).place(it, thursday) })
        // In the United States a week begins on Sunday.
        assertEquals("Earlier this week" to "Sun", clock(Locale.US).place(at(13), thursday))
        // Sections follow each other in the order of the mail, so no heading can appear twice.
        for (locale in listOf(Locale.UK, Locale.US, Locale.forLanguageTag("ar-EG"))) {
            val headings = (0..900).map { clock(locale).place(thursday - it * 86_400L, thursday).first }
            assertEquals(headings.distinct(), headings.zipWithNext().filter { (a, b) -> a != b }.map { it.second }.let { listOf("Today") + it })
        }
    }

    @Test fun datesSayTheLeastThatStillPlacesAMessage() {
        val clock = clock(Locale.UK)
        val now = at(15) + 3600
        assertEquals(listOf("09:05", "Mon", "Wed", "8 Dec", "3 Mar", "15/12/2025"),
            listOf(at(15), at(14), at(9), at(8), at(3, 3), at(15, year = 2025)).map { clock.brief(it, now) })
        assertEquals(listOf("09:05", "Mon, 09:05"), listOf(at(15), at(14)).map { clock.sent(it, now) })
        assertEquals("Tue, 15 Dec 2026, 09:05", clock.full(at(15)))
    }

    @Test fun lastSyncUsesTheLocalDayAndOmitsMissingAndFutureValues() {
        val clock = clock(Locale.UK)
        val now = at(15)
        assertEquals("Last synced 09:05", clock.lastSync(now, now))
        val midnight = ZonedDateTime.of(2026, 12, 15, 0, 0, 0, 0, zone).toEpochSecond()
        assertEquals("Last synced 14 Dec, 23:59", clock.lastSync(midnight - 1, midnight))
        assertEquals("Last synced 15/12/2025, 09:05", clock.lastSync(at(15, year = 2025), now))
        for (value in listOf(null, 0L, -1L, now + 1, Long.MAX_VALUE)) assertNull(clock.lastSync(value, now))
    }

    @Test fun inboxCheckKeepsItsOwnDateEvenIfTheFullSyncFinishedLater() {
        val clock = clock(Locale.UK)
        val now = at(15)
        assertEquals("Inbox checked 09:05", clock.lastSync(null, now, now))
        assertEquals("Inbox checked 09:05", clock.lastSync(now, now, now))
        assertEquals("Inbox checked 14 Dec, 09:05", clock.lastSync(now, now, at(14)))
        assertEquals("Inbox checked 15/12/2025, 09:05", clock.lastSync(now, now, at(15, year = 2025)))
        for (checked in listOf(null, 0L, -1L, now + 1, Long.MAX_VALUE)) {
            assertEquals("Last synced 14 Dec, 09:05", clock.lastSync(at(14), now, checked))
            assertNull(clock.lastSync(null, now, checked))
        }
    }

    @Test fun invalidMailDatesKeepTheMessageVisibleWithoutInventingATime() {
        val clock = clock(Locale.UK)
        for (value in listOf(Long.MIN_VALUE, -62_135_596_801L, 253_402_300_800L, Long.MAX_VALUE)) {
            assertEquals("Unknown date" to "", clock.place(value, at(15)))
            assertEquals("Unknown date", clock.brief(value, at(15)))
            assertEquals("Unknown date", clock.sent(value, at(15)))
            assertEquals("Unknown date", clock.full(value))
        }
        assertEquals("15/12/1969", clock.brief(at(15, year = 1969), at(15)))
    }

    @Test fun offeredTimesAreAlwaysAhead() {
        for (hour in 0..23) for (day in 14..20) {
            val now = ZonedDateTime.of(2026, 12, day, hour, 30, 0, 0, ZoneId.of("America/New_York"))
            val times = (laterTimes(now) + reminderTimes(now)).map { it.at }
            assertTrue(times.all { it > now.toEpochSecond() } && times.toSet().size == times.size)
        }
    }

    @Test fun mailboxesAreNamedApart() {
        fun box(id: String, email: String) = account.copy(id = id, email = email)
        assertEquals(mapOf("a" to "Northwind", "b" to "Harbor"), accountLabels(listOf(box("a", "a@northwind.example"), box("b", "b@mail.harbor.co"))))
        assertEquals(mapOf("a" to "a@gmail.com", "b" to "b@gmail.com"), accountLabels(listOf(box("a", "a@gmail.com"), box("b", "b@gmail.com"))))
        assertEquals(listOf("Travel"), visibleLabels(listOf("INBOX", "Travel", "Label_12", "CATEGORY_UPDATES", "spoke:body-unavailable", "Travel")))
    }

    @Test fun sampleNamesAreStableAndShareTheSameCollisionRules() {
        val work = account.copy(sample = true)
        val home = account.copy(id = "personal", email = "alex@harbor.example", sample = true)
        assertEquals(mapOf("work" to "Work", "personal" to "Personal"), accountLabels(listOf(work, home)))
        assertEquals("Northwind", accountLabels(listOf(account))["work"])
        val another = account.copy(id = "other", email = "m@work.example")
        assertEquals(mapOf("work" to work.email, "other" to another.email), accountLabels(listOf(work, another)))
    }

    @Test fun imapLabelsFollowTheRulesOfTheEngine() {
        listOf("Travel", "follow-up", "2026_taxes", "a.b+c", "x}").forEach { assertNull(it, labelProblem(it)) }
        listOf("Follow up", "Caf\u00e9", "\u65c5\u884c", "(a", "a)", "{a", "50%", "a*b", "\"a", "a\\b", "a]", "\$MDNSent").forEach {
            assertTrue(it, labelProblem(it).orEmpty().startsWith("On IMAP accounts"))
        }
        listOf("Junk", "nonjunk", "NotJunk", "Forwarded", "Redirected", "MDNSent", "spoke:body-unavailable").forEach {
            assertTrue(it, labelProblem(it).orEmpty().startsWith("Mail programs"))
        }
    }

    @Test fun senderIsShownWithTheFullAddress() {
        val mail = Message("work", "m", "t", from = "maya@paper.example", senderName = "Maya Patel", to = listOf("alex@northwind.example"),
            cc = listOf("lena@northwind.example", "theo@northwind.example"), subject = "", body = "", at = NOW, unread = false, starred = false,
            folder = "inbox", labels = emptyList(), attachments = emptyList(), revision = "1")
        assertEquals("maya@paper.example to alex@northwind.example, cc lena@northwind.example, theo@northwind.example", mail.route())
        // Without a name, the address is already the line above.
        assertEquals("To alex@northwind.example", mail.copy(senderName = "", cc = emptyList()).route())
        assertEquals("maya@paper.example to undisclosed recipients, bcc alex@northwind.example",
            mail.copy(to = emptyList(), cc = emptyList(), bcc = listOf("alex@northwind.example")).route())
    }

    // Search

    @Test fun aFilterIsLeftOutUntilItsValueIsTyped() {
        for (text in listOf("quote from:", " quote  Subject:", "quote after:", "quote after:2026-12-", "quote has:")) assertEquals(text, "quote", searchable(text))
        assertEquals("", searchable("to:"))
        for (text in listOf("quote", "from:maya", "quote after:2026-12-01", "has:attachment", "re: quote")) assertEquals(text, searchable("$text "))
        // Mistakes still reach the engine, which explains them.
        for (text in listOf("after:monday", "from: maya")) assertEquals(text, searchable(text))
    }

    // Colors

    @Test fun textStaysReadableInEveryPalette() {
        fun contrast(a: Color, b: Color) = listOf(a.luminance(), b.luminance()).sortedDescending().let { (x, y) -> (x + 0.05f) / (y + 0.05f) }
        for ((palette, least) in listOf(LightPalette to 4.5f, DarkPalette to 4.5f, LightContrastPalette to 7f, DarkContrastPalette to 7f)) with(palette.colors) {
            assertTrue(contrast(onSurface, surface.matchBackground()) >= least)
            for (initial in 'A'..'Z') {
                val tone = palette.senderTint(initial.toString())
                assertTrue(contrast(tone.ink, tone.fill) >= least)
            }
            // Pages, sheets, menus and dialogs. The last one marks selected rows.
            for (surface in listOf(surface, surfaceContainerLow, surfaceContainer, surfaceContainerHigh, secondaryContainer)) {
                for (text in listOf(onSurface, onSurfaceVariant, primary, error, palette.unread,
                        palette.accountInk(Provider.graph), palette.accountInk(Provider.gmail))) assertTrue(contrast(text, surface) >= least)
                assertTrue(contrast(palette.star, surface) >= 3f)
                assertTrue(contrast(palette.unreadMarker, surface) >= 3f)
                assertTrue(contrast(outline, surface) >= 3f)
            }
            for ((text, fill) in listOf(onPrimary to primary, onSecondary to secondary, onSecondaryContainer to secondaryContainer, onSurface to surfaceContainerHighest,
                onErrorContainer to errorContainer, inverseOnSurface to inverseSurface, inversePrimary to inverseSurface)) assertTrue(contrast(text, fill) >= 4.5f)
        }
    }
}
