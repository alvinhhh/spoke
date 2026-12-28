package org.spoke.mail

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import java.util.TimeZone
import java.util.concurrent.Executors
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

/** Mail for cleanup, which the shared sample mail is too recent for. */
internal fun oldMail(index: Int, days: Int, sender: String = "news@studio.example", account: String = "personal") = Message(account, "old$index", "thread$index",
    from = sender, senderName = "Studio", to = listOf("alex@harbor.example"), cc = emptyList(), subject = "Studio news $index", body = "News.",
    at = NOW - days * 86_400L - index, unread = false, starred = false, folder = "inbox", labels = emptyList(), attachments = emptyList(), revision = "1")

@OptIn(ExperimentalCoroutinesApi::class)
class OrganizationTest {
    private val quote = ThreadKey("work", "quote")
    private fun TestScope.open(host: TestHost, sample: Boolean = true): Mailbox {
        if (host.fake.accounts.isEmpty()) host.fake.install(sample)
        return Mailbox(host, host.engine, host.scope, Settings(sample = sample), host.fake.accounts.toList()) {}.also { runCurrent() }
    }
    private fun JsonObject.text(name: String) = getValue(name).jsonPrimitive.content
    private fun FakeEngine.rules(action: String) = operations("rules").filter { it.text("action") == action }
    private fun FakeEngine.looks(id: String) = operations("achievements").filter { it.text("accountId") == id }.map { it.text("action") }
    private fun Mailbox.keys() = page!!.rows.map { it.key }
    private fun RuleForm.fill(name: String = "", sender: String = "", recipient: String = "", words: String = "") = apply {
        label.setTextAndPlaceCursorAtEnd(name); from.setTextAndPlaceCursorAtEnd(sender)
        to.setTextAndPlaceCursorAtEnd(recipient); subject.setTextAndPlaceCursorAtEnd(words)
    }

    // Engine

