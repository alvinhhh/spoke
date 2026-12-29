package org.spoke.mail

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ReaderActionsTest {
    private val quote = ThreadKey("work", "quote")
    /** The same thread ID in another account. */
    private val twin = ThreadKey("personal", "quote")

    private fun TestScope.reading(host: TestHost, unread: Boolean = false): Mailbox {
        host.fake.install()
        for (mail in host.fake.thread(quote)) {
            host.fake.deliver(mail.copy(unread = unread, starred = false))
            host.fake.deliver(mail.copy(id = "twin-${mail.id}", accountId = twin.accountId, unread = unread, starred = false))
        }
        return Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}.also {
            runCurrent()
            it.open(quote); runCurrent()
            assertTrue(it.messages.isNotEmpty())
        }
    }
    private fun Mailbox.actions() = ReaderActions(this, opened!!, account(opened!!.accountId)!!)
    private fun TestHost.mutations() = fake.operations("mutate").map { it.getValue("action").jsonObject }

    @Test fun actionsHeldFromAnEarlierVisitNeverRun() = runTest {
        val departures = buildMap<String, Mailbox.() -> Unit> {
            put("back") { closeThread() }
            put("reopened") { closeThread(); open(quote) }
            put("same ID in another account") { open(twin) }
            put("account switched") { narrow("personal") }
            put("settings") { show(Place.Settings) }
            put("composer") { compose(quote.accountId, Mode.reply) }
        }
        for ((name, leave) in departures) {
            val host = testHost()
            val vm = reading(host)
            val held = vm.actions()
            var ran = false
            val item = held.guard(Item("Move to Spam") { ran = true })
            assertTrue(name, held.current())
            vm.leave(); runCurrent()
            val opened = vm.opened
            assertFalse(name, held.current())
            held.act(Mutation.trash)
            held.toggleStar()
            held.toggleRead()
            item.action()
            runCurrent()
            assertFalse(name, ran)
            assertTrue(name, host.mutations().isEmpty())
            assertEquals(name, opened, vm.opened)
        }
    }

    @Test fun currentActionsReachOnlyTheOpenAccount() = runTest {
        val host = testHost()
        val vm = reading(host)
        vm.open(twin); runCurrent()
        vm.actions().act(Mutation.trash); runCurrent()
        val keys = host.fake.operations("mutate").single().getValue("keys")
        assertEquals(Json.encodeToJsonElement(listOf(twin)), keys)
        assertTrue(host.fake.thread(twin).all { it.folder == "trash" })
        assertTrue(host.fake.thread(quote).all { it.folder == "inbox" })
    }

    @Test fun aFlagChangedByARefreshIsNotSetByTheOldLabel() = runTest {
        val host = testHost()
        val vm = reading(host)
        val held = vm.actions()
        assertFalse(held.starred)
        assertFalse(held.unread)
        for (mail in host.fake.thread(quote)) host.fake.deliver(mail.copy(unread = true, starred = true))
        vm.reload(); runCurrent()
        assertTrue(held.current())
        held.toggleStar()
        held.toggleRead()
        runCurrent()
        assertTrue(host.mutations().isEmpty())
        assertEquals(quote, vm.opened)
        // The toolbar drawn after the refresh works in the direction it now names.
        vm.actions().toggleStar(); runCurrent()
        vm.actions().toggleRead(); runCurrent()
        assertEquals(listOf("star", "read"), host.mutations().map { it.getValue("kind").jsonPrimitive.content })
        assertEquals(listOf(false, true), host.mutations().map { it.getValue("value").jsonPrimitive.boolean })
    }

    @Test fun anOldMarkReadLeavesMailThatArrivedSinceUnread() = runTest {
        val host = testHost()
        val vm = reading(host, unread = true)
        val held = vm.actions()
        assertTrue(held.unread)
        val latest = host.fake.thread(quote).last()
        host.fake.deliver(latest.copy(id = "arrival", at = latest.at + 1))
        vm.reload(); runCurrent()
        held.toggleRead(); runCurrent()
        assertTrue(host.mutations().isEmpty())
        assertTrue(host.fake.thread(quote).all { it.unread })
    }
}
