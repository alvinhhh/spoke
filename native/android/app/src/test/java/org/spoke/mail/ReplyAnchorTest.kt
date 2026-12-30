package org.spoke.mail

import android.view.KeyEvent.*
import androidx.compose.material3.SnackbarHostState
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

/** A reply or forward answers the message that was on screen when it was offered, or nothing. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class ReplyAnchorTest {
    private val quote = ThreadKey("work", "quote")
    private val alias = "studio@northwind.example"
    private val changed = "This conversation changed. Check the latest message."
    private val snackbar = SnackbarHostState()
    private val modes = listOf(Mode.reply, Mode.replyAll, Mode.forward)

    private fun TestScope.reading(host: TestHost, prepare: FakeEngine.() -> Unit = {}): Mailbox {
        host.fake.install().prepare()
        return Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}.also {
            backgroundScope.launch { it.foreground() }
            it.open(quote); runCurrent()
            // The reader draws the conversation once it has loaded.
            it.visit!!.acknowledgeMessages(it.messages.mapTo(mutableSetOf()) { mail -> mail.id })
        }
    }
    private fun TestHost.latest() = fake.thread(quote).last { it.folder != "drafts" }
    private fun TestHost.arrive(change: Message.() -> Message = { this }) =
        fake.deliver(latest().copy(id = "arrival", at = NOW + 1, body = "Please wait.").change())
    /** Let the reader load what was delivered, without scrolling to it. */
    private fun TestScope.refresh() { advanceTimeBy(3_000); runCurrent() }
    private fun TestHost.composed() = fake.calls.filter { it["op"] in listOf(JsonPrimitive("beginReply"), JsonPrimitive("compose")) }
    private fun TestHost.source() = Json.encodeToJsonElement(fake.composeSource(quote))
    private fun Mailbox.press(code: Int, shown: ReplyAnchor? = replyAnchor()) =
        mailShortcut(code, snackbar, { error("Unexpected sender choice") }, { null }, { false }, shown)

    private fun assertRefused(name: String, vm: Mailbox) {
        assertNull(name, vm.editor)
        assertEquals(name, changed, vm.notice?.text)
        assertTrue(name, vm.visit!!.showLatest)
        vm.notice = null
        vm.visit!!.showLatest = false
    }

    @Test fun everyActionSendsTheMessageOnScreen() = runTest {
        for (mode in modes) {
            val host = testHost()
            val vm = reading(host)
            vm.reply(vm.replyAnchor()!!, mode); runCurrent()
            val request = host.composed().single()
            assertEquals(JsonPrimitive(mode.name), request["mode"])
            assertEquals(host.source(), request["expectedSource"])
            assertEquals(setOf("id", "version"), request.getValue("expectedSource").jsonObject.keys)
            assertNotNull(vm.editor)
        }
    }

    @Test fun aHeldActionNeverMovesToMailThatArrivedAndNewMailMustBeSeenFirst() = runTest {
        for (mode in modes) {
            val host = testHost()
            val vm = reading(host)
            val held = vm.replyAnchor()!!
            host.arrive(); refresh()
            assertEquals("arrival", vm.messages.last().id)
            vm.reply(held, mode); runCurrent()
            assertRefused("held $mode", vm)
            // The button has been drawn again for the arrival, which is still off screen.
            vm.reply(vm.replyAnchor()!!, mode); runCurrent()
            assertRefused("unseen $mode", vm)
            assertTrue(host.composed().isEmpty())
            vm.visit!!.acknowledgeMessages(setOf("arrival"))
            vm.reply(held, mode); runCurrent()
            assertRefused("held after reading $mode", vm)
            vm.reply(vm.replyAnchor()!!, mode); runCurrent()
            assertEquals(host.source(), host.composed().single()["expectedSource"])
            assertNotNull(vm.editor)
        }
    }

    @Test fun mailThatOnlyTheStoreHasIsLoadedAndShownWithoutADraft() = runTest {
        for (mode in modes) {
            val host = testHost()
            val saved = Draft("held", "work", "quote", body = "Unsent", revision = 3)
            val vm = reading(host) { drafts[saved.id] = saved }
            val shown = host.source()
            host.arrive()
            vm.reply(vm.replyAnchor()!!, mode); runCurrent()
            assertEquals(shown, host.composed().single()["expectedSource"])
            assertEquals("arrival", vm.messages.last().id)
            assertTrue(vm.visit!!.hasNewMessage)
            assertRefused("$mode", vm)
            assertEquals(mapOf(saved.id to saved), host.fake.drafts)
            // Nothing is retried against the arrival.
            refresh()
            assertEquals(1, host.composed().size)
        }
    }

    @Test fun revealingTheLatestMessageKeepsTheCurrentUndoAction() = runTest {
        val host = testHost()
        val vm = reading(host)
        val shown = vm.replyAnchor()!!
        var undone = false
        val receipt = Notice("Done", "Undo") { undone = true }
        vm.notice = receipt
        host.arrive()
        vm.reply(shown, Mode.reply)
        runCurrent()
        assertNull(vm.editor)
        assertTrue(vm.visit!!.showLatest)
        assertSame(receipt, vm.notice)
        vm.notice!!.perform()
        assertTrue(undone)
    }

    @Test fun leavingWhileTheChangeLoadsShowsNothingInTheNextConversation() = runTest {
        val host = testHost()
        val vm = reading(host)
        host.arrive()
        vm.reply(vm.replyAnchor()!!, Mode.reply)
        vm.open(ThreadKey("personal", "weekend")); runCurrent()
        assertNull(vm.notice)
        assertNull(vm.editor)
        assertFalse(vm.visit!!.showLatest)
    }

    @Test fun theSameMessageWithOtherContentsHoldsBackAReplyButNotDone() = runTest {
        for (change in listOf<Message.() -> Message>({ copy(body = "The price changed.") },
            { copy(cc = listOf("copy@example.org")) }, { copy(attachments = emptyList()) })) {
            val host = testHost()
            val vm = reading(host)
            val held = vm.replyAnchor()!!
            host.fake.deliver(host.latest().change()); refresh()
            assertEquals(held.source.id, vm.replyAnchor()!!.source.id)
            assertNotEquals(held.source, vm.replyAnchor()!!.source)
            vm.reply(held, Mode.reply); runCurrent()
            assertRefused("held", vm)
            vm.reply(vm.replyAnchor()!!, Mode.reply); runCurrent()
            assertRefused("unseen", vm)
            assertFalse(vm.visit!!.hasNewMessage)
            assertTrue(vm.canDone(Target.One(quote)))
            vm.visit!!.acknowledgeMessages(setOf(held.source.id))
            vm.reply(vm.replyAnchor()!!, Mode.reply); runCurrent()
            assertEquals(host.source(), host.composed().single()["expectedSource"])
            assertNotNull(vm.editor)
        }
    }

    @Test fun readingStarringAndFilingKeepAHeldActionUsable() = runTest {
        for (mode in modes) {
            val host = testHost()
            val vm = reading(host)
            val held = vm.replyAnchor()!!
            val session = CommandSession(vm, snackbar)
            for (mail in host.fake.thread(quote))
                host.fake.deliver(mail.copy(unread = true, starred = true, folder = "archive", revision = "later"))
            host.fake.deliver(host.latest().copy(id = "draft", folder = "drafts", at = NOW + 9))
            refresh()
            assertTrue(vm.messages.any { it.starred && it.revision == "later" })
            if (mode == Mode.forward) assertTrue(session.perform(MailCommand.Forward, vm, snackbar) { fail() })
            else vm.reply(held, mode)
            runCurrent()
            assertNull(vm.notice)
            assertEquals(host.source(), host.composed().single()["expectedSource"])
            assertNotNull(vm.editor)
        }
    }

    @Test fun keysAnswerOnlyTheMessageTheyWereDrawnWithAndNeverGoDead() = runTest {
        for (code in listOf(KEYCODE_ENTER, KEYCODE_R, KEYCODE_A, KEYCODE_F)) {
            val host = testHost()
            val vm = reading(host) { deliver(thread(quote).last().copy(cc = listOf("copy@example.org"), canReplyAll = true)) }
            val shown = vm.replyAnchor()
            // Reply all is not offered on the arrival. Its key must still lead there.
            host.arrive { copy(cc = emptyList(), canReplyAll = false) }; refresh()
            assertTrue(vm.press(code, shown)); runCurrent()
            assertRefused("held $code", vm)
            assertTrue(vm.press(code)); runCurrent()
            assertRefused("unseen $code", vm)
            assertTrue(host.composed().isEmpty())
            vm.visit!!.acknowledgeMessages(setOf("arrival"))
            assertEquals(code != KEYCODE_A, vm.press(code)); runCurrent()
            assertEquals(if (code == KEYCODE_A) 0 else 1, host.composed().size)
        }
    }

    @Test fun aCommandMenuKeepsTheMessageItWasOpenedOn() = runTest {
        for (command in listOf(MailCommand.Reply, MailCommand.ReplyAll, MailCommand.Forward)) {
            val host = testHost()
            val vm = reading(host) { deliver(thread(quote).last().copy(cc = listOf("copy@example.org"), canReplyAll = true)) }
            val menu = CommandSession(vm, snackbar)
            host.arrive(); refresh()
            vm.visit!!.acknowledgeMessages(setOf("arrival"))
            assertTrue(menu.perform(command, vm, snackbar) { fail() }); runCurrent()
            assertRefused("$command", vm)
            assertTrue(host.composed().isEmpty())
            assertTrue(CommandSession(vm, snackbar).perform(command, vm, snackbar) { fail() }); runCurrent()
            assertEquals(host.source(), host.composed().single()["expectedSource"])
        }
    }

    @Test fun choosingAnAddressKeepsTheOriginalMessage() = runTest {
        for (arrives in listOf(false, true)) for (mode in modes) {
            val host = testHost()
            val vm = reading(host) { deliver(thread(quote).last().copy(to = accounts.first { it.id == "work" }.addresses)) }
            val shown = host.source()
            vm.reply(vm.replyAnchor()!!, mode); runCurrent()
            val choice = vm.senderChoice!!
            val asked = host.composed().size
            if (arrives) {
                host.arrive(); refresh()
                assertSame(choice, vm.senderChoice)
                vm.visit!!.acknowledgeMessages(setOf("arrival"))
            }
            choice.choose(alias); runCurrent()
            assertNull(vm.senderChoice)
            if (arrives) {
                assertRefused("$mode", vm)
                assertEquals(asked, host.composed().size)
            } else {
                assertNotNull(vm.editor)
                assertEquals(List(asked + 1) { shown }, host.composed().map { it["expectedSource"] })
                assertEquals(JsonPrimitive(alias), host.composed().last()["sender"])
            }
        }
    }

    @Test fun anotherAddressIsAskedForTheMessageItsMenuWasOpenedOn() = runTest {
        val host = testHost()
        host.fake.install(sample = false)
        host.fake.accounts.replaceAll { if (it.id == "work") it.copy(provider = Provider.gmail) else it }
        host.fake.gmailAlternates["work"] = listOf("prints@press.example")
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), host.fake.accounts.toList()) {}
        vm.open(quote); runCurrent()
        val shown = host.source()
        val held = vm.replyAnchor()!!
        vm.chooseAddress(held, Mode.forward); runCurrent()
        vm.senderChoice!!.choose("prints@press.example"); runCurrent()
        assertEquals(shown, host.composed().single()["expectedSource"])
        vm.closeEditor(save = false); runCurrent()
        // The reader has not loaded the arrival, so only the engine can refuse this one.
        host.arrive()
        vm.chooseAddress(held, Mode.reply); runCurrent()
        vm.senderChoice!!.choose("prints@press.example"); runCurrent()
        assertRefused("menu", vm)
        assertTrue(host.composed().all { it["expectedSource"] == shown })
    }

    @Test fun savedReplyQuestionsKeepTheMessageAndTheDraft() = runTest {
        val saved = Draft("held", "work", "quote", bcc = "other@example.org", body = "Unsent", revision = 7)
        val questions = mapOf<String, Pair<ReplyStart, Mailbox.() -> (() -> Unit)>>(
            "continue" to (ReplyStart(saved, true, true) to { savedReply!!.resume }),
            "new" to (ReplyStart(saved, true, true) to { savedReply!!.startNew }),
            "outbox" to (ReplyStart(Draft("preview", "work", "quote"), false, false, OtherReply.outbox) to { otherReply!!.startNew }),
            "drafts" to (ReplyStart(Draft("preview", "work", "quote"), false, false, OtherReply.drafts) to
                { (threadDraftDialog as ThreadDraftDialog.Choice).startNew }),
        )
        for ((name, question) in questions) for (arrives in listOf(false, true)) {
            val (start, answer) = question
            val host = testHost()
            val vm = reading(host) { drafts[saved.id] = saved; answers["beginReply"] = Json.encodeToJsonElement(start) }
            val shown = host.source()
            vm.reply(vm.replyAnchor()!!, Mode.reply); runCurrent()
            val go = vm.answer()
            if (arrives) { host.arrive(); refresh(); vm.visit!!.acknowledgeMessages(setOf("arrival")) }
            go(); runCurrent()
            assertNull(name, vm.savedReply); assertNull(name, vm.otherReply); assertNull(name, vm.threadDraftDialog)
            if (arrives) {
                assertRefused(name, vm)
                assertEquals(name, 1, host.composed().size)
            } else {
                assertNotNull(name, vm.editor)
                assertEquals(name, listOf(shown, shown), host.composed().map { it["expectedSource"] })
            }
            assertEquals(name, saved, host.fake.drafts[saved.id])
        }
    }

    @Test fun aMessageWithoutAVersionIsStillNamed() = runTest {
        val host = testHost()
        host.fake.install()
        host.engine.beginReply(quote, Mode.reply, source = ComposeSource("q2"))
        assertEquals(Json.parseToJsonElement("""{"id":"q2"}"""), host.composed().single()["expectedSource"])
    }

    @Test fun newMailAndSavedDraftsDoNotNeedTheLatestMessage() = runTest {
        val host = testHost()
        val saved = Draft("held", "work", "quote", to = "maya@paper.example", body = "Unsent", revision = 3)
        val vm = reading(host) { drafts[saved.id] = saved }
        host.arrive(); refresh()
        assertTrue(vm.visit!!.hasNewMessage)
        vm.openThreadDraft(vm.visit!!); runCurrent()
        assertEquals(saved, vm.editor!!.draft)
        vm.closeEditor(save = false); runCurrent()
        vm.compose("work"); runCurrent()
        assertEquals(setOf("op", "accountId", "mode"), host.composed().single().keys)
        assertNull(vm.editor!!.draft.threadId)
    }
}