    @Test fun requestsCarryExactlyWhatTheEngineExpects() = runTest {
        val zone = TimeZone.getDefault()
        TimeZone.setDefault(TimeZone.getTimeZone("America/St_Johns"))
        try {
            val host = testHost()
            host.fake.install()
            val organizer = host.engine.organizer
            val rule = LabelRule(label = "Quotes", domain = "paper.example")
            val fields = """"rule":{"label":"Quotes","enabled":false,"domain":"paper.example"}"""
            suspend fun check(expected: String, call: suspend () -> Unit) {
                host.fake.calls.clear()
                // Only the request matters here. The engine may know nothing about these IDs.
                try { call() } catch (_: MailError) {}
                assertEquals(Json.parseToJsonElement("""{"accountId":"work",$expected}"""), host.fake.calls.single())
            }
            check(""""op":"rules","action":"list"""") { organizer.index("work") }
            check(""""op":"rules","action":"save",$fields""") { organizer.save("work", rule) }
            check(""""op":"rules","action":"save","rule":{"id":"r","label":"A","enabled":true,"sender":"a@b.example","recipient":"c@d.example","subject":"e","hasAttachment":false}""") {
                organizer.save("work", LabelRule("r", "A", true, "a@b.example", null, "c@d.example", "e", false))
            }
            check(""""op":"rules","action":"delete","id":"r"""") { organizer.delete("work", "r") }
            check(""""op":"rules","action":"preview",$fields""") { organizer.preview("work", rule) }
            check(""""op":"rules","action":"apply",$fields,"messageIds":["q1","q2"]""") { organizer.apply("work", rule, listOf("q1", "q2")) }
            check(""""op":"rules","action":"undo","receipt":"x"""") { organizer.undo("work", "x") }
            check(""""op":"rules","action":"labels","threadId":"quote"""") { organizer.labels(quote) }
            check(""""op":"rules","action":"remove","messageId":"q1","label":"Quotes"""") { organizer.mark("work", "q1", "Quotes", false) }
            check(""""op":"rules","action":"restore","messageId":"q1","label":"Quotes"""") { organizer.mark("work", "q1", "Quotes", true) }
            check(""""op":"rules","action":"cleanup","sender":"a@b.example"""") { organizer.cleanup("work", "a@b.example") }
            check(""""op":"cleanupArchive","sender":"a@b.example","threadIds":["t"]""") { organizer.archive("work", "a@b.example", listOf("t")) }
            // West of Greenwich is negative, and not every zone is a whole hour away.
            for (action in HistoryAction.entries) check(""""op":"achievements","action":"$action","offsetMinutes":-210""") { organizer.history("work", action, NOW) }
        } finally { TimeZone.setDefault(zone) }
    }

    @Test fun engineCallsStayOffTheCallingThread() = runBlocking {
        val io = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
        val threads = mutableSetOf<Thread>()
        val fake = FakeEngine().install()
        val engine = Engine(object : Bridge by fake {
            override fun call(handle: Long, requestId: Long, json: String) = fake.call(handle, requestId, json).also { threads += Thread.currentThread() }
        }, 1, io)
        engine.organizer.index("work"); engine.organizer.labels(quote); engine.organizer.history("work", HistoryAction.status, NOW)
        assertTrue(threads.isNotEmpty() && Thread.currentThread() !in threads)
        engine.close(); io.close()
    }

    @Test fun answersThatMakeNoSenseAreOrdinaryErrors() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.answers["rules"] = Json.parseToJsonElement("""{"rules":"none"}""")
        assertEquals("internal", runCatching { host.engine.organizer.index("work") }.exceptionOrNull()?.code)
    }

    // Rules

    @Test fun oneFieldTakesAnAddressOrADomain() {
        fun from(text: String) = RuleForm(LabelRule()).fill("Quotes", text).run { Triple(rule.sender, rule.domain, fromProblem == null) }
        assertEquals(Triple("maya@paper.example", null, true), from(" maya@paper.example "))
        assertEquals(Triple(null, "paper.example", true), from("paper.example"))
        assertEquals(Triple(null, "paper.example", true), from("@paper.example"))
        for (text in listOf("maya@", "@", "maya@paper..example", "Maya <maya@paper.example>", "maya@-paper.example", "paper example", "a@b@c.example"))
            assertFalse(text, from(text).third)
        assertTrue(from("").run { third && first == null && second == null })
    }

    @Test fun mistakesInARuleShowOnlyOnceSomeoneTriesToUseIt() {
        val form = RuleForm(LabelRule())
        assertEquals(0, form.refused)
        assertFalse(form.check())
        assertEquals(1, form.refused)
        assertEquals("Enter a label." to "Fill in at least one condition.", form.labelProblem to form.conditionProblem)
        form.fill("My \"best\" label", recipient = "maya")
        assertFalse(form.check())
        assertEquals("Labels cannot contain quotation marks." to "Enter a complete address.", form.labelProblem to form.toProblem)
        // A line break can only come from pasted text. The engine would refuse it.
        form.fill("Work\nreceipts ", words = "Receipt\n")
        assertTrue(form.check())
        assertEquals("Work receipts" to "Receipt", form.rule.label to form.rule.subject)
        // Files alone are a condition too.
        assertTrue(RuleForm(LabelRule(label = "Files", hasAttachment = false)).check())
    }

    @Test fun conditionsReadAsASentence() {
        assertEquals("From anyone at paper.example, to or cc me@work.example, subject contains “proof”, with files",
            LabelRule(label = "Proofs", domain = "paper.example", recipient = "me@work.example", subject = "proof", hasAttachment = true).conditions)
        assertEquals("Without files", LabelRule(label = "Text", hasAttachment = false).conditions)
    }

    @Test fun savedRuleSaysThatItIsOffAndCanBeTurnedOn() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.organize("work"); runCurrent()
        val page = vm.labeling!!
        page.edit(page.index!!.suggestions.first { it.label == "Receipts" })
        page.save(); runCurrent()
        assertNull(page.form)
        assertFalse(page.index!!.rules.single().enabled)
        assertEquals("Rule saved. It is off." to "Turn on", vm.notice!!.text to vm.notice!!.action)
        vm.notice!!.perform(); runCurrent()
        assertTrue(page.index!!.rules.single().enabled)
        assertTrue(host.fake.organization.rules["personal"].orEmpty().isEmpty())

        page.edit(page.index!!.rules.single())
        page.delete(); runCurrent()
        assertTrue(page.index!!.rules.isEmpty())
        vm.notice!!.perform(); runCurrent()
        assertEquals("Receipts" to true, page.index!!.rules.single().run { label to enabled })
    }

    @Test fun ruleThatIsGoneIsNotTurnedOn() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.organize("work"); runCurrent()
        val page = vm.labeling!!
        page.turn(LabelRule("deleted elsewhere", "Receipts", subject = "receipt"), true); runCurrent()
        assertEquals("This rule no longer exists.", vm.notice?.text)
        assertTrue(page.index!!.rules.isEmpty())
    }

    // Reviews

    @Test fun onlyChosenMatchesGetALabelAndUndoTakesItOff() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.organize("work"); runCurrent()
        val page = vm.labeling!!
        page.edit(LabelRule(sender = "maya@paper.example"))
        page.form!!.label.setTextAndPlaceCursorAtEnd("Paper")
        page.preview(); runCurrent()
        val review = page.review!!
        // The same person also writes to the other account.
        assertEquals(listOf("q2", "q1"), review.matches.map { it.messageId })
        assertTrue(review.selected.isEmpty())
        page.confirm(); runCurrent()
        assertTrue(host.fake.rules("apply").isEmpty())

        review.toggle(review.matches.first())
        page.confirm(); page.confirm(); runCurrent()
        assertEquals(JsonArray(listOf(JsonPrimitive("q2"))), host.fake.rules("apply").single()["messageIds"])
        assertEquals("1 message labeled “Paper”" to "Undo", vm.notice!!.text to vm.notice!!.action)
        assertNull(page.review)
        assertNotNull(page.form)
        // Labeling mail that is here says nothing about new mail.
        assertTrue(host.fake.organization.rules["work"].orEmpty().isEmpty())
        assertEquals(listOf(emptyList<String>(), listOf("Paper")), vm.localLabels.map { it.labels })
        assertEquals(listOf("Paper" to 1), page.index!!.undo.map { it.label to it.count })
        vm.notice!!.perform(); runCurrent()
        assertEquals("“Paper” removed from 1 message", vm.notice?.text)
        assertTrue(vm.localLabels.all { it.labels.isEmpty() } && page.index!!.undo.isEmpty())
    }

    @Test fun changedMailIsReviewedAgainAndNothingIsLabeledMeanwhile() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.organize("work"); runCurrent()
        val page = vm.labeling!!
        page.edit(LabelRule(label = "Paper", sender = "maya@paper.example"))
        page.preview(); runCurrent()
        val review = page.review!!
        review.toggleAll()
        // Another window labels one of the two.
        host.engine.organizer.apply("work", review.rule!!, listOf("q1"))
        page.confirm(); runCurrent()
        assertSame(review, page.review)
        assertEquals("Some of this mail has changed. Check the selection, then try again.", review.problem)
        assertEquals(listOf("q2") to setOf("q2"), review.matches.map { it.messageId } to review.selected)
        assertFalse(page.busy)
        page.confirm(); runCurrent()
        assertNull(page.review)
        assertEquals("1 message labeled “Paper”", vm.notice?.text)
    }

    @Test fun longReviewContinuesWithWhatWasNotListedYet() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.messages += (1..130).map { oldMail(it, 30) }
        val vm = open(host)
        vm.organize("personal"); runCurrent()
        val page = vm.labeling!!
        page.cleanUp(" News@studio.example "); runCurrent()
        val review = page.review!!
        assertTrue(review.found!!.hasMore)
        review.toggleAll()
        page.confirm(); runCurrent()
        val first = vm.notice!!
        assertEquals("100 threads moved to Done · #1", first.text)
        assertEquals(30 to emptySet<String>(), review.matches.size to review.selected)
        assertFalse(review.found!!.hasMore)
        review.toggleAll(); page.confirm(); runCurrent()
        assertNull(page.review)
        assertEquals(130, host.fake.messages.count { it.folder == "archive" && it.accountId == "personal" })
        assertSame(first, vm.notice)
        first.perform(); runCurrent()
        assertEquals(30, host.fake.messages.count { it.folder == "archive" && it.accountId == "personal" })
        assertEquals("30 threads moved to Done · #2", vm.notice?.text)
        vm.notice!!.perform(); runCurrent()
        assertEquals(0, host.fake.messages.count { it.folder == "archive" && it.accountId == "personal" })
    }

    @Test fun cleanupArchivesReviewedThreadsOfOneSenderAndCanBeUndone() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.messages += listOf(oldMail(1, 30), oldMail(2, 20), oldMail(3, 10), oldMail(4, 40).copy(starred = true), oldMail(5, 3), oldMail(6, 30, "other@studio.example"),
            oldMail(7, 30, account = "work"))
        val vm = open(host)
        val first = ThreadKey("personal", "thread1")
        vm.open(first); runCurrent()
        vm.organize("personal"); runCurrent()
        val page = vm.labeling!!
        page.cleanUp("news@studio.example"); runCurrent()
        val review = page.review!!
        assertEquals(listOf("old3", "old2", "old1"), review.matches.map { it.messageId })
        assertTrue(host.fake.operations("cleanupArchive").isEmpty())
        review.matches.filter { it.messageId != "old2" }.forEach(review::toggle)
        page.confirm(); runCurrent()
        val request = host.fake.operations("cleanupArchive").single()
        assertEquals(listOf("personal", "news@studio.example") to listOf("thread3", "thread1"),
            listOf(request.text("accountId"), request.text("sender")) to request.getValue("threadIds").jsonArray.map { it.jsonPrimitive.content })
        assertEquals("2 threads moved to Done · #1" to "Undo", vm.notice!!.text to vm.notice!!.action)
        // The thread underneath is gone from the inbox like after any other archiving.
        assertNull(vm.opened)
        assertFalse(first in vm.keys())
        assertTrue(ThreadKey("personal", "thread2") in vm.keys() && ThreadKey("work", "thread7") in vm.keys())
        vm.notice!!.perform(); runCurrent()
        assertTrue(first in vm.keys())
        assertTrue(host.fake.messages.filter { it.subject.startsWith("Studio news") }.all { it.folder == "inbox" })
    }

