package org.spoke.mail

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class MessageLoadTest {
    private val owner = Account("work", Provider.gmail, "alex@example.org", "Alex", emptyList(), "", false)
    private val key = ThreadKey(owner.id, "thread")
    private val mail = Message(owner.id, "earlier", key.threadId, from = "lee@example.org", senderName = "Lee",
        to = listOf(owner.email), cc = emptyList(), subject = "Review", body = "Retained text", at = NOW,
        unread = true, starred = false, folder = "inbox", labels = listOf("spoke:body-unavailable"),
        attachments = emptyList(), revision = "00012")

    private fun TestScope.open(host: TestHost): Mailbox {
        host.fake.accounts += owner
        host.fake.deliver(mail)
        return Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(owner)) {}.also {
            it.open(key)
            runCurrent()
        }
    }

    @Test fun onlyAnIncompleteDeliveredMessageFromTheSameRealMailboxCanLoad() {
        assertTrue(mail.canLoad(owner))
        assertFalse(mail.canLoad(owner.copy(sample = true)))
        assertFalse(mail.canLoad(owner.copy(id = "personal")))
        assertFalse(mail.copy(folder = "drafts").canLoad(owner))
        assertFalse(mail.copy(labels = emptyList()).canLoad(owner))
        assertFalse(mail.copy(id = "").canLoad(owner))
        assertFalse(mail.copy(threadId = "").canLoad(owner))
        assertFalse(mail.copy(revision = "").canLoad(owner))
    }

    @Test fun eachProviderUsesOnlyItsOwnCredentialAndTheExactRevision() = runTest {
        for (provider in Provider.entries) {
            val host = testHost()
            val account = owner.copy(provider = provider)
            host.fake.accounts += account
            host.ledger.microsoft.write(owner.id, "binding")
            host.ledger.passwords.write(owner.id, "saved")
            val message = if (provider.standard) mail.copy(revision = "") else mail
            host.fake.answers["loadMessage"] = Json.parseToJsonElement("""{"more":false,"changed":1}""")
            assertEquals(SyncResult(false, 1), host.auth.loadMessage(host.engine, account, message) { true })
            assertEquals(buildJsonObject {
                put("op", "loadMessage")
                put("accountId", key.accountId)
                put("threadId", key.threadId)
                put("messageId", mail.id)
                put("messageRevision", message.revision)
                if (provider.standard) put("appPassword", "saved") else put("token", "token")
            }, host.fake.operations("loadMessage").single())
        }
    }

    @Test fun failureStaysWithTheMessageUntilAnExplicitRetryAndBothSuccessCountsRereadInPlace() = runTest {
        for (changed in 0..1) {
            val host = testHost()
            val vm = open(host)
            val visit = requireNotNull(vm.visit)
            host.fake.failures["loadMessage"] = "syncBusy"
            vm.loadMessage(visit, mail)
            vm.loadMessage(visit, mail)
            assertTrue(vm.messageLoad!!.matches(mail))
            runCurrent()
            assertEquals(1, host.fake.operations("loadMessage").size)
            assertEquals(MailError("syncBusy").description, vm.messageLoad?.problem)
            assertEquals(host.fake.readerThread(key), vm.messages)
            assertNull(vm.notice)

            host.fake.failures.remove("loadMessage")
            host.fake.answers["loadMessage"] = Json.parseToJsonElement("""{"more":false,"changed":$changed}""")
            val complete = mail.copy(body = "Full message", labels = emptyList())
            host.fake.deliver(complete)
            vm.loadMessage(visit, mail)
            runCurrent()
            assertSame(visit, vm.visit)
            assertNull(vm.messageLoad)
            assertEquals(host.fake.readerThread(key), vm.messages)
            assertEquals(complete.body, vm.messages.single().body)
            assertEquals(complete.body, vm.page!!.rows.single().preview)
            assertEquals(2, host.fake.operations("loadMessage").size)
            assertFalse(vm.sync.refreshing)
            for (op in listOf("sync", "backgroundSync", "syncStandard", "checkReplies", "queue"))
                assertTrue(host.fake.operations(op).isEmpty())
        }
    }

    @Test fun aReopenedVisitOrChangedSignInCannotUseThePreviousRequest() = runTest {
        val host = testHost()
        val vm = open(host)
        val visit = requireNotNull(vm.visit)
        val ready = CompletableDeferred<Unit>()
        host.google.beforeSilent = { ready.await() }
        vm.loadMessage(visit, mail)
        runCurrent()
        vm.open(key)
        ready.complete(Unit)
        runCurrent()
        vm.loadMessage(visit, mail)
        vm.loadMessage(requireNotNull(vm.visit), mail.copy(revision = "different"))
        runCurrent()
        assertNull(vm.messageLoad)
        assertTrue(host.fake.operations("loadMessage").isEmpty())

        host.google.beforeSilent = { host.fake.accounts[0] = owner.copy(email = "other@example.org") }
        vm.loadMessage(requireNotNull(vm.visit), mail)
        runCurrent()
        assertTrue(host.fake.operations("loadMessage").isEmpty())
        assertNull(vm.messageLoad)
        assertNull(vm.notice)
    }

    @Test fun failureAndProgressBelongToTheTappedMessageEvenWhenThereIsNewerMail() = runTest {
        val host = testHost()
        val newer = mail.copy(id = "newer", at = NOW + 1, revision = "new-revision")
        host.fake.deliver(newer)
        val vm = open(host)
        val visit = requireNotNull(vm.visit)
        host.fake.failures["loadMessage"] = "unavailable"
        vm.loadMessage(visit, vm.messages.first())
        vm.loadMessage(visit, newer)
        runCurrent()
        val load = requireNotNull(vm.messageLoad)
        assertTrue(load.matches(mail))
        assertFalse(load.matches(newer))
        assertFalse(load.matches(mail.copy(revision = "replaced")))
        assertTrue(load.problem.orEmpty().contains("too large"))
        val request = host.fake.operations("loadMessage").single()
        assertEquals(JsonPrimitive(mail.id), request["messageId"])
        assertEquals(JsonPrimitive(mail.revision), request["messageRevision"])
        vm.closeThread()
        assertNull(vm.messageLoad)
    }
}
