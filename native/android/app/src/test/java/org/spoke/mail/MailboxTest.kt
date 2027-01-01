package org.spoke.mail

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class MailboxTest {
    private val quote = ThreadKey("work", "quote")
    private val weekend = ThreadKey("personal", "weekend")
    private fun TestScope.open(host: TestHost, sample: Boolean = true): Mailbox {
        if (host.fake.accounts.isEmpty()) host.fake.install(sample)
        return Mailbox(host, host.engine, host.scope, Settings(sample = sample), host.fake.accounts.toList()) {}.also { runCurrent() }
    }
    private fun JsonObject.keys() = getValue("keys").jsonArray.map { Json.decodeFromJsonElement<ThreadKey>(it) }
    private fun Mailbox.keys() = page!!.rows.map { it.key }
    private fun mail(index: Int, at: Long) = Message("work", "m$index", "t$index", from = "sender$index@example.org", senderName = "Sender $index",
        to = listOf("alex@northwind.example"), cc = emptyList(), subject = "Subject $index", body = "Body", at = at, unread = false, starred = false,
        folder = "inbox", labels = emptyList(), attachments = emptyList(), revision = "1")

    @Test fun aFilePickerResultOnlyAppliesToTheOriginalPartOnce() {
        val picker = FilePicker()
        val message = mail(0, 1).copy(attachments = listOf(Attachment("terms.txt", "text/plain")),
            attachmentInfo = listOf(AttachmentInfo(3, "version-a")))
        assertNull(picker.begin(message, -1))
        assertNull(picker.begin(message, 1))
        assertNull(picker.begin(message.copy(attachmentInfo = emptyList()), 0))
        assertNull(picker.begin(message.copy(attachmentInfo = listOf(null)), 0))
        val old = picker.begin(message, 0)
        val valid = picker.begin(message, 0)
        assertNull(picker.take(old, message))
        assertEquals(0, picker.take(valid, message.copy(unread = false, revision = "2")))
        assertNull(picker.take(valid, message))
        for (other in listOf(message.copy(accountId = "personal"), message.copy(id = "other"),
            message.copy(attachmentInfo = listOf(AttachmentInfo(3, "version-b"))))) {
            val key = picker.begin(message, 0)
            assertNull(picker.take(key, other))
            assertNull(picker.take(key, message))
        }
        assertNull(FilePicker().take(picker.begin(message, 0), message))
    }

    // Selection

    @Test fun bulkActionsReachOnlyMailThatIsStillListed() = runTest {
        val host = testHost()
        val vm = open(host)
        val visible = launch { vm.foreground() }
        vm.toggle(quote); vm.toggle(weekend)
        // Another device archives one of the two.
        host.fake.deliver(host.fake.thread(weekend).single().copy(folder = "archive"))
        advanceTimeBy(3000); runCurrent()
        assertFalse(weekend in vm.keys())
        assertEquals(setOf(quote), vm.selected)
        vm.act(Target.Selection, Mutation.trash); runCurrent()
        assertEquals(listOf(quote), host.fake.operations("mutate").single().keys())
        assertEquals("archive", host.fake.thread(weekend).single().folder)
        visible.cancelAndJoin()
    }

    @Test fun showingOtherMailEndsTheSelection() = runTest {
        val vm = open(testHost())
        val changes = listOf<Mailbox.() -> Unit>({ choose(null, Folder.starred) }, { narrow("personal") }, { search("quote", 0) }, { show(Place.Drafts) })
        for (change in changes) {
            vm.choose(null, Folder.inbox); runCurrent()
            vm.toggle(quote)
            vm.change(); runCurrent()
            assertNull(vm.selected)
            vm.act(Target.Selection, Mutation.trash); runCurrent()
            assertEquals("The selected mail is no longer in this list.", vm.notice?.text)
        }
    }

    private fun TestScope.openInbox(host: TestHost, count: Int): Mailbox {
        host.fake.install()
        host.fake.messages.clear()
        host.fake.messages += (1..count).map { mail(it, NOW - it) }
        return open(host)
    }
    private fun work(numbers: Iterable<Int>) = numbers.mapTo(mutableSetOf()) { ThreadKey("work", "t$it") }

    @Test fun selectAllMarksOnlyLoadedMailAndSaysSo() = runTest {
        val host = testHost()
        val vm = openInbox(host, 120)
        assertEquals("Select all loaded", vm.selectAllLabel)
        vm.selectAll()
        assertEquals(work(1..50), vm.selected)
        assertNull(vm.selectAllLabel)
        // Rows that load later stay unmarked until they are asked for.
        vm.more(); runCurrent()
        assertEquals(work(1..50), vm.selected)
        assertEquals("Select all loaded", vm.selectAllLabel)
        vm.more(); runCurrent()
        assertEquals("Select all", vm.selectAllLabel)
        vm.selectAll()
        assertEquals(work(1..120), vm.selected)
        vm.clearSelection()
        assertEquals(emptySet<ThreadKey>(), vm.selected)
        vm.act(Target.Selection, Mutation.archive); runCurrent()
        assertTrue(host.fake.operations("mutate").isEmpty())
        // Mail that has not been downloaded is not part of all.
        host.fake.incomplete = true
        vm.reload(); runCurrent()
        assertEquals("Select all loaded", vm.selectAllLabel)
    }

    @Test fun aLongListOffersItsFirst500AsOneReversibleAction() = runTest {
        val host = testHost()
        val vm = openInbox(host, 620)
        while (vm.page!!.more) { vm.more(); runCurrent() }
        assertEquals("Select first 500", vm.selectAllLabel)
        vm.selectAll()
        assertEquals(work(1..500), vm.selected)
        assertNull(vm.selectAllLabel)
        // One more is refused, rather than marked and left out of the action.
        vm.toggle(ThreadKey("work", "t501"))
        assertEquals(work(1..500), vm.selected)
        assertEquals("You can select up to 500 threads at a time.", vm.notice?.text)
        vm.notice = null
        vm.toggle(ThreadKey("work", "t500")); vm.toggle(ThreadKey("work", "t501"))
        val chosen = work(1..499) + ThreadKey("work", "t501")
        assertEquals(chosen, vm.selected)
        vm.act(Target.Selection, Mutation.archive); runCurrent()
        assertEquals(chosen, host.fake.operations("mutate").single().keys().toSet())
        assertNull(vm.selected)
        assertEquals("500 threads moved to Done", vm.notice?.text)
        vm.notice!!.perform(); runCurrent()
        assertEquals(1, host.fake.operations("undo").size)
        assertTrue(host.fake.messages.all { it.folder == "inbox" })
    }

    @Test fun selectingTheFirst500NeverUnmarksMailFurtherDown() = runTest {
        val vm = openInbox(testHost(), 620)
        while (vm.page!!.more) { vm.more(); runCurrent() }
        val far = ThreadKey("work", "t600")
        vm.toggle(far)
        assertNull(vm.selectAllLabel)
        vm.selectAll()
        assertEquals(setOf(far), vm.selected)
    }

    @Test fun newMailNeitherJoinsTheSelectionNorPushesRowsOutOfIt() = runTest {
        val host = testHost()
        val vm = openInbox(host, 130)
        vm.selectAll()
        // One marked thread moves up with a reply, while new mail takes the places of others.
        host.fake.deliver(mail(50, NOW + 1).copy(id = "reply"))
        (501..503).forEach { host.fake.deliver(mail(it, NOW)) }
        vm.reload(); runCurrent()
        assertEquals(work(1..50), vm.selected)
        assertTrue(vm.keys().containsAll(work(1..50) + work(501..503)))
        vm.act(Target.Selection, Mutation.archive); runCurrent()
        assertEquals(work(1..50), host.fake.operations("mutate").single().keys().toSet())
        assertTrue(host.fake.thread(ThreadKey("work", "t501")).all { it.folder == "inbox" })
    }

    @Test fun lookingForMarkedMailThatLeftDoesNotLoadTheWholeList() = runTest {
        val host = testHost()
        val vm = openInbox(host, 620)
        vm.toggle(ThreadKey("work", "t1")); vm.toggle(ThreadKey("work", "t50"))
        host.fake.deliver(host.fake.thread(ThreadKey("work", "t50")).single().copy(folder = "archive"))
        vm.reload(); runCurrent()
        assertEquals(work(1..1), vm.selected)
        assertEquals(50, vm.page?.rows?.size)
    }

    @Test fun selectAllStaysInsideTheAccountAndUnreadFilter() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.messages.clear()
        host.fake.messages += (1..8).map { mail(it, NOW - it).copy(accountId = if (it % 2 == 0) "personal" else "work", unread = it <= 4) }
        val vm = open(host)
        vm.selectAll()
        assertEquals(8, vm.selected?.size)
        vm.narrow("personal"); runCurrent()
        assertNull(vm.selected)
        vm.selectAll()
        assertEquals(4, vm.selected?.size)
        vm.toggleUnread(); runCurrent()
        assertNull(vm.selected)
        vm.selectAll()
        val shown = setOf(ThreadKey("personal", "t2"), ThreadKey("personal", "t4"))
        assertEquals(shown, vm.selected)
        vm.act(Target.Selection, Mutation.archive); runCurrent()
        assertEquals(shown, host.fake.operations("mutate").single().keys().toSet())
    }

    // List

    @Test fun newMailDoesNotShortenAListThatWasExtended() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.messages.clear()
        host.fake.messages += (1..130).map { mail(it, NOW - it) }
        val vm = open(host)
        val visible = launch { vm.foreground() }
        assertEquals(50, vm.page?.rows?.size)
        vm.more(); runCurrent()
        assertEquals(100, vm.page?.rows?.size)
        host.fake.deliver(mail(500, NOW))
        advanceTimeBy(3000); runCurrent()
        assertEquals(100, vm.page?.rows?.size)
        assertEquals("t500", vm.keys().first().threadId)
        vm.more(); runCurrent()
        assertEquals(131, vm.page?.rows?.size)
        assertFalse(vm.page!!.more)
        // Another view starts over.
        vm.choose(null, Folder.all); runCurrent()
        assertEquals(50, vm.page?.rows?.size)
        visible.cancelAndJoin()
    }

    @Test fun reachingTheEndDuringAReloadStillLoadsMore() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.messages.clear()
        host.fake.messages += (1..130).map { mail(it, NOW - it) }
        val vm = open(host)
        vm.reload(); vm.more(); runCurrent()
        assertEquals(100, vm.page?.rows?.size)
        // Asking twice does not start over.
        host.fake.calls.clear()
        vm.more(); vm.more(); runCurrent()
        assertEquals(130, vm.page?.rows?.size)
        assertEquals(1, host.fake.operations("list").size)
    }

    @Test fun oneListKeepsEveryRowWithItsMailbox() = runTest {
        val vm = open(testHost())
        assertEquals(mapOf("work" to "Work", "personal" to "Personal"), vm.labels)
        assertEquals(setOf("work", "personal"), vm.keys().map { it.accountId }.toSet())
        vm.narrow("personal"); runCurrent()
        assertEquals(setOf("personal"), vm.keys().map { it.accountId }.toSet())
    }

    @Test fun searchWaitsForAPauseAndExplainsWhatItCannotRead() = runTest {
        val host = testHost()
        val vm = open(host)
        host.fake.calls.clear()
        for (text in listOf("r", "re", "renewal")) { vm.search(text); advanceTimeBy(50) }
        // A rapid sequence coalesces. The first page still starts within 100 ms of the final letter.
        assertTrue(host.fake.operations("list").isEmpty())
        advanceTimeBy(49); runCurrent()
        assertEquals(listOf("renewal"), host.fake.operations("list").map { it.getValue("query").jsonPrimitive.content })
        assertEquals(listOf(ThreadKey("personal", "renewal")), vm.keys())
        vm.search("after:monday", 0); runCurrent()
        assertEquals("search", vm.listProblem)
    }

    @Test fun searchOpensOnlyTheTappedResultAndNeverAReloadedMatchOrDraft() = runTest {
        val host = testHost()
        val vm = open(host)
        val row = vm.page!!.rows.single { it.key == quote }
        val (old, latest) = host.fake.thread(quote)
        val match = SearchMatch(old.id, old.at, old.folder, true, "body", "800")
        val draft = latest.copy(id = "draft", folder = "drafts", at = latest.at + 1)
        host.fake.deliver(draft)
        fun result(hit: SearchMatch) {
            host.fake.answers["list"] = Json.encodeToJsonElement(vm.page!!.copy(rows = listOf(row.copy(searchMatch = hit))))
        }
        result(match)
        vm.openSearch(); vm.search("800", 0); runCurrent()
        val tapped = vm.page!!.rows.single()
        vm.open(tapped); runCurrent()
        assertEquals(old.id, vm.visit?.matchId)
        assertEquals(listOf(old.id, latest.id), vm.messages.map { it.id })
        result(match.copy(messageId = draft.id, at = draft.at))
        vm.reload(); runCurrent()
        assertEquals(old.id, vm.visit?.matchId)
        vm.open(vm.page!!.rows.single()); runCurrent()
        assertNull(vm.visit?.matchId)
        assertEquals(latest.id, vm.messages.last().id)
        vm.closeThread(); vm.open(tapped); runCurrent()
        assertNull(vm.opened)
        host.fake.answers.remove("list")
        vm.narrow("personal"); vm.open(tapped); runCurrent()
        assertNull(vm.opened)
        assertTrue(vm.messages.isEmpty())
    }

    @Test fun readingAnEarlierHitLeavesTheLatestSenderAsTheReplyTarget() = runTest {
        val host = testHost()
        val vm = open(host)
        val row = vm.page!!.rows.single { it.key == quote }
        val (old, latest) = host.fake.thread(quote)
        host.fake.deliver(old.copy(from = "earlier@example.org"))
        val hit = SearchMatch(old.id, old.at, old.folder, true, "sender", "earlier@example.org")
        host.fake.answers["list"] = Json.encodeToJsonElement(vm.page!!.copy(rows = listOf(row.copy(searchMatch = hit))))
        vm.openSearch(); vm.search("earlier", 0); runCurrent()
        vm.open(vm.page!!.rows.single()); runCurrent()
        assertEquals(old.id, vm.visit?.matchId)
        vm.compose("work", Mode.reply); runCurrent()
        assertEquals(latest.from, vm.editor!!.draft.to)
    }

    @Test fun onlyAnExactBodyRangeOnTheSelectedMessageCanBeHighlighted() {
        val message = mail(1, NOW).copy(body = "🌻 800 + 900")
        val key = ThreadKey(message.accountId, message.threadId)
        val range = SearchHighlight(3, 3)
        val hit = SearchMatch(message.id, NOW, "inbox", false, "body", "800 + 900",
            listOf(SearchHighlight(0, 3), SearchHighlight(6, 3)), range)
        assertEquals(range, hit.bodyHit(key, message))
        assertNull(hit.bodyHit(key.copy(accountId = "other"), message))
        assertNull(hit.bodyHit(key.copy(threadId = "other"), message))
        assertNull(hit.bodyHit(key, message.copy(folder = "drafts")))
        for (bad in listOf(hit.copy(messageId = "other"), hit.copy(at = NOW - 1), hit.copy(folder = "drafts"),
            hit.copy(field = "subject"), hit.copy(bodyRange = null), hit.copy(highlights = emptyList()),
            hit.copy(bodyRange = SearchHighlight(9, 3)), hit.copy(bodyRange = SearchHighlight(3, Int.MAX_VALUE)),
            hit.copy(highlights = listOf(SearchHighlight(-1, 3))), hit.copy(bodyRange = SearchHighlight(1, 3))))
            assertNull(bad.bodyHit(key, message))
        val visit = ThreadVisit(key, true, hit)
        visit.checkMatch(listOf(message))
        assertEquals(message.id, visit.matchId)
        visit.checkMatch(listOf(message.copy(body = "🌻 650 + 800")))
        visit.checkMatch(listOf(message))
        assertNull(visit.matchId)
    }

    @Test fun staleAndCrossMailboxHitsCannotBeReactivatedByRefresh() {
        val message = mail(1, NOW)
        val latest = message.copy(id = "latest", at = NOW + 1)
        val hit = SearchMatch(message.id, message.at, "inbox", true, "body", "Body")
        for (other in listOf(message.copy(accountId = "personal"), message.copy(threadId = "another"),
            message.copy(folder = "drafts"), message.copy(at = NOW - 1), message.copy(id = "another"))) {
            val visit = ThreadVisit(ThreadKey(message.accountId, message.threadId), true, hit)
            visit.checkMatch(listOf(other, latest))
            visit.checkMatch(listOf(message, latest))
            assertNull(visit.matchId)
        }
    }

    @Test fun delayedKeyboardInputCannotRestoreAClearedSearchOrChangeAnotherInbox() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        assertTrue(vm.editSearch("", "renewal"))
        vm.closeSearch()
        assertFalse(vm.editSearch("renewal", "renewal"))
        assertFalse(vm.editSearch("", "renewal"))
        advanceTimeBy(300); runCurrent()
        assertEquals("", vm.terms)
        assertEquals(setOf("work", "personal"), vm.keys().map { it.accountId }.toSet())
        vm.openSearch()
        vm.narrowSearch("from:")
        assertFalse(vm.editSearch("", "renewal"))
        assertTrue(vm.editSearch("from:", "from:maya"))
        vm.choose("work")
        assertFalse(vm.editSearch("from:maya", "from:maya "))
        advanceTimeBy(300); runCurrent()
        assertEquals("", vm.terms)
        assertEquals(setOf("work"), vm.keys().map { it.accountId }.toSet())
    }

    @Test fun temporarySearchScopeSurvivesClearAndReturnsToUnreadWithoutRestoringSelection() = runTest {
        val vm = open(testHost())
        vm.choose("work"); vm.toggleUnread(); runCurrent()
        val original = vm.keys()
        vm.toggle(quote)
        vm.openSearch()
        assertNull(vm.selected)
        vm.search("weekend", 0)
        vm.narrow("personal", forSearch = true)
        vm.openSearch()
        vm.narrow(null, forSearch = true)
        vm.search("", 0); runCurrent()
        assertTrue(vm.searching)
        assertNull(vm.filter)
        vm.toggle(weekend)
        vm.closeSearch(); runCurrent()
        assertEquals("work", vm.filter)
        assertTrue(vm.unreadOnly)
        assertNull(vm.selected)
        assertEquals(original, vm.keys())
    }

    @Test fun temporarySearchScopeNeverReturnsToARemovedOrReplacedOwner() = runTest {
        for (replace in listOf(false, true)) {
            val host = testHost()
            val owners = host.fake.install().accounts.toMutableList()
            val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), owners) {}
            vm.choose("personal", Folder.sent); runCurrent()
            vm.openSearch()
            vm.rememberSearchPosition { MailPosition("old", 12, 5) }
            vm.narrow("work", forSearch = true)
            vm.search("quote", 0); runCurrent()
            val previous = owners.single { it.id == "personal" }
            owners.remove(previous)
            if (replace) owners.add(previous.copy())
            vm.closeSearch(); runCurrent()
            assertEquals("work" to Folder.sent, vm.filter to vm.folder)
            assertNull(vm.returnPosition)
            assertNull(vm.selected)
        }
    }

    @Test fun permanentMailboxChoiceSurvivesLaterTemporaryAndSavedSearchScopes() = runTest {
        val host = testHost()
        host.fake.install()
        host.engine.saveSearch("work", "Quotes", "quote")
        for (account in host.fake.accounts) host.engine.saveSearch(account.id, "Studio", "ceramics")
        val vm = open(host)
        vm.openSearch()
        vm.search("quote", 0)
        vm.narrow("work", forSearch = true)
        vm.narrow("personal")
        vm.narrow(null, forSearch = true)
        vm.rememberSearchPosition { error("The search results are not the previous mailbox") }
        vm.back(); runCurrent()
        assertEquals("personal", vm.filter)
        assertEquals(0, vm.returnPosition?.index)
        vm.openSearch()
        vm.narrow("personal")
        vm.run(vm.searches.single { it.name == "Quotes" }); runCurrent()
        assertEquals("work", vm.filter)
        assertEquals(listOf(quote), vm.keys())
        vm.run(vm.searches.single { it.name == "Studio" }); runCurrent()
        assertNull(vm.filter)
        assertTrue(weekend in vm.keys())
        vm.closeSearch(); runCurrent()
        assertEquals("personal", vm.filter)
        assertTrue(vm.query.isEmpty())
    }

    @Test fun draftsCommandFromAResultReturnsToThePermanentInbox() = runTest {
        checkBoxCommand(MailCommand.Drafts, Place.Drafts)
    }

    @Test fun outboxCommandFromAResultReturnsToThePermanentInbox() = runTest {
        checkBoxCommand(MailCommand.Outbox, Place.Outbox)
    }

    private fun TestScope.checkBoxCommand(command: MailCommand, destination: Place) {
        val vm = open(testHost())
        vm.choose("personal", Folder.sent)
        vm.openSearch()
        vm.rememberSearchPosition { MailPosition("old", 12, 5) }
        vm.narrow("work", forSearch = true)
        vm.search("quote", 0); runCurrent()
        vm.open(vm.page!!.rows.single { it.key == quote }); runCurrent()
        assertTrue(vm.goTo(command)); runCurrent()
        assertEquals("personal" to destination, vm.filter to vm.place)
        assertFalse(vm.searching)
        assertNull(vm.returnPosition)
        assertNull(vm.opened)
        vm.back(); runCurrent()
        assertEquals(Place.Mail, vm.place)
        assertEquals("personal" to Folder.inbox, vm.filter to vm.folder)
        assertEquals(setOf("personal"), vm.keys().map { it.accountId }.toSet())
        assertNull(vm.returnPosition)
    }

    @Test fun folderCommandsFromAnOpenSearchResultUseThePermanentAccount() = runTest {
        val vm = open(testHost())
        vm.choose("personal", Folder.inbox)
        vm.openSearch()
        vm.narrow("work", forSearch = true)
        vm.search("quote", 0); runCurrent()
        vm.open(vm.page!!.rows.single { it.key == quote }); runCurrent()
        assertTrue(vm.goTo(MailCommand.Archived)); runCurrent()
        assertFalse(vm.searching)
        assertNull(vm.opened)
        assertEquals("personal" to Folder.archive, vm.filter to vm.folder)
    }

    @Test fun temporarySearchScopeCannotOverrideReminderDraftOrOutboxNavigation() = runTest {
        val vm = open(testHost())
        vm.choose("personal", Folder.sent)
        vm.openSearch()
        vm.narrow("work", forSearch = true)
        vm.search("weekend")
        vm.choose("work", Folder.reminders)
        vm.narrow("personal", forSearch = true)
        assertFalse(vm.searching)
        assertNull(vm.returnPosition)
        vm.openSearch(); vm.back(); runCurrent()
        assertEquals("work" to Folder.reminders, vm.filter to vm.folder)

        for (destination in listOf(Place.Drafts, Place.Outbox)) {
            vm.choose("work")
            vm.openSearch()
            vm.narrow("personal", forSearch = true)
            vm.search("quote")
            vm.show(destination); runCurrent()
            assertEquals(destination, vm.place)
            assertFalse(vm.searching)
            assertEquals("personal", vm.filter)
            assertNull(vm.returnPosition)
            vm.back(); runCurrent()
            assertEquals("personal" to Folder.inbox, vm.filter to vm.folder)
        }
    }

    @Test fun unreadInboxFollowsTheAccountAndLeavesOutArchivedAndSnoozedMail() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.messages.replaceAll { if (it.threadId == "launch") it.copy(folder = "archive") else it }
        host.fake.snoozed[ThreadKey("work", "layouts")] = NOW + 600
        val vm = open(host)
        fun asked() = host.fake.operations("list").last().let { request ->
            listOf("accountId", "view", "query").map { request.getValue(it).jsonPrimitive.content }
        }
        vm.choose("work"); runCurrent()
        val all = vm.keys()
        vm.toggleUnread(); runCurrent()
        assertEquals(listOf(quote), vm.keys())
        assertEquals(listOf("work", "unreadInbox", ""), asked())
        vm.toggleUnread(); runCurrent()
        assertEquals(all, vm.keys())
        assertEquals(listOf("work", "inbox", ""), asked())

        vm.toggleUnread(); vm.narrow("personal"); runCurrent()
        assertEquals(listOf(weekend, ThreadKey("personal", "renewal")), vm.keys())
        vm.toggleUnread(); runCurrent()
        assertEquals("personal", vm.filter)
        assertEquals(listOf("personal", "inbox", ""), asked())
    }

    @Test fun unreadInboxAndSearchDoNotReplaceEachOther() = runTest {
        val host = testHost()
        val vm = open(host)
        fun asked() = host.fake.operations("list").last().let { it.getValue("view").jsonPrimitive.content to it.getValue("query").jsonPrimitive.content }
        vm.toggleUnread(); runCurrent()
        val unread = vm.keys()
        vm.openSearch(); vm.search("is:unread", 0); runCurrent()
        assertEquals("inbox" to "is:unread", asked())
        vm.toggleUnread(); runCurrent()
        assertEquals("is:unread", vm.query)
        assertTrue(vm.unreadOnly)
        vm.closeSearch(); runCurrent()
        assertEquals("unreadInbox" to "", asked())
        assertEquals(unread, vm.keys())
        vm.choose(null, Folder.sent); runCurrent()
        vm.toggleUnread(); runCurrent()
        assertFalse(vm.unreadOnly)
        assertEquals("sent" to "", asked())
    }

    @Test fun unreadInboxKeepsTheOpenThreadAndBackRestoresAllMail() = runTest {
        val vm = open(testHost())
        val all = vm.keys()
        vm.open(quote); runCurrent()
        vm.toggleUnread(); runCurrent()
        assertEquals(quote, vm.opened)
        vm.back()
        assertNull(vm.opened)
        assertTrue(vm.unreadOnly && vm.inside)
        vm.back(); runCurrent()
        assertFalse(vm.unreadOnly || vm.inside)
        assertEquals(all, vm.keys())
    }

    @Test fun relatedSearchKeepsPhrasesAndSelection() {
        val query = """subject:"airline" "is:related" flight receipts"""
        val tokens = SearchTokens(query)
        assertFalse(SearchFlag.Related in tokens)
        val selected = TextRange(query.length, 3)
        val added = tokens.toggle(SearchFlag.Related, selected)
        assertEquals("is:related $query", added.text)
        val restored = SearchTokens(added.text).toggle(SearchFlag.Related, added.selection)
        assertEquals(query, restored.text)
        assertEquals(selected, restored.selection)
    }

    @Test fun searchFlagsFollowStoreTokensAndRemoveEveryAliasWithoutChangingOtherText() = runTest {
        val vm = open(testHost())
        vm.choose("work", Folder.sent)
        vm.openSearch()
        val words = """subject:"a is:unread b"  label:"has:attachment is:starred" is:Unread HAS:Attachments İS:unread"""
        val input = """IS:RELATED is:related IS:"unread" "is:unread" $words HA"S":attachments has:attachment iS:starred"""
        val start = input.indexOf("label:")
        assertTrue(vm.editSearch("", TextFieldValue(input, TextRange(start + 5, start))))
        for (flag in SearchFlag.entries) {
            assertTrue(flag in vm.searchTokens)
            vm.toggleSearch(flag)
            assertFalse(flag in vm.searchTokens)
        }
        val label = words.indexOf("label:")
        assertEquals(words, vm.query)
        assertEquals(TextRange(label + 5, label), vm.searchInput.selection)
        assertEquals("work", vm.filter)
        assertEquals(Folder.sent, vm.folder)
        assertTrue(vm.searching)
        assertFalse(vm.editSearch(input, input))
    }

    @Test fun clearingQuickFlagsKeepsOtherFieldsSelectionAndPendingDateInOneEdit() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.choose("work", Folder.sent)
        vm.openSearch()
        val words = """Cc:"Lee Park"  subject:"a is:unread b" label:"Team is:starred" before:2026-12-25"""
        val tail = "after:2026-12-"
        val input = """IS:"unread" $words HAS:attachments has:attachment is:starred "is:unread" $tail"""
        val start = input.indexOf("Lee")
        assertTrue(vm.editSearch("", TextFieldValue(input, TextRange(input.length, start))))
        host.fake.calls.clear()
        vm.clearSearchFlags(input)
        runCurrent()
        val expected = "$words $tail"
        assertEquals(expected, vm.query)
        assertEquals(TextRange(expected.length, expected.indexOf("Lee")), vm.searchInput.selection)
        assertEquals(words, vm.terms)
        assertEquals(words, host.fake.operations("list").single().getValue("query").jsonPrimitive.content)
        assertFalse(vm.searchTokens.hasFlags)
        assertTrue(vm.searching)
        assertEquals("work", vm.filter)
        assertEquals(Folder.sent, vm.folder)
        assertFalse(vm.editSearch(input, input))
    }

    @Test fun clearingQuickFlagsIgnoresStaleQueriesOpenQuotesAndNonFlags() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        val old = "is:unread renewal"
        vm.search(old, 0)
        vm.search("is:starred renewal", 0)
        vm.clearSearchFlags(old)
        assertEquals("is:starred renewal", vm.query)
        for (query in listOf("is:starred subject:\"open", "subject:\"is:unread report\" is:Unread has:image")) {
            vm.search(query, 0)
            val before = vm.searchInput
            vm.clearSearchFlags(query)
            assertEquals(before, vm.searchInput)
        }
        vm.search("is:starred from:", 0)
        vm.clearSearchFlags(vm.query)
        assertEquals("from:", vm.query)
        assertEquals("", vm.terms)
        vm.search(" is:unread  has:attachments ", 0)
        vm.clearSearchFlags(vm.query)
        assertEquals(TextFieldValue(), vm.searchInput)
        assertTrue(vm.searching)
    }

    @Test fun clearingFlagsDoesNotTurnAQuotedSearchIntoAnInbox() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        for (quoted in listOf("\"has:\"", "\"is:\"", "award \"has:\"")) {
            vm.search("$quoted is:unread", 0)
            vm.clearSearchFlags(vm.query)
            assertEquals(quoted, vm.terms)
            assertFalse(vm.searchTokens.pending)
        }
        vm.search("from:\"", 0)
        assertTrue(vm.searchTokens.pending)
    }

    @Test fun addingFiltersChecksTheEnginesByteLimitButRemovingThemAlwaysWorks() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        val fits = "é".repeat(1019)
        vm.search(fits, 0)
        vm.toggleSearch(SearchFlag.Unread)
        assertEquals("is:unread $fits", vm.query)
        val entered = vm.searchInput
        vm.toggleSearch(SearchFlag.Starred)
        vm.narrowSearch("to:")
        assertEquals(entered, vm.searchInput)
        assertNotNull(vm.notice)
        vm.search("is:unread $fits!", 0)
        vm.toggleSearch(SearchFlag.Unread)
        assertEquals("$fits!", vm.query)
    }

    @Test fun togglesKeepTheCaretAndThePendingFieldAtTheEnd() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        for (tail in listOf("from:", "after:2026-12-", "label:")) {
            val original = "renewal  $tail"
            vm.search(original, 0)
            vm.toggleSearch(SearchFlag.Unread)
            assertEquals("is:unread $original", vm.query)
            assertEquals("is:unread renewal", vm.terms)
            assertEquals(TextRange(vm.query.length), vm.searchInput.selection)
            vm.narrowSearch("to:")
            assertEquals("is:unread $original", vm.query)
            vm.toggleSearch(SearchFlag.Unread)
            assertEquals(original, vm.query)
            assertEquals(TextRange(original.length), vm.searchInput.selection)
        }
    }

    @Test fun filterEditsLeaveOpenQuotesAloneAndKeepQuotedFieldNamesInTheQuery() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        val query = "is:starred subject:\"report is:unread from:"
        vm.search(query, 0)
        val original = vm.searchInput
        assertEquals(query, vm.terms)
        assertFalse(SearchFlag.Unread in vm.searchTokens)
        vm.toggleSearch(SearchFlag.Unread)
        vm.toggleSearch(SearchFlag.Starred)
        for (field in listOf("to:", "before:2026-12-20", labelQuery("Team mail"))) vm.narrowSearch(field)
        assertEquals(original, vm.searchInput)
        assertNotNull(vm.notice)
        vm.search(query + "\"", 0)
        assertEquals(query + "\"", vm.terms)
        vm.narrowSearch(labelQuery("Team mail"))
        assertEquals(query + "\" label:\"Team mail\"", vm.terms)
    }

    private fun Mailbox.typeSender(text: String, sender: SearchSender? = null): SenderEdit {
        editSender(sender)
        return senderEdit!!.also { it.text.setTextAndPlaceCursorAtEnd(text) }
    }

    @Test fun aSenderIsAddedEditedAndRemovedWithoutChangingTheRestOfTheSearch() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.choose("work", Folder.sent)
        vm.openSearch()
        val words = """is:unread subject:"note from:lee"  label:"Team mail" quote to:"""
        val caret = words.indexOf("quote") + 2
        assertTrue(vm.editSearch("", TextFieldValue(words, TextRange(caret))))
        assertTrue(vm.searchTokens.senders.isEmpty())
        host.fake.calls.clear()
        assertTrue(vm.applySender(vm.typeSender("  Maya \n Patel ")))
        runCurrent()
        assertEquals("from:\"Maya Patel\" $words", vm.query)
        assertEquals(vm.query.indexOf("quote") + 2, vm.searchInput.selection.start)
        assertEquals(vm.terms, host.fake.operations("list").single().getValue("query").jsonPrimitive.content)
        assertNull(vm.senderEdit)

        val sender = vm.searchTokens.senders.single()
        assertEquals("Maya Patel", sender.value)
        assertTrue(vm.applySender(vm.typeSender("maya@paper.example", sender)))
        assertEquals("from:maya@paper.example $words", vm.query)
        assertEquals(vm.query.indexOf("quote") + 2, vm.searchInput.selection.start)
        assertTrue(vm.removeSender(vm.searchTokens.senders.single()))
        assertEquals(words, vm.query)
        assertEquals(TextRange(caret), vm.searchInput.selection)
        assertEquals("work" to Folder.sent, vm.filter to vm.folder)
        assertTrue(vm.searching)
    }

    @Test fun everySenderInTheStoreIsKeptAndEditedOnItsOwn() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        vm.search("""from:maya SENDER:"Lee Park" from:maya fr"om":ana report ſender:x cc:from:y""", 0)
        val senders = vm.searchTokens.senders
        assertEquals(listOf("maya", "Lee Park", "maya", "ana"), senders.map { it.value })
        assertEquals(4, senders.toSet().size)
        // A first sender is only offered while there is none.
        vm.editSender()
        assertNull(vm.senderEdit)
        assertTrue(vm.applySender(vm.typeSender("sam", senders[2])))
        assertEquals("""from:maya SENDER:"Lee Park" from:sam fr"om":ana report ſender:x cc:from:y""", vm.query)
        assertFalse(vm.removeSender(senders[2]))
        assertTrue(vm.removeSender(senders[1]))
        assertEquals("""from:maya from:sam fr"om":ana report ſender:x cc:from:y""", vm.query)
        // Closing an unchanged field leaves even another spelling of the filter alone.
        vm.search("""report sender:"maya" """, 0)
        val before = vm.searchInput
        vm.editSender(vm.searchTokens.senders.single())
        assertTrue(vm.applySender(vm.senderEdit!!))
        assertEquals(before, vm.searchInput)
    }

    @Test fun aHalfTypedSenderIsFilledInsteadOfAddingASecondOne() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        vm.search("report from:", 0)
        assertTrue(vm.applySender(vm.typeSender("Maya Patel", vm.searchTokens.senders.single())))
        assertEquals("report from:\"Maya Patel\" ", vm.query)
        assertEquals(TextRange(vm.query.length), vm.searchInput.selection)
        assertEquals("report from:\"Maya Patel\"", vm.terms)
    }

    @Test fun senderNamesCannotEscapeTheirFilter() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        for ((typed, query) in listOf("Maya \"MJ\" Patel" to "from:\"Maya MJ Patel\"", "O\"Brien" to "from:\"O Brien\"",
            "x\" is:starred" to "from:\"x is:starred\"", "is:unread" to "from:is:unread",
            "Zoë\u00a0Lee\t\u0007" to "from:\"Zoë Lee\"")) {
            vm.search("report", 0)
            assertTrue(vm.applySender(vm.typeSender(typed)))
            assertEquals("$query report", vm.query)
            assertFalse(vm.searchTokens.hasFlags)
            assertFalse(vm.searchTokens.openQuote)
        }
        vm.search("report", 0)
        for (typed in listOf("", "  ", "\"\"", "--")) {
            assertFalse(vm.applySender(vm.typeSender(typed)))
            assertNotNull(vm.senderEdit)
        }
        assertEquals("report", vm.query)
    }

    @Test fun senderEditsRespectOpenQuotesAndTheEnginesByteLimit() = runTest {
        val vm = open(testHost())
        vm.openSearch()
        val open = "from:maya subject:\"open"
        vm.search(open, 0)
        val sender = vm.searchTokens.senders.single()
        vm.editSender(sender)
        assertNull(vm.senderEdit)
        assertFalse(vm.removeSender(sender))
        assertEquals(open, vm.query)
        assertNotNull(vm.notice)

        // Quotation marks opened behind the field keep it, so nothing typed is lost.
        vm.search("report", 0)
        val waiting = vm.typeSender("maya")
        vm.search("report \"open", 0)
        assertFalse(vm.applySender(waiting))
        assertSame(waiting, vm.senderEdit)
        vm.search("report \"open\"", 0)
        assertTrue(vm.applySender(waiting))
        assertEquals("from:maya report \"open\"", vm.query)

        val words = "x".repeat(2048 - "from:eeee ".length)
        vm.search("from:eeee $words", 0)
        // As many letters, but two bytes each.
        val long = vm.typeSender("éééé", vm.searchTokens.senders.single())
        assertFalse(vm.applySender(long))
        assertSame(long, vm.senderEdit)
        assertEquals("from:eeee $words", vm.query)
        long.text.setTextAndPlaceCursorAtEnd("éé")
        assertTrue(vm.applySender(long))
        assertEquals("from:éé $words", vm.query)
        vm.search("$words${"y".repeat(9)}", 0)
        assertFalse(vm.applySender(vm.typeSender("a@b.example")))
        vm.search("from:maya $words!!", 0)
        assertTrue(vm.removeSender(vm.searchTokens.senders.single()))
        assertEquals("$words!!", vm.query)
    }

    @Test fun cancelledOrStaleSenderEditsChangeNothing() = runTest {
        val host = testHost()
        val vm = open(host)
        fun unchanged(edit: SenderEdit) {
            val before = vm.searchInput
            assertFalse(vm.applySender(edit))
            assertEquals(before, vm.searchInput)
        }
        vm.openSearch()
        vm.editSender()
        assertNull(vm.senderEdit) // There is no search to refine yet.
        vm.search("from:maya report", 0)
        val sender = vm.searchTokens.senders.single()
        val cancelled = vm.typeSender("lee", sender)
        vm.cancelSender(cancelled)
        unchanged(cancelled)
        // Back closes the field before the search.
        val back = vm.typeSender("lee", sender)
        vm.back()
        assertNull(vm.senderEdit)
        assertTrue(vm.searching)
        unchanged(back)
        // Another edit of the words keeps the field. A change to its own sender does not.
        val kept = vm.typeSender("lee", sender)
        vm.toggleSearch(SearchFlag.Unread)
        assertSame(kept, vm.senderEdit)
        vm.search("is:unread from:ana report", 0)
        assertNull(vm.senderEdit)
        unchanged(kept)
        val account = vm.typeSender("lee", vm.searchTokens.senders.single())
        vm.narrow("work")
        assertNull(vm.senderEdit)
        unchanged(account)
        val closed = vm.typeSender("lee", vm.searchTokens.senders.single())
        vm.closeSearch()
        assertNull(vm.senderEdit)
        unchanged(closed)
        vm.openSearch(); vm.search("report", 0)
        val first = vm.typeSender("lee")
        vm.choose("personal")
        assertNull(vm.senderEdit)
        unchanged(first)
        // A repeated keyboard action applies once.
        vm.openSearch(); vm.search("report", 0)
        val once = vm.typeSender("lee")
        assertTrue(vm.applySender(once))
        unchanged(once)
        assertEquals("from:lee report", vm.query)
    }

    @Test fun halfTypedFiltersChangeNothingYet() = runTest {
        val host = testHost()
        val vm = open(host)
        fun asked() = host.fake.operations("list").map { it.getValue("query").jsonPrimitive.content }
        vm.openSearch(); vm.search("renewal", 0); runCurrent()
        vm.narrowSearch("from:"); runCurrent()
        assertEquals("renewal from:", vm.query)
        assertEquals(listOf(ThreadKey("personal", "renewal")), vm.keys())
        host.fake.calls.clear()
        vm.search("renewal from:registry", 0); runCurrent()
        vm.narrowSearch("is:unread"); runCurrent()
        assertEquals(listOf("renewal from:registry", "renewal from:registry is:unread"), asked())
    }

    @Test fun savedSearchesCoverTheMailboxesTheyWereSavedFor() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.search("quote", 0); vm.saveSearch("Quotes")
        vm.narrow("work"); vm.search("proof", 0); vm.saveSearch("Proofs"); runCurrent()
        assertEquals(listOf(SavedSearch("Proofs", "proof", setOf("work")), SavedSearch("Quotes", "quote", setOf("work", "personal"))), vm.searches)
        vm.run(vm.searches.last()); runCurrent()
        assertEquals(null to "quote", vm.filter to vm.query)
        vm.deleteSearch(vm.searches.last()); runCurrent()
        assertEquals(listOf("Proofs"), vm.searches.map { it.name })
        vm.notice!!.perform(); runCurrent()
        assertEquals(listOf("Proofs", "Quotes"), vm.searches.map { it.name })
    }

    private fun TestScope.addAccountAfterSaving(host: TestHost): Mailbox {
        val fake = host.fake.install(sample = false)
        fake.accounts.replaceAll { it.copy(provider = Provider.gmail) }
        val original = open(host, sample = false)
        original.search("estimate", 0)
        original.saveSearch("Quotes"); runCurrent()
        assertEquals(setOf("work", "personal"), original.searches.single().accounts)
        fake.savedSearchWrites.clear()
        fake.accounts += Account("third", Provider.gmail, "alex@studio.example", "Studio", emptyList(), "", false)
        fake.messages.clear()
        fake.messages += fake.accounts.mapIndexed { index, owner ->
            mail(index, NOW - index).copy(accountId = owner.id, subject = "Estimate for ${owner.name}")
        }
        return open(host, sample = false).also { it.openSearch() }
    }

    @Test fun savedSearchBatchUsesOneReadAndOneEditRegardlessOfMailboxCount() = runTest {
        val host = testHost()
        val fake = host.fake.install()
        fake.accounts += Account("third", Provider.gmail, "alex@studio.example", "Studio", emptyList(), "", true)
        fun requests() = fake.calls.map { it.getValue("op").jsonPrimitive.content }
            .filter { it in setOf("searches", "saveSearch", "savedSearches", "editSavedSearch") }
        val vm = open(host)
        assertEquals(listOf("savedSearches"), requests())
        vm.search("quote", 0); runCurrent()
        for (step in listOf("save", "delete", "undo")) {
            fake.calls.clear()
            when (step) {
                "save" -> vm.saveSearch("Quotes")
                "delete" -> vm.deleteSearch(vm.searches.single())
                "undo" -> vm.notice!!.perform()
            }
            runCurrent()
            assertEquals(step, listOf("editSavedSearch", "savedSearches"), requests())
            val edit = fake.operations("editSavedSearch").single()
            assertEquals(step == "delete", edit.getValue("remove").jsonPrimitive.boolean)
            assertEquals(fake.accounts.map { it.id }.toSet(), edit.getValue("accountIds").jsonArray.map { it.jsonPrimitive.content }.toSet())
            assertEquals(step == "delete", vm.searches.isEmpty())
        }
    }

    @Test fun savedSearchMalformedBatchCannotPublishAnyChoiceOrExpandTheCurrentSearch() = runTest {
        val host = testHost()
        val vm = addAccountAfterSaving(host)
        val old = vm.searches.first()
        vm.narrow("third", forSearch = true)
        vm.search("ceramics", 0); runCurrent()
        host.fake.answers["savedSearches"] = Json.parseToJsonElement("""[
            {"name":"Plans","query":"ceramics","accountIds":["third"]},
            {"name":"Quotes","query":"estimate","accountIds":["work","personal"]}
        ]""")
        vm.saveSearch("Plans"); runCurrent()
        assertTrue(vm.searches.isEmpty())
        assertEquals("Retry", vm.notice?.action)
        host.fake.calls.clear()
        vm.run(old); vm.deleteSearch(old); runCurrent()
        assertEquals("third" to "ceramics", vm.filter to vm.query)
        assertTrue(host.fake.operations("editSavedSearch").isEmpty())
        assertTrue(host.fake.operations("remoteSearch").isEmpty())
        assertTrue(host.fake.operations("list").isEmpty())
        host.fake.answers.remove("savedSearches")
        host.fake.calls.clear()
        vm.notice!!.perform(); runCurrent()
        assertEquals(1, host.fake.operations("savedSearches").size)
        assertTrue(host.fake.operations("editSavedSearch").isEmpty())
        assertEquals(3, vm.searches.size)
        vm.searchProvider(); runCurrent()
        assertEquals("third", host.fake.operations("remoteSearch").single().getValue("accountId").jsonPrimitive.content)
    }

    @Test fun savedSearchNeverIncludesANewMailboxLocallyOrOnline() = runTest {
        val host = testHost()
        val vm = addAccountAfterSaving(host)
        fun online() = host.fake.operations("remoteSearch").map { it.getValue("accountId").jsonPrimitive.content }
        val expected = mutableListOf<String>()
        for (id in listOf("work", "personal")) {
            vm.run(vm.searches.single { id in it.accounts }); runCurrent()
            val local = vm.keys().map { it.accountId }.toSet()
            assertEquals(expected, online())
            vm.searchProvider(); runCurrent()
            expected += id
            assertEquals(setOf(id) to expected, local to online())
            assertEquals(id, host.fake.operations("list").last()["accountId"]?.jsonPrimitive?.content)
            assertEquals("estimate", vm.query)
            vm.search("", 0); runCurrent()
        }
        assertEquals(setOf(setOf("work"), setOf("personal")), vm.searches.map { it.accounts }.toSet())
        vm.closeSearch(); runCurrent()
        assertNull(vm.filter)
        assertEquals(expected, online())
    }

    @Test fun savedSearchDeleteAndUndoTouchOnlyTheChosenCopy() = runTest {
        val host = testHost()
        val vm = addAccountAfterSaving(host)
        host.fake.calls.clear()
        vm.deleteSearch(vm.searches.single { "work" in it.accounts }); runCurrent()
        assertEquals(listOf("work"), host.fake.savedSearchWrites)
        assertEquals(setOf("personal"), vm.searches.single().accounts)
        vm.notice!!.perform(); runCurrent()
        assertEquals(listOf("work", "work"), host.fake.savedSearchWrites)
        assertEquals(setOf("work", "personal"), vm.searches.flatMap { it.accounts }.toSet())
        assertTrue(host.engine.searches("third").isEmpty())
    }

    @Test fun savedSearchDeletesQueuedTogetherEachRemoveTheirOwnCopyOnce() = runTest {
        val host = testHost()
        val vm = addAccountAfterSaving(host)
        val (first, second) = vm.searches
        host.fake.calls.clear()
        vm.deleteSearch(first)
        vm.deleteSearch(second)
        vm.deleteSearch(first)
        runCurrent()
        assertTrue(vm.searches.isEmpty())
        assertEquals(2, host.fake.operations("editSavedSearch").size)
        assertEquals(listOf(first.accounts.single(), second.accounts.single()), host.fake.savedSearchWrites)
    }

    @Test fun savedSearchRechecksTheMailboxBeforeAQueuedEditReachesTheBridge() = runTest {
        for (action in listOf("save", "delete", "undo")) {
            val io = GatedDispatcher()
            val host = TestHost(backgroundScope, io) { 0 }
            val owners = host.fake.install().accounts
            val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), owners) {}
            vm.narrow("work"); vm.search("quote", 0); vm.saveSearch("Quotes"); runCurrent()
            val row = vm.searches.single()
            if (action == "undo") { vm.deleteSearch(row); runCurrent() }
            host.fake.calls.clear()
            io.holding = true
            when (action) {
                "save" -> vm.saveSearch("More quotes")
                "delete" -> vm.deleteSearch(row)
                "undo" -> vm.notice!!.perform()
            }
            runCurrent()
            val index = owners.indexOfFirst { it.id == "work" }
            owners[index] = owners[index].copy()
            io.resume(); runCurrent()
            assertTrue(action, host.fake.operations("editSavedSearch").isEmpty())
            assertTrue(action, host.fake.operations("savedSearches").isEmpty())
        }
    }

    @Test fun savedSearchUnifiesOnlyAfterSavingOnTheLastMissingAccount() = runTest {
        val host = testHost()
        val vm = addAccountAfterSaving(host)
        val old = vm.searches.first()
        vm.narrow("third", forSearch = true)
        vm.search("estimate", 0); runCurrent()
        assertFalse(vm.searchSavedHere)
        vm.saveSearch("Quotes"); runCurrent()
        val all = vm.searches.single()
        assertEquals(setOf("work", "personal", "third"), all.accounts)
        assertTrue(vm.searchSavedHere)
        host.fake.calls.clear()
        vm.run(old); vm.deleteSearch(old); runCurrent()
        assertEquals("third", vm.filter)
        assertTrue(host.fake.operations("editSavedSearch").isEmpty())
        vm.run(all); runCurrent()
        assertNull(vm.filter)
        assertEquals(all.accounts, vm.keys().map { it.accountId }.toSet())
        assertTrue(host.fake.operations("remoteSearch").isEmpty())
        vm.deleteSearch(all); runCurrent()
        assertTrue(vm.searches.isEmpty())
        vm.notice!!.perform(); runCurrent()
        assertEquals(listOf(all), vm.searches)
    }

    @Test fun savedSearchNameConflictPreservesBothDefinitionsAndTheEmptyMailbox() = runTest {
        val host = testHost()
        val vm = addAccountAfterSaving(host)
        host.engine.saveSearch("work", "Quotes", "quote")
        host.fake.calls.clear()
        vm.search("ceramics", 0); vm.saveSearch(" Quotes "); runCurrent()
        assertEquals(1, host.fake.operations("editSavedSearch").size)
        assertTrue(host.fake.savedSearchWrites.isEmpty())
        assertEquals("Name in use. Choose another name.", vm.notice?.text)
        assertEquals("quote", host.engine.searches("work")["Quotes"])
        assertEquals("estimate", host.engine.searches("personal")["Quotes"])
        assertTrue(host.engine.searches("third").isEmpty())
        vm.narrow("third", forSearch = true)
        assertNull(vm.savedSearchNameProblem("Quotes"))
        vm.saveSearch("Quotes"); runCurrent()
        assertEquals("ceramics", host.engine.searches("third")["Quotes"])
        assertEquals(3, vm.searches.size)
    }

    @Test fun savedSearchRechecksLaterOwnersBeforeWritingTheFirstOne() = runTest {
        val host = testHost()
        val vm = addAccountAfterSaving(host)
        host.fake.calls.clear()
        vm.narrow("personal", forSearch = true)
        vm.search("estimate", 0); vm.saveSearch("Orders")
        vm.narrow(null, forSearch = true)
        vm.search("ceramics", 0); vm.saveSearch("Orders"); runCurrent()
        assertEquals("Name in use. Choose another name.", vm.notice?.text)
        assertEquals(2, host.fake.operations("editSavedSearch").size)
        assertEquals(listOf("personal"), host.fake.savedSearchWrites)
        assertEquals("estimate", host.engine.searches("personal")["Orders"])
    }

    @Test fun savedSearchCanFinishAPartialSaveWithoutRewritingMatchingCopies() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.search("quote", 0)
        host.fake.failAfterFirstSearchWrite = true
        vm.saveSearch("Quotes"); runCurrent()
        assertEquals(MailError("storage").description, vm.notice?.text)
        assertEquals(setOf(vm.accounts.first().id), vm.searches.single().accounts)
        assertFalse(vm.searchSavedHere)
        assertNull(vm.savedSearchNameProblem("Quotes"))
        vm.saveSearch("Quotes"); runCurrent()
        assertEquals(vm.accounts.map { it.id }, host.fake.savedSearchWrites)
        assertTrue(vm.searchSavedHere)
    }

    @Test fun savedSearchLostEditReplyReadsTheCommittedCopiesWithoutRepeatingTheEdit() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.search("quote", 0); runCurrent()
        host.fake.calls.clear()
        host.fake.loseReply += "editSavedSearch"
        vm.saveSearch("Quotes"); runCurrent()
        assertEquals(MailError("storage").description, vm.notice?.text)
        assertEquals(1, host.fake.operations("editSavedSearch").size)
        assertEquals(1, host.fake.operations("savedSearches").size)
        assertEquals(vm.accounts.map { it.id }.toSet(), vm.searches.single().accounts)
        assertTrue(vm.searchSavedHere)
    }

    @Test fun savedSearchMissingLastCopyBlocksTheEntireDeleteAndRefreshesTheList() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.search("quote", 0); vm.saveSearch("Quotes"); runCurrent()
        val all = vm.searches.single()
        host.engine.saveSearch(all.accounts.last(), all.name, null)
        host.fake.savedSearchWrites.clear()
        vm.deleteSearch(all); runCurrent()
        assertTrue(host.fake.savedSearchWrites.isEmpty())
        assertEquals("This saved search has changed.", vm.notice?.text)
        assertEquals(setOf(all.accounts.first()), vm.searches.single().accounts)
    }

    @Test fun savedSearchPartialDeleteReplacesTheAllRowAndKeepsTheError() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.search("quote", 0); vm.saveSearch("Quotes"); runCurrent()
        val all = vm.searches.single()
        host.fake.failAfterFirstSearchWrite = true
        vm.deleteSearch(all); runCurrent()
        assertEquals(MailError("storage").description, vm.notice?.text)
        val remaining = vm.searches.single()
        assertEquals(all.accounts.drop(1).toSet(), remaining.accounts)
        host.fake.calls.clear()
        vm.deleteSearch(all); runCurrent()
        assertTrue(host.fake.operations("editSavedSearch").isEmpty())
        vm.deleteSearch(remaining); runCurrent()
        assertTrue(vm.searches.isEmpty())
    }

    @Test fun savedSearchFailedReloadHidesStaleRowsAndRetryOnlyReads() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.search("quote", 0); vm.saveSearch("Quotes"); runCurrent()
        val all = vm.searches.single()
        host.fake.calls.clear()
        host.fake.failAfterFirstSearchWrite = true
        host.fake.failures["savedSearches"] = "unavailable"
        vm.deleteSearch(all); runCurrent()
        assertEquals(1, host.fake.operations("editSavedSearch").size)
        assertEquals(1, host.fake.operations("savedSearches").size)
        assertTrue(vm.searches.isEmpty())
        assertEquals(MailError("storage").description, vm.notice?.text)
        assertEquals("Retry", vm.notice?.action)
        host.fake.failures.clear()
        host.engine.saveSearch(all.accounts.first(), "Quotes", "revised")
        host.fake.calls.clear()
        vm.notice!!.perform(); runCurrent()
        assertTrue(host.fake.operations("editSavedSearch").isEmpty())
        assertEquals(1, host.fake.operations("savedSearches").size)
        assertEquals("revised", vm.searches.single { all.accounts.first() in it.accounts }.query)
        assertEquals("quote", vm.searches.single { all.accounts.last() in it.accounts }.query)
    }

    @Test fun savedSearchDeleteCannotEraseAChangedDefinitionWithTheSameName() = runTest {
        val host = testHost()
        val vm = addAccountAfterSaving(host)
        val old = vm.searches.single { "work" in it.accounts }
        host.engine.saveSearch("work", old.name, "revised")
        host.fake.calls.clear()
        vm.deleteSearch(old); runCurrent()
        assertEquals(1, host.fake.operations("editSavedSearch").size)
        assertTrue(host.fake.savedSearchWrites.isEmpty())
        assertEquals("This saved search has changed.", vm.notice?.text)
        assertEquals("revised", vm.searches.single { "work" in it.accounts }.query)
        assertEquals("estimate", vm.searches.single { "personal" in it.accounts }.query)
    }

    @Test fun staleSavedSearchCannotRunOrDeleteAfterAddingRemovingOrReplacingAnAccount() = runTest {
        for (change in listOf("add", "remove", "replace")) {
            val host = testHost()
            val owners = host.fake.install().accounts
            val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), owners) {}
            if (change != "add") vm.narrow("work")
            vm.search("quote", 0); vm.saveSearch("Quotes"); runCurrent()
            val stale = vm.searches.single()
            vm.choose("personal", Folder.sent); vm.openSearch(); vm.search("ceramics", 0); runCurrent()
            val index = owners.indexOfFirst { it.id == "work" }
            when (change) {
                "add" -> owners += owners[index].copy(id = "third", email = "alex@studio.example")
                "remove" -> owners.removeAt(index)
                "replace" -> owners[index] = owners[index].copy()
            }
            host.fake.calls.clear()
            vm.run(stale); vm.deleteSearch(stale); runCurrent()
            assertEquals(change, "personal" to "ceramics", vm.filter to vm.query)
            assertTrue(change, host.fake.operations("editSavedSearch").isEmpty())
            assertTrue(change, host.fake.operations("remoteSearch").isEmpty())
        }
    }

    @Test fun savedSearchUndoCannotWriteToAReplacementOrOverwriteANewDefinition() = runTest {
        for (replace in listOf(true, false)) {
            val host = testHost()
            val owners = host.fake.install().accounts
            val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), owners) {}
            vm.narrow("work")
            vm.search("quote", 0); vm.saveSearch("Quotes"); runCurrent()
            vm.deleteSearch(vm.searches.single()); runCurrent()
            val undo = vm.notice!!
            if (replace) {
                val index = owners.indexOfFirst { it.id == "work" }
                owners[index] = owners[index].copy()
            } else host.engine.saveSearch("work", "Quotes", "revised")
            host.fake.calls.clear()
            host.fake.savedSearchWrites.clear()
            undo.perform(); runCurrent()
            assertEquals(if (replace) 0 else 1, host.fake.operations("editSavedSearch").size)
            assertTrue(host.fake.savedSearchWrites.isEmpty())
            assertEquals(if (replace) null else "revised", host.engine.searches("work")["Quotes"])
        }
    }

    @Test fun backLeavesOneThingAtATime() = runTest {
        val vm = open(testHost())
        val renewal = ThreadKey("personal", "renewal")
        assertFalse(vm.inside)
        vm.choose("personal", Folder.all); vm.openSearch(); vm.search("renewal", 0); runCurrent()
        vm.open(renewal); runCurrent()
        vm.compose("personal", Mode.reply); runCurrent()
        assertNotNull(vm.editor)
        vm.back(); runCurrent()
        assertNull(vm.editor)
        vm.show(Place.Settings); vm.back()
        assertEquals(Place.Mail to renewal, vm.place to vm.opened)
        vm.back()
        assertEquals(null to "renewal", vm.opened to vm.query)
        vm.toggle(renewal); vm.back()
        assertEquals(null to "renewal", vm.selected to vm.query)
        vm.back(); runCurrent()
        assertEquals(Triple(false, "", Folder.all), Triple(vm.searching, vm.query, vm.folder))
        vm.back(); runCurrent()
        assertEquals("personal" to Folder.inbox, vm.filter to vm.folder)
        assertFalse(vm.inside)
    }

    // Actions

    /** Release individual reads and writes in a known order without depending on wall time. */
    private class GatedDispatcher : CoroutineDispatcher() {
        private val pending = ArrayDeque<Runnable>()
        var holding = false
        override fun dispatch(context: CoroutineContext, block: Runnable) {
            if (holding) pending.addLast(block) else block.run()
        }
        fun step() = pending.removeFirst().run()
        fun resume() {
            holding = false
            while (pending.isNotEmpty()) step()
        }
    }

    @Test fun delayedSuggestionApprovalCannotSummarizeANewVisit() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = open(host)
        vm.open(quote); runCurrent()
        val actions = ReaderActions(vm, quote, vm.account(quote.accountId)!!)
        io.holding = true
        vm.allowSuggestions(quote.accountId, true, actions::current, vm::summarize)
        runCurrent()
        io.holding = false // Finish the new reader before releasing the old approval.
        vm.open(quote); runCurrent()
        assertTrue(vm.messages.isNotEmpty())
        io.resume(); runCurrent()
        assertTrue(quote.accountId in vm.assisted)
        assertTrue(host.fake.operations("summary").isEmpty())
        assertNull(vm.summary)
    }

    @Test fun summaryChecksTheDisplayedVersionsWithoutSendingBodiesOrUnsentMail() = runTest {
        val host = testHost()
        val fake = host.fake.install()
        fake.assisted += quote.accountId
        val base = fake.thread(quote).last().copy(unread = false, revision = "r1", labels = emptyList())
        fake.messages.removeAll { it.threadId == quote.threadId }
        fake.deliver(base.copy(id = "first", at = NOW - 3, contentVersion = "c1"))
        fake.deliver(base.copy(id = "later", at = NOW - 2, contentVersion = "c2", labels = listOf("spoke:body-unavailable")))
        fake.deliver(base.copy(id = "writing", at = NOW - 1, folder = "Drafts"))
        fake.deliver(base.copy(id = "queued", at = NOW, folder = "outbox"))
        val vm = open(host)
        vm.open(quote); runCurrent()
        fake.failures["summary"] = "conflict"
        vm.summarize(); runCurrent()
        assertEquals(Json.parseToJsonElement("""{"op":"summary","accountId":"work","threadId":"quote",
            "messages":[{"id":"first","revision":"r1","contentVersion":"c1"},
                {"id":"later","revision":"r1","contentVersion":"c2","bodyMissing":true}]}"""),
            fake.operations("summary").single())
        assertNull(vm.summary)
        assertFalse(vm.summarizing)
        assertTrue(vm.notice?.text.orEmpty().contains("Refresh"))
    }

    @Test fun summariesRequireEveryCitedRevisionToBeInTheReader() = runTest {
        val host = testHost()
        val fake = host.fake.install()
        fake.assisted += quote.accountId
        val vm = open(host)
        vm.open(quote); runCurrent()
        val mail = vm.messages.last()
        val valid = Summary.Source(mail.accountId, mail.threadId, mail.id, mail.revision)
        for (wrong in listOf(valid.copy(accountId = weekend.accountId), valid.copy(threadId = weekend.threadId),
            valid.copy(messageId = "arrival"), valid.copy(revision = "new"))) {
            val facts = listOf(Summary.Fact(valid), Summary.Fact(wrong))
            fake.answers["summary"] = Json.encodeToJsonElement(Summary("Wrong", facts.map { it.source.messageId }.distinct(), facts))
            vm.summarize(); runCurrent()
            assertNull(vm.summary)
            assertFalse(vm.summarizing)
        }
        fake.answers.remove("summary")
        vm.summarize(); runCurrent()
        assertNotNull(vm.summary)
        backgroundScope.launch { vm.foreground() }; runCurrent()
        fake.deliver(mail.copy(id = "editing", revision = "private", folder = "drafts", at = mail.at + 1))
        advanceTimeBy(3000); runCurrent()
        assertTrue(vm.messages.any { it.id == "editing" })
        assertNotNull(vm.summary)
        fake.deliver(mail.copy(revision = "new"))
        advanceTimeBy(3000); runCurrent()
        assertEquals("new", vm.messages.single { it.id == mail.id }.revision)
        assertNull(vm.summary)
    }

    @Test fun disablingSuggestionsClearsOnlyThatAccountAcrossWindows() = runTest {
        val host = testHost()
        host.fake.install().assisted.addAll(listOf(quote.accountId, weekend.accountId))
        val first = open(host)
        val second = open(host)
        first.open(quote); second.open(weekend); runCurrent()
        first.summarize(); second.summarize(); runCurrent()
        assertNotNull(first.summary)
        assertNotNull(second.summary)
        second.allowSuggestions(quote.accountId, false); runCurrent()
        assertNotNull(second.summary)
        assertNull(first.summary)
        assertFalse(quote.accountId in first.assisted)
        first.summarize(); runCurrent()
        assertEquals(2, host.fake.operations("summary").size)
        host.fake.loseReply += "setLocalAI"
        second.allowSuggestions(weekend.accountId, false); runCurrent()
        assertFalse(weekend.accountId in second.assisted)
        assertNull(second.summary)
    }

    @Test fun cancelledSummaryRepliesCannotOverwriteTheReopenedReader() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        host.fake.install().assisted += quote.accountId
        val vm = open(host)
        vm.open(quote); runCurrent()
        for (fail in listOf(false, true)) {
            if (fail) host.fake.failures["summary"] = "unavailable"
            io.holding = true
            vm.summarize(); runCurrent()
            io.step() // The bridge has replied, but the reader has not resumed.
            assertTrue(vm.summarizing)
            vm.open(quote)
            io.resume(); runCurrent()
            assertNull(vm.summary)
            assertNull(vm.notice)
            assertFalse(vm.summarizing)
        }
        assertEquals(2, host.fake.operations("summary").size)
    }

    @Test fun openingOnlyMarksLoadedUnreadRevisionsAndLeavesUndoAndLaterMailAlone() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        val fake = host.fake.install()
        val base = fake.thread(quote).last()
        fake.messages.removeAll { it.threadId == quote.threadId }
        fun add(id: String, at: Long, unread: Boolean = true, folder: String = "inbox") =
            fake.deliver(base.copy(id = id, at = NOW + at, unread = unread, folder = folder, revision = "0007"))
        add("read", 1, unread = false)
        add("old", 2)
        add("draft", 3, folder = "drafts")
        add("latest", 4)
        val vm = open(host)
        backgroundScope.launch { vm.foreground() }; runCurrent()
        vm.act(Target.One(weekend), Mutation.archive); runCurrent()
        val undo = checkNotNull(vm.notice)
        io.holding = true
        vm.open(vm.page!!.rows.single { it.key == quote }); runCurrent()
        io.step(); runCurrent()
        assertEquals(4, vm.messages.size)
        assertTrue(vm.messages.single { it.id == "draft" }.unread)
        val visit = vm.visit
        fake.deliver(fake.thread(quote).first { it.id == "old" }.copy(revision = "0008"))
        add("arrival", 5)
        io.resume(); runCurrent()
        assertEquals(Json.parseToJsonElement("""{"op":"markViewedRead","accountId":"work","threadId":"quote",
            "messages":[{"id":"old","revision":"0007"},{"id":"latest","revision":"0007"}]}"""),
            fake.operations("markViewedRead").single())
        assertEquals(listOf("old", "draft", "arrival"), vm.messages.filter { it.unread }.map { it.id })
        assertTrue(vm.visit!!.hasNewMessage)
        assertTrue(vm.readerUnread(vm.page!!.rows.single { it.key == quote }))
        assertSame(visit, vm.visit)
        assertSame(undo, vm.notice)
        undo.perform(); runCurrent()
        assertTrue(weekend in vm.keys())
        advanceTimeBy(3_000); runCurrent()
        assertEquals(1, fake.operations("markViewedRead").size)
        assertTrue(fake.thread(quote).last().unread)
    }

    @Test fun immediateMarkUnreadWinsBeforeTheOpenWriteOrItsListRefresh() = runTest {
        for (swipe in listOf(false, true)) {
            val io = GatedDispatcher()
            val host = TestHost(backgroundScope, io) { 0 }
            val fake = host.fake.install()
            val other = quote.copy(accountId = weekend.accountId)
            fake.deliver(fake.thread(quote).last().copy(accountId = other.accountId, id = "other", unread = true))
            val vm = open(host)
            val window = launch { vm.foreground() }; runCurrent()
            vm.choose(null, Folder.unread); runCurrent()
            vm.act(Target.One(weekend), Mutation.archive); runCurrent()
            val undo = checkNotNull(vm.notice)
            fun row() = vm.page!!.rows.single { it.key == quote }
            val original = row()
            io.holding = true
            vm.open(original); runCurrent()
            io.step(); runCurrent()
            assertTrue(fake.operations("markViewedRead").isEmpty())
            assertFalse(vm.readerUnread(row()))
            assertFalse(vm.readerUnread(null))
            assertTrue(vm.page!!.rows.single { it.key == other }.unread)
            assertSame(undo, vm.notice)
            if (swipe) {
                while (fake.operations("markViewedRead").isEmpty()) io.step()
                runCurrent()
                assertTrue(vm.reading)
                assertFalse(vm.readerUnread(row()))
                vm.back()
                vm.swipe(original, Swipe.Read)
            } else {
                vm.act(Target.One(quote), Mutation.read(vm.readerUnread(row())))
            }
            assertNull(vm.opened)
            assertTrue(row().unread)
            io.resume(); runCurrent()
            advanceTimeBy(3_000); runCurrent()
            assertEquals(1, fake.operations("markViewedRead").size)
            assertTrue(fake.thread(quote).all { it.unread })
            assertTrue(row().unread)
            assertEquals("Marked unread · Action 2", vm.notice?.text)
            window.cancelAndJoin()
        }
    }

    @Test fun aPartialBodyOrANewerListRowStaysUnreadDuringOpen() = runTest {
        for (partial in listOf(true, false)) {
            val io = GatedDispatcher()
            val host = TestHost(backgroundScope, io) { 0 }
            val fake = host.fake.install()
            val snapshot = fake.readerThread(quote)
            if (!partial) fake.answers["thread"] = Json.encodeToJsonElement(snapshot)
            fake.deliver(snapshot.last().copy(id = "latest", at = NOW, unread = true,
                body = if (partial) "" else "New mail", labels = if (partial) listOf("spoke:body-unavailable") else emptyList()))
            val vm = open(host)
            val window = launch { vm.foreground() }; runCurrent()
            io.holding = true
            vm.open(quote); runCurrent()
            io.step(); runCurrent()
            fake.answers.remove("thread")
            assertTrue(vm.page!!.rows.single { it.key == quote }.unread)
            assertEquals(partial, vm.readerUnread(null))
            io.resume(); runCurrent()
            assertEquals(listOf("latest"), fake.thread(quote).filter { it.unread }.map { it.id })
            assertTrue(vm.readerUnread(vm.page!!.rows.single { it.key == quote }))
            window.cancelAndJoin()
        }
    }

    @Test fun unreadListsDropTheRowAndRefreshCountsWithoutDismissingTheReader() = runTest {
        for (view in listOf("unreadInbox", "unread", "is:unread")) {
            val host = testHost()
            val vm = open(host)
            val window = launch { vm.foreground() }; runCurrent()
            when (view) {
                "unreadInbox" -> vm.toggleUnread()
                "unread" -> vm.choose(null, Folder.unread)
                else -> { vm.openSearch(); vm.search(view, 0) }
            }
            runCurrent()
            val listing = vm.listing
            val version = checkNotNull(vm.inboxCounts.version)
            vm.open(vm.page!!.rows.single { it.key == quote })
            val visit = checkNotNull(vm.visit)
            runCurrent()
            assertSame(visit, vm.visit)
            assertEquals(listing, vm.listing)
            assertTrue(vm.messages.isNotEmpty() && vm.messages.none { it.unread })
            assertFalse(quote in vm.keys())
            assertTrue(weekend in vm.keys())
            assertTrue(vm.page!!.version > version)
            assertEquals(vm.page!!.version, vm.inboxCounts.version)
            assertNull(vm.notice)
            vm.act(Target.One(quote), Mutation.read(false)); runCurrent()
            advanceTimeBy(3_000); runCurrent()
            assertNull(vm.visit)
            assertTrue(quote in vm.keys())
            assertEquals("Marked unread", vm.notice?.text)
            assertEquals(1, host.fake.operations("markViewedRead").size)
            window.cancelAndJoin()
        }
    }

    private fun TestScope.archiveFromUnread(vm: Mailbox) {
        backgroundScope.launch { vm.foreground() }; runCurrent()
        vm.toggleUnread(); runCurrent()
        vm.open(vm.page!!.rows.single { it.key == quote }); runCurrent()
        vm.act(Target.One(quote), Mutation.archive); runCurrent()
        assertNull(vm.opened)
        assertEquals("Undo", vm.notice?.action)
    }

    @Test fun undoDoneConfirmsReadMailHiddenByUnreadWithoutChangingItsAccountOrFilter() = runTest {
        val host = testHost()
        val vm = open(host, sample = false)
        vm.narrow(quote.accountId); runCurrent()
        archiveFromUnread(vm)
        assertEquals("Moved to Done", vm.notice?.text)
        vm.notice!!.perform(); runCurrent()
        assertEquals("Back in Inbox", vm.notice?.text)
        assertNull(vm.notice!!.action)
        assertEquals(quote.accountId, vm.filter)
        assertTrue(vm.unreadOnly)
        assertFalse(quote in vm.keys())
        vm.toggleUnread(); runCurrent()
        assertNull(vm.notice)
        assertFalse(vm.page!!.rows.single { it.key == quote }.unread)
    }

    @Test fun undoDoneNeedsNoConfirmationWhenTheUnreadRowReturns() = runTest {
        val vm = open(testHost())
        vm.change(vm.settings.copy(markReadOnOpen = false))
        archiveFromUnread(vm)
        vm.notice!!.perform(); runCurrent()
        assertTrue(vm.page!!.rows.single { it.key == quote }.unread)
        assertNull(vm.notice)
    }

    @Test fun anotherAccountsUnreadThreadWithTheSameIdDoesNotHideTheConfirmation() = runTest {
        val host = testHost()
        val vm = open(host)
        archiveFromUnread(vm)
        val other = ThreadKey(weekend.accountId, quote.threadId)
        host.fake.deliver(mail(42, NOW).copy(accountId = other.accountId, threadId = other.threadId, unread = true))
        vm.notice!!.perform(); runCurrent()
        assertTrue(other in vm.keys())
        assertFalse(quote in vm.keys())
        assertEquals("Back in Inbox", vm.notice?.text)
    }

    @Test fun failedUndoDoneInUnreadKeepsTheConflictMessage() = runTest {
        val host = testHost()
        val vm = open(host)
        archiveFromUnread(vm)
        host.fake.failures["undo"] = "conflict"
        vm.notice!!.perform(); runCurrent()
        assertEquals("This mail has changed since. It was not undone.", vm.notice?.text)
        assertTrue(host.fake.thread(quote).none { it.folder == "inbox" })
    }

    @Test fun undoDoneInUnreadKeepsTheNextReceiptReachable() = runTest {
        val host = testHost()
        val vm = open(host)
        archiveFromUnread(vm)
        val first = vm.notice!!
        vm.act(Target.One(weekend), Mutation.archive); runCurrent()
        first.perform(); runCurrent()
        assertTrue(host.fake.thread(quote).any { it.folder == "inbox" })
        assertEquals("Undo", vm.notice?.action)
        vm.notice!!.perform(); runCurrent()
        assertTrue(weekend in vm.keys())
        assertNull(vm.notice)
    }

    @Test fun lateUndoDoneDoesNotConfirmInAnotherAccountOrReplaceANewerNotice() = runTest {
        for (switchAccount in listOf(true, false)) {
            val io = GatedDispatcher()
            val host = TestHost(backgroundScope, io) { 0 }
            val vm = open(host)
            archiveFromUnread(vm)
            io.holding = true
            vm.notice!!.perform(); runCurrent()
            val newer = if (switchAccount) null else Notice("Search saved")
            if (switchAccount) vm.narrow(weekend.accountId) else vm.notice = newer
            io.resume(); runCurrent()
            assertTrue(host.fake.thread(quote).any { it.folder == "inbox" })
            assertSame(newer, vm.notice)
        }
    }

    @Test fun hiddenFailedAndDisabledOpensNeverWriteAndAReadFailureIsSilent() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        backgroundScope.launch { vm.foreground() }; runCurrent()
        val read = mail(1, NOW)
        host.fake.deliver(read)
        host.fake.deliver(read.copy(id = "draft", folder = "drafts", unread = true))
        vm.open(ThreadKey(read.accountId, read.threadId)); runCurrent()
        assertEquals(2, vm.messages.size)
        vm.change(vm.settings.copy(markReadOnOpen = false))
        vm.open(quote); runCurrent()
        assertTrue(vm.readerUnread(vm.page!!.rows.single { it.key == quote }))
        vm.change(vm.settings.copy(markReadOnOpen = true))
        host.fake.failures["thread"] = "unavailable"
        vm.open(quote); runCurrent()
        assertEquals("unavailable", vm.threadProblem)
        assertTrue(host.fake.operations("markViewedRead").isEmpty())
        host.fake.failures.remove("thread")
        host.fake.failures["markViewedRead"] = "storage"
        vm.open(quote); runCurrent()
        assertEquals(1, host.fake.operations("markViewedRead").size)
        assertNull(vm.threadProblem)
        assertNull(vm.notice)
        assertTrue(vm.messages.any { it.unread })
        assertTrue(vm.page!!.rows.single { it.key == quote }.unread)
        assertEquals(quote, vm.opened)
    }

    @Test fun aReaderThatLeavesTheForegroundBeforeLoadingCannotMarkOnResume() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = open(host)
        val window = launch { vm.foreground() }; runCurrent()
        io.holding = true
        vm.open(quote); runCurrent()
        window.cancelAndJoin()
        io.resume(); runCurrent()
        assertTrue(vm.messages.any { it.unread })
        backgroundScope.launch { vm.foreground() }
        host.fake.changed(listOf(quote))
        advanceTimeBy(3_000); runCurrent()
        assertTrue(host.fake.operations("markViewedRead").isEmpty())
        assertTrue(vm.messages.any { it.unread })
    }

    @Test fun anOldReadResponseCannotReplaceAManualUnreadOrAnotherAccount() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = open(host)
        backgroundScope.launch { vm.foreground() }; runCurrent()
        io.holding = true
        vm.open(quote); runCurrent()
        io.step(); runCurrent()
        // Commit the write but leave its completion on the main dispatcher.
        while (host.fake.operations("markViewedRead").isEmpty()) io.step()
        assertTrue(host.fake.thread(quote).none { it.unread })
        vm.act(Target.One(quote), Mutation.read(false))
        vm.narrow(weekend.accountId)
        vm.open(weekend)
        io.resume(); runCurrent()
        assertEquals(weekend, vm.opened)
        assertEquals(weekend.accountId, vm.filter)
        assertEquals(host.fake.readerThread(weekend), vm.messages)
        assertTrue(vm.keys().all { it.accountId == weekend.accountId })
        assertTrue(host.fake.thread(quote).all { it.unread })
        assertEquals(listOf("quote", "weekend"), host.fake.operations("markViewedRead").map { it.getValue("threadId").jsonPrimitive.content })
    }

    @Test fun aLatePageCannotPutAnArchivedRowBackWhileOtherActionsWait() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = open(host)
        io.holding = true
        vm.reload(); runCurrent()
        vm.act(Target.One(quote), Mutation.archive)
        vm.act(Target.One(weekend), Mutation.archive)
        runCurrent()
        // A sync read that was already in the queue finishes before either edit.
        io.step(); runCurrent()
        assertFalse(quote in vm.keys())
        assertFalse(weekend in vm.keys())
        host.fake.calls.clear()
        vm.reload(); runCurrent()
        io.resume(); runCurrent()
        assertFalse(quote in vm.keys())
        assertFalse(weekend in vm.keys())
        assertEquals(2, host.fake.operations("mutate").size)
        assertEquals(1, host.fake.operations("list").size)
        assertFalse(vm.reading)
    }

    @Test fun failedEditRestoresTheRowButNeverThePreviousAccount() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = open(host)
        host.fake.failures["mutate"] = "offline"
        io.holding = true
        vm.act(Target.One(quote), Mutation.archive); runCurrent()
        assertFalse(quote in vm.keys())
        vm.narrow("personal"); runCurrent()
        io.resume(); runCurrent()
        assertTrue(vm.keys().isNotEmpty() && vm.keys().all { it.accountId == "personal" })
        vm.narrow("work"); runCurrent()
        assertTrue(quote in vm.keys())
    }

    @Test fun firstMailCanAppearWithoutWaitingForAnotherPage() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.messages.clear()
        val vm = open(host)
        assertTrue(vm.keys().isEmpty())
        val first = mail(5, NOW)
        host.fake.deliver(first)
        vm.afterSync()
        runCurrent()
        assertEquals(listOf(ThreadKey(first.accountId, first.threadId)), vm.keys())
    }

    @Test fun syncPagesShareOneRefreshAndNeverRestartAForegroundSearch() = runTest {
        val host = testHost()
        val vm = open(host)
        host.fake.calls.clear()
        repeat(5) { vm.afterSync() }
        vm.search("renewal", 400)
        advanceTimeBy(350); runCurrent()
        assertTrue(host.fake.operations("list").isEmpty())
        assertTrue(host.fake.operations("mailboxOverview").isEmpty())
        advanceTimeBy(100); runCurrent()
        assertEquals("renewal", vm.terms)
        assertEquals(1, host.fake.operations("list").size)
        assertEquals(1, host.fake.operations("mailboxOverview").size)
        repeat(3) { vm.afterSync() }
        advanceTimeBy(350); runCurrent()
        assertEquals(2, host.fake.operations("list").size)
        assertEquals(2, host.fake.operations("mailboxOverview").size)
    }

    @Test fun anEmptyOutboxNeedsTheLatestOverviewToFinishSuccessfully() = runTest {
        val io = GatedDispatcher().apply { holding = true }
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = open(host)
        assertFalse(vm.outboxLoaded)
        io.resume(); runCurrent()
        assertTrue(vm.outboxLoaded)
        assertTrue(vm.outbox.isEmpty())

        io.holding = true
        vm.show(Place.Outbox)
        assertFalse(vm.outboxLoaded)
        runCurrent()
        vm.loadBoxes() // Another change arrived while the first empty result was in flight.
        io.step(); runCurrent()
        assertFalse(vm.outboxLoaded)
        host.fake.failures["mailboxOverview"] = "storage"
        io.resume(); runCurrent()
        assertEquals("storage", vm.boxProblem)
        assertFalse(vm.outboxLoaded)

        host.fake.failures.clear()
        vm.loadBoxes(); runCurrent()
        assertTrue(vm.outboxLoaded)
        assertNull(vm.boxProblem)
    }

    @Test fun aFailedContinuationKeepsThePreviousDraftsOutboxAndWarningsTogether() = runTest {
        val host = testHost()
        host.fake.drafts["old"] = Draft("old", "work", revision = 1)
        host.fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble("old", "conflict")), emptyList(), emptyList())
        val vm = open(host)
        val first = host.fake.operations("mailboxOverview").single()
        assertFalse("accountId" in first || "draftAccountId" in first)
        assertTrue(host.fake.operations("draftRows").isEmpty())
        assertTrue(host.fake.operations("deliveryIssues").isEmpty())
        assertTrue(host.fake.operations("outbox").isEmpty())

        repeat(200) { host.fake.drafts["d$it"] = Draft("d$it", "work", revision = 1) }
        host.fake.issues.clear()
        host.fake.outbox["later"] = Outbox("personal", "later", "Scheduled", NOW + 100, "queued", "send-1")
        host.fake.failures["draftRows"] = "storage"
        vm.loadBoxes(); runCurrent()
        assertEquals("storage", vm.boxProblem)
        assertEquals(listOf("old"), vm.drafts.map { it.id })
        assertTrue(vm.outbox.isEmpty())
        assertEquals("conflict", vm.trouble("work", "old"))
        host.fake.failures.clear()
        vm.loadBoxes(); runCurrent()
        assertNull(vm.boxProblem)
        assertEquals(201, vm.drafts.size)
        assertEquals("later", vm.outbox.single().draftId)
        assertNull(vm.trouble("work", "old"))
    }

    @Test fun outboxPollPicksUpSignInChangesWithoutANewTicketOrMailVersion() = runTest {
        val host = testHost()
        val work = Outbox("work", "later", "Proofs", NOW + 7200, "queued", "ticket", "quote")
        val personal = work.copy(accountId = "personal", draftId = "other")
        host.fake.outbox[work.draftId] = work
        host.fake.outbox[personal.draftId] = personal
        val vm = open(host)
        val visible = launch { vm.foreground() }
        vm.narrow("personal"); vm.show(Place.Drafts); runCurrent()
        for (blocked in listOf(true, false)) {
            val updated = work.copy(needsSignIn = blocked)
            host.fake.outbox[work.draftId] = updated
            advanceTimeBy(2500); runCurrent()
            assertEquals(listOf(updated, personal), vm.outbox)
            assertEquals(listOf(personal), vm.shownOutbox)
            assertEquals(if (blocked) 1 else 0, vm.stuck)
        }
        visible.cancelAndJoin()
    }

    @Test fun signingBackInCannotHideAnUnconfirmedDelivery() = runTest {
        val host = testHost()
        val work = Outbox("work", "later", "Proofs", NOW + 7200, "queued", "ticket")
        host.fake.outbox[work.draftId] = work.copy(needsSignIn = true)
        host.fake.issues["work"] = DeliveryIssues(emptyList(),
            listOf(UncertainSend("work", work.draftId, "id", false)), emptyList())
        val vm = open(host)
        assertEquals(1, vm.stuck)
        host.fake.outbox[work.draftId] = work
        vm.loadBoxes(); runCurrent()
        assertFalse(vm.canChangeSend(work))
        assertEquals(1, vm.stuck)
        host.fake.issues.clear()
        vm.loadBoxes(); runCurrent()
        assertEquals(0, vm.stuck)
    }

    @Test fun aFailedOverviewRecoversWithoutAnotherEditOrVersionChange() = runTest {
        for (newVersion in listOf(false, true)) {
            val host = testHost()
            val vm = open(host)
            val visible = launch { vm.foreground() }
            runCurrent()
            val queued = Outbox("work", "later", "Scheduled", NOW + 100, "queued", "send-1")
            host.fake.outbox["later"] = queued
            host.fake.failures["mailboxOverview"] = "storage"
            if (newVersion) {
                host.fake.changed(emptyList())
                advanceTimeBy(2500)
            } else host.engine.outboxEdited.emit("work")
            runCurrent()
            assertEquals("storage", vm.boxProblem)
            assertTrue(vm.outbox.isEmpty())
            val reads = host.fake.operations("mailboxOverview").size

            host.fake.failures.remove("mailboxOverview")
            advanceTimeBy(2500); runCurrent()
            assertEquals(reads + 1, host.fake.operations("mailboxOverview").size)
            assertNull(vm.boxProblem)
            assertEquals(listOf(queued), vm.outbox)
            visible.cancelAndJoin()
        }
    }

    @Test fun aChangeDuringADraftReadIsNotLostOrRepeatedForEachPage() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = open(host)
        host.fake.calls.clear()
        io.holding = true
        repeat(201) { host.fake.drafts["d$it"] = Draft("d$it", "work", revision = 1) }
        vm.loadBoxes(); runCurrent()
        io.step(); runCurrent() // Overview returned, second page still pending.
        host.fake.drafts["new"] = Draft("new", "work", revision = 1)
        repeat(5) { vm.loadBoxes() }
        io.step(); runCurrent()
        assertTrue(vm.drafts.isEmpty())
        io.resume(); runCurrent()
        assertEquals(202, vm.drafts.size)
        assertEquals("new", vm.drafts.first().id)
        assertEquals(2, host.fake.operations("mailboxOverview").size)
        assertEquals(2, host.fake.operations("draftRows").size)
        assertTrue(host.fake.operations("outbox").isEmpty())
        assertTrue(host.fake.operations("deliveryIssues").isEmpty())
        assertNull(vm.boxProblem)
    }

    @Test fun actionsOfferToBeUndone() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.act(Target.One(quote), Mutation.archive)
        assertFalse(quote in vm.keys())
        runCurrent()
        assertEquals("Moved to Done: Revised quote for the print run" to "Undo", vm.notice!!.text to vm.notice!!.action)
        vm.notice!!.perform(); runCurrent()
        assertEquals(quote, vm.keys().first())
        // Nothing changed, so there is nothing to undo.
        vm.notice = null
        vm.act(Target.One(weekend), Mutation.star(false)); runCurrent()
        assertNull(vm.notice)
    }

    @Test fun swipesDoWhatSettingsSay() = runTest {
        val actions = mapOf(
            Swipe.Archive to """{"kind":"archive"}""", Swipe.Trash to """{"kind":"trash"}""",
            Swipe.Read to """{"kind":"read","value":true}""", Swipe.Star to """{"kind":"star","value":false}""",
            Swipe.Off to null
        )
        for ((swipe, action) in actions) {
            val host = testHost()
            val vm = open(host)
            val row = vm.page!!.rows.first()
            vm.swipe(row, swipe); runCurrent()
            val mutations = host.fake.operations("mutate")
            if (action == null) assertTrue(mutations.isEmpty())
            else assertEquals(Json.parseToJsonElement(action), mutations.single()["action"])
        }
    }

    @Test fun aDismissedWorkRowCannotEditMailAfterNavigation() = runTest {
        val host = testHost()
        val vm = open(host)
        val row = vm.page!!.rows.single { it.key == quote }
        fun dismiss() {
            for (swipe in Swipe.entries) vm.swipe(row, swipe)
            runCurrent()
            assertTrue(host.fake.operations("mutate").isEmpty())
            assertNull(vm.notice)
        }
        vm.choose(weekend.accountId)
        dismiss()
        assertTrue(weekend in vm.keys())
        assertFalse(quote in vm.keys())
        dismiss()
        vm.choose(quote.accountId); runCurrent()
        vm.show(Place.Drafts)
        dismiss()
    }

    @Test fun aListButtonOrSpokenActionOnlyActsOnTheRowItDescribed() = runTest {
        val host = testHost()
        val vm = open(host)
        val before = vm.page!!.rows.single { it.key == quote }
        val actions = listOf(Mutation.archive, Mutation.trash, Mutation.read(before.unread), Mutation.star(!before.starred))
        for (old in listOf(before.copy(at = before.at - 1), before.copy(count = before.count - 1))) {
            for (action in actions) assertFalse(vm.rowAction(old, action))
        }
        assertFalse(vm.rowAction(before.copy(unread = !before.unread), Mutation.read(!before.unread)))
        assertFalse(vm.rowAction(before.copy(starred = !before.starred), Mutation.star(before.starred)))
        vm.choose(weekend.accountId); runCurrent()
        for (action in actions) assertFalse(vm.rowAction(before, action))
        assertFalse(vm.toggleRow(before))
        assertNull(vm.selected)
        runCurrent()
        assertTrue(host.fake.operations("mutate").isEmpty())
        vm.choose(quote.accountId); runCurrent()
        val current = vm.page!!.rows.single { it.key == quote }
        assertTrue(vm.rowAction(current, Mutation.archive)); runCurrent()
        assertFalse(vm.rowAction(current, Mutation.trash))
        vm.choose(quote.accountId, Folder.archive); runCurrent()
        val done = vm.page!!.rows.single { it.key == quote }
        vm.choose(weekend.accountId); runCurrent()
        assertFalse(vm.rowAction(done, Mutation.move("inbox")))
        vm.choose(quote.accountId, Folder.archive); runCurrent()
        assertTrue(vm.rowAction(done, Mutation.move("inbox"))); runCurrent()
        assertEquals(2, host.fake.operations("mutate").size)
    }

    @Test fun oneSwipeCannotReverseItselfButTheNextSwipeCan() = runTest {
        for (swipe in listOf(Swipe.Read, Swipe.Star)) {
            val host = testHost()
            val vm = open(host)
            fun row() = vm.page!!.rows.single { it.key == quote }
            val before = row()
            vm.swipe(before, swipe)
            vm.swipe(before, swipe)
            runCurrent()
            vm.swipe(before, swipe); runCurrent()
            assertEquals(swipe.name, 1, host.fake.operations("mutate").size)
            assertNotEquals(before, row())
            vm.swipe(row(), swipe); runCurrent()
            assertEquals(2, host.fake.operations("mutate").size)
            assertEquals(before, row())
        }
    }

    @Test fun snoozedMailReturnsAtTheChosenTime() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.snooze(Target.One(quote), host.now() - 1, "earlier"); runCurrent()
        assertEquals("Choose a future time.", vm.notice?.text)
        vm.snooze(Target.One(quote), host.now() + 60, "10:06"); runCurrent()
        assertFalse(quote in vm.keys())
        assertEquals(NOW + 60, host.scheduled.last())
        advanceTimeBy(61_000)
        vm.reload(); runCurrent()
        assertTrue(quote in vm.keys())
    }

    @Test fun choosingAGroupCanGoBackToAutomatic() = runTest {
        val host = testHost()
        val vm = open(host)
        fun row() = vm.page!!.rows.first { it.key == quote }
        vm.classify(quote, Group.waiting); runCurrent()
        assertEquals("waiting" to "You chose this group", row().category to row().reason)
        vm.classify(quote, null); runCurrent()
        assertEquals("important", row().category)
    }

    @Test fun manualRetryAlsoWakesDeliveryAfterTheWindowCloses() = runTest {
        val host = testHost()
        val vm = open(host, sample = false)
        host.scheduled.clear()
        vm.retry("work")
        runCurrent()
        assertEquals(1, host.fake.operations("retry").size)
        assertEquals(listOf(host.now()), host.scheduled)
    }

    @Test fun visibleWindowSyncsConnectedMailAndShowsWhatArrives() = runTest {
        val host = testHost()
        val vm = open(host, sample = false)
        host.ledger.microsoft.secrets["work"] = "w"
        val visible = launch { vm.foreground() }
        runCurrent()
        assertEquals(setOf("work", "personal"), host.fake.operations("sync").map { it.getValue("accountId").jsonPrimitive.content }.toSet())
        host.fake.sync = { host.fake.deliver(mail(9, host.now())); SyncResult(false, 1) }
        advanceTimeBy(61_000); runCurrent()
        assertEquals("t9", vm.keys().first().threadId)
        visible.cancelAndJoin()
    }

    // Drafts and outbox

    @Test fun draftRowsDistinguishMatchingEnvelopesWithoutDisclosingCopyAddresses() = runTest {
        val host = testHost()
        val first = Draft("d1", "work", to = "Pat", subject = "Proofs", cc = "other@example.org", body = "First idea", revision = 1)
        val second = first.copy(id = "d2", body = "Second idea", bcc = "private@example.org")
        for (draft in listOf(first, second)) host.fake.drafts[draft.id] = draft
        val vm = open(host)
        val window = launch { vm.foreground() }
        runCurrent()
        assertTrue(host.fake.operations("mailboxOverview").all { it["includePreview"] == JsonPrimitive(false) })
        vm.show(Place.Drafts); runCurrent()
        val rows = vm.shownDrafts.associateBy { it.id }
        assertEquals("From Work, To Pat, Includes Cc, Proofs, First idea, Tuesday", rows.getValue("d1").spokenLabel("Work", "Tuesday"))
        val row = rows.getValue("d2")
        assertEquals("From Work, To Pat, Includes Cc and Bcc, Proofs, Second idea, Tuesday", row.spokenLabel("Work", "Tuesday"))
        assertEquals("No recipient, Proofs, Second idea, Tuesday", row.copy(to = "", hasCc = false,
            hasBcc = false).spokenLabel("", "Tuesday"))
        assertEquals("Bcc only, No subject, Tuesday, Has files", row.copy(to = "", subject = "", hasCc = false,
            preview = null, hasAttachments = true).spokenLabel(null, "Tuesday"))
        assertTrue(host.fake.operations("openDraft").isEmpty())
        vm.edit(row); runCurrent()
        assertEquals(second, vm.editor?.draft)
        assertTrue(vm.drafts.all { it.preview == null })
        vm.loadBoxes(); runCurrent()
        assertEquals(JsonPrimitive(false), host.fake.operations("mailboxOverview").last()["includePreview"])
        vm.closeEditor(save = false); runCurrent()
        assertEquals("Second idea", vm.shownDrafts.first { it.id == "d2" }.preview)
        window.cancelAndJoin()
    }

    @Test fun draftCopyLabelsUseOnlyPresenceFlagsAndDescribeEachFieldOnce() {
        val base = DraftRow("one", "work", 5, "Proofs", "Pat", false,
            ccPreview = "copy@example.org", bccPreview = "hidden@example.org")
        assertNull(base.copies)
        assertEquals("To Pat, Proofs, Tuesday", base.spokenLabel(null, "Tuesday"))
        fun check(cc: Boolean, bcc: Boolean, fields: String, compact: String) {
            val row = base.copy(hasCc = cc, hasBcc = bcc)
            assertEquals("To Pat", row.recipient)
            assertEquals(compact, row.copies)
            assertEquals("To Pat, Includes $fields, Proofs, Tuesday", row.spokenLabel(null, "Tuesday"))
            val only = row.copy(to = "  ")
            assertEquals("$fields only", only.recipient)
            assertNull(only.copies)
            assertEquals("$fields only, Proofs, Tuesday", only.spokenLabel(null, "Tuesday"))
        }
        check(true, false, "Cc", "+ Cc")
        check(false, true, "Bcc", "+ Bcc")
        check(true, true, "Cc and Bcc", "+ Cc + Bcc")
    }

    @Test fun aClosedDraftIsShownOnlyInAFreshListAndForgottenAfterLeavingIt() = runTest {
        val host = testHost()
        for (id in listOf("work", "personal")) host.fake.drafts[id] = Draft(id, id, body = "Draft $id", revision = 1)
        val vm = open(host)
        val window = launch { vm.foreground() }
        vm.show(Place.Drafts); runCurrent()
        fun openWork() { vm.edit(vm.shownDrafts.first { it.id == "work" }); runCurrent(); assertEquals("work", vm.editor?.draft?.id) }
        openWork()
        assertNull(vm.returnedDraft)

        host.fake.failures["mailboxOverview"] = "storage"
        vm.closeEditor(); runCurrent()
        assertNull(vm.editor)
        assertEquals("storage", vm.boxProblem)
        assertEquals(ReturnedDraft("work", "work"), vm.returnedDraft)
        assertTrue(vm.drafts.all { it.preview == null })
        host.fake.failures.clear()
        vm.loadBoxes(); runCurrent()
        val listed = vm.returnedDraft!!
        assertEquals(ReturnedDraft("work", "work", listed = true), listed)
        // A late callback for an earlier return can't clear this one.
        vm.forgetReturned(listed.copy())
        assertSame(listed, vm.returnedDraft)

        vm.narrow("personal"); runCurrent()
        assertNull(vm.returnedDraft)
        assertEquals(listOf("personal"), vm.shownDrafts.map { it.id })

        vm.narrow(null); runCurrent()
        openWork()
        vm.discardDraft(); runCurrent()
        assertNull(vm.editor)
        assertFalse("work" in host.fake.drafts)
        assertNull(vm.returnedDraft)
        assertEquals(Place.Drafts to null, vm.place to vm.filter)
        window.cancelAndJoin()
    }

    @Test fun draftPreviewsFollowOnlyTheVisibleAccountAndWindow() = runTest {
        val host = testHost()
        for (id in listOf("work", "personal")) host.fake.drafts[id] = Draft(id, id, body = "Draft $id", revision = 1)
        host.fake.outbox["later"] = Outbox("work", "later", "Scheduled", NOW + 100, "queued", "send-1")
        val vm = open(host)
        vm.narrow("work"); vm.show(Place.Drafts); runCurrent()
        assertTrue(host.fake.operations("mailboxOverview").all { it["includePreview"] == JsonPrimitive(false) })
        fun hidden() = assertTrue(vm.drafts.all { it.preview == null })
        fun shown(account: String) {
            assertEquals(listOf("Draft $account"), vm.drafts.mapNotNull { it.preview })
            assertEquals(JsonPrimitive(account), host.fake.operations("mailboxOverview").last()["draftAccountId"])
        }
        val window = launch { vm.foreground() }
        runCurrent(); shown("work")
        val reads = host.fake.operations("mailboxOverview").size
        advanceTimeBy(3000); runCurrent()
        assertEquals(reads, host.fake.operations("mailboxOverview").size)
        vm.narrow("personal"); hidden(); runCurrent(); shown("personal")
        vm.show(Place.Settings); hidden(); runCurrent()
        vm.back(); runCurrent(); shown("personal")
        window.cancelAndJoin(); hidden()
        vm.loadBoxes(); runCurrent(); hidden()
        assertEquals(JsonPrimitive(false), host.fake.operations("mailboxOverview").last()["includePreview"])
        val again = launch { vm.foreground() }
        runCurrent(); shown("personal")
        vm.showStuck(); hidden(); runCurrent()
        assertEquals(JsonPrimitive(false), host.fake.operations("mailboxOverview").last()["includePreview"])
        assertEquals(2, vm.shownDrafts.size)
        again.cancelAndJoin()
    }

    @Test fun aLateDraftReadCannotRestoreExcerptsAfterSwitchingAccountsOrLeaving() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        for (id in listOf("work", "personal")) host.fake.drafts[id] = Draft(id, id, body = "Draft $id", revision = 1)
        val vm = open(host)
        val window = launch { vm.foreground() }
        vm.narrow("work"); runCurrent()
        io.holding = true
        vm.show(Place.Drafts); runCurrent()
        io.step() // Work rows returned, but the main dispatcher has not applied them.
        assertEquals(JsonPrimitive("work"), host.fake.operations("mailboxOverview").last()["draftAccountId"])
        vm.narrow("personal"); runCurrent()
        io.resume(); runCurrent()
        assertEquals(listOf("Draft personal"), vm.drafts.mapNotNull { it.preview })
        io.holding = true
        val stale = vm.shownDrafts.single()
        vm.loadBoxes(); runCurrent()
        io.step()
        vm.edit(stale); runCurrent()
        host.fake.drafts["new"] = Draft("new", "work", body = "Other account", revision = 1)
        vm.back()
        assertTrue(vm.drafts.all { it.preview == null })
        io.resume(); runCurrent()
        assertTrue(vm.drafts.all { it.preview == null })
        assertEquals(setOf("work", "personal", "new"), vm.drafts.map { it.id }.toSet())
        assertEquals(JsonPrimitive(false), host.fake.operations("mailboxOverview").last()["includePreview"])
        vm.edit(stale); runCurrent()
        assertNull(vm.editor)
        assertNull(vm.boxProblem)
        window.cancelAndJoin()
    }

    @Test fun anEmptyPreviewCannotBypassTheDraftListOrAccountFilter() = runTest {
        val host = testHost()
        host.fake.drafts["held"] = Draft("held", "work", revision = 3)
        val vm = open(host)
        val window = launch { vm.foreground() }
        vm.show(Place.Drafts); runCurrent()
        val row = vm.shownDrafts.single()
        assertNull(row.preview)
        vm.narrow("personal"); runCurrent()
        assertTrue(row in vm.drafts)
        vm.edit(row); runCurrent()
        vm.narrow("work"); runCurrent()
        vm.edit(row.copy(revision = 2)); runCurrent()
        vm.back(); runCurrent()
        vm.edit(row, fromList = true); runCurrent()
        assertNull(vm.editor)
        assertTrue(host.fake.operations("openDraft").isEmpty())
        vm.show(Place.Drafts); runCurrent()
        vm.edit(vm.shownDrafts.single()); runCurrent()
        assertEquals("held", vm.editor?.draft?.id)
        window.cancelAndJoin()
    }

    @Test fun lastPageStillRequiresSelectionAndOnlyItsOwnRowsCanOpen() = runTest {
        val host = testHost()
        val held = Draft("held", "work", "quote", body = "First", bcc = "private@example.org", revision = 3)
        host.fake.drafts[held.id] = held
        repeat(20) { host.fake.drafts["d$it"] = held.copy(id = "d$it", body = "Option $it") }
        host.fake.drafts["elsewhere"] = held.copy(id = "elsewhere", threadId = "another")
        host.fake.drafts["private"] = held.copy(id = "private", accountId = "personal")
        val vm = open(host)
        vm.open(quote); runCurrent()
        val source = vm.visit!!
        vm.openThreadDraft(source); runCurrent()
        val first = vm.threadDraftDialog as ThreadDraftDialog.Picker
        assertEquals(20, first.page.rows.size)
        assertEquals("Option 19", first.page.rows.first().preview)
        vm.pageThreadDrafts(first, true); runCurrent()
        val last = vm.threadDraftDialog as ThreadDraftDialog.Picker
        assertEquals("First", last.page.rows.single().preview)
        assertFalse(last.page.more)
        assertEquals(Json.parseToJsonElement("""{"op":"threadDraftRows","accountId":"work","threadId":"quote","limit":20,"offset":20,"includePreview":true}"""),
            host.fake.operations("threadDraftRows").last())
        vm.pickThreadDraft(first, first.page.rows.first())
        vm.pickThreadDraft(last, first.page.rows.first()); runCurrent()
        assertTrue(host.fake.operations("openThreadDraft").isEmpty())
        vm.pageThreadDrafts(last, false); runCurrent()
        val back = vm.threadDraftDialog as ThreadDraftDialog.Picker
        assertEquals(first.page, back.page)
        vm.pageThreadDrafts(back, true); runCurrent()
        val current = vm.threadDraftDialog as ThreadDraftDialog.Picker
        repeat(2) { vm.pickThreadDraft(current, current.page.rows.single()) }
        runCurrent()
        assertNull(vm.editor)
        val review = vm.threadDraftDialog as ThreadDraftDialog.Review
        assertEquals(held, review.reply.draft)
        vm.backToThreadDrafts(review); runCurrent()
        val returned = vm.threadDraftDialog as ThreadDraftDialog.Picker
        assertEquals(20, returned.offset)
        assertEquals(last.page, returned.page)
        vm.acceptThreadDraft(review)
        vm.pickThreadDraft(returned, returned.page.rows.single()); runCurrent()
        val confirmed = vm.threadDraftDialog as ThreadDraftDialog.Review
        repeat(2) { vm.acceptThreadDraft(confirmed) }
        runCurrent()
        assertEquals(held, vm.editor?.draft)
        assertSame(source, vm.visit)
        assertNull(vm.filter)
        assertEquals(Place.Mail, vm.place)
        val calls = host.fake.operations("openThreadDraft")
        assertEquals(3, calls.size)
        assertTrue(calls.all { it == calls.first() })
        assertEquals(JsonPrimitive(false), calls.first()["requireSingle"])
        for (op in listOf("openDraft", "beginReply", "compose", "save", "queue")) assertTrue(host.fake.operations(op).isEmpty())
    }

    @Test fun recipientReviewRechecksTheExactDraftAndSoleRowBeforeEditing() = runTest {
        for (change in listOf("to", "cc", "bcc", "body", "sender", "parent", "comparison", "extra", "cancel")) {
            val host = testHost()
            val held = Draft("held", "work", "quote", to = "first@example.org", revision = 7)
            host.fake.drafts[held.id] = held
            host.fake.changedRecipients += held.id
            val vm = open(host)
            vm.open(quote); runCurrent()
            vm.openThreadDraft(vm.visit!!); runCurrent()
            val review = vm.threadDraftDialog as ThreadDraftDialog.Review
            assertTrue(review.reply.recipientsChanged)
            when (change) {
                "to" -> host.fake.drafts[held.id] = held.copy(to = "second@example.org")
                "cc" -> host.fake.drafts[held.id] = held.copy(cc = "copy@example.org")
                "bcc" -> host.fake.drafts[held.id] = held.copy(bcc = "secret@example.org")
                "body" -> host.fake.drafts[held.id] = held.copy(body = "Updated")
                "sender" -> host.fake.draftSenders[held.id] = "another@example.org"
                "parent" -> host.fake.answers["openThreadDraft"] = Json.encodeToJsonElement(
                    ReplyStart(held, true, true, replyContext = review.reply.replyContext!!.copy(parentVerified = false)))
                "comparison" -> host.fake.changedRecipients.remove(held.id)
                "extra" -> host.fake.drafts["extra"] = held.copy(id = "extra")
                "cancel" -> vm.dismissThreadDraft(review)
            }
            vm.acceptThreadDraft(review); runCurrent()
            assertNull(vm.editor)
            val calls = host.fake.operations("openThreadDraft")
            assertEquals(if (change == "cancel") 1 else 2, calls.size)
            assertTrue(calls.all { it["requireSingle"] == JsonPrimitive(true) })
            if (change == "cancel") assertNull(vm.threadDraftDialog)
            else assertTrue(vm.threadDraftDialog is ThreadDraftDialog.Conflict)
        }
    }

    @Test fun stalePickerAndRecipientReviewCannotFollowNavigationOrRotation() = runTest {
        for (change in listOf("account", "reopen", "rotate", "settings")) {
            val host = testHost()
            val held = Draft("held", "work", "quote", cc = "copy@example.org")
            host.fake.drafts[held.id] = held
            host.fake.drafts["second"] = held.copy(id = "second")
            val vm = open(host)
            val window = launch { vm.foreground() }
            vm.open(quote); runCurrent()
            vm.openThreadDraft(vm.visit!!); runCurrent()
            val picker = vm.threadDraftDialog as ThreadDraftDialog.Picker
            vm.pickThreadDraft(picker, picker.page.rows.first()); runCurrent()
            val review = vm.threadDraftDialog as ThreadDraftDialog.Review
            when (change) {
                "account" -> vm.narrow("personal")
                "reopen" -> vm.open(quote)
                "rotate" -> window.cancelAndJoin()
                "settings" -> { vm.show(Place.Settings); vm.back() }
            }
            vm.acceptThreadDraft(review)
            vm.pickThreadDraft(picker, picker.page.rows.first()); runCurrent()
            assertNull(vm.threadDraftDialog)
            assertNull(vm.editor)
            assertEquals(1, host.fake.operations("openThreadDraft").size)
            window.cancelAndJoin()
        }
    }

    @Test fun threadDraftOpensOnlyTheSavedVersionInTheReceivingMailbox() = runTest {
        val host = testHost()
        val held = Draft("held", "work", "quote", to = "other@example.org", body = "Private notes",
            attachments = listOf(Attachment("one.txt", "text/plain", "MQ==")), revision = 0)
        host.fake.drafts[held.id] = held
        host.fake.drafts["other"] = held.copy(id = "other", accountId = "personal")
        host.fake.drafts["later"] = held.copy(id = "later", threadId = "later")
        val vm = open(host)
        vm.open(quote); runCurrent()
        val source = vm.visit!!
        vm.openThreadDraft(source); vm.openThreadDraft(source); runCurrent()
        assertEquals(Json.parseToJsonElement("""{"op":"threadDraftRows","accountId":"work","threadId":"quote","limit":2,"offset":0,"includePreview":false}"""),
            host.fake.operations("threadDraftRows").single())
        assertEquals(Json.parseToJsonElement("""{"op":"openThreadDraft","accountId":"work","threadId":"quote","draftId":"held","expectedRevision":0,"requireSingle":true}"""),
            host.fake.operations("openThreadDraft").single())
        val editor = vm.editor!!
        assertEquals(held, editor.draft)
        assertEquals("alex@northwind.example", editor.from)
        assertTrue(editor.saved)
        assertFalse(editor.untouched)
        assertFalse(vm.openingThreadDraft)
        for (op in listOf("openDraft", "compose", "beginReply", "save", "queue")) assertTrue(host.fake.operations(op).isEmpty())
        editor.edit { copy(to = "changed@example.org") }
        vm.closeEditor(); runCurrent()
        assertEquals(JsonPrimitive(0L), host.fake.operations("save").single()["expectedRevision"])
        assertSame(source, vm.visit)
    }

    @Test fun noMatchFailureOrAmbiguityNeverStartsANewMessage() = runTest {
        val host = testHost()
        val held = Draft("held", "work", "quote", revision = 7)
        host.fake.drafts[held.id] = held
        val vm = open(host)
        vm.open(quote); runCurrent()
        fun attempt() {
            vm.notice = null
            vm.openThreadDraft(vm.visit!!); runCurrent()
            assertNull(vm.editor)
            assertFalse(vm.openingThreadDraft)
        }
        host.fake.drafts.clear()
        attempt()
        vm.dismissThreadDraft(vm.threadDraftDialog as ThreadDraftDialog.Conflict)
        assertTrue(host.fake.operations("openThreadDraft").isEmpty())
        host.fake.drafts[held.id] = held
        for (op in listOf("threadDraftRows", "openThreadDraft")) {
            host.fake.failures[op] = "storage"
            attempt()
            assertEquals(MailError("storage").description, vm.notice?.text)
            host.fake.failures.clear()
        }
        host.fake.drafts["also"] = held.copy(id = "also")
        attempt()
        assertEquals(Place.Mail, vm.place)
        assertNull(vm.filter)
        val picker = vm.threadDraftDialog as ThreadDraftDialog.Picker
        assertEquals(listOf("also", "held"), picker.page.rows.map { it.id })
        vm.dismissThreadDraft(picker)
        vm.pickThreadDraft(picker, picker.page.rows.first()); runCurrent()
        assertEquals(1, host.fake.operations("openThreadDraft").size)
        for (op in listOf("openDraft", "compose", "beginReply", "save", "queue")) assertTrue(host.fake.operations(op).isEmpty())
    }

    @Test fun aRevisionOrDeliveryChangeBetweenListingAndOpeningRequiresReview() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        val held = Draft("held", "work", "quote", revision = 7)
        val vm = open(host)
        vm.open(quote); runCurrent()
        for (change in listOf("edit", "queued", "uncertain", "unconfirmed", "additional")) {
            host.fake.issues.clear()
            host.fake.drafts[held.id] = held
            host.fake.outbox.clear()
            vm.notice = null
            io.holding = true
            vm.openThreadDraft(vm.visit!!); runCurrent()
            io.step(); runCurrent()
            when (change) {
                "edit" -> host.fake.drafts[held.id] = held.copy(revision = 8)
                "queued" -> host.fake.outbox[held.id] = Outbox("work", held.id, "Later", NOW, "queued", "send")
                "uncertain" -> host.fake.issues["work"] = DeliveryIssues(emptyList(),
                    listOf(UncertainSend("work", held.id, "id", false)), emptyList())
                "unconfirmed" -> host.fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble(held.id, "unconfirmed")),
                    emptyList(), emptyList())
                "additional" -> host.fake.drafts["also"] = held.copy(id = "also")
            }
            io.resume(); runCurrent()
            assertNull(vm.editor)
            val conflict = vm.threadDraftDialog as ThreadDraftDialog.Conflict
            vm.dismissThreadDraft(conflict)
            vm.checkThreadDraft(conflict, Place.Outbox)
            assertEquals(Place.Mail, vm.place)
        }
        assertEquals(5, host.fake.operations("openThreadDraft").size)
        for (op in listOf("openDraft", "compose", "beginReply", "save", "queue", "cancelSend", "abandon"))
            assertTrue(host.fake.operations(op).isEmpty())
    }

    @Test fun neitherThreadDraftReadCanFollowAChangedVisitWindowOrEditor() = runTest {
        for (second in listOf(false, true)) for (change in listOf("reopen", "account", "rotate", "editor")) {
            val io = GatedDispatcher()
            val host = TestHost(backgroundScope, io) { 0 }
            host.fake.drafts["held"] = Draft("held", "work", "quote", revision = 2)
            val vm = open(host)
            val window = launch { vm.foreground() }
            vm.open(quote); runCurrent()
            val source = vm.visit!!
            io.holding = true
            vm.openThreadDraft(source); runCurrent()
            if (second) { io.step(); runCurrent() }
            assertTrue(vm.openingThreadDraft)
            if (change == "rotate") window.cancelAndJoin() else io.step()
            when (change) {
                "reopen" -> { vm.closeThread(); vm.open(quote); vm.openThreadDraft(source) }
                "account" -> vm.narrow("personal")
                "editor" -> vm.compose("personal", Mode.new)
            }
            io.resume(); runCurrent()
            assertFalse(vm.openingThreadDraft)
            assertEquals(if (change == "editor") "personal" else null, vm.editor?.draft?.accountId)
            assertNull(vm.notice)
            if (!second) assertTrue(host.fake.operations("openThreadDraft").isEmpty())
            assertEquals(if (change == "rotate" && !second) 0 else 1, host.fake.operations("threadDraftRows").size)
            window.cancelAndJoin()
        }
    }

    @Test fun draftsAndOutboxFollowTheChosenAccount() = runTest {
        val host = testHost()
        host.fake.install()
        for (id in listOf("work", "personal")) {
            host.fake.drafts["draft-$id"] = Draft("draft-$id", id, revision = 1)
            host.fake.drafts["failed-$id"] = Draft("failed-$id", id, revision = 1)
            host.fake.outbox["failed-$id"] = Outbox(id, "failed-$id", "Proofs", NOW, "failed", "send-1")
        }
        val vm = open(host)
        vm.narrow("personal"); vm.show(Place.Drafts); runCurrent()
        assertEquals(listOf("draft-personal") to listOf("failed-personal"), vm.shownDrafts.map { it.id } to vm.shownOutbox.map { it.draftId })
        // Mail that is stuck anywhere is counted, and the way to it shows all of it.
        assertEquals(2, vm.stuck)
        vm.showStuck(); runCurrent()
        assertEquals(Place.Outbox to 2, vm.place to vm.shownOutbox.size)
    }

    @Test fun unrelatedMailKeepsTheOpenReplyPageAndNewMailRefreshesIt() = runTest {
        val host = testHost()
        val vm = open(host)
        val visible = launch { vm.foreground() }
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        val editor = checkNotNull(vm.editor)
        advanceTimeBy(3000); runCurrent()
        val first = editor.replyVersion
        editor.edit { copy(body = "Checking the corrected price.") }
        advanceTimeBy(3000); runCurrent()
        assertTrue(host.fake.operations("save").isNotEmpty())
        assertEquals(first, editor.replyVersion)
        val from = checkNotNull(editor.latest)
        host.fake.deliver(host.fake.thread(weekend).single().copy(folder = "archive"))
        advanceTimeBy(3000); runCurrent()
        assertEquals(first, editor.replyVersion)
        host.fake.deliver(from.copy(id = "q3", at = NOW, body = "Please confirm today."))
        advanceTimeBy(3000); runCurrent()
        assertTrue(editor.replyVersion > first)
        assertEquals("q3", editor.latest?.id)
        val fresh = editor.replyVersion
        host.fake.changed(emptyList())
        advanceTimeBy(3000); runCurrent()
        assertTrue(editor.replyVersion > fresh)
        visible.cancelAndJoin()
    }

    @Test fun aLostQueueResponseNeverQueuesAgainOrInventsAnUndoTicket() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        val editor = vm.editor!!
        editor.edit { copy(body = "Use the corrected price.") }
        host.fake.loseReply += "queue"
        vm.send(); vm.send(); runCurrent()
        assertNull(vm.editor)
        val warning = vm.notice!!
        assertEquals("Open Outbox", warning.action)
        assertTrue(warning.text.contains("Check Outbox and Sent"))
        editor.edit { copy(body = "Too late") }
        editor.flush()
        editor.send { fail("A stale editor must not queue another copy") }
        warning.perform(); runCurrent()
        assertEquals(Place.Outbox, vm.place)
        assertEquals(1, host.fake.operations("queue").size)
        assertEquals(editor.draft.id, vm.outbox.single().draftId)
        assertTrue(host.fake.operations("cancelSend").isEmpty())
        assertEquals("Use the corrected price.", host.fake.drafts[editor.draft.id]?.body)
    }

    @Test fun aRejectedQueueLeavesTheExactEditableDraftOpen() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        val editor = vm.editor!!
        editor.edit { copy(body = "Pause the order.") }
        host.fake.failures["queue"] = "storage"
        vm.send(); runCurrent()
        assertSame(editor, vm.editor)
        assertTrue(host.fake.outbox.isEmpty())
        host.fake.failures.remove("queue")
        editor.edit { copy(body = "One change after the error.") }
        editor.flush(); runCurrent()
        assertEquals(editor.draft, host.fake.drafts[editor.draft.id])
        assertTrue(host.fake.outbox.isEmpty())
    }

    @Test fun sendingCanBeUndoneUntilItStarts() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        vm.editor!!.edit { copy(body = "Yes, please." + body) }
        vm.send(); runCurrent()
        assertNull(vm.editor)
        assertEquals("Queued" to "Undo send", vm.notice!!.text to vm.notice!!.action)
        assertEquals(NOW + 10, host.scheduled.last())
        vm.notice!!.perform(); runCurrent()
        assertTrue(vm.editor!!.draft.body.startsWith("Yes, please."))
        assertTrue(vm.outbox.isEmpty())

        vm.send(); runCurrent()
        val item = vm.outbox.single()
        host.fake.outbox[item.draftId] = item.copy(state = "sending")
        vm.recover(item); runCurrent()
        assertNull(vm.editor)
        assertEquals("Too late to undo. This message is already being sent.", vm.notice?.text)
    }

    @Test fun anOlderUndoCannotCancelTheSecondSendOfAnUnchangedDraft() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        vm.editor!!.edit { copy(body = "Please confirm availability." + body) }
        vm.send(); runCurrent()
        val first = vm.outbox.single()
        vm.recover(first); runCurrent()
        vm.send(); runCurrent()
        val replacement = vm.outbox.single()
        assertEquals(first.draftId, replacement.draftId)
        assertNotEquals(first.ticket, replacement.ticket)
        vm.recover(first); runCurrent()
        assertNull(vm.editor)
        assertEquals(replacement, vm.outbox.single())
        assertEquals("Send changed elsewhere. Check Drafts and Outbox.", vm.notice?.text)
        vm.recover(replacement); runCurrent()
        assertTrue(vm.editor!!.draft.body.startsWith("Please confirm"))
        assertTrue(vm.outbox.isEmpty())
    }

    @Test fun undoStopsAMessageWhileAnotherDraftIsOpen() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        vm.editor!!.edit { copy(body = "Too early." + body) }
        vm.send(); runCurrent()
        val undo = vm.notice!!
        val sent = vm.outbox.single().draftId
        vm.compose("personal", Mode.new); runCurrent()
        val other = vm.editor
        undo.perform(); runCurrent()
        assertTrue(host.fake.outbox.isEmpty() && vm.outbox.isEmpty())
        assertEquals(listOf(sent), vm.drafts.map { it.id })
        assertSame(other, vm.editor)
        assertEquals("Not sent. The message is in Drafts.", vm.notice?.text)
    }

    @Test fun outboxRecoveryRespectsANewerComposeRequestOrMailboxSwitch() = runTest {
        for (uncertain in listOf(false, true)) for (change in listOf("compose", "beforeLaunch", "switch")) {
            val io = GatedDispatcher()
            val host = TestHost(backgroundScope, io) { 0 }
            val draft = Draft("d", "work", subject = "Proofs", revision = 2)
            host.fake.drafts[draft.id] = draft
            val state = if (uncertain) "uncertain" else "queued"
            host.fake.outbox[draft.id] = Outbox("work", draft.id, draft.subject, NOW, state, "send-1")
            val vm = open(host)
            val sender = vm.account("personal")!!.email
            io.holding = true
            if (uncertain) vm.editAgain(UncertainSend("work", draft.id, "id-1", replied = false))
            else vm.recover(vm.outbox.single())
            if (change != "beforeLaunch") runCurrent()
            if (change == "switch") vm.narrow("personal") else vm.compose("personal", Mode.new, sender)
            runCurrent()

            // Finish the Work operation while the Personal editor or inbox is still loading.
            io.step(); runCurrent()
            assertTrue(host.fake.outbox.isEmpty())
            assertNull(vm.editor)
            io.resume(); runCurrent()
            assertTrue(vm.outbox.isEmpty())
            assertEquals(draft, host.fake.drafts[draft.id])
            assertEquals("work" to draft.id, vm.drafts.single().let { it.accountId to it.id })
            assertEquals(if (uncertain) "The message is in Drafts." else "Not sent. The message is in Drafts.", vm.notice?.text)
            if (change == "switch") {
                assertEquals("personal", vm.filter)
                assertNull(vm.editor)
            } else {
                assertEquals("personal", vm.editor?.draft?.accountId)
                assertEquals(sender, vm.editor?.from)
            }
        }
    }

    @Test fun messageThatAlreadyWentOutIsNotReportedAsSentAgain() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.compose("work", Mode.new); runCurrent()
        vm.editor!!.edit { copy(to = "maya@paper.example", subject = "Hello", body = "Hello") }
        val draft = vm.editor!!.draft
        host.fake.answers["queue"] = Json.encodeToJsonElement(Outbox("work", draft.id, "Hello", NOW, "submitted", "send-1"))
        vm.send(); runCurrent()
        assertEquals("This message had already been sent. It was not sent again." to null, vm.notice!!.text to vm.notice!!.action)
    }

    @Test fun unconfirmedMessageIsOnlyTakenBackByNameAndOnRequest() = runTest {
        val host = testHost()
        val vm = open(host)
        host.fake.drafts["d"] = Draft("d", "work", to = "maya@paper.example", subject = "Proofs", revision = 2)
        host.fake.outbox["d"] = Outbox("work", "d", "Proofs", NOW, "uncertain", "send-1")
        host.fake.issues["work"] = DeliveryIssues(emptyList(), listOf(UncertainSend("work", "d", "id-1", replied = true)), emptyList())
        vm.show(Place.Outbox); runCurrent()
        val send = vm.uncertain(vm.outbox.single())!!
        assertTrue(send.replied && host.fake.operations("abandon").isEmpty())
        vm.editAgain(send); runCurrent()
        val request = host.fake.operations("abandon").single()
        assertEquals(listOf("work", "d", "id-1", "true"), listOf("accountId", "draftId", "internetId", "confirmed").map { request.getValue(it).jsonPrimitive.content })
        assertEquals("Proofs", vm.editor?.draft?.subject)
    }

    @Test fun delayedEditAgainCannotReplaceAnOpenDraftOrCancelItsAutosave() = runTest {
        val host = testHost()
        val vm = open(host)
        host.fake.drafts["d"] = Draft("d", "work", subject = "Already queued", revision = 2)
        host.fake.outbox["d"] = Outbox("work", "d", "Already queued", NOW, "uncertain", "send-1")
        val saved = Draft("keep", "personal", subject = "Continue editing", revision = 1)
        host.fake.drafts[saved.id] = saved
        vm.edit(DraftRow(saved.id, saved.accountId, NOW, saved.subject, "", false))
        vm.editAgain(UncertainSend("work", "d", "id-1", replied = false))
        runCurrent()
        val current = checkNotNull(vm.editor)
        assertEquals(saved, current.draft)
        assertTrue(host.fake.outbox.isEmpty())
        assertEquals("The message is in Drafts.", vm.notice?.text)
        current.edit { copy(body = "Latest") }
        vm.edit(DraftRow("d", "work", NOW, "Already queued", "", false))
        advanceTimeBy(500); runCurrent()
        assertSame(current, vm.editor)
        assertEquals(saved.copy(body = "Latest", revision = 2), host.fake.drafts[saved.id])
        assertEquals("Already queued", host.fake.drafts["d"]?.subject)
        assertEquals(1, host.fake.operations("openDraft").size)
    }

    @Test fun backCannotReopenAndQueueADraftWithoutItsPendingFile() = runTest {
        val host = testHost()
        val vm = open(host)
        host.fake.drafts["d"] = Draft("d", "work", to = "maya@paper.example", subject = "Proofs", revision = 1)
        vm.show(Place.Drafts); runCurrent()
        val row = vm.drafts.single()
        vm.edit(row); runCurrent()
        val original = vm.editor!!
        val read = CompletableDeferred<Attachment>()
        original.edit { copy(body = "See the plan.") }
        original.add(listOf({ read.await() }))
        vm.back(); runCurrent()
        assertSame(original, vm.editor)
        assertEquals("See the plan.", host.fake.drafts.getValue("d").body)
        assertFalse(original.saved)
        vm.edit(row); vm.send(); runCurrent()
        assertSame(original, vm.editor)
        assertEquals(1, host.fake.operations("openDraft").size)
        assertTrue(host.fake.operations("queue").isEmpty())
        val file = Attachment("plan.txt", "text/plain", "cGxhbg==")
        read.complete(file); runCurrent()
        assertSame(original, vm.editor)
        vm.closeEditor(); runCurrent()
        assertNull(vm.editor)
        vm.edit(vm.drafts.single()); runCurrent()
        assertNotSame(original, vm.editor)
        assertEquals(listOf(file), vm.editor!!.draft.attachments)
        vm.send(); runCurrent()
        val queued = host.fake.operations("queue").single().getValue("draft")
        assertEquals(listOf(file), Json.decodeFromJsonElement<Draft>(queued).attachments)
    }

    @Test fun draftChangedOnAnotherDeviceWaitsForADecision() = runTest {
        val host = testHost()
        val vm = open(host)
        host.fake.drafts["d"] = Draft("d", "work", to = "maya@paper.example", subject = "Proofs", body = "Ready", revision = 2)
        host.fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble("d", "conflict")), emptyList(), emptyList())
        vm.show(Place.Drafts); runCurrent()
        assertEquals("conflict", vm.trouble("work", "d"))
        vm.edit(vm.drafts.single()); runCurrent()
        vm.send(); runCurrent()
        assertEquals(MailError("draftConflict").description, vm.notice?.text)
        assertNotNull(vm.editor)
        vm.keepBoth(); runCurrent()
        assertNull(vm.trouble("work", "d"))
        vm.send(); runCurrent()
        assertEquals("d", host.fake.outbox.keys.single())
    }

    @Test fun draftMissingAtTheProviderIsUploadedOnlyOnRequest() = runTest {
        val host = testHost()
        val vm = open(host)
        host.fake.drafts["d"] = Draft("d", "work", to = "maya@paper.example", subject = "Proofs", body = "Ready", revision = 2)
        host.fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble("d", "missing")), emptyList(), emptyList())
        vm.show(Place.Drafts); runCurrent()
        vm.edit(vm.drafts.single()); runCurrent()
        vm.editor!!.edit { copy(body = "Ready on Thursday") }
        vm.closeEditor(); runCurrent()
        assertEquals("Ready on Thursday" to "missing", host.fake.drafts.getValue("d").body to vm.trouble("work", "d"))
        assertTrue(host.fake.operations("retryDraft").isEmpty())
        vm.upload("work", "d"); runCurrent()
        assertEquals(listOf("work" to "d"), host.fake.operations("retryDraft").map { request ->
            request.getValue("accountId").jsonPrimitive.content to request.getValue("draftId").jsonPrimitive.content
        })
        assertNull(vm.trouble("work", "d"))
    }

    @Test fun draftsWithoutAProviderCopyCanBeSentOrDiscarded() = runTest {
        for (state in listOf("missing", "rejected")) {
            val host = testHost()
            val vm = open(host)
            for (id in listOf("sent", "discarded")) host.fake.drafts[id] = Draft(id, "work", to = "maya@paper.example", subject = id, body = "Ready", revision = 2)
            host.fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble("sent", state), DraftTrouble("discarded", state)), emptyList(), emptyList())
            vm.show(Place.Drafts); runCurrent()
            assertEquals(state, vm.trouble("work", "sent"))
            vm.edit(vm.drafts.first { it.id == "sent" }); runCurrent()
            val clock = Clock(java.time.ZoneOffset.UTC, java.util.Locale.US, true) { it }
            val warning = vm.sendCautions(vm.editor!!.draft, clock)
            vm.send(confirmed = warning); runCurrent()
            assertEquals(state == "missing", host.fake.operations("queue").single()["acknowledgeMissing"] == JsonPrimitive(true))
            assertEquals(setOf("sent"), host.fake.outbox.keys)
            vm.edit(vm.drafts.single()); runCurrent()
            vm.discardDraft(); runCurrent()
            assertNull(vm.editor)
            assertTrue(vm.drafts.isEmpty())
        }
    }

    @Test fun passingProblemsWithDraftsNeedNoDecision() = runTest {
        val host = testHost()
        host.fake.install()
        host.fake.issues["work"] = DeliveryIssues(listOf(DraftTrouble("a", "retrying"), DraftTrouble("b", "unconfirmed"), DraftTrouble("c", "rejected")), emptyList(), emptyList())
        val vm = open(host)
        assertEquals(listOf(null, null, "rejected"), listOf("a", "b", "c").map { vm.trouble("work", it) })
        assertNull(vm.trouble("personal", "c"))
    }

    @Test fun replyAsksWhichAddressToUseOnlyWhenSeveralFit() = runTest {
        val host = testHost()
        host.fake.install()
        val last = host.fake.thread(quote).last()
        host.fake.deliver(last.copy(to = listOf("alex@northwind.example", "studio@northwind.example")))
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        assertNull(vm.editor)
        assertEquals(listOf("alex@northwind.example", "studio@northwind.example"), vm.senderChoice?.options)
        vm.senderChoice!!.choose("studio@northwind.example"); runCurrent()
        assertNull(vm.senderChoice)
        assertNotNull(vm.editor)
        assertEquals("studio@northwind.example", host.fake.operations("beginReply").last()["sender"]?.jsonPrimitive?.content)
    }

    @Test fun replyOpensTheSavedRevisionWithoutSavingOrSending() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = Draft("saved", "work", "quote", to = "test@example.org", body = "Notes", revision = 7)
        host.fake.answers["beginReply"] = Json.encodeToJsonElement(ReplyStart(draft, resumed = true, recipientsChanged = false))
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        assertEquals(Json.parseToJsonElement("""{"op":"beginReply","accountId":"work","threadId":"quote","mode":"reply","expectedSource":${Json.encodeToJsonElement(host.fake.composeSource(quote))}}"""),
            host.fake.operations("beginReply").single())
        assertNull(vm.savedReply)
        assertEquals(draft, vm.editor?.draft)
        for (op in listOf("compose", "save", "queue")) assertTrue(host.fake.operations(op).isEmpty())
    }

    @Test fun undoDiscardRetriesOneCopyAndKeepsTheReceivingAccount() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        val old = vm.editor!!
        val sender = old.from
        old.tracking.requestReceipt(true)
        old.tracking.includeFooter(false)
        old.edit { copy(body = "Only this text", sendAt = NOW + 900, remindAt = NOW + 1800) }
        val original = old.draft
        runCurrent()
        vm.discardDraft(); runCurrent()
        assertNull(vm.editor)
        val undo = vm.notice!!
        assertEquals("Undo", undo.action)
        host.fake.loseReply += "recoverDraft"
        undo.perform(); undo.perform(); runCurrent()
        assertNull(vm.editor)
        assertEquals(1, host.fake.operations("recoverDraft").size)
        val retry = vm.notice!!
        assertEquals("Retry", retry.action)
        retry.perform(); retry.perform(); runCurrent()
        val back = vm.editor!!
        assertEquals(sender, back.from)
        assertEquals(quote.threadId, back.draft.threadId)
        assertEquals(original.copy(id = back.draft.id, sendAt = null, remindAt = null, revision = 1), back.draft)
        assertEquals("Draft restored. Set send times and reminders again.", vm.notice?.text)
        assertEquals(true, back.tracking.shown?.receipt)
        assertEquals(false, back.tracking.shown?.spokeFooter)
        val attempts = host.fake.operations("recoverDraft")
        assertEquals(2, attempts.size)
        assertEquals(attempts[0], attempts[1])
        assertNotNull(attempts[0]["recoveryId"])
        assertEquals(JsonPrimitive(true), attempts[0]["undoDiscard"])
        assertEquals(JsonPrimitive(quote.threadId), attempts[0].getValue("draft").jsonObject["threadId"])
        assertEquals(Json.parseToJsonElement("""{"accountId":"work","sample":true,"origin":null,"pixel":false,"receipt":true,"spokeFooter":false}"""),
            attempts[0]["restoreDelivery"])
        assertTrue(host.fake.operations("queue").isEmpty())
        old.flush(); retry.perform(); runCurrent()
        assertEquals(2, host.fake.operations("recoverDraft").size)
    }

    @Test fun discardUndoKeepsTheReplyWithoutDeliveryOptions() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        host.fake.tracking.failures["status"] = "storage"
        vm.compose("work", Mode.reply); runCurrent()
        val old = vm.editor!!
        old.edit { copy(body = "Keep this reply") }
        old.flush(); runCurrent()
        assertNull(old.tracking.shown)
        vm.discardDraft(); runCurrent()
        vm.notice!!.perform(); runCurrent()
        val request = host.fake.operations("recoverDraft").single()
        assertEquals(JsonPrimitive(true), request["undoDiscard"])
        assertTrue(request.getValue("recoveryId").jsonPrimitive.content.isNotBlank())
        assertFalse("restoreDelivery" in request)
        assertEquals(JsonPrimitive(quote.threadId), request.getValue("draft").jsonObject["threadId"])
        assertEquals(quote, vm.editor!!.draft.key)
        assertEquals("Draft restored. Check delivery options.", vm.notice?.text)
    }

    @Test fun discardUndoDetachesWhenOnlyAnotherParentIsAvailable() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        val old = vm.editor!!
        old.edit { copy(body = "Keep this reply", sendAt = NOW + 900) }
        old.flush(); runCurrent()
        vm.discardDraft(); runCurrent()
        val parent = host.fake.thread(quote).last()
        host.fake.messages.remove(parent)
        host.fake.deliver(parent.copy(id = "newest", at = NOW))
        vm.notice!!.perform(); runCurrent()
        val copy = vm.editor!!.draft
        assertEquals(old.draft.copy(id = copy.id, threadId = null, sendAt = null, revision = 1), copy)
        assertEquals("Restored as a new message in Drafts. Set send times and reminders again.", vm.notice?.text)
    }

    @Test fun discardRetryKeepsTheChoiceMadeAfterTheFirstRestore() = runTest {
        checkDiscardRetry { copy(pixel = false, receipt = false) }
    }

    @Test fun discardRetryKeepsANewerFooterChoiceWithoutChangingTracking() = runTest {
        checkDiscardRetry { copy(spokeFooter = false) }
    }

    private suspend fun TestScope.checkDiscardRetry(change: TrackingSettings.() -> TrackingSettings) {
        val host = testHost()
        val vm = open(host)
        host.fake.tracking.connect("work")
        vm.compose("work", Mode.new); runCurrent()
        val old = vm.editor!!
        old.edit { copy(body = "Keep this") }
        old.tracking.requestReceipt(true); runCurrent()
        val choice = old.tracking.shown!!
        vm.discardDraft(); runCurrent()
        host.fake.loseReply += "recoverDraft"
        vm.notice!!.perform(); runCurrent()
        val retry = vm.notice!!
        assertEquals("Retry", retry.action)
        val copy = host.fake.drafts.values.single()
        assertEquals(choice, host.engine.tracking.choice(old.account, copy.id))
        val changed = choice.change()
        host.engine.tracking.choose(old.account, copy.id, changed)
        val before = host.fake.operations("tracking").size
        retry.perform(); runCurrent()
        val attempts = host.fake.operations("recoverDraft")
        assertEquals(2, attempts.size)
        assertEquals(attempts.first(), attempts.last())
        assertEquals(choice, Json.decodeFromJsonElement<TrackingSettings>(attempts.first().getValue("restoreDelivery")))
        assertEquals(copy, host.fake.drafts.values.single())
        assertEquals(copy, vm.editor?.draft)
        assertEquals(changed, vm.editor?.tracking?.shown)
        assertEquals("Draft restored. Check delivery options.", vm.notice?.text)
        val reads = host.fake.operations("tracking").drop(before)
        assertTrue(reads.isNotEmpty())
        assertTrue(reads.all { it["action"] == JsonPrimitive("status") && it["accountId"] == JsonPrimitive("work") &&
            it["draftId"] == JsonPrimitive(copy.id) })
    }

    @Test fun discardUndoCannotRestoreAReplacedServiceOrAReceiptClearedBeforeDeletion() = runTest {
        val host = testHost()
        val vm = open(host)
        host.fake.tracking.connect("work", receipt = true)
        vm.compose("work", Mode.new); runCurrent()
        val old = vm.editor!!
        old.edit { copy(body = "Keep this") }
        val shown = old.tracking.shown!!
        host.engine.tracking.choose(old.account, old.draft.id, shown.copy(receipt = false))
        vm.discardDraft(); runCurrent()
        host.fake.tracking.connect("work", origin = "https://other.example.org", receipt = true)
        vm.notice!!.perform(); runCurrent()
        assertEquals(shown.copy(origin = "https://other.example.org", pixel = false, receipt = false), vm.editor?.tracking?.shown)
        assertEquals("Draft restored. Check delivery options.", vm.notice?.text)
        assertEquals(1, host.fake.operations("tracking").count { it["action"] == JsonPrimitive("choose") })
    }

    @Test fun discardUndoKeepsAFooterOptOutSavedByAnotherWindow() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.compose("work", Mode.new); runCurrent()
        val old = vm.editor!!
        old.edit { copy(body = "Keep this draft") }
        val shown = old.tracking.shown!!
        assertTrue(shown.spokeFooter)
        val newer = shown.copy(spokeFooter = false)
        host.engine.tracking.choose(old.account, old.draft.id, newer)
        vm.discardDraft(); runCurrent()
        vm.notice!!.perform(); runCurrent()
        assertEquals(newer, vm.editor!!.tracking.shown)
        assertEquals("Draft restored. Check delivery options.", vm.notice?.text)
        assertEquals(1, host.fake.operations("tracking").count { it["action"] == JsonPrimitive("choose") })
    }

    @Test fun discardUndoWarnsWhenItCannotCheckDeliveryOptions() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.compose("work", Mode.new); runCurrent()
        vm.editor!!.edit { copy(body = "Keep this") }
        vm.discardDraft(); runCurrent()
        host.fake.tracking.failures["status"] = "storage"
        vm.notice!!.perform(); runCurrent()
        assertEquals(host.fake.drafts.values.single(), vm.editor?.draft)
        assertEquals("Draft restored. Check delivery options.", vm.notice?.text)
        assertTrue(host.fake.operations("tracking").none { it["action"] == JsonPrimitive("choose") })
    }

    @Test fun discardUndoDoesNotReplaceAnotherOpenEditor() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        vm.editor!!.edit { copy(body = "Earlier response", remindAt = NOW + 1800) }
        vm.discardDraft(); runCurrent()
        val undo = vm.notice!!
        vm.open(weekend); runCurrent()
        vm.compose("personal", Mode.reply); runCurrent()
        val current = vm.editor!!
        current.edit { copy(body = "Keep typing") }
        undo.perform(); runCurrent()
        assertSame(current, vm.editor)
        assertEquals("Keep typing", current.draft.body)
        assertEquals(1, host.fake.drafts.values.count { it.body == "Earlier response" && it.accountId == "work" })
        assertEquals("Work · Draft restored. Set send times and reminders again in that draft.", vm.notice?.text)
    }

    @Test fun discardUndoFinishingAfterAnAccountSwitchKeepsTheNewInbox() = runTest {
        val io = GatedDispatcher()
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = open(host)
        vm.choose("work"); runCurrent()
        vm.compose("work", Mode.new); runCurrent()
        val old = vm.editor!!
        old.edit { copy(body = "Restore this Work draft") }
        old.flush(); runCurrent()
        val original = old.draft
        vm.discardDraft(); runCurrent()
        val undo = vm.notice!!
        assertTrue(host.fake.drafts.isEmpty())

        io.holding = true
        undo.perform(); runCurrent()
        assertTrue(host.fake.operations("recoverDraft").isEmpty())
        vm.narrow("personal"); runCurrent()

        // Restore the Work draft before the Personal inbox read completes.
        io.step(); runCurrent()
        val restored = host.fake.drafts.values.single()
        assertEquals(original.copy(id = restored.id, revision = 1), restored)
        assertNull(vm.editor)
        io.resume(); runCurrent()

        assertEquals(1, host.fake.operations("recoverDraft").size)
        assertEquals("personal", vm.filter)
        assertEquals(Place.Mail, vm.place)
        assertEquals(Folder.inbox, vm.folder)
        assertTrue(vm.keys().isNotEmpty() && vm.keys().all { it.accountId == "personal" })
        assertTrue(vm.shownDrafts.isEmpty())
        assertNull(vm.editor)
        assertEquals("Work · Draft restored.", vm.notice?.text)
    }

    @Test fun lateDiscardUndoPreservesANewerAction() = runTest {
        val host = testHost()
        val vm = open(host)
        vm.compose("work", Mode.new); runCurrent()
        vm.editor!!.edit { copy(body = "Earlier response") }
        vm.discardDraft(); runCurrent()
        val undo = vm.notice!!
        vm.compose("personal", Mode.new); runCurrent()
        vm.editor!!.edit { copy(body = "Newer response") }
        vm.discardDraft(); runCurrent()
        val latest = vm.notice!!
        undo.perform(); runCurrent()
        assertSame(latest, vm.notice)
        assertNull(vm.editor)
        latest.perform(); runCurrent()
        assertEquals("Newer response", vm.editor?.draft?.body)
        assertEquals("personal", vm.editor?.draft?.accountId)
        assertEquals(setOf("personal", "work"), host.fake.drafts.values.map { it.accountId }.toSet())
    }

    @Test fun recoveryUsesTheOriginalReplyAndSenderAndIgnoresLateWorkFromTheOldEditor() = runTest {
        val host = testHost()
        val vm = open(host)
        val sender = "studio@northwind.example"
        host.fake.answers["identity"] = JsonPrimitive(sender)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply, sender); runCurrent()
        val old = vm.editor!!
        host.fake.answers.remove("identity")
        old.edit { copy(body = "Original response", sendAt = NOW + 900, remindAt = NOW + 1800) }
        val local = old.draft
        val other = local.copy(body = "Other window", revision = 9)
        host.fake.drafts[local.id] = other
        host.fake.deliver(host.fake.thread(quote).last().copy(id = "newest", body = "More news", at = NOW))
        old.flush()
        vm.copyDraft(); vm.copyDraft()
        old.edit { copy(body = "Late change") }
        old.flush(); runCurrent()
        val copy = vm.editor!!
        assertNotSame(old, copy)
        assertEquals(sender, copy.from)
        assertEquals(local.copy(id = copy.draft.id, sendAt = null, remindAt = null, revision = 1), copy.draft)
        assertEquals(other, host.fake.drafts[local.id])
        assertEquals(copy.draft, host.fake.drafts[copy.draft.id])
        val recovery = host.fake.operations("recoverDraft").single()
        assertEquals(JsonPrimitive(sender), recovery["sender"])
        assertFalse("undoDiscard" in recovery)
        assertTrue(host.fake.operations("compose").isEmpty())
        vm.send(old, local.revision); vm.discardDraft(old, local.revision); vm.copyDraft(old, local.revision)
        old.flush(); advanceTimeBy(1000); runCurrent()
        assertSame(copy, vm.editor)
        for (op in listOf("save", "discard", "queue")) assertTrue(host.fake.operations(op).isEmpty())
        assertEquals(1, host.fake.operations("recoverDraft").size)
        copy.edit { copy(body = "Updated") }
        advanceTimeBy(300); runCurrent()
        assertEquals(JsonPrimitive(1L), host.fake.operations("save").single()["expectedRevision"])
    }

    @Test fun recoveryWaitsForFilesAndPreservesTheEditorOnFailureThenWarnsOnDetachment() = runTest {
        val host = testHost()
        val vm = open(host)
        host.fake.tracking.connect("work", receipt = true)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        val old = vm.editor!!
        old.edit { copy(body = "Draft") }
        old.flush(); runCurrent()
        host.engine.discard(quote.accountId, old.draft.id, expectedRevision = 1)
        old.edit { copy(body = "Keep this text") }
        advanceTimeBy(300); runCurrent()
        assertEquals("conflict", old.problem)
        val file = CompletableDeferred<Attachment>()
        old.add(listOf({ file.await() }))
        vm.copyDraft(); runCurrent()
        assertTrue(host.fake.operations("recoverDraft").isEmpty())
        file.complete(Attachment("one.txt", "text/plain", "MQ==")); runCurrent()
        val local = old.draft
        assertEquals(1, local.attachments.size)
        host.fake.failures["recoverDraft"] = "storage"
        vm.copyDraft(); runCurrent()
        assertSame(old, vm.editor)
        assertFalse(old.busy)
        assertEquals(local, old.draft)
        assertEquals(MailError("storage").description, vm.notice?.text)
        host.fake.failures.clear()
        vm.copyDraft(); runCurrent()
        val copy = vm.editor!!.draft
        assertEquals(local.copy(id = copy.id, threadId = null, revision = 1), copy)
        assertEquals(copy, host.fake.drafts.values.single())
        assertTrue(host.fake.operations("recoverDraft").all { "restoreDelivery" !in it && "undoDiscard" !in it })
        assertEquals(false, vm.editor?.tracking?.shown?.pixel)
        assertEquals(false, vm.editor?.tracking?.shown?.receipt)
        assertEquals("Saved as a new message outside the original conversation. Check Sent before sending.", vm.notice?.text)
    }

    @Test fun savedRevisionZeroIsNotANewDraftAndDiscardCannotFollowAnEditOrAnotherEditor() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = Draft("saved", "work", "quote", body = "Notes", revision = 0)
        host.fake.drafts[draft.id] = draft
        host.fake.answers["beginReply"] = Json.encodeToJsonElement(ReplyStart(draft, resumed = true, recipientsChanged = false))
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        val resumed = vm.editor!!
        assertFalse(resumed.untouched)
        resumed.edit { copy(body = "Updated") }
        vm.discardDraft(resumed, draft.revision); runCurrent()
        assertTrue(host.fake.operations("discard").isEmpty())
        vm.closeEditor(); runCurrent()
        assertEquals(JsonPrimitive(0L), host.fake.operations("save").single()["expectedRevision"])
        vm.compose("work", Mode.new); runCurrent()
        assertTrue(vm.editor!!.untouched)
        vm.discardDraft(resumed, resumed.draft.revision); runCurrent()
        assertTrue(host.fake.operations("discard").isEmpty())
        vm.discardDraft(); runCurrent()
        assertEquals(JsonPrimitive(-1L), host.fake.operations("discard").single()["expectedRevision"])
        assertEquals("Updated", host.fake.drafts[draft.id]?.body)
    }

    @Test fun changedRecipientsRequireAChoiceAndNewReplyKeepsTheSelectedSender() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = Draft("saved", "work", "quote", bcc = "test@example.org", body = "Notes", revision = 7)
        host.fake.drafts[draft.id] = draft
        host.fake.answers["beginReply"] = Json.encodeToJsonElement(ReplyStart(draft, resumed = true, recipientsChanged = true))
        vm.open(quote); runCurrent()
        val sender = "studio@northwind.example"
        vm.compose("work", Mode.replyAll, sender); runCurrent()
        assertNull(vm.editor)
        val canceled = vm.savedReply!!
        canceled.cancel()
        canceled.resume()
        assertNull(vm.savedReply)
        assertNull(vm.editor)

        vm.compose("work", Mode.replyAll, sender); runCurrent()
        vm.savedReply!!.resume(); runCurrent()
        assertEquals(draft, vm.editor?.draft)
        vm.closeEditor(save = false)
        vm.compose("work", Mode.replyAll, sender); runCurrent()
        val choice = vm.savedReply!!
        choice.startNew(); choice.startNew(); runCurrent()
        assertNull(vm.savedReply)
        assertNotEquals(draft.id, vm.editor!!.draft.id)
        assertEquals("", vm.editor!!.draft.bcc)
        assertEquals(4, host.fake.operations("beginReply").size)
        assertEquals(Json.parseToJsonElement("""{"op":"compose","accountId":"work","threadId":"quote","mode":"replyAll","sender":"$sender","expectedSource":${Json.encodeToJsonElement(host.fake.composeSource(quote))}}"""),
            host.fake.operations("compose").single())
        assertEquals(draft, host.fake.drafts[draft.id])
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    private fun FakeEngine.warnAbout(reason: OtherReply) {
        answers["beginReply"] = Json.encodeToJsonElement(ReplyStart(
            Draft("preview", "work", "quote"), resumed = false, recipientsChanged = false, otherReply = reason))
    }

    @Test fun anotherSavedReplyOpensInPlaceOrStartsFreshWithTheChosenSender() = runTest {
        for (fresh in listOf(false, true)) {
            val host = testHost()
            val vm = open(host)
            val held = Draft("held", "work", "quote", body = "Saved", revision = 2)
            host.fake.drafts[held.id] = held
            host.fake.warnAbout(OtherReply.drafts)
            vm.open(quote); runCurrent()
            val visit = vm.visit
            val sender = "studio@northwind.example"
            vm.compose("work", Mode.replyAll, sender); runCurrent()
            val choice = vm.threadDraftDialog as ThreadDraftDialog.Choice
            if (fresh) choice.startNew() else vm.continueThreadDraft(choice)
            choice.startNew(); vm.continueThreadDraft(choice); runCurrent()
            assertSame(visit, vm.visit)
            assertNull(vm.filter)
            assertNull(vm.threadDraftDialog)
            if (fresh) {
                assertNotEquals(held.id, vm.editor!!.draft.id)
                val request = host.fake.operations("compose").single()
                assertEquals(JsonPrimitive(sender), request["sender"])
                assertEquals(JsonPrimitive("replyAll"), request["mode"])
                assertTrue(host.fake.operations("threadDraftRows").isEmpty())
            } else {
                assertEquals(held, vm.editor!!.draft)
                assertEquals(1, host.fake.operations("openThreadDraft").size)
                assertTrue(host.fake.operations("compose").isEmpty())
            }
            assertEquals(held, host.fake.drafts[held.id])
        }
    }

    @Test fun legacyReviewReadsTheActualSenderAgainBeforeEditing() = runTest {
        val host = testHost()
        val vm = open(host)
        val held = Draft("held", "work", "quote", cc = "copy@example.org", body = "Saved", revision = 2)
        host.fake.drafts[held.id] = held
        host.fake.answers["openThreadDraft"] = Json.encodeToJsonElement(ReplyStart(held, true, false))
        host.fake.draftSenders[held.id] = "studio@northwind.example"
        vm.open(quote); runCurrent()
        vm.openThreadDraft(vm.visit!!); runCurrent()
        val review = vm.threadDraftDialog as ThreadDraftDialog.Review
        assertEquals("studio@northwind.example", review.sender)
        assertEquals(held.body, review.reply.savedPreview())
        host.fake.draftSenders.clear()
        vm.acceptThreadDraft(review); runCurrent()
        assertTrue(vm.threadDraftDialog is ThreadDraftDialog.Conflict)
        assertNull(vm.editor)
    }

    @Test fun anotherReplyOpensOnlyTheRelevantAccountAndFolder() = runTest {
        for ((reason, destination) in listOf(OtherReply.outbox to Place.Outbox,
            OtherReply.uncertain to Place.Outbox, OtherReply.withdrawn to Place.Drafts)) {
            val host = testHost()
            val vm = open(host)
            host.fake.warnAbout(reason)
            vm.open(quote); runCurrent()
            vm.compose("work", Mode.reply); runCurrent()
            assertNull(vm.editor)
            assertNull(vm.savedReply)
            val choice = vm.otherReply!!
            assertEquals(reason, choice.reason)
            choice.open(); choice.startNew(); runCurrent()
            assertEquals(destination, vm.place)
            assertEquals("work", vm.filter)
            assertNull(vm.opened)
            assertNull(vm.otherReply)
            assertNull(vm.editor)
            for (op in listOf("compose", "openDraft", "save", "queue", "cancelSend", "abandon"))
                assertTrue(host.fake.operations(op).isEmpty())
        }
    }

    @Test fun explicitNewReplyKeepsSenderAndLeavesPendingDeliveryAlone() = runTest {
        val host = testHost()
        val draft = Draft("waiting", "work", "quote", body = "Already queued", revision = 4)
        val item = Outbox("work", draft.id, "Proofs", NOW, "uncertain", "send-1")
        host.fake.drafts[draft.id] = draft
        host.fake.outbox[draft.id] = item
        val vm = open(host)
        host.fake.warnAbout(OtherReply.uncertain)
        vm.open(quote); runCurrent()
        val sender = "studio@northwind.example"
        vm.compose("work", Mode.replyAll, sender); runCurrent()
        val choice = vm.otherReply!!
        choice.startNew(); choice.startNew(); choice.open(); runCurrent()
        assertNull(vm.otherReply)
        assertEquals(quote, vm.editor!!.draft.key)
        assertNotEquals("preview", vm.editor!!.draft.id)
        assertNotEquals(draft.id, vm.editor!!.draft.id)
        assertEquals(1, host.fake.operations("beginReply").size)
        assertEquals(Json.parseToJsonElement("""{"op":"compose","accountId":"work","threadId":"quote","mode":"replyAll","sender":"$sender","expectedSource":${Json.encodeToJsonElement(host.fake.composeSource(quote))}}"""),
            host.fake.operations("compose").single())
        assertEquals(draft, host.fake.drafts[draft.id])
        assertEquals(item, host.fake.outbox[draft.id])
        for (op in listOf("save", "queue", "cancelSend", "abandon")) assertTrue(host.fake.operations(op).isEmpty())
    }

    @Test fun staleWarningCannotNavigateOrCreateAReply() = runTest {
        val host = testHost()
        val other = Draft("other", "personal", body = "Unrelated", revision = 1)
        host.fake.drafts[other.id] = other
        val vm = open(host)
        host.fake.warnAbout(OtherReply.withdrawn)
        vm.open(quote); runCurrent()
        fun warning(): OtherReplyChoice {
            vm.compose("work", Mode.reply); runCurrent()
            return vm.otherReply!!
        }
        fun stale(choice: OtherReplyChoice) {
            assertNull(vm.otherReply)
            choice.startNew(); choice.open(); runCurrent()
            assertEquals(Place.Mail, vm.place)
            assertTrue(host.fake.operations("compose").isEmpty())
        }
        val canceled = warning()
        canceled.cancel(); stale(canceled)
        val selection = warning()
        vm.toggle(weekend); vm.stopSelecting(); stale(selection)
        val reopened = warning()
        vm.open(weekend); vm.open(quote); stale(reopened)
        val changedAccount = warning()
        vm.narrow("personal"); stale(changedAccount)
        assertEquals("personal", vm.filter)
        assertNull(vm.editor)
        vm.narrow("work"); vm.open(quote); runCurrent()
        val editing = warning()
        vm.edit(vm.drafts.single()); runCurrent()
        stale(editing)
        assertEquals(other, vm.editor?.draft)
    }

    @Test fun recipientConfirmationCannotBypassANewDeliveryWarning() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = Draft("saved", "work", "quote", revision = 3)
        host.fake.answers["beginReply"] = Json.encodeToJsonElement(ReplyStart(draft, resumed = true, recipientsChanged = true))
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        host.fake.warnAbout(OtherReply.outbox)
        vm.savedReply!!.resume(); runCurrent()
        assertNull(vm.savedReply)
        assertNull(vm.otherReply)
        assertNull(vm.editor)
        assertNotNull(vm.notice)
        for (op in listOf("compose", "save", "queue")) assertTrue(host.fake.operations(op).isEmpty())
    }

    @Test fun aChangedDraftCannotInheritAnEarlierRecipientDecision() = runTest {
        val host = testHost()
        val vm = open(host)
        val draft = Draft("saved", "work", "quote", bcc = "press@paper.example", revision = 2)
        fun saved(value: Draft) {
            host.fake.answers["beginReply"] = Json.encodeToJsonElement(ReplyStart(value, resumed = true, recipientsChanged = true))
        }
        saved(draft)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        val choice = vm.savedReply!!
        saved(draft.copy(bcc = "someoneelse@paper.example", revision = 3))
        choice.resume()
        choice.startNew()
        runCurrent()
        assertNull(vm.editor)
        assertNull(vm.savedReply)
        assertNotNull(vm.notice)
        assertEquals(2, host.fake.operations("beginReply").size)
        for (op in listOf("compose", "save", "queue")) assertTrue(host.fake.operations(op).isEmpty())
    }

    @Test fun lateReplyCannotFollowNavigationOrReplaceAnotherEditor() = runTest {
        val host = testHost()
        val other = Draft("other", "personal", body = "Unrelated", revision = 1)
        host.fake.drafts[other.id] = other
        val vm = open(host)
        vm.open(quote); runCurrent()
        vm.compose("work", Mode.reply)
        backgroundScope.launch { vm.open(weekend); vm.open(quote) }
        runCurrent()
        assertEquals(1, host.fake.operations("beginReply").size)
        assertNull(vm.editor)
        vm.edit(vm.drafts.single())
        vm.compose("work", Mode.reply); runCurrent()
        assertEquals(other, vm.editor?.draft)
        assertNull(vm.savedReply)
    }

    // Accounts

    @Test fun removalAsksAgainBeforeDeletingUnsentMail() = runTest {
        val host = testHost()
        host.fake.install(sample = false)
        host.fake.drafts["d"] = Draft("d", "work", revision = 1)
        host.ledger.microsoft.secrets["work"] = "w"
        var reopened: Notice? = null
        val vm = Mailbox(host, host.engine, host.scope, Settings(), host.fake.accounts.toList()) { reopened = it }
        runCurrent()
        vm.remove(vm.account("work")!!); runCurrent()
        assertTrue(vm.removal!!.unsent)
        assertEquals(2, host.fake.accounts.size)
        vm.remove(vm.account("work")!!, discardUnsent = true); runCurrent()
        assertEquals(listOf("personal"), host.fake.accounts.map { it.id })
        assertEquals("alex@northwind.example removed", reopened?.text)
    }

    @Test fun removalSaysWhenTheSignInCouldNotBeClearedYet() = runTest {
        val host = testHost()
        host.fake.install(sample = false)
        host.ledger.microsoft.secrets["work"] = "w"; host.microsoft.kept += "w"
        host.microsoft.clearing = { throw MailError("offline") }
        var reopened: Notice? = null
        val vm = Mailbox(host, host.engine, host.scope, Settings(), host.fake.accounts.toList()) { reopened = it }
        runCurrent()
        vm.remove(vm.account("work")!!); runCurrent()
        assertEquals(MailError("credentials").description, reopened?.text)
        assertTrue(host.ledger.debts.microsoft)
    }

    @Test fun everyErrorCodeHasItsOwnExplanation() {
        val codes = listOf("invalid", "conflict", "uncertain", "wrongAccount", "otherAccount", "chooseSender", "offline", "unauthorized", "denied", "rateLimited",
            "unsent", "storage", "unavailable", "cancelled", "suggestionsOff", "instruction", "draftConflict", "attachmentLimit", "graphLimit",
            "appPassword", "serverLogin", "serverDenied", "certificate", "servers", "unreachable", "unsupported", "addressTaken", "email", "tooManyLogins")
        assertEquals(codes.size, codes.map { MailError(it).description }.toSet().size)
        assertFalse(codes.any { MailError(it).description == MailError("internal").description })
        assertEquals(MailError("uncertain").description, MailError("ambiguous").description)
    }
}
