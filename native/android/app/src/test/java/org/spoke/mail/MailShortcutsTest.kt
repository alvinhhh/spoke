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
        assertTrue(vm.finishArchiveNotice(shown, true))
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
    @Test fun onlyUnmodifiedPhysicalKeyDownsAreEligible() {
        fun accepts(action: Int = ACTION_DOWN, repeat: Int = 0, meta: Int = 0, device: Int = 3,
                    flags: Int = 0, source: Int = InputDevice.SOURCE_KEYBOARD) =
            KeyEvent(10L, 10L, action, KEYCODE_ENTER, repeat, meta, device, 0, flags, source).isMailKey()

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
