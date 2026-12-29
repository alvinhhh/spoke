package org.spoke.mail

import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.job
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ContactsTest {
    @Test fun initialsFollowTheDisplayedNameWithoutSplittingCharacters() {
        assertEquals("MP", contactInitials(" Maya   Patel "))
        assertEquals("M", contactInitials("maya@paper.example"))
        assertEquals("李文", contactInitials("李 文"))
        assertEquals("E\u0301N", contactInitials("e\u0301lodie Noel"))
        assertEquals("🐋S", contactInitials("🐋 Studio"))
    }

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

    private fun TestScope.mailbox(host: TestHost, gmail: Boolean = false, scope: CoroutineScope = host.scope): Mailbox {
        val fake = host.fake.install(sample = !gmail)
        if (gmail) {
            val index = fake.accounts.indexOfFirst { it.id == work.accountId }
            fake.accounts[index] = fake.accounts[index].copy(provider = Provider.gmail)
            fake.gmailAlternates[work.accountId] = listOf(alternate)
        }
        val seed = fake.thread(work).first()
        fake.deliver(fake.thread(work).last().copy(from = "Jo <$recipient>", senderName = "Jo"))
        fake.messages += seed.copy(id = "same-id", accountId = other.accountId)
        val older = seed.copy(id = "old-work", threadId = "older", folder = "archive", from = recipient, unread = true)
        fake.messages += older
        fake.messages += seed.copy(id = "old-personal", threadId = "older", accountId = other.accountId)
        fake.answers["contactContext"] = context
        fake.answers["contactMessages"] = Json.encodeToJsonElement(listOf(older))
        fake.followUps[work] = listOf(reminder)
        fake.followUps[other] = listOf(reminder)
        val vm = Mailbox(host, host.engine, scope, Settings(sample = !gmail), fake.accounts.toList()) {}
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
        val visit = vm.visit
        val messages = vm.messages
        calls.clear()
        assertTrue(contact.open(vm, message))
        val preview = vm.contactPreview!!
        val older = vm.readContactPreview(preview)!!.single()
        assertEquals("old-work", older.id)
        assertTrue(older.unread)
        assertEquals(work, vm.opened)
        vm.closeContactPreview(preview)
        runCurrent()
        assertNull(vm.contactPreview)
        assertSame(visit, vm.visit)
        assertSame(messages, vm.messages)
        assertNull(vm.editor)
        assertEquals(Json.parseToJsonElement("""
            {"op":"contactMessages","accountId":"work","sourceThreadId":"quote","threadId":"older","email":"jo@example.org"}
        """), calls.single())
    }

    @Test fun previewUsesTheStoreAddressForAMixedCaseSender() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        host.fake.deliver(host.fake.thread(work).last().copy(from = "Jo <Jo@Example.org>"))
        vm.open(other); runCurrent()
        vm.open(work); runCurrent()
        val source = checkNotNull(vm.contactSource())
        assertEquals("Jo@Example.org", source.email)
        val contact = checkNotNull(vm.readContact(source))
        assertTrue(contact.open(vm, contact.recent.single()))
        assertEquals("old-work", vm.readContactPreview(vm.contactPreview!!)!!.single().id)
        assertEquals(JsonPrimitive(recipient), host.fake.operations("contactMessages").single()["email"])
    }

    @Test fun previewChecksEveryMessageAndNeverFallsBackToTheFullThread() = runTest {
        val host = testHost()
        val vm = mailbox(host, gmail = true)
        val contact = vm.readContact(vm.contactSource()!!)!!
        val recent = contact.recent.single()
        assertTrue(contact.open(vm, recent))
        val preview = vm.contactPreview!!
        val prior = host.fake.thread(ThreadKey(work.accountId, recent.threadId)).single()
        host.fake.calls.clear()
        for (foreign in listOf(prior.copy(accountId = other.accountId), vm.messages.first())) {
            host.fake.answers["contactMessages"] = Json.encodeToJsonElement(listOf(prior, foreign))
            val error = runCatching { vm.readContactPreview(preview) }.exceptionOrNull()
            assertEquals("wrongAccount", (error as MailError).code)
        }
        host.fake.answers["contactMessages"] = JsonArray(emptyList())
        assertTrue(vm.readContactPreview(preview)!!.isEmpty())
        assertEquals(List(3) { "contactMessages" }, host.fake.calls.map { it.getValue("op").jsonPrimitive.content })
        assertNull(vm.threadProblem)
    }

    @Test fun previewKeepsDeliveredMessagesInOrderAndExcludesDraftsAndHiddenFolders() = runTest {
        val host = testHost()
        val vm = mailbox(host, gmail = true)
        val contact = vm.readContact(vm.contactSource()!!)!!
        val recent = contact.recent.single()
        assertTrue(contact.open(vm, recent))
        val prior = host.fake.thread(ThreadKey(work.accountId, recent.threadId)).single()
        host.fake.answers["contactMessages"] = Json.encodeToJsonElement(listOf(
            prior, prior.copy(id = "unsent", folder = "drafts"), prior.copy(id = "draft", labels = listOf("DRAFT")),
            prior.copy(id = "spam", folder = "spam"), prior.copy(id = "deleted", folder = "trash"),
            prior.copy(id = "reply", at = prior.at + 1),
        ))
        assertEquals(listOf("old-work", "reply"), vm.readContactPreview(vm.contactPreview!!)!!.map { it.id })
    }

    private fun TestScope.openEarlierMatch(host: TestHost, vm: Mailbox): Message {
        val first = vm.messages.first()
        val hit = SearchMatch(first.id, first.at, first.folder, true, "subject", first.subject)
        val page = vm.page!!
        val row = page.rows.single { it.key == work }.copy(searchMatch = hit)
        host.fake.answers["list"] = Json.encodeToJsonElement(page.copy(rows = listOf(row)))
        vm.openSearch(); vm.search("quote", 0); runCurrent()
        vm.open(vm.page!!.rows.single()); runCurrent()
        assertEquals(first.id, vm.visit!!.matchId)
        return first
    }

    @Test fun backFromRecentKeepsEarlierSearchMatchAndRejectsLatePreview() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val first = openEarlierMatch(host, vm)
        val visit = vm.visit!!
        val messages = vm.messages
        val contact = vm.readContact(vm.contactSource()!!)!!
        assertTrue(contact.open(vm, contact.recent.single()))
        val preview = vm.contactPreview!!
        val pending = async(start = CoroutineStart.UNDISPATCHED) { vm.readContactPreview(preview) }
        vm.back()
        assertNull(pending.await())
        assertNull(vm.contactPreview)
        assertSame(visit, vm.visit)
        assertSame(messages, vm.messages)
        assertEquals(first.id, vm.visit!!.matchId)
        vm.back()
        assertNull(vm.opened)
        assertTrue(vm.searching)
        assertEquals("quote", vm.query)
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
            assertFalse(old.open(vm, old.recent.single()))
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
        assertFalse(old.open(vm, old.recent.single()))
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

    @Test fun newSenderWaitsForReaderEvenWhenListAlreadyRefreshed() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val old = vm.readContact(vm.contactSource()!!)!!
        val visible = launch { vm.foreground() }
        runCurrent()
        val reply = vm.messages.last().copy(id = "reply", from = alternate, senderName = "Press", at = NOW + 1)
        host.fake.deliver(reply)
        vm.afterSync()
        visible.cancelAndJoin()
        advanceTimeBy(350); runCurrent()
        val between = vm.contactSource()!!
        assertNotEquals(old.source.version, between.version)
        assertNotEquals(reply.id, vm.messages.last().id)
        val held = vm.readContact(between)!!
        val refreshed = JsonObject(context.jsonObject + ("email" to JsonPrimitive(alternate)))
        host.fake.answers["contactContext"] = refreshed
        assertNull(vm.readContact(between))

        val resumed = launch { vm.foreground() }
        advanceTimeBy(2500); runCurrent()
        resumed.cancelAndJoin()
        assertEquals(reply.id, vm.messages.last().id)
        val current = vm.contactSource()!!
        assertEquals(between.version, current.version)
        assertNull(vm.readContact(between))
        host.fake.answers["contactContext"] = context
        assertNull(vm.readContact(current))
        assertFalse(held.open(vm, held.recent.single()))
        held.done(vm, reminder)
        vm.composeContact(held)
        runCurrent()
        assertEquals(work, vm.opened)
        assertEquals(listOf(reminder), vm.followUps)
        assertNull(vm.editor)
        host.fake.answers["contactContext"] = refreshed
        vm.composeContact(vm.readContact(current)!!)
        runCurrent()
        assertEquals(alternate, vm.editor!!.draft.to)
    }

    @Test fun olderSearchMatchDoesNotChooseTheContact() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val first = openEarlierMatch(host, vm)
        val source = vm.contactSource()!!
        assertEquals(recipient, vm.readContact(source)!!.info.email)
        host.fake.answers["contactContext"] = JsonObject(context.jsonObject + ("email" to JsonPrimitive(first.from)))
        assertNull(vm.readContact(source))
    }

    @Test fun sentFallbackIgnoresOwnAddressesAndDraftsAndYieldsToIncomingMail() = runTest {
        val host = testHost()
        val vm = mailbox(host, gmail = true)
        val owner = vm.account(work.accountId)!!
        val incoming = vm.messages.last()
        val sent = incoming.copy(id = "sent", labels = listOf("SENT"), from = owner.email,
            to = listOf(owner.aliases.first(), "\"Press, Shop\" <$alternate>"))
        val draft = incoming.copy(id = "draft", labels = listOf("Draft"))
        fun contact(vararg messages: Message) = messages.toList().contactSource(vm.visit!!, owner, vm.page?.version)
        assertEquals(alternate, contact(sent, draft)!!.email)
        assertEquals(recipient, contact(incoming, sent, draft)!!.email)
        assertNull(contact(incoming.copy(from = owner.email), sent))
        assertNull(contact(draft, incoming.copy(folder = "trash"), incoming.copy(folder = "spam")))
    }

    @Test fun switchingFromWorkToPersonalRejectsTheWorkContextForTheSameThreadId() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.narrow(work.accountId); vm.open(work); runCurrent()
        val workContact = vm.readContact(vm.contactSource()!!)!!
        vm.narrow(other.accountId); vm.open(other)
        assertNull(vm.contactSource())
        runCurrent()
        val personal = vm.contactSource()!!
        assertNull(vm.readContact(personal))
        val sender = vm.messages.single().from
        host.fake.answers["contactContext"] = JsonObject(context.jsonObject + ("email" to JsonPrimitive(sender)))
        workContact.done(vm, reminder)
        vm.composeContact(workContact)
        runCurrent()
        assertNull(vm.editor)
        assertEquals(listOf(reminder), vm.followUps)
        vm.composeContact(vm.readContact(personal)!!)
        runCurrent()
        assertEquals(other.accountId, vm.editor!!.draft.accountId)
        assertEquals(sender, vm.editor!!.draft.to)
    }

    @Test fun cancelledSessionRetiresLateReadsAndDelayedSheetActions() = runTest {
        val host = testHost()
        val session = Job(host.scope.coroutineContext.job)
        val vm = mailbox(host, scope = CoroutineScope(host.scope.coroutineContext + session))
        val source = vm.contactSource()!!
        val old = vm.readContact(source)!!
        val pending = async(start = CoroutineStart.UNDISPATCHED) { vm.readContact(source) }
        session.cancel()
        assertNull(pending.await())
        assertNull(vm.contactSource())
        assertFalse(old.open(vm, old.recent.single()))
        old.done(vm, reminder)
        vm.composeContact(old)
        runCurrent()
        assertEquals(work, vm.opened)
        assertTrue(host.fake.operations("compose").isEmpty())
        assertTrue(host.fake.operations("followUp").all { it["action"] == JsonPrimitive("list") })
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

    // Contact decoding runs off the test dispatcher. Join only the work started by this tap.
    private suspend fun TestScope.finishTap(tap: () -> Unit) {
        val scope = backgroundScope.coroutineContext.job
        val existing = scope.children.toSet()
        tap()
        scope.children.filterNot { it in existing }.toList().joinAll()
        runCurrent()
    }

    @Test fun acceptedSenderChoiceSurvivesAnUnrelatedRefreshButAnOldTapDoesNot() = runTest {
        val host = testHost()
        val vm = mailbox(host, gmail = true)
        val contact = vm.readContact(vm.contactSource()!!)!!
        vm.composeContact(contact); runCurrent()
        val choice = vm.senderChoice!!
        host.fake.changed(listOf(other))
        vm.reload(); runCurrent()
        assertNotEquals(contact.source.version, vm.contactSource()!!.version)
        vm.composeContact(contact); runCurrent()
        assertSame(choice, vm.senderChoice)
        finishTap { choice.choose(alternate) }
        val editor = checkNotNull(vm.editor)
        assertEquals(work.accountId, editor.draft.accountId)
        assertEquals(alternate, editor.from)
        assertEquals(recipient, editor.draft.to)
        choice.choose(choice.options.first()); runCurrent()
        assertSame(editor, vm.editor)
        assertEquals(1, host.fake.operations("compose").size)
    }

    @Test fun senderChoiceRejectsAChangedAddressBeforeTheReaderCatchesUp() = runTest {
        val host = testHost()
        val vm = mailbox(host, gmail = true)
        val contact = vm.readContact(vm.contactSource()!!)!!
        vm.composeContact(contact); runCurrent()
        val choice = vm.senderChoice!!
        val original = vm.messages.last()
        val replacement = "another@example.org"
        host.fake.deliver(original.copy(from = "Jo <$replacement>"))
        host.fake.answers["contactContext"] = JsonObject(context.jsonObject + ("email" to JsonPrimitive(replacement)))
        vm.reload(); runCurrent()
        assertEquals(original, vm.messages.last())
        assertNotEquals(contact.source.version, vm.contactSource()!!.version)
        finishTap { choice.choose(alternate) }
        assertNull(vm.editor)
        assertTrue(host.fake.operations("compose").isEmpty())
    }

    @Test fun sameMessageAndDisplayNameCannotMoveASenderChoiceToAnotherAddress() = runTest {
        val host = testHost()
        val vm = mailbox(host, gmail = true)
        val contact = vm.readContact(vm.contactSource()!!)!!
        vm.composeContact(contact); runCurrent()
        val choice = vm.senderChoice!!
        val visible = launch { vm.foreground() }
        runCurrent()
        val original = vm.messages.last()
        host.fake.deliver(original.copy(from = "Jo <another@example.org>"))
        advanceTimeBy(2500); runCurrent()
        visible.cancelAndJoin()
        val current = vm.contactSource()!!
        assertSame(contact.source.visit, current.visit)
        assertEquals(contact.source.messageId, current.messageId)
        assertEquals(original.senderName, vm.messages.last().senderName)
        assertNotEquals(contact.source.email, current.email)
        finishTap { choice.choose(alternate) }
        assertNull(vm.editor)
        assertTrue(host.fake.operations("compose").isEmpty())
    }

    @Test fun composeWaitingForADraftRechecksTheTargetAfterRefreshOrReopening() = runTest {
        val io = object : CoroutineDispatcher() {
            var holdNext = false
            lateinit var pending: Runnable
            override fun dispatch(context: CoroutineContext, block: Runnable) {
                if (holdNext) { holdNext = false; pending = block } else block.run()
            }
        }
        for (reopen in listOf(false, true)) {
            val host = TestHost(backgroundScope, io) { 0 }
            val vm = mailbox(host)
            val contact = vm.readContact(vm.contactSource()!!)!!
            finishTap {
                io.holdNext = true
                vm.composeContact(contact); runCurrent()
                assertFalse(io.holdNext)
                assertTrue(host.fake.operations("compose").isEmpty())
                host.fake.changed(listOf(other))
                vm.reload(); runCurrent()
                assertNotEquals(contact.source.version, vm.contactSource()!!.version)
                if (reopen) {
                    vm.open(other); runCurrent()
                    vm.open(work); runCurrent()
                    assertNotSame(contact.source.visit, vm.visit)
                }
                io.pending.run()
            }
            assertEquals(1, host.fake.operations("compose").size)
            if (reopen) assertNull(vm.editor) else assertEquals(recipient, vm.editor?.draft?.to)
        }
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
        for (address in listOf("another@example.org", source.owner.email.uppercase(), "a@example.org,b@example.org",
            "Jo <jo@example.org>", "x\r\nBcc: a@example.org")) {
            vm.composeContact(ContactSelection(source, ContactContext("Jo", address, emptyList(), emptyList())))
            runCurrent()
            assertNull(vm.senderChoice)
        }
        vm.composeContact(vm.readContact(source)!!)
        runCurrent()
        val choice = vm.senderChoice!!
        vm.open(other); runCurrent()
        vm.open(work); runCurrent()
        choice.choose(alternate); runCurrent()
        assertNull(vm.editor)
        assertTrue(host.fake.operations("compose").isEmpty())
    }
}
