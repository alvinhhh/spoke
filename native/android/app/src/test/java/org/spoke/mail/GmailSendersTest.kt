package org.spoke.mail

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class GmailSendersTest {
    private val key = ThreadKey("work", "quote")
    private val primary = "alex@northwind.example"
    private val alternate = "prints@press.example"
    private val alias = "studio@northwind.example"

    private fun TestScope.mailbox(host: TestHost): Mailbox {
        val fake = host.fake.install(sample = false)
        val index = fake.accounts.indexOfFirst { it.id == key.accountId }
        fake.accounts[index] = fake.accounts[index].copy(provider = Provider.gmail, email = primary, aliases = listOf(alias))
        fake.gmailAlternates["work"] = listOf(alternate)
        return Mailbox(host, host.engine, host.scope, Settings(sample = false), fake.accounts.toList()) {}
            .also { runCurrent() }
    }

    @Test fun newMailUsesOnlyVerifiedOptionsAndChecksTheSelectedAddress() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.compose("work", Mode.new); runCurrent()
        val choice = vm.senderChoice!!
        assertTrue(choice.newMessage)
        assertEquals(listOf(primary, alternate), choice.options)
        assertEquals(listOf(primary, alias), vm.account("work")!!.addresses)
        choice.choose(alias); runCurrent()
        assertTrue(host.fake.operations("compose").isEmpty())
        host.fake.answers["identity"] = JsonPrimitive(primary)
        choice.choose(alternate); runCurrent()
        val editor = vm.editor!!
        assertTrue(editor.senderUnavailable)
        assertEquals("", editor.from)
        assertNull(editor.previousSender)
        vm.copyFromPrimary(editor, editor.draft.revision); runCurrent()
        assertTrue(host.fake.operations("copyFromPrimary").isEmpty())
        host.fake.answers.remove("identity")
        editor.retrySender(); runCurrent()
        assertEquals(alternate, editor.from)
        assertFalse(editor.canAskComputer || editor.canUseEndpoint)
        assertTrue(host.fake.operations("senderOptions").all { it.keys == setOf("op", "accountId") })
    }

    @Test fun optionsAreBoundToOneMailboxAndRevocationsToOneDraft() = runTest {
        val host = testHost()
        val work = mailbox(host).account("work")!!
        val engine = host.engine
        assertEquals(work.addresses, engine.senderOptions(work.copy(sample = true)).addresses)
        for (provider in listOf(Provider.imap, Provider.pop3, Provider.graph))
            assertEquals(listOf(primary), engine.senderOptions(work.copy(provider = provider)).addresses)
        assertTrue(host.fake.operations("senderOptions").isEmpty())
        for (options in listOf(
            SenderOptions("personal", primary, listOf(primary)),
            SenderOptions("work", alternate, listOf(alternate)),
            SenderOptions("work", primary, listOf(alternate)),
            SenderOptions("work", primary, listOf(primary), alternate),
        )) {
            host.fake.answers["senderOptions"] = Json.encodeToJsonElement(options)
            assertTrue(runCatching { engine.senderOptions(work) }.exceptionOrNull() is MailError)
        }
        host.fake.answers["senderOptions"] = Json.encodeToJsonElement(SenderOptions("work", primary, listOf(primary), alias))
        host.fake.answers["identity"] = JsonPrimitive(alternate)
        val editor = Editor(host, engine, host.scope, work, Draft("a", "work", revision = 3)) {}
        runCurrent()
        assertTrue(editor.senderUnavailable)
        assertNull(editor.previousSender)
        assertFalse(editor.canStartWriting)
    }

    @Test fun aPrimaryCopyCannotChangeTheMessageReuseAnIdOrDetachAReply() = runTest {
        val host = testHost()
        val original = Draft("old", "work", "quote", body = "Keep this", revision = 3)
        val copy = original.copy(id = "new", revision = 1)
        for (invalid in listOf(copy.copy(id = original.id), copy.copy(accountId = "personal"), copy.copy(threadId = null),
            copy.copy(body = "Changed"), copy.copy(sendAt = NOW + 10), copy.copy(remindAt = NOW + 90), copy.copy(revision = 2))) {
            host.fake.answers["copyFromPrimary"] = Json.encodeToJsonElement(invalid)
            assertTrue(runCatching { host.engine.copyFromPrimary(original, alternate) }.exceptionOrNull() is MailError)
        }
    }

    @Test fun repliesKeepTheReceivingAddressAndAskWhenTwoMatch() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val message = host.fake.thread(key).last().copy(to = listOf(alternate), cc = emptyList())
        host.fake.deliver(message)
        vm.open(key); runCurrent()
        vm.compose("work", Mode.reply); runCurrent()
        assertNull(vm.senderChoice)
        assertEquals(alternate, vm.editor?.from)
        vm.closeEditor(); runCurrent()
        host.fake.gmailAlternates["work"] = listOf(alternate, "other@press.example")
        host.fake.deliver(message.copy(cc = listOf(primary)))
        vm.open(key); runCurrent()
        vm.compose("work", Mode.replyAll); runCurrent()
        assertNull(vm.editor)
        assertEquals(listOf(primary, alternate), vm.senderChoice?.options)
        vm.senderChoice!!.choose(alternate); runCurrent()
        assertEquals(alternate, vm.editor?.from)
        assertEquals(key, vm.editor?.draft?.key)
        assertEquals(JsonPrimitive(alternate), host.fake.operations("beginReply").last()["sender"])
    }

    @Test fun revokedDraftCopiesOnlyAfterSavingAndNeverQueuesOrAdoptsTracking() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val fake = host.fake
        val original = Draft("saved", "work", "quote", to = "pat@example.org", body = "First version",
            attachments = listOf(Attachment("sample.txt", "text/plain", "QQ==")), sendAt = NOW + 90, remindAt = NOW + 180, revision = 5)
        fake.drafts[original.id] = original
        fake.draftSenders[original.id] = alternate
        fake.gmailAlternates.clear()
        fake.tracking.choices["work" to original.id] = FakeTracking.Choice(receipt = true)
        vm.edit(DraftRow(original.id, "work", NOW, "", original.to, true)); runCurrent()
        val editor = vm.editor!!
        assertEquals(alternate, editor.previousSender)
        assertFalse(editor.canStartWriting)
        vm.send(); runCurrent()
        assertTrue(fake.operations("copyFromPrimary").isEmpty())
        editor.edit { copy(body = "Latest version") }
        val latest = editor.draft
        fake.failures["save"] = "storage"
        vm.copyFromPrimary(editor, latest.revision); runCurrent()
        assertSame(editor, vm.editor)
        assertTrue(fake.operations("copyFromPrimary").isEmpty())
        fake.failures.clear()
        repeat(2) { vm.copyFromPrimary(editor, latest.revision) }
        runCurrent()
        assertEquals(Json.parseToJsonElement("""{"op":"copyFromPrimary","accountId":"work","draftId":"saved",
            "sender":"$alternate","expectedRevision":6}"""), fake.operations("copyFromPrimary").single())
        val copy = vm.editor!!
        assertNotSame(editor, copy)
        assertEquals(primary, copy.from)
        assertEquals(latest, fake.drafts[original.id])
        assertEquals(latest.copy(id = copy.draft.id, revision = 1, sendAt = null, remindAt = null), copy.draft)
        assertEquals(copy.draft, fake.drafts[copy.draft.id])
        assertEquals(false, copy.tracking.shown?.receipt)
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun aRevokedSenderCanStillSaveLocalEditsAfterAnotherWindowDiscardsTheDraft() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val original = Draft("old", "work", "quote", to = "pat@example.org", body = "First", revision = 1)
        host.fake.drafts[original.id] = original
        host.fake.draftSenders[original.id] = alternate
        host.fake.gmailAlternates.clear()
        vm.edit(DraftRow(original.id, "work", NOW, "", original.to, false)); runCurrent()
        val editor = vm.editor!!
        assertEquals(alternate, editor.previousSender)
        host.engine.discard("work", original.id, expectedRevision = original.revision)
        editor.edit { copy(body = "Unsaved edits") }
        vm.closeEditor(); runCurrent()
        assertEquals("conflict", editor.problem)
        vm.copyDraft(editor, editor.draft.revision); runCurrent()
        val recovered = vm.editor!!
        assertNotSame(editor, recovered)
        assertEquals("Unsaved edits", recovered.draft.body)
        assertNull(recovered.draft.threadId)
        assertEquals(alternate, recovered.previousSender)
        assertFalse(recovered.canStartWriting)
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun revocationWhileEditingLeavesTheSavedDraftWithItsExactSender() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.compose("work", Mode.new, alternate); runCurrent()
        val editor = vm.editor!!
        editor.edit { copy(to = "pat@example.org", body = "Final") }
        host.fake.gmailAlternates.clear()
        host.fake.failures["queue"] = "senderUnavailable"
        vm.send(); runCurrent()
        assertSame(editor, vm.editor)
        assertEquals(alternate, editor.previousSender)
        assertEquals(editor.draft, host.fake.drafts[editor.draft.id])
        assertEquals(JsonPrimitive(editor.draft.id), host.fake.operations("senderOptions").last()["draftId"])
        vm.send(); runCurrent()
        assertEquals(1, host.fake.operations("queue").size)
        assertTrue(host.fake.outbox.isEmpty())
        assertTrue(host.fake.operations("copyFromPrimary").isEmpty())
    }
}
