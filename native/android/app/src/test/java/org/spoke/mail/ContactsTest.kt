package org.spoke.mail

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ContactsTest {
    private val work = ThreadKey("work", "quote")
    private val other = ThreadKey("personal", "quote")
    private val recipient = "jo@example.org"
    private val alternate = "prints@press.example"
    private val reminder = FollowUp("d1", "r1", NOW + 60, recipient)
    private val context = Json.parseToJsonElement("""
        {"name":"Jo","email":"jo@example.org","recent":[
            {"threadId":"older","subject":"Proof","at":1700000000,"unread":true},
            {"threadId":"quote","subject":"Current","at":1700000001,"unread":false}],
         "followUps":[{"draftId":"d1","revision":"r1","due":${reminder.due},"recipient":"jo@example.org"}]}
    """)

    private fun TestScope.mailbox(host: TestHost, gmail: Boolean = false): Mailbox {
        val fake = host.fake.install(sample = !gmail)
        if (gmail) {
            val index = fake.accounts.indexOfFirst { it.id == work.accountId }
            fake.accounts[index] = fake.accounts[index].copy(provider = Provider.gmail)
            fake.gmailAlternates[work.accountId] = listOf(alternate)
        }
        val seed = fake.thread(work).first()
        fake.messages += seed.copy(id = "same-id", accountId = other.accountId)
        fake.messages += seed.copy(id = "old-work", threadId = "older", folder = "archive")
        fake.messages += seed.copy(id = "old-personal", threadId = "older", accountId = other.accountId)
        fake.answers["contactContext"] = context
        fake.followUps[work] = listOf(reminder)
        fake.followUps[other] = listOf(reminder)
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = !gmail), fake.accounts.toList()) { _, _ -> }
        runCurrent()
        assertNull(vm.contactSource())
        vm.open(work)
        runCurrent()
        return vm
    }

    @Test fun oneScopedMetadataRequestAndNoPrefetchOrPaging() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val calls = host.fake.calls
        calls.clear()
        val contact = vm.readContact(vm.contactSource()!!)!!
        assertEquals(Json.parseToJsonElement("""{"op":"contactContext","accountId":"work","threadId":"quote"}"""), calls.single())
        assertEquals("Jo", contact.info.name)
        assertEquals(listOf(reminder), contact.info.followUps)
        val message = contact.recent.single()
        assertEquals("Proof", message.subject)
        assertEquals(1700000000L, message.at)
        assertTrue(message.unread)
        contact.open(vm, message)
        runCurrent()
        assertEquals(ThreadKey("work", "older"), vm.opened)
        assertEquals("old-work", vm.messages.single().id)
        assertEquals(1, host.fake.operations("thread").size)
        assertTrue(host.fake.operations("list").isEmpty())
        assertTrue(host.fake.operations("loadMessage").isEmpty())
    }

    @Test fun noContactAndBrokenRepliesAreDistinct() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val source = vm.contactSource()!!
        host.fake.answers["contactContext"] = JsonNull
        assertNull(vm.readContact(source))
        host.fake.answers["contactContext"] = Json.parseToJsonElement("""{"name":"Jo"}""")
        val error = runCatching { vm.readContact(source) }.exceptionOrNull()
        assertEquals("internal", (error as MailError).code)
        assertNull(vm.threadProblem)
    }

    @Test fun pendingReadAndOldActionsCannotFollowTheSameIdToAnotherMailboxOrVisit() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val source = vm.contactSource()!!
        val old = vm.readContact(source)!!
        val pending = async(start = CoroutineStart.UNDISPATCHED) { vm.readContact(source) }
        vm.open(other)
        assertNull(pending.await())
        runCurrent()
        for (key in listOf(other, work)) {
            if (key != vm.opened) { vm.open(key); runCurrent() }
            old.open(vm, old.recent.single())
            old.done(vm, reminder)
            vm.composeContact(old)
            runCurrent()
            assertEquals(key, vm.opened)
            assertNull(vm.editor)
            assertEquals(listOf(reminder), vm.followUps)
        }
        assertTrue(host.fake.operations("compose").isEmpty())
        assertTrue(host.fake.operations("followUp").all { it["action"] == JsonPrimitive("list") })
    }

    @Test fun syncRetiresOldRowsAndOnlyCurrentFollowUpCanBeCompleted() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val old = vm.readContact(vm.contactSource()!!)!!
        host.fake.changed(listOf(work))
        vm.reload(); runCurrent()
        old.open(vm, old.recent.single())
        vm.composeContact(old)
        old.done(vm, reminder)
        runCurrent()
        assertEquals(work, vm.opened)
        assertNull(vm.editor)
        assertEquals(listOf(reminder), vm.followUps)
        val updated = vm.readContact(vm.contactSource()!!)!!
        updated.done(vm, reminder)
        runCurrent()
        assertTrue(vm.followUps.isEmpty())
        assertEquals(listOf(reminder), host.fake.followUps[other])
        assertEquals(JsonPrimitive("work"), host.fake.operations("followUp").single { it["action"] == JsonPrimitive("dismiss") }["accountId"])
    }

    @Test fun composeRetainsRecipientThroughVerifiedSenderChoice() = runTest {
        val host = testHost()
        val vm = mailbox(host, gmail = true)
        vm.composeContact(vm.readContact(vm.contactSource()!!)!!)
        runCurrent()
        val choice = vm.senderChoice!!
        assertTrue(choice.newMessage)
        choice.choose(alternate); runCurrent()
        val editor = vm.editor!!
        assertEquals(alternate, editor.from)
        assertEquals(work.accountId, editor.draft.accountId)
        assertEquals(recipient, editor.draft.to)
        assertNull(editor.draft.threadId)
        assertTrue(editor.draft.cc.isEmpty() && editor.draft.bcc.isEmpty())
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun composeRejectsAnUnexpectedEnvelopeOrAccount() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val contact = vm.readContact(vm.contactSource()!!)!!
        val fresh = Draft("new", work.accountId)
        for (draft in listOf(fresh.copy(accountId = other.accountId), fresh.copy(threadId = work.threadId),
            fresh.copy(bcc = "extra@example.org"))) {
            host.fake.answers["compose"] = Json.encodeToJsonElement(draft)
            vm.composeContact(contact)
            runCurrent()
            assertNull(vm.editor)
        }
        host.fake.answers.remove("compose")
        vm.composeContact(contact)
        runCurrent()
        assertEquals(recipient, vm.editor!!.draft.to)
        assertEquals(contact.source.owner.email, vm.editor!!.from)
    }

    @Test fun staleSenderChoiceAndUnsafeRecipientsCannotOpenAnEditor() = runTest {
        val host = testHost()
        val vm = mailbox(host, gmail = true)
        val source = vm.contactSource()!!
        for (address in listOf(source.owner.email.uppercase(), "a@example.org,b@example.org", "Jo <jo@example.org>", "x\r\nBcc: a@example.org")) {
            vm.composeContact(ContactSelection(source, ContactContext("Jo", address, emptyList(), emptyList())))
            runCurrent()
            assertNull(vm.senderChoice)
        }
        vm.composeContact(vm.readContact(source)!!)
        runCurrent()
        val choice = vm.senderChoice!!
        vm.open(other)
        choice.choose(alternate); runCurrent()
        assertNull(vm.editor)
        assertTrue(host.fake.operations("compose").isEmpty())
    }
}