    @Test fun cleanupThatNoLongerFitsArchivesNothing() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.messages += listOf(oldMail(1, 30), oldMail(2, 20))
        val vm = open(host)
        vm.organize("personal"); runCurrent()
        val page = vm.labeling!!
        page.cleanUp("news@studio.example"); runCurrent()
        page.review!!.toggleAll()
        host.fake.deliver(oldMail(3, 0).copy(threadId = "thread1", unread = true))
        page.confirm(); runCurrent()
        assertTrue(host.fake.messages.none { it.accountId == "personal" && it.folder == "archive" })
        assertEquals(setOf("old2"), page.review!!.selected)
        assertNull(vm.notice)
    }

    @Test fun leavingAReviewNeverLosesTheWayToUndoIt() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.organize("work"); runCurrent()
        val page = vm.labeling!!
        page.edit(LabelRule(label = "Paper", sender = "maya@paper.example"))
        page.preview(); runCurrent()
        page.review!!.toggleAll()
        page.confirm()
        vm.back(); vm.back(); vm.back()
        assertNull(vm.labeling)
        runCurrent()
        assertEquals("2 messages labeled “Paper”" to "Undo", vm.notice!!.text to vm.notice!!.action)
        // A failure is not lost with the page either.
        vm.organize("work"); runCurrent()
        vm.labeling!!.run { edit(LabelRule(label = "Proofs", sender = "maya@paper.example")); preview() }; runCurrent()
        vm.labeling!!.review!!.toggleAll()
        host.fake.failures["rules"] = "storage"
        vm.labeling!!.confirm(); vm.back(); runCurrent()
        assertEquals(MailError("storage").description, vm.notice?.text)
    }

    // Labels on a thread

    @Test fun removedLabelStaysOffUntilItIsRestored() = runTest {
        val host = testHost()
        val vm = open(host)
        val rule = LabelRule(label = "Paper", sender = "maya@paper.example")
        host.engine.organizer.apply("work", rule, listOf("q1", "q2"))
        vm.open(quote); runCurrent()
        vm.organize("work"); runCurrent()
        val page = vm.labeling!!
        page.remove(vm.localLabels.byLabel().single()); runCurrent()
        assertEquals(Triple("Paper", emptyList<String>(), listOf("q1", "q2")), vm.localLabels.byLabel().single().run { Triple(name, on, off) })
        assertEquals("“Paper” removed" to "Undo", vm.notice!!.text to vm.notice!!.action)
        // It counts as handled, so no rule offers to add it again.
        assertTrue(host.engine.organizer.preview("work", rule).matches.isEmpty())
        // The provider's own labels are something else.
        assertTrue(host.fake.operations("mutate").isEmpty())
        page.restore(vm.localLabels.byLabel().single()); runCurrent()
        assertEquals(listOf("q1", "q2"), vm.localLabels.byLabel().single().on)
        vm.notice!!.perform(); runCurrent()
        assertEquals(listOf("q1", "q2"), vm.localLabels.byLabel().single().off)
        vm.closeThread()
        assertTrue(vm.localLabels.isEmpty())
    }

    @Test fun threadStaysReadableWithoutItsLocalLabels() = runTest {
        val host = testHost()
        host.fake.failures["rules"] = "storage"
        val vm = open(host)
        vm.open(quote); runCurrent()
        assertEquals(2 to null, vm.messages.size to vm.threadProblem)
        vm.organize("work"); runCurrent()
        assertEquals(MailError("storage").description, vm.labeling!!.problem)
        host.fake.failures.clear()
        vm.labeling!!.load(); runCurrent()
        assertNull(vm.labeling!!.problem)
        assertNotNull(vm.labeling!!.index)
    }

    // Navigation

    @Test fun backLeavesOneStepAtATimeAndAsksAboutUnsavedChanges() = runTest {
        val vm = open(testHost())
        vm.open(quote); runCurrent()
        vm.organize("work"); runCurrent()
        val page = vm.labeling!!
        assertEquals(quote, page.thread)
        assertTrue(vm.inside)
        // Nothing was typed yet, so there is nothing to lose.
        page.edit(LabelRule(sender = "maya@paper.example")); vm.back()
        assertNull(page.form)
        page.edit(LabelRule(sender = "maya@paper.example"))
        page.form!!.label.setTextAndPlaceCursorAtEnd("Paper")
        page.preview(); runCurrent()
        vm.back()
        assertNull(page.review)
        assertFalse(page.discarding)
        vm.back()
        assertTrue(page.discarding && page.form != null)
        page.discard()
        assertNull(page.form)
        vm.back()
        assertEquals(null to quote, vm.labeling to vm.opened)
        // From Settings, the page is about the whole account.
        vm.show(Place.Settings); vm.organize("work"); runCurrent()
        assertNull(vm.labeling!!.thread)
        vm.back()
        assertEquals(null to Place.Settings, vm.labeling to vm.place)
    }

    // Search

    @Test fun labelsWithSpacesAreQuotedInASearch() {
        assertEquals("label:Receipts" to "label:\"Work receipts\"", labelQuery("Receipts") to labelQuery("Work receipts"))
        assertEquals("renewal", searchable("renewal label:"))
        assertEquals("renewal", searchable("renewal label:\""))
        assertEquals("label:\"Work receipts\"", searchable(labelQuery("Work receipts") + " "))
    }

    @Test fun labeledMailIsListedForOneAccount() = runTest {
        val host = testHost()
        val vm = open(host)
        host.engine.organizer.apply("work", LabelRule(label = "Print shop", sender = "maya@paper.example"), listOf("q1"))
        host.engine.organizer.apply("personal", LabelRule(label = "Print shop", sender = "maya@paper.example"), listOf("p1"))
        host.engine.organizer.save("personal", LabelRule(label = "Bills", subject = "due"))
        vm.show(Place.Settings); vm.organize("work"); runCurrent()
        vm.showLabel("work", "Print shop"); runCurrent()
        assertEquals(listOf(null, Place.Mail, "work"), listOf(vm.labeling, vm.place, vm.filter))
        assertEquals("label:\"Print shop\" ", vm.query)
        assertEquals(listOf(quote), vm.keys())
        assertEquals(listOf("Print shop"), vm.labelNames())
        vm.narrow(null); runCurrent()
        assertEquals(setOf(quote, ThreadKey("personal", "weekend")), vm.keys().toSet())
        assertEquals(listOf("Bills", "Print shop"), vm.labelNames())
    }

    // Inbox history

    @Test fun clearingAnInboxCountsOnceAndUndoTakesItBack() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.organization.remember("personal", streak = 2, days = 9, best = 4)
        val vm = open(host)
        fun history() = vm.records.histories.getValue("personal")
        assertEquals(Triple(2, 9, false), history().run { Triple(streak, days, today) })
        vm.narrow("personal"); runCurrent()
        assertTrue(vm.clearedInboxes().isEmpty())
        vm.selectAll(); vm.act(Target.Selection, Mutation.archive); runCurrent()
        assertEquals(Triple(3, 10, true), history().run { Triple(streak, days, today) })
        assertEquals(listOf("Cleared 3 days in a row"), vm.clearedInboxes())
        // The other account still has mail, so only this one is named among all.
        vm.narrow(null); runCurrent()
        assertEquals(listOf("Personal: Cleared 3 days in a row"), vm.clearedInboxes())
        vm.notice!!.perform(); runCurrent()
        assertFalse(history().today)
        assertTrue(vm.clearedInboxes().isEmpty())
    }

    @Test fun emptyListsThatProveNothingStayPlain() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.messages.removeAll { it.accountId == "personal" && it.folder == "inbox" && it.id != "p1" }
        val vm = open(host)
        vm.narrow("personal"); runCurrent(); vm.act(Target.One(ThreadKey("personal", "weekend")), Mutation.archive); runCurrent()
        assertEquals(listOf("Cleared today"), vm.clearedInboxes())
        val others = listOf<Mailbox.() -> Unit>({ choose("personal", Folder.snoozed) }, { choose("personal", Folder.inbox); search("nothing like this", 0) }, { choose("work", Folder.inbox) })
        for (leave in others) { vm.leave(); runCurrent(); assertTrue(vm.clearedInboxes().isEmpty()) }
        // Mail is missing, or the provider's inbox is not known for certain.
        vm.choose("personal", Folder.inbox); runCurrent()
        assertEquals(1, vm.clearedInboxes().size)
        host.fake.incomplete = true; vm.reload(); runCurrent()
        assertTrue(vm.clearedInboxes().isEmpty())
        host.fake.incomplete = false; vm.reload(); host.fake.organization.unsure += "personal"; vm.records.refresh(); runCurrent()
        assertTrue(vm.clearedInboxes().isEmpty())
    }

    @Test fun historyIsReadPerAccountAndPausedOnesAreLeftAlone() = runTest {
        val host = testHost()
        host.fake.install(sample = false)
        host.fake.organization.remember("work", streak = 1)
        val vm = open(host, sample = false)
        // The first look tells the engine the time zone, even where nothing is counted yet.
        assertEquals(listOf("status") to listOf("status"), host.fake.looks("work") to host.fake.looks("personal"))
        assertEquals(true to false, vm.records.histories.getValue("work").enabled to vm.records.histories.getValue("personal").enabled)
        host.fake.calls.clear()
        vm.records.refresh(); runCurrent()
        assertEquals(listOf("status") to emptyList<String>(), host.fake.looks("work") to host.fake.looks("personal"))

        vm.records.change("work", HistoryAction.disable) { fail() }; runCurrent()
        assertEquals(false to 1, vm.records.histories.getValue("work").run { enabled to days })
        vm.records.change("work", HistoryAction.reset) { fail() }; runCurrent()
        assertEquals(false to 0, vm.records.histories.getValue("work").run { enabled to days })
        vm.records.change("personal", HistoryAction.enable) { fail() }; runCurrent()
        assertTrue(vm.records.histories.getValue("personal").enabled && !vm.records.histories.getValue("work").enabled)
    }

    @Test fun lateAnswerDoesNotCoverANewerOne() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.records.refresh()
        vm.records.change("work", HistoryAction.disable) { fail() }
        runCurrent()
        assertFalse(vm.records.histories.getValue("work").enabled)
        vm.records.change("work", HistoryAction.enable) { fail() }
        vm.records.refresh()
        runCurrent()
        assertTrue(vm.records.histories.getValue("work").enabled)
    }

    @Test fun historyThatCannotBeReadIsNotReportedOverTheMail() = runTest {
        val host = testHost()
        host.fake.failures["achievements"] = "storage"
        val vm = open(host)
        assertNull(vm.notice)
        assertEquals(mapOf("work" to "storage", "personal" to "storage"), vm.records.problems)
        var refused: String? = null
        vm.records.change("work", HistoryAction.enable) { refused = it.code }; runCurrent()
        assertEquals("storage", refused)
        host.fake.failures.clear()
        vm.records.refresh(); runCurrent()
        assertTrue(vm.records.problems.isEmpty() && vm.records.histories.size == 2)
    }

    @Test fun newDayIsNoticedWhileTheWindowStaysOpen() = runTest {
        val host = testHost()
        val vm = open(host)
        val visible = launch { vm.foreground() }
        runCurrent(); host.fake.calls.clear()
        advanceTimeBy(121_000); runCurrent()
        // Once a minute is enough. Each account is asked the same number of times.
        assertEquals(listOf(2, 2), listOf("work", "personal").map { host.fake.looks(it).size })
        visible.cancelAndJoin()
    }

    @Test fun syncUpdatesTheHistoryOfConnectedMail() = runTest {
        val host = testHost()
        host.fake.install(sample = false)
        host.ledger.microsoft.secrets["work"] = "w"
        host.fake.organization.remember("work", streak = 1)
        host.fake.organization.unsure += "work"
        host.fake.messages.removeAll { it.accountId == "work" && it.folder == "inbox" && it.id != "q2" }
        val vm = open(host, sample = false)
        vm.narrow("work"); runCurrent(); vm.act(Target.One(quote), Mutation.archive); runCurrent()
        // Archived here, but the provider has not confirmed it.
        assertFalse(vm.records.histories.getValue("work").today)
        assertTrue(vm.keys().isEmpty() && vm.clearedInboxes().isEmpty())
        host.fake.sync = { host.fake.organization.unsure -= it; SyncResult(false, 0) }
        val visible = launch { vm.foreground() }
        runCurrent()
        assertEquals(listOf("Cleared 2 days in a row"), vm.clearedInboxes())
        visible.cancelAndJoin()
    }
}
