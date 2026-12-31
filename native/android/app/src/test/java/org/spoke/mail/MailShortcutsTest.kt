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
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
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

    private val flagCommands = listOf(MailCommand.Star, MailCommand.Unstar, MailCommand.MarkRead, MailCommand.MarkUnread)
    private fun Mailbox.offered() = CommandSession(this, snackbar).commands.filter { it in flagCommands }
    private fun TestHost.flagged() = fake.operations("mutate").map {
        it.getValue("action").jsonObject.getValue("kind").jsonPrimitive.content
    }
    private fun TestHost.starred() = fake.thread(quote).any { it.starred }
    private fun TestHost.unread() = fake.thread(quote).any { it.unread }
    /** An unread conversation without a star, whatever the sample mail says. */
    private fun TestHost.unreadQuote() {
        fake.install()
        for (mail in fake.thread(quote)) fake.deliver(mail.copy(unread = true, starred = false))
    }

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

    @Test fun starAndReadKeysNeedAKeyboardSelectionAndFollowTheRowAsShown() = runTest {
        val host = testHost()
        host.unreadQuote()
        val vm = mail(host)
        val row = vm.page!!.rows.single { it.key == quote }
        for (code in listOf(KEYCODE_S, KEYCODE_U)) {
            assertFalse(vm.press(code))
            // Enter may open the first result. A flag key never chooses it.
            assertFalse(vm.mailShortcut(code, snackbar, { fail() }, { first -> row.takeIf { first } }, { false }))
        }
        assertTrue(host.flagged().isEmpty())
        assertTrue(vm.press(KEYCODE_S, row))
        runCurrent()
        assertTrue(host.starred())
        // The selection still holds the row from before. The list as shown decides the direction.
        assertTrue(vm.press(KEYCODE_S, row))
        runCurrent()
        assertFalse(host.starred())
        assertTrue(vm.press(KEYCODE_U, row))
        runCurrent()
        assertFalse(host.unread())
        assertTrue(vm.press(KEYCODE_U, row))
        runCurrent()
        assertTrue(host.unread())
        assertNull(vm.opened)
        assertEquals(listOf("star", "star", "read", "read"), host.flagged())
        assertTrue(host.fake.thread(quote).all { it.folder == "inbox" })
    }

    @Test fun flagKeysIgnoreASelectionFromAnotherAccountAndAMailboxBeingSelected() = runTest {
        val host = testHost()
        host.unreadQuote()
        val vm = mail(host)
        val row = vm.page!!.rows.single { it.key == quote }
        vm.choose("personal", Folder.inbox)
        runCurrent()
        for (code in listOf(KEYCODE_S, KEYCODE_U)) assertFalse(vm.press(code, row))
        vm.choose(null, Folder.inbox)
        runCurrent()
        vm.startSelecting()
        for (code in listOf(KEYCODE_S, KEYCODE_U)) assertFalse(vm.press(code, row))
        vm.stopSelecting()
        // A conversation of an account that this mailbox does not show has no reader actions either.
        vm.choose("personal", Folder.inbox)
        runCurrent()
        vm.open(quote)
        runCurrent()
        assertEquals(quote, vm.opened)
        assertTrue(vm.offered().isEmpty())
        for (code in listOf(KEYCODE_S, KEYCODE_U)) assertFalse(vm.press(code))
        assertTrue(host.flagged().isEmpty())
        vm.choose(null, Folder.inbox)
        runCurrent()
        assertTrue(vm.press(KEYCODE_S, row))
        runCurrent()
        assertTrue(host.starred())
    }

    @Test fun readerKeysAndCommandsNameTheSameFlagAndRefuseAStaleLabel() = runTest {
        val host = testHost()
        host.unreadQuote()
        val vm = mail(host)
        assertTrue(vm.offered().isEmpty())
        vm.open(quote)
        // Nothing has loaded, so there is no state to name or to toggle.
        assertTrue(vm.offered().isEmpty())
        assertFalse(vm.press(KEYCODE_S))
        assertFalse(vm.press(KEYCODE_U))
        runCurrent()
        val first = CommandSession(vm, snackbar)
        assertEquals(listOf(MailCommand.Star, MailCommand.MarkRead), vm.offered())
        assertTrue(vm.press(KEYCODE_S))
        runCurrent()
        assertTrue(host.starred())
        assertEquals(quote, vm.opened)
        // This menu offered Star before the key. It can neither repeat it nor remove the star.
        assertFalse(first.perform(MailCommand.Star, vm, snackbar) { fail() })
        assertFalse(first.perform(MailCommand.Unstar, vm, snackbar) { fail() })
        val second = CommandSession(vm, snackbar)
        assertEquals(listOf(MailCommand.Unstar, MailCommand.MarkRead), vm.offered())
        assertTrue(vm.press(KEYCODE_S))
        runCurrent()
        assertFalse(host.starred())
        assertFalse(second.perform(MailCommand.Unstar, vm, snackbar) { fail() })
        runCurrent()
        assertFalse(host.starred())
        assertTrue(second.perform(MailCommand.MarkRead, vm, snackbar) { fail() })
        runCurrent()
        assertFalse(host.unread())
        assertEquals(quote, vm.opened)
        assertFalse(second.perform(MailCommand.MarkRead, vm, snackbar) { fail() })
        val third = CommandSession(vm, snackbar)
        assertEquals(listOf(MailCommand.Star, MailCommand.MarkUnread), vm.offered())
        assertTrue(third.perform(MailCommand.Star, vm, snackbar) { fail() })
        runCurrent()
        assertTrue(host.starred())
        // Marking unread puts the conversation away, exactly as the reader's own menu does.
        assertTrue(third.perform(MailCommand.MarkUnread, vm, snackbar) { fail() })
        runCurrent()
        assertTrue(host.unread())
        assertNull(vm.opened)
        assertFalse(third.perform(MailCommand.Unstar, vm, snackbar) { fail() })
        assertFalse(third.perform(MailCommand.Star, vm, snackbar) { fail() })
        assertEquals(listOf("star", "star", "read", "star", "read"), host.flagged())
    }

    @Test fun readKeyWaitsUntilNewMailInTheReaderHasBeenSeen() = runTest {
        val host = testHost()
        host.unreadQuote()
        val vm = mail(host)
        vm.open(quote)
        runCurrent()
        val menu = CommandSession(vm, snackbar)
        vm.visit!!.checkNewMessages(vm.messages + vm.messages.last().copy(id = "unseen"))
        assertFalse(vm.press(KEYCODE_U))
        assertFalse(menu.perform(MailCommand.MarkRead, vm, snackbar) { fail() })
        assertTrue(host.flagged().isEmpty())
        assertTrue(host.unread())
        vm.visit!!.acknowledgeMessages(setOf("unseen"))
        assertTrue(vm.press(KEYCODE_U))
        runCurrent()
        assertFalse(host.unread())
        assertEquals(quote, vm.opened)
        assertEquals(listOf("read"), host.flagged())
    }

    @Test fun aDraftOnlyResultHasNoFlagKeysOrCommands() = runTest {
        val host = testHost()
        host.fake.install()
        for (mail in host.fake.thread(quote)) host.fake.deliver(mail.copy(folder = "drafts", body = "Unsent 650"))
        val vm = mail(host)
        vm.openSearch(); vm.search("650", 0); runCurrent()
        vm.open(vm.page!!.rows.single { it.key == quote })
        runCurrent()
        assertNotNull(vm.draftOnlySubject)
        assertTrue(vm.offered().isEmpty())
        assertFalse(vm.press(KEYCODE_S))
        assertFalse(vm.press(KEYCODE_U))
        assertTrue(CommandSession(vm, snackbar).commands.none { it in filingKeys.values })
        assertTrue(host.flagged().isEmpty())
    }

    private val filingKeys = mapOf(KEYCODE_H to MailCommand.Snooze, KEYCODE_V to MailCommand.Move, KEYCODE_L to MailCommand.Labels)

    @Test fun filingRequiresAnExplicitCurrentRowAndDoesNotMutateOnOpen() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = mail(host)
        val menu = MailCommandMenu(vm, snackbar)
        val row = vm.page!!.rows.single { it.key == quote }
        assertTrue(CommandSession(vm, snackbar).commands.none { it in filingKeys.values })
        for (code in filingKeys.keys) {
            assertFalse(menu.filingShortcut(code) { null })
            assertTrue(menu.filingShortcut(code) { row })
            val source = menu.filing!!
            assertEquals(quote, source.target.key)
            assertTrue(menu.active)
            menu()
            assertNull(menu.session)
            assertFalse(menu.filingShortcut(code) { row })
            assertTrue(menu.confirm(source))
            assertFalse(menu.confirm(source))
        }
        assertTrue(menu.filingShortcut(KEYCODE_V) { row })
        val pending = menu.filing!!
        val latest = host.fake.thread(quote).last()
        host.fake.deliver(latest.copy(id = "arrival", at = latest.at + 1))
        vm.reload()
        runCurrent()
        assertFalse(menu.confirm(pending))
        for (code in filingKeys.keys) assertFalse(menu.filingShortcut(code) { row })
        val refreshed = vm.page!!.rows.single { it.key == quote }
        assertTrue(menu.filingShortcut(KEYCODE_H) { refreshed })
        vm.choose("personal", Folder.inbox)
        runCurrent()
        assertFalse(menu.confirm(menu.filing!!))
        assertTrue(host.flagged().isEmpty())
        assertTrue(host.fake.operations("snooze").isEmpty())
    }

    @Test fun readerFilingCommandsAndKeysUseTheSameDialogsAndRejectNewMail() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = mail(host)
        val menu = MailCommandMenu(vm, snackbar)
        vm.open(quote)
        for (code in filingKeys.keys) assertFalse(menu.filingShortcut(code) { error("Reader owns input") })
        runCurrent()
        fun dialog() = menu.filing!!.more.let { listOf(it.snoozing, it.moving, it.labeling) }
        for ((code, command) in filingKeys) {
            assertTrue(menu.filingShortcut(code) { error("Reader owns input") })
            val opened = dialog()
            assertEquals(filingKeys.values.map { it == command }, opened)
            menu.dismiss(menu.filing!!)
            assertTrue(CommandSession(vm, snackbar).perform(command, vm, snackbar, menu) { fail() })
            assertEquals(opened, dialog())
            menu.dismiss(menu.filing!!)
        }
        val session = CommandSession(vm, snackbar)
        assertTrue(menu.filingShortcut(KEYCODE_L) { null })
        vm.visit!!.checkNewMessages(vm.messages + vm.messages.last().copy(id = "unseen"))
        assertFalse(menu.confirm(menu.filing!!))
        for ((code, command) in filingKeys) {
            assertFalse(menu.filingShortcut(code) { null })
            assertFalse(session.perform(command, vm, snackbar, menu) { fail() })
        }
        assertTrue(CommandSession(vm, snackbar).commands.none { it in filingKeys.values })
        assertTrue(host.flagged().isEmpty())
        assertTrue(host.fake.operations("snooze").isEmpty())
    }

    @Test fun gmailWithoutSampleLabelsOffersOnlyMoveAndSnooze() = runTest {
        val host = testHost()
        host.fake.install()
        val accounts = host.fake.accounts
        val index = accounts.indexOfFirst { it.id == quote.accountId }
        accounts[index] = accounts[index].copy(provider = Provider.gmail, sample = false)
        val vm = mail(host)
        val menu = MailCommandMenu(vm, snackbar)
        assertFalse(menu.filingShortcut(KEYCODE_L) { vm.page!!.rows.single { it.key == quote } })
        vm.open(quote)
        runCurrent()
        assertFalse(menu.filingShortcut(KEYCODE_L) { null })
        assertEquals(listOf(MailCommand.Snooze, MailCommand.Move),
            CommandSession(vm, snackbar).commands.filter { it in filingKeys.values })
    }

    @Test fun commandSearchKeepsActionsDistinctFromDestinations() {
        val commands = MailCommand.entries
        fun first(text: String) = commands.matchingCommands(text).first()
        assertEquals(MailCommand.ReplyAll, first("  REply   all "))
        assertEquals(MailCommand.Compose, first("write"))
        assertEquals(MailCommand.Archived, first("go to done"))
        assertEquals(MailCommand.Archived, first("archived"))
        val unavailable = commands - MailCommand.Done
        for (term in listOf("done", "  ARCHIVE ")) {
            assertEquals(listOf(MailCommand.Done, MailCommand.Archived), commands.matchingCommands(term, reading = true))
            assertEquals(listOf(MailCommand.Archived), unavailable.matchingCommands(term, reading = true))
            assertEquals(listOf(MailCommand.Archived), unavailable.matchingCommands(term))
        }
        assertEquals(MailCommand.Archived, unavailable.matchingCommands("go to done", reading = true).first())
        assertEquals(MailCommand.Snooze, first("snooze"))
        assertEquals(MailCommand.Snoozed, first("snoozed"))
        assertEquals(MailCommand.Move, first("move"))
        assertTrue((commands - MailCommand.Move).matchingCommands("move", reading = true).isEmpty())
        assertTrue((commands - MailCommand.Snooze).matchingCommands("snooze", reading = true).isEmpty())
        assertEquals(MailCommand.Labels, first("label"))
        assertEquals(MailCommand.Restore, first("move inbox"))
        assertEquals(MailCommand.Restore, first("unarchive"))
        assertFalse(MailCommand.Restore in unavailable.matchingCommands("arch"))
        assertEquals(listOf(MailCommand.Inbox, MailCommand.Restore), unavailable.matchingCommands("inbox", reading = true))
        assertEquals(MailCommand.Inbox, first("inbox"))
        assertEquals(MailCommand.Outbox, first("scheduled"))
        assertEquals(MailCommand.FollowUps, first("reminders"))
        assertEquals(MailCommand.Settings, first("accounts"))
        assertEquals(MailCommand.Star, first("star"))
        assertEquals(MailCommand.Unstar, first("unstar"))
        assertEquals(MailCommand.Unstar, first("remove"))
        assertEquals(MailCommand.Starred, first("starred"))
        assertEquals(MailCommand.Starred, (commands - MailCommand.Star).matchingCommands("star").first())
        assertEquals(MailCommand.MarkRead, first("read"))
        assertEquals(MailCommand.MarkUnread, first("unread"))
        assertEquals(MailCommand.Unread, (commands - MailCommand.MarkUnread).matchingCommands("unread").first())
        // An already read conversation offers only Mark unread. "Read" must not choose it.
        for (term in listOf("read", "mark read", "rea"))
            assertFalse(MailCommand.MarkUnread in commands.matchingCommands(term))
        assertEquals(listOf(MailCommand.MarkRead, MailCommand.MarkUnread), commands.matchingCommands("mark"))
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
        for (flag in first.commands.filter { it in flagCommands }.also { assertEquals(2, it.size) })
            assertFalse(first.perform(flag, vm, snackbar) { fail() })
        vm.open(quote)
        runCurrent()
        assertFalse(first.perform(MailCommand.Done, vm, snackbar) { fail() })
        for (flag in first.commands.filter { it in flagCommands }) assertFalse(first.perform(flag, vm, snackbar) { fail() })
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
        assertTrue(host.flagged().isEmpty())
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
            val row = vm.page!!.rows.single { it.key == quote }
            vm.show(place)
            runCurrent()
            var asked = false
            assertTrue(vm.mailShortcut(KEYCODE_C, snackbar, { asked = true }, { null }, { false }))
            assertTrue(asked)
            assertFalse(vm.press(KEYCODE_E))
            assertFalse(vm.press(KEYCODE_ENTER))
            assertFalse(vm.press(KEYCODE_Z))
            assertFalse(vm.press(KEYCODE_S, row))
            assertFalse(vm.press(KEYCODE_U, row))
            assertTrue(host.fake.operations("mutate").isEmpty())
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
        assertEquals(IndexedValue(2, a), adjacentMail(sections, 1, null, a.key, 1))
        assertEquals(IndexedValue(4, b), adjacentMail(sections, 1, a.key, a.key, 1))
        assertEquals(IndexedValue(1, a), adjacentMail(sections, 0, b.key, b.key, -1))
        assertNull(adjacentMail(sections, 1, a.key, a.key, -1))
        assertNull(adjacentMail(sections, 1, b.key, b.key, 1))
        assertNull(adjacentMail(sections, 1, ThreadKey("other", a.threadId), a.key, 1))
    }

    @Test fun relatedResultsKeepTheirPlaceAcrossDaysAndKeyboardNavigation() = runTest {
        val host = testHost()
        host.fake.install()
        val first = mail(host).page!!.rows.first()
        val clock = Clock(java.time.ZoneOffset.UTC, java.util.Locale.US, true) { it }
        val now = 1_800_000_000L
        val today = first.copy(at = now - 15)
        val yesterday = first.copy(at = now - 86400, threadId = "older")
        val related = first.copy(at = now, threadId = "newer", related = true)
        val rows = listOf(today, yesterday, related)
        val groups = clock.inboxSections(rows, now)
        assertEquals(listOf("Today", "Yesterday", "Related · Today"), groups.keys.toList())
        assertEquals(rows, groups.values.flatten())
        assertEquals(IndexedValue(7, related), adjacentMail(groups.values, 2, yesterday.key, today.key, 1))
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
        val before = destinations.toList()
        for (key in listOf(KEYCODE_E, KEYCODE_A, KEYCODE_S, KEYCODE_H, KEYCODE_L)) {
            assertTrue(press(KEYCODE_G))
            keys.invalidate()
            assertTrue(press(key))
        }
        assertEquals(before, destinations)
        assertTrue(press(KEYCODE_G))
        keys.invalidate()
        assertTrue(press(KEYCODE_G))
        assertTrue(press(KEYCODE_E))
        assertEquals(before + MailCommand.Archived, destinations)
        assertTrue(press(KEYCODE_G))
        assertFalse(press(KEYCODE_R))
        // G then S is a destination. G then U is nothing, so it must not reach Mark read either.
        assertTrue(press(KEYCODE_G))
        assertTrue(press(KEYCODE_S))
        assertEquals(before + MailCommand.Archived + MailCommand.Starred, destinations)
        assertTrue(press(KEYCODE_G))
        assertFalse(press(KEYCODE_U))
        assertTrue(press(KEYCODE_G))
        assertFalse(press(KEYCODE_V))
        assertTrue(singles.isEmpty())
        assertTrue(press(KEYCODE_K))
        assertTrue(press(KEYCODE_G))
        time += 2000
        assertTrue(press(KEYCODE_E))
        assertEquals(listOf(KEYCODE_K, KEYCODE_E), singles)
        assertTrue(press(KEYCODE_S))
        assertTrue(press(KEYCODE_U))
        assertFalse(press(KEYCODE_S, META_SHIFT_ON))
        assertFalse(press(KEYCODE_U, META_CTRL_ON))
        assertEquals(listOf(KEYCODE_K, KEYCODE_E, KEYCODE_S, KEYCODE_U), singles)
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
