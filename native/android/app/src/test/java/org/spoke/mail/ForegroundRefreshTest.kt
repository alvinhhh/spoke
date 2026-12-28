package org.spoke.mail

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ForegroundRefreshTest {
    private val quote = ThreadKey("work", "quote")
    private val renewal = ThreadKey("personal", "renewal")

    private fun TestScope.open(host: TestHost): Mailbox {
        host.fake.install()
        return Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}
            .also { runCurrent() }
    }

    @Test fun listRefreshWhilePausedCannotHideAReplyFromTheOpenThread() = runTest {
        val host = testHost()
        val vm = open(host)
        val visible = launch { vm.foreground() }
        vm.open(quote); runCurrent()
        val version = vm.page!!.version
        val reply = host.fake.thread(quote).last().copy(id = "reply", at = NOW + 1, body = "New details")
        host.fake.deliver(reply)
        vm.afterSync(); runCurrent()
        visible.cancelAndJoin()
        advanceTimeBy(350); runCurrent()
        assertTrue(vm.page!!.version > version)
        assertFalse(vm.messages.any { it.id == reply.id })

        host.fake.calls.clear()
        val resumed = launch { vm.foreground() }
        advanceTimeBy(5_100); runCurrent()
        assertEquals(reply.id, vm.messages.last().id)
        assertEquals(1, host.fake.operations("thread").size)
        assertTrue(host.fake.operations("list").isEmpty())
        resumed.cancelAndJoin()
    }

    @Test fun switchingAccountsDuringASyncRefreshKeepsOnlyTheNewSearchAndReader() = runTest {
        val host = testHost()
        val vm = open(host)
        // Count only reads caused by navigation and sync, without a read-state edit on open.
        vm.change(vm.settings.copy(markReadOnOpen = false))
        val visible = launch { vm.foreground() }
        vm.choose("work"); vm.openSearch(); vm.open(quote); runCurrent()
        host.fake.calls.clear()
        host.fake.changed(listOf(quote))
        vm.afterSync()
        vm.search("quote", 400)
        advanceTimeBy(310); runCurrent() // The sync refresh is waiting on the old search.
        vm.narrow("personal"); vm.search("renewal", 80)
        advanceTimeBy(100); runCurrent()
        assertNull(vm.opened)
        assertTrue(vm.messages.isEmpty())
        assertEquals(listOf(renewal), vm.page!!.rows.map { it.key })
        vm.open(renewal)
        advanceTimeBy(2_500); runCurrent()
        assertEquals(renewal, vm.opened)
        assertEquals(host.fake.thread(renewal).map { it.id }, vm.messages.map { it.id })
        assertEquals(1, host.fake.operations("thread").size)
        assertEquals(1, host.fake.operations("list").size)
        visible.cancelAndJoin()
    }
}
