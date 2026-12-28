package org.spoke.mail

import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.KeyEvent.*
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@OptIn(ExperimentalCoroutinesApi::class)
class MailShortcutsTest {
    private val quote = ThreadKey("work", "quote")
    private val snackbar = SnackbarHostState()

    private fun TestScope.mail(host: TestHost): Mailbox =
        Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}
            .also { runCurrent() }

    private fun Mailbox.press(code: Int, row: Row? = null) =
        mailShortcut(code, snackbar, { error("Unexpected sender choice") }, { row }, { false })

    @Test fun enterOpensTheCurrentRowThenReturnNumpadEnterAndRReplyToItsOwner() = runTest {
        for (code in listOf(KEYCODE_ENTER, KEYCODE_NUMPAD_ENTER, KEYCODE_R)) {
            val host = testHost()
            host.fake.install()
            val vm = mail(host)
            val row = vm.page!!.rows.single { it.key == quote }
            assertFalse(vm.press(KEYCODE_R, row))
            assertTrue(vm.press(KEYCODE_ENTER, row))
            assertEquals(quote, vm.opened)
            assertFalse(vm.press(code)) // No delivered message yet.
            runCurrent()
            assertFalse(vm.press(KEYCODE_A))
            assertTrue(vm.press(code))
            runCurrent()
            val request = host.fake.operations("beginReply").single()
            assertEquals(JsonPrimitive("reply"), request["mode"])
            assertEquals(JsonPrimitive(quote.accountId), request["accountId"])
            assertEquals(JsonPrimitive(quote.threadId), request["threadId"])
            assertNotNull(vm.editor)
            assertFalse(vm.press(KEYCODE_E))
            assertFalse(vm.press(KEYCODE_R))
            assertTrue(host.fake.operations("queue").isEmpty())
        }
    }

    @Test fun replyAllAndForwardUseTheReadersEligibilityAndComposePaths() = runTest {
        for (code in listOf(KEYCODE_A, KEYCODE_F)) {
            val host = testHost()
            host.fake.install()
            host.fake.deliver(host.fake.thread(quote).last().copy(cc = listOf("copy@example.org"), canReplyAll = code == KEYCODE_A))
            val vm = mail(host)
            vm.open(quote)
            runCurrent()
            if (code == KEYCODE_F) assertFalse(vm.press(KEYCODE_A))
            assertTrue(vm.press(code))
            runCurrent()
            val request = host.fake.operations(if (code == KEYCODE_A) "beginReply" else "compose").single()
            assertEquals(JsonPrimitive(if (code == KEYCODE_A) "replyAll" else "forward"), request["mode"])
            assertEquals(JsonPrimitive(quote.threadId), request["threadId"])
        }
    }

    @Test fun doneNeedsATargetAndUndoPerformsOnlyTheMatchingVisibleOffer() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = mail(host)
        assertFalse(vm.press(KEYCODE_E))
        vm.open(quote)
        runCurrent()
        assertTrue(vm.press(KEYCODE_E))
        runCurrent()
        assertNull(vm.opened)
        assertTrue(host.fake.thread(quote).all { it.folder == "archive" })
        assertFalse(vm.press(KEYCODE_Z))
        val shown = vm.notice!!
        val result = async { snackbar.showSnackbar(NoticeVisuals(shown, SnackbarDuration.Indefinite)) }
        runCurrent()
        vm.notice = Notice("Something else", "Undo")
        assertFalse(vm.press(KEYCODE_Z))
        vm.notice = null
        assertSame(shown, vm.notice)
        assertTrue(vm.press(KEYCODE_Z))
        assertEquals(SnackbarResult.ActionPerformed, result.await())
        assertTrue(vm.mailActions.finish(shown, true))
        runCurrent()
        assertTrue(host.fake.thread(quote).all { it.folder == "inbox" })
        assertFalse(vm.press(KEYCODE_Z))
    }

    @Test fun undoKeyTakesBackBothImmediateAndScheduledSends() = runTest {
        for ((due, action) in listOf(null to "Undo send", NOW + 3600 to "Cancel and edit")) {
            val host = testHost()
            host.fake.install()
            val vm = mail(host)
            val sender = host.fake.accounts.first()
            vm.compose(sender.id, Mode.new, sender.email)
            runCurrent()
            vm.editor!!.edit { copy(to = "maya@paper.example", subject = "Order", body = "Please go ahead.", sendAt = due) }
            runCurrent()
            vm.send()
            runCurrent()
            val shown = vm.notice!!
            assertSame(shown, vm.sendUndo)
            assertEquals(action, shown.action)
            assertFalse(vm.press(KEYCODE_Z))
            val result = async { snackbar.showSnackbar(NoticeVisuals(shown, SnackbarDuration.Indefinite)) }
            runCurrent()
            assertTrue(vm.press(KEYCODE_Z))
            assertEquals(SnackbarResult.ActionPerformed, result.await())
            assertTrue(vm.finishSendNotice(shown, true))
            runCurrent()
            assertEquals(1, host.fake.operations("cancelSend").size)
            assertTrue(host.fake.outbox.isEmpty())
        }
    }

    @Test fun searchAndSelectionOwnInputAndNewMailAsksForAnAccount() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = mail(host)
        var asked = false
        assertTrue(vm.mailShortcut(KEYCODE_C, snackbar, { asked = true }, { null }, { false }))
        assertTrue(asked)
        vm.startSelecting()
        assertFalse(vm.press(KEYCODE_SLASH))
        assertFalse(vm.press(KEYCODE_C))
        vm.stopSelecting()
        vm.open(quote)
        runCurrent()
        assertTrue(vm.press(KEYCODE_SLASH))
        assertTrue(vm.searching)
        assertNull(vm.opened)
        assertFalse(vm.press(KEYCODE_C))
        assertFalse(vm.press(KEYCODE_ENTER))
        assertFalse(vm.press(KEYCODE_SLASH))
    }

    @Test fun commandSearchKeepsActionsDistinctFromDestinations() {
        val commands = MailCommand.entries
        fun first(text: String) = commands.matchingCommands(text).first()
        assertEquals(MailCommand.ReplyAll, first("  REply   all "))
        assertEquals(MailCommand.Compose, first("write"))
        assertEquals(MailCommand.Archived, first("go to done"))
        assertEquals(MailCommand.Archived, first("archived"))
        assertEquals(MailCommand.Done, first("done"))
        val unavailable = commands - MailCommand.Done
        for (term in listOf("done", "  ARCHIVE ")) {
            assertTrue(unavailable.matchingCommands(term, reading = true).isEmpty())
            assertEquals(MailCommand.Archived, unavailable.matchingCommands(term).first())
        }
        assertEquals(MailCommand.Archived, unavailable.matchingCommands("go to done", reading = true).first())
        assertEquals(MailCommand.Restore, first("move inbox"))
        assertEquals(MailCommand.Restore, first("unarchive"))
        assertFalse(MailCommand.Restore in unavailable.matchingCommands("arch"))
        assertEquals(listOf(MailCommand.Done), commands.matchingCommands("archive", reading = true))
        assertEquals(MailCommand.Inbox, first("inbox"))
        assertEquals(MailCommand.Outbox, first("scheduled"))
        assertEquals(MailCommand.FollowUps, first("reminders"))
        assertEquals(MailCommand.Settings, first("accounts"))
        assertTrue(commands.matchingCommands("unavailable command").isEmpty())
        assertEquals(commands, commands.matchingCommands("   "))
    }

    @Test fun menuAndKeyboardStartTheSameWorkReplyWithoutSubmitting() = runTest {
        for (command in listOf(MailCommand.Reply, MailCommand.ReplyAll, MailCommand.Forward)) {
            val host = testHost()
            host.fake.install()
            if (command == MailCommand.ReplyAll) {
                host.fake.deliver(host.fake.thread(quote).last().copy(cc = listOf("copy@example.org"), canReplyAll = true))
            }
            val vm = mail(host)
            assertFalse(MailCommand.Reply in CommandSession(vm, snackbar).commands)
            vm.open(quote)
            assertFalse(MailCommand.Forward in CommandSession(vm, snackbar).commands)
            runCurrent()
            val menu = CommandSession(vm, snackbar)
            assertEquals(command == MailCommand.ReplyAll, MailCommand.ReplyAll in menu.commands)
            assertTrue(menu.perform(command, vm, snackbar) { fail() })
            runCurrent()
            val request = host.fake.operations(if (command == MailCommand.Forward) "compose" else "beginReply").single()
            assertEquals(JsonPrimitive("work"), request["accountId"])
            assertEquals(JsonPrimitive("quote"), request["threadId"])
            assertEquals(JsonPrimitive(command.name.replaceFirstChar { it.lowercase() }), request["mode"])
            assertFalse(menu.perform(command, vm, snackbar) { fail() })
            assertTrue(host.fake.operations("queue").isEmpty())
        }
    }

    @Test fun navigationPreservesMailboxAndDoesNotFileOrSendAnything() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = mail(host)
        vm.choose("work", Folder.inbox)
        runCurrent()
        vm.open(quote)
        runCurrent()
        val menu = CommandSession(vm, snackbar)
        assertTrue(MailCommand.Done in menu.commands)
        assertTrue(menu.perform(MailCommand.Archived, vm, snackbar) { fail() })
        runCurrent()
        assertNull(vm.opened)
        assertEquals(Folder.archive, vm.folder)
        assertFalse(menu.perform(MailCommand.Done, vm, snackbar) { fail() })
        assertTrue(host.fake.thread(quote).all { it.folder == "inbox" })
        for ((command, place) in listOf(MailCommand.Drafts to Place.Drafts, MailCommand.Outbox to Place.Outbox,
            MailCommand.Inbox to Place.Mail, MailCommand.Settings to Place.Settings)) {
            assertTrue(CommandSession(vm, snackbar).perform(command, vm, snackbar) { fail() })
            runCurrent()
            assertEquals(place, vm.place)
            assertEquals("work", vm.filter)
        }
        assertFalse(vm.goTo(MailCommand.Sent))
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun aMenuCannotActOnAnotherConversationOrEvenAnotherVisitToTheSameOne() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = mail(host)
        vm.open(quote)
        runCurrent()
        val first = CommandSession(vm, snackbar)
        vm.open(ThreadKey("personal", "weekend"))
        runCurrent()
        assertFalse(first.perform(MailCommand.Reply, vm, snackbar) { fail() })
        vm.open(quote)
        runCurrent()
        assertFalse(first.perform(MailCommand.Done, vm, snackbar) { fail() })
        assertFalse(first.perform(MailCommand.Forward, vm, snackbar) { fail() })
        val current = CommandSession(vm, snackbar)
        vm.visit!!.checkNewMessages(vm.messages + vm.messages.last().copy(id = "unseen"))
        assertFalse(current.perform(MailCommand.Done, vm, snackbar) { fail() })
        val refreshed = CommandSession(vm, snackbar)
        for (term in listOf("done", "archive")) {
            val command = refreshed.commands.matchingCommands(term).first()
            assertEquals(MailCommand.Done, command)
            assertFalse(refreshed.perform(command, vm, snackbar) { fail() })
            assertEquals(quote, vm.opened)
        }
        assertTrue(host.fake.thread(quote).all { it.folder == "inbox" })
        assertTrue(host.fake.operations("beginReply").isEmpty())
        assertTrue(host.fake.operations("compose").isEmpty())
    }

    @Test fun openingCommandsWhileReadingStartsOnlyAfterTheFirstMessageArrives() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = mail(host)
        vm.open(quote)
        val menu = MailCommandMenu(vm, snackbar)
        menu()
        assertTrue(menu.active)
        assertTrue(menu.pending)
        assertNull(menu.session)
        runCurrent()
        assertFalse(menu.loading)
        menu.finishLoading()
        assertTrue(MailCommand.Reply in menu.session!!.commands)
        assertTrue(MailCommand.Done in menu.session!!.commands)
    }

    @Test fun composeAndUndoShortcutsAreAvailableInDraftsAndOutbox() = runTest {
        for (place in listOf(Place.Drafts, Place.Outbox)) {
            val host = testHost()
            host.fake.install()
            val vm = mail(host)
            vm.show(place)
            runCurrent()
            var asked = false
            assertTrue(vm.mailShortcut(KEYCODE_C, snackbar, { asked = true }, { null }, { false }))
            assertTrue(asked)
            assertFalse(vm.press(KEYCODE_E))
            assertFalse(vm.press(KEYCODE_ENTER))
            assertFalse(vm.press(KEYCODE_Z))
        }
    }

    @Test fun menuUndoMustStillBelongToTheSameVisibleReceipt() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = mail(host)
        vm.open(quote)
        runCurrent()
        assertTrue(CommandSession(vm, snackbar).perform(MailCommand.Done, vm, snackbar) { fail() })
        runCurrent()
        assertTrue(host.fake.thread(quote).all { it.folder == "archive" })
        assertFalse(MailCommand.Undo in CommandSession(vm, snackbar).commands)
        val shown = vm.notice!!
        val result = async { snackbar.showSnackbar(NoticeVisuals(shown, SnackbarDuration.Indefinite)) }
        runCurrent()
        val menu = CommandSession(vm, snackbar)
        assertTrue(MailCommand.Undo in menu.commands)
        vm.notice = Notice("Something else", "Undo")
        assertFalse(menu.perform(MailCommand.Undo, vm, snackbar) { fail() })
        assertFalse(result.isCompleted)
        vm.notice = null
        assertTrue(menu.perform(MailCommand.Undo, vm, snackbar) { fail() })
        assertEquals(SnackbarResult.ActionPerformed, result.await())
        assertTrue(vm.mailActions.finish(shown, true))
        runCurrent()
        assertTrue(host.fake.thread(quote).all { it.folder == "inbox" })
    }

    @Test fun commandNavigationDoesNotTakeOverSearchOrSelection() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = mail(host)
        var choosing = false
        val menu = CommandSession(vm, snackbar)
        assertTrue(menu.perform(MailCommand.Compose, vm, snackbar) { choosing = true })
        assertTrue(choosing)
        vm.startSelecting()
        assertFalse(vm.goTo(MailCommand.Drafts))
        assertFalse(menu.perform(MailCommand.Search, vm, snackbar) { fail() })
        vm.stopSelecting()
        assertTrue(CommandSession(vm, snackbar).perform(MailCommand.Search, vm, snackbar) { fail() })
        assertTrue(vm.searching)
        assertFalse(vm.goTo(MailCommand.Sent))
        assertEquals(Place.Mail, vm.place)
        assertEquals(Folder.inbox, vm.folder)
    }

    @Test fun navigationSkipsHeadersAndNotesWithoutWrappingOrOpeningAMissingThread() = runTest {
        val host = testHost()
        host.fake.install()
        val rows = mail(host).page!!.rows
        val a = rows.first()
        val b = rows[1]
        val sections = listOf(listOf(a), listOf(b))
        assertEquals(IndexedValue(2, a), adjacentMail(sections, true, null, a.key, 1))
        assertEquals(IndexedValue(4, b), adjacentMail(sections, true, a.key, a.key, 1))
        assertEquals(IndexedValue(1, a), adjacentMail(sections, false, b.key, b.key, -1))
        assertNull(adjacentMail(sections, true, a.key, a.key, -1))
        assertNull(adjacentMail(sections, true, b.key, b.key, 1))
        assertNull(adjacentMail(sections, true, ThreadKey("other", a.threadId), a.key, 1))
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(application = TestApp::class)
class MailKeyEventTest {
    @Test fun commandKeyAndGoSequencesCannotTriggerOrdinaryMailActions() {
        val keys = MailSequence()
        var commands = 0
        var time = 5000L
        val destinations = mutableListOf<MailCommand>()
        val singles = mutableListOf<Int>()
        fun press(code: Int, meta: Int = 0, repeat: Int = 0, device: Int = 4): Boolean {
            val event = KeyEvent(time, time++, ACTION_DOWN, code, repeat, meta, device, 0, 0, InputDevice.SOURCE_KEYBOARD)
            return keys.handle(event, { commands++ }, { destinations.add(it) }, { singles.add(it) })
        }
        assertTrue(press(KEYCODE_K, META_CTRL_ON))
        assertTrue(press(KEYCODE_K, META_META_ON))
        assertFalse(press(KEYCODE_K, META_CTRL_ON or META_SHIFT_ON))
        assertFalse(press(KEYCODE_K, META_ALT_ON))
        assertFalse(press(KEYCODE_K, META_CTRL_ON, repeat = 1))
        assertFalse(press(KEYCODE_K, META_CTRL_ON, device = KeyCharacterMap.VIRTUAL_KEYBOARD))
        assertEquals(2, commands)
        for (command in MailCommand.entries.filter { it.shortcut.startsWith("G ") }) {
            assertTrue(press(KEYCODE_G))
            assertTrue(press(KEYCODE_A + (command.shortcut.last() - 'A')))
            assertEquals(command, destinations.last())
        }
        assertTrue(press(KEYCODE_G))
        assertFalse(press(KEYCODE_R))
        assertTrue(singles.isEmpty())
        assertTrue(press(KEYCODE_K))
        assertTrue(press(KEYCODE_G))
        time += 2000
        assertTrue(press(KEYCODE_E))
        assertEquals(listOf(KEYCODE_K, KEYCODE_E), singles)
    }

    @Test fun onlyUnmodifiedPhysicalKeyDownsAreEligible() {
        fun accepts(action: Int = ACTION_DOWN, repeat: Int = 0, meta: Int = 0, device: Int = 3,
                    flags: Int = 0, source: Int = InputDevice.SOURCE_KEYBOARD) =
            KeyEvent(10L, 10L, action, KEYCODE_ENTER, repeat, meta, device, 0, flags, source)
                .let { event -> MailSequence().handle(event, { fail() }, { false }, { it == KEYCODE_ENTER }) }

        assertTrue(accepts())
        assertFalse(accepts(action = ACTION_UP))
        assertFalse(accepts(action = ACTION_MULTIPLE))
        assertFalse(accepts(repeat = 1))
        for (meta in listOf(META_CTRL_ON, META_ALT_ON, META_SHIFT_ON, META_META_ON, META_FUNCTION_ON, META_SYM_ON))
            assertFalse(accepts(meta = meta))
        assertFalse(accepts(device = KeyCharacterMap.VIRTUAL_KEYBOARD))
        assertFalse(accepts(source = InputDevice.SOURCE_DPAD))
        for (flag in listOf(FLAG_SOFT_KEYBOARD, FLAG_EDITOR_ACTION, FLAG_FALLBACK, FLAG_CANCELED))
            assertFalse(accepts(flags = flag))
    }
}
