package org.spoke.mail

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ProviderSearchTest {
    private val work = Account("work", Provider.gmail, "work@example.org", "Work", emptyList(), "", false)
    private val home = work.copy(id = "home", email = "home@example.org", name = "Home")
    private val initial = "Search mail not on this device"

    private fun TestScope.open(host: TestHost, vararg accounts: Account): Mailbox {
        host.fake.accounts += accounts
        return Mailbox(host, host.engine, host.scope, Settings(sample = false), accounts.toList()) {}.also {
            it.openSearch()
            it.search("  review ", 0)
            runCurrent()
        }
    }

    @Test fun onlyUnfinishedAccountsContinueOncePerTapIncludingAnEmptyFinalPage() = runTest {
        val host = testHost()
        val vm = open(host, work, home, work.copy(id = "server", provider = Provider.imap))
        val fake = host.fake
        assertEquals(initial, vm.providerAction)
        assertTrue(fake.operations("remoteSearch").isEmpty())
        fake.sync = { id -> SyncResult(id == work.id, 0, incomplete = true, limited = id == home.id) }
        vm.searchProvider()
        vm.searchProvider()
        runCurrent()
        val first = fake.operations("remoteSearch")
        assertEquals(listOf("work", "home"), first.map { it.getValue("accountId").jsonPrimitive.content })
        assertEquals("review", first.first().getValue("query").jsonPrimitive.content)
        assertEquals("Find more online", vm.providerAction)
        assertTrue(vm.incompleteSearch)
        assertTrue(vm.providerLimited)

        val reads = fake.operations("list").size
        fake.sync = { SyncResult(false, 0) }
        vm.searchProvider()
        runCurrent()
        assertEquals(first + first.first(), fake.operations("remoteSearch"))
        assertTrue(fake.operations("list").size > reads)
        assertTrue(vm.providerLimited)
        assertNull(vm.providerAction)
        vm.searchProvider()
        runCurrent()
        assertEquals(3, fake.operations("remoteSearch").size)
        vm.search("another", 0)
        assertFalse(vm.providerLimited)
        assertEquals(initial, vm.providerAction)
    }

    @Test fun refiningBySenderNeverContactsAProvider() = runTest {
        val host = testHost()
        val vm = open(host, work, home)
        vm.searchProvider()
        runCurrent()
        val asked = host.fake.operations("remoteSearch")
        assertEquals(2, asked.size)
        vm.editSender()
        val edit = vm.senderEdit!!
        edit.text.setTextAndPlaceCursorAtEnd("Lee Park")
        runCurrent()
        assertTrue(vm.applySender(edit))
        runCurrent()
        assertEquals("from:\"Lee Park\"   review", vm.terms)
        assertTrue(vm.removeSender(vm.searchTokens.senders.single()))
        runCurrent()
        assertEquals(asked, host.fake.operations("remoteSearch"))
        // Results for the earlier words say nothing about these.
        assertEquals(initial, vm.providerAction)
    }

    @Test fun failuresRetryWithoutRepeatingCompletedSearchesOrLosingSelectedHits() = runTest {
        val host = testHost()
        val fake = host.fake
        fun match(index: Int) = Message(work.id, "m$index", "t$index", from = "lee@example.org", senderName = "Lee",
            to = listOf(work.email), cc = emptyList(), subject = "Review $index", body = "", at = NOW + index,
            unread = false, starred = false, folder = "inbox", labels = emptyList(), attachments = emptyList(), revision = "1")
        fake.messages += (1..Mailbox.PAGE).map(::match)
        val vm = open(host, work, home)
        val selected = vm.page!!.rows.last().key
        vm.toggle(selected)
        fake.sync = { id ->
            if (id == home.id) throw MailError("offline")
            fake.deliver(match(100))
            SyncResult(false, 1)
        }
        vm.searchProvider()
        runCurrent()
        assertEquals(setOf(selected), vm.selected)
        assertEquals("t100", vm.page!!.rows.first().threadId)
        assertEquals("Retry online search", vm.providerAction)
        assertNotNull(vm.notice)
        assertTrue(vm.incompleteSearch)

        fake.incomplete = true
        fake.sync = { SyncResult(false, 0, incomplete = true) }
        vm.searchProvider()
        runCurrent()
        assertEquals(listOf("work", "home", "home"), fake.operations("remoteSearch").map { it.getValue("accountId").jsonPrimitive.content })
        assertNull(vm.providerAction)
        assertTrue(vm.incompleteSearch)
        assertFalse(vm.providerLimited)
        fake.incomplete = false
        vm.reload()
        runCurrent()
        assertFalse(vm.incompleteSearch)
        assertNull(vm.providerAction)
    }

    @Test fun changingScopeOrTermsCancelsTheOldSearchAndClearsItsContinuation() = runTest {
        val host = testHost()
        val vm = open(host, work, home)
        host.fake.sync = { SyncResult(true, 0) }
        vm.searchProvider()
        runCurrent()
        assertEquals("Find more online", vm.providerAction)
        val gate = CompletableDeferred<Unit>()
        host.google.beforeSilent = { gate.await() }
        vm.searchProvider()
        runCurrent()
        assertTrue(vm.searchingProvider)
        vm.narrow(home.id)
        assertEquals(initial, vm.providerAction)
        vm.searchProvider()
        runCurrent()
        vm.search("changed", 0)
        gate.complete(Unit)
        runCurrent()
        assertFalse(vm.searchingProvider)
        assertEquals(initial, vm.providerAction)
        assertEquals(2, host.fake.operations("remoteSearch").size)
        assertNull(vm.notice)
    }

    @Test fun localOnlyScopesKeepTheirExistingEmptyState() = runTest {
        for (owner in listOf(work.copy(sample = true), work.copy(provider = Provider.imap), work.copy(provider = Provider.pop3))) {
            val host = testHost()
            host.fake.incomplete = true
            val vm = open(host, owner)
            assertNull(vm.providerAction)
            assertFalse(vm.incompleteSearch)
            vm.searchProvider()
            runCurrent()
            assertTrue(host.fake.operations("remoteSearch").isEmpty())
        }
    }
}
