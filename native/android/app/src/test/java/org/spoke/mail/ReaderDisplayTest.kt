package org.spoke.mail

import androidx.activity.compose.setContent
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.text.AnnotatedString
import androidx.test.core.app.ActivityScenario
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.launch
import kotlinx.coroutines.plus
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestCoroutineScheduler
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@OptIn(ExperimentalCoroutinesApi::class)
class ReaderDisplayTest {
    private val owner = Account("work", Provider.gmail, "reader@example.org", "Reader", emptyList(), "", false)
    private val key = ThreadKey(owner.id, "receipt")
    private val old = Message(owner.id, "order", key.threadId, from = "store@example.org", senderName = "Store",
        to = listOf(owner.email), cc = emptyList(), subject = "Receipt", body = "Tea 2.45", at = NOW,
        unread = false, starred = false, folder = "inbox", labels = emptyList(), attachments = emptyList(),
        revision = "v1", needsHtmlRefresh = true, imagesScanned = true)

    @Test fun onlyTheOpenedTargetAndIndividuallyExpandedMessagesCanRefreshOnce() {
        assertTrue(old.canLoad(owner))
        assertFalse(old.copy(readerHtml = "<p>Tea</p>").canLoad(owner))
        assertFalse(old.copy(needsHtmlRefresh = false).canLoad(owner))
        assertFalse(old.copy(folder = "drafts").canLoad(owner))
        assertFalse(old.copy(folder = "outbox").canLoad(owner))
        assertFalse(old.copy(labels = listOf("spoke:body-unavailable")).wantsReaderHtml())
        assertFalse(old.canLoad(owner.copy(sample = true)))
        val visit = ThreadVisit(key, false, null)
        val earlier = old.copy(id = "before", at = NOW - 1)
        val later = old.copy(id = "after", at = NOW + 1)
        visit.checkNewMessages(listOf(earlier, old))
        visit.checkNewMessages(listOf(earlier, old, later))
        assertFalse(visit.canAutoRefresh(later))
        assertFalse(visit.claimHtmlRefresh(later))
        assertFalse(visit.claimHtmlRefresh(earlier))
        assertFalse(visit.claimHtmlRefresh(old.copy(threadId = "other")))
        assertFalse(visit.claimHtmlRefresh(old.copy(at = NOW + 2)))
        assertTrue(visit.claimHtmlRefresh(old))
        assertFalse(visit.claimHtmlRefresh(old.copy(revision = "v2")))
        visit.openedBody(earlier)
        assertTrue(visit.claimHtmlRefresh(earlier))
    }

    @Test fun changingFormatRereadsTheCoveredThreadAndPreservesImageChoices() = runTest {
        val host = testHost()
        host.fake.accounts += owner
        val formatted = hydrated.copy(contentVersion = "cached", htmlVersion = 1, canRequestHtml = true)
        val plain = formatted.copy(readerHtml = null, canRequestHtml = false, formatSender = old.from)
        host.fake.deliver(formatted)
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(owner)) {}
        vm.open(key)
        runCurrent()
        val visit = requireNotNull(vm.visit)
        val original = requireNotNull(visit.openBody(formatted))
        assertNotNull(vm.messages.single().readerHtml)
        vm.show(Place.Settings)
        val prefs = vm.imagePreferences(owner)
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"senders":["store@example.org"]}""")
        val initial = launch { prefs.status() }
        runCurrent()
        assertTrue(initial.isCompleted)
        assertTrue(requireNotNull(prefs.settings).formatted)
        host.fake.answers["readerImages"] = Json.parseToJsonElement(
            """{"always":false,"formatted":false,"senders":["store@example.org"]}""")
        host.fake.deliver(plain)
        vm.setFormatted(prefs, false)
        runCurrent()
        assertEquals(buildJsonObject {
            put("op", "readerImages"); put("action", "setFormatted"); put("accountId", owner.id); put("formatted", false)
        }, host.fake.operations("readerImages").last())
        val status = requireNotNull(prefs.settings)
        assertFalse(status.formatted)
        assertFalse(status.always)
        assertEquals(listOf(old.from), status.senders)
        assertSame(visit, vm.visit)
        assertNull(vm.messages.single().readerHtml)
        assertTrue(visit.openedWith(vm.messages.single()))
        assertNull(visit.openBody(formatted))
        host.fake.deliver(formatted)
        host.fake.answers["readerImages"] = Json.parseToJsonElement(
            """{"always":false,"formatted":true,"senders":["store@example.org"]}""")
        vm.setFormatted(prefs, true)
        runCurrent()
        assertEquals(formatted.readerHtml, vm.messages.single().readerHtml)
        assertTrue(visit.openedWith(vm.messages.single()))
        assertNotSame(original, visit.openBody(formatted))
        vm.back()
        val restored = vm.messages.single()
        assertTrue(vm.canLoadMessage(visit, restored))
        assertFalse(visit.canAutoRefresh(restored))
        vm.refreshReaderHtml(visit, restored) { true }
        assertTrue(host.fake.operations("loadMessage").isEmpty())
    }

    @Test fun displayingHtmlCannotRestoreLostPictureEvidenceOrAdmitAnArrival() {
        val formatted = hydrated.copy(contentVersion = "cached")
        val plain = formatted.copy(readerHtml = null)
        for (changed in listOf(plain.copy(contentVersion = "changed"), plain.copy(body = "Coffee"),
            plain.copy(from = "other@example.org"), plain.copy(internetId = "different"), plain.copy(folder = "trash"),
            plain.copy(accountId = "other"), plain.copy(threadId = "other"), plain.copy(pictures = layout.copy(version = "new")),
            plain.copy(pictures = layout.copy(items = emptyList())), formatted.copy(readerHtml = "<p>Other</p>"))) {
            val visit = ThreadVisit(key, false, null)
            visit.checkNewMessages(listOf(formatted))
            visit.checkNewMessages(listOf(changed))
            assertFalse(visit.openedWith(changed))
            visit.checkNewMessages(listOf(formatted))
            assertFalse(visit.openedWith(formatted))
        }
        val visit = ThreadVisit(key, false, null)
        visit.checkNewMessages(emptyList())
        visit.checkNewMessages(listOf(plain))
        visit.openedBody(plain)
        visit.checkNewMessages(listOf(formatted))
        assertFalse(visit.openedWith(formatted))
    }

    @Test fun remoteImageChangesSurviveDismissalAndImmediateReopen() = runTest {
        val host = testHost()
        host.fake.accounts += owner
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(owner)) {}
        vm.show(Place.Settings)
        val prefs = vm.imagePreferences(owner)
        val reader = vm.imagePreferences(owner, ThreadVisit(key, false, null))
        vm.setMailboxImages(prefs, true) // No settings yet.
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":true,"senders":["store@example.org"]}""")
        prefs.status()
        vm.setMailboxImages(prefs, true)
        vm.removeImageSender(prefs, "unknown@example.org")
        assertFalse(prefs.busy)
        val version = reader.revocation
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"senders":["store@example.org"]}""")
        val dialog = launch(start = CoroutineStart.UNDISPATCHED) {
            vm.setMailboxImages(prefs, false)
            awaitCancellation()
        }
        dialog.cancel()
        assertTrue(reader.revoking)
        assertEquals(version + 1, reader.revocation)
        val reopened = vm.imagePreferences(owner)
        assertTrue(reopened.busy)
        reopened.status()
        vm.removeImageSender(reopened, old.from)
        runCurrent()
        assertFalse(reader.revoking)
        assertFalse(requireNotNull(reopened.settings).always)
        assertEquals(listOf(old.from), reopened.settings?.senders)

        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"senders":[]}""")
        vm.removeImageSender(reopened, old.from)
        assertTrue(reader.revoking)
        assertEquals(version + 2, reader.revocation)
        val afterRemoval = vm.imagePreferences(owner)
        afterRemoval.status()
        runCurrent()
        assertTrue(requireNotNull(afterRemoval.settings).senders.isEmpty())
        assertFalse(reader.revoking)
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":true,"senders":[]}""")
        vm.setMailboxImages(afterRemoval, true)
        assertFalse(reader.revoking)
        vm.back()
        runCurrent()
        vm.setMailboxImages(afterRemoval, true)
        runCurrent()
        val calls = host.fake.operations("readerImages")
        assertEquals(listOf("status", "setMailbox", "removeSender", "setMailbox").map { JsonPrimitive(it) },
            calls.map { it["action"] })
        assertEquals(JsonPrimitive(false), calls[1]["always"])
        assertEquals(JsonPrimitive(old.from), calls[2]["sender"])
        assertEquals(JsonPrimitive(true), calls[3]["always"])
        assertTrue(calls.all { it["accountId"] == JsonPrimitive(owner.id) })
        assertTrue(host.fake.operations("loadMessage").isEmpty())
    }

    @Test fun failedImageRemovalAfterLeavingSettingsStillReportsTheFailure() = runTest {
        val host = testHost()
        host.fake.accounts += owner
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(owner)) {}
        vm.show(Place.Settings)
        val prefs = vm.imagePreferences(owner)
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"senders":["store@example.org"]}""")
        prefs.status()
        host.fake.failures["readerImages"] = "storage"
        vm.removeImageSender(prefs, old.from)
        vm.back()
        runCurrent()
        assertFalse(prefs.revoking)
        assertFalse(prefs.busy)
        assertEquals("Couldn’t update remote image settings.", vm.notice?.text)
        vm.show(Place.Settings)
        assertNull(vm.imagePreferences(owner).settings)
    }

    @Test fun visibleLegacyMessageRefreshesOnceEvenIfTheEngineReturnsNoChange() = runTest {
        val host = testHost()
        host.fake.accounts += owner
        host.fake.deliver(old)
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":true,"formatted":true,"senders":[]}""")
        host.fake.answers["loadMessage"] = Json.parseToJsonElement("""{"more":false,"changed":0}""")
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(owner)) {}
        vm.open(key)
        runCurrent()
        val visit = requireNotNull(vm.visit)
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertTrue(host.fake.operations("loadMessage").isEmpty())
        backgroundScope.launch { vm.foreground() }
        runCurrent()
        launch { vm.refreshReaderHtml(visit, old) { false } }
        runCurrent()
        assertTrue(host.fake.operations("loadMessage").isEmpty())
        repeat(2) {
            launch { vm.refreshReaderHtml(visit, old) { true } }
            runCurrent()
        }
        assertEquals(JsonPrimitive(old.id), host.fake.operations("loadMessage").single()["messageId"])
        assertNull(vm.messageLoad)

        vm.open(key)
        runCurrent()
        val next = requireNotNull(vm.visit)
        val wait = CompletableDeferred<Unit>()
        host.google.beforeSilent = { wait.await() }
        val pending = launch { vm.refreshReaderHtml(next, old) { true } }
        runCurrent()
        assertNotNull(vm.messageLoad)
        pending.cancel()
        runCurrent()
        wait.complete(Unit)
        runCurrent()
        assertEquals(1, host.fake.operations("loadMessage").size)
        assertNull(vm.messageLoad)
        assertTrue(next.canAutoRefresh(old))
        assertTrue(vm.canLoadMessage(next, old))
        vm.loadMessage(next, old) { true }
        runCurrent()
        assertEquals(2, host.fake.operations("loadMessage").size)

        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":true,"formatted":false,"senders":[]}""")
        vm.open(key)
        runCurrent()
        launch { vm.refreshReaderHtml(requireNotNull(vm.visit), old) { true } }
        runCurrent()
        assertEquals(2, host.fake.operations("loadMessage").size)
        assertNull(vm.messageLoad)
    }

    private val layout = ReaderPictures("layout-2", old.from, listOf(ReaderPicture(0, "Tea", remote = true)))
    private val hydrated = old.copy(revision = "v2", readerHtml = "<p>Tea</p>", needsHtmlRefresh = false, pictures = layout)

    private fun TestScope.reader(host: TestHost, saved: Message = old): Mailbox {
        host.fake.accounts += owner
        host.fake.deliver(saved)
        host.fake.answers["readerImages"] = Json.parseToJsonElement(
            """{"always":false,"formatted":false,"formattedSenders":["store@example.org"],"senders":[]}""")
        host.fake.answers["loadMessage"] = Json.parseToJsonElement(
            """{"more":false,"changed":1,"readerImageVersion":"layout-2"}""")
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(owner)) {}
        vm.open(key)
        backgroundScope.launch { vm.foreground() }
        runCurrent()
        return vm
    }

    @Test fun offlineTokenRefreshCanRecoverTheOriginalOnceAfterAHealthyRead() = runTest {
        val host = testHost()
        val vm = reader(host)
        val visit = requireNotNull(vm.visit)
        host.google.beforeSilent = { throw MailError("offline") }
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertTrue(host.fake.operations("loadMessage").isEmpty())
        assertFalse(visit.canAutoRefresh(old))
        host.google.beforeSilent = {}
        vm.sync.refreshAccount(owner); runCurrent()
        assertTrue(visit.canAutoRefresh(old))
        host.fake.failures["loadMessage"] = "offline"
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        vm.sync.refreshAccount(owner); runCurrent()
        assertEquals(1, host.fake.operations("loadMessage").size)
        assertFalse(visit.canAutoRefresh(old))
    }

    @Test fun aFailedLocalReadWaitsForTheSavedCopyBeforeRetryingFormatting() = runTest {
        val host = testHost()
        val vm = reader(host)
        val visit = requireNotNull(vm.visit)
        host.fake.failures["loadMessage"] = "offline"
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        host.fake.failures.remove("loadMessage")
        vm.sync.refreshAccount(owner); runCurrent()
        assertTrue(visit.canAutoRefresh(old))
        host.fake.loseReply += "thread"
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertEquals("storage", vm.threadProblem)
        assertFalse(visit.canAutoRefresh(old))
        assertEquals(1, host.fake.operations("loadMessage").size)
        vm.retryThread(visit); runCurrent()
        assertNull(vm.threadProblem)
        assertTrue(visit.canAutoRefresh(old))
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertEquals(2, host.fake.operations("loadMessage").size)
    }

    @Test fun recoveredFormattingWaitsForVisibilityAndKeepsTheImageReceiptCheck() = runTest {
        val host = testHost()
        val cached = old.copy(readerHtml = "<p>Saved</p>", canRequestHtml = true,
            pictures = layout.copy(version = "layout-1"))
        val vm = reader(host, cached)
        val visit = requireNotNull(vm.visit)
        host.fake.failures["loadMessage"] = "rateLimited"
        launch { vm.refreshReaderHtml(visit, cached) { true } }
        runCurrent()
        assertFalse(visit.canAutoRefresh(cached))
        assertEquals(cached.readerHtml, vm.messages.single().readerHtml)
        host.fake.failures.remove("loadMessage")
        host.fake.sync = { SyncResult(false, 0, incomplete = true) }
        vm.sync.refreshAccount(owner); runCurrent()
        assertTrue(visit.canAutoRefresh(cached))
        vm.refreshReaderHtml(visit, cached) { false }
        assertEquals(1, host.fake.operations("loadMessage").size)
        host.google.beforeSilent = { host.fake.deliver(hydrated) }
        launch { vm.refreshReaderHtml(visit, cached) { true } }
        runCurrent()
        assertEquals(List(2) { JsonPrimitive(cached.id) },
            host.fake.operations("loadMessage").map { it["messageId"] })
        assertEquals(hydrated.readerHtml, vm.messages.single().readerHtml)
        assertTrue(visit.openedWith(hydrated))
        assertFalse(visit.openedWith(hydrated.copy(pictures = layout.copy(version = "other"))))
    }

    @Test fun readerRecoveryCannotFollowCollapseReplacementManualLoadOrDisabledFormatting() = runTest {
        for (change in listOf("collapse", "replace", "manual", "disabled", "permanent")) {
            val host = testHost()
            val vm = reader(host)
            val visit = requireNotNull(vm.visit)
            host.fake.failures["loadMessage"] = if (change == "permanent") "unavailable" else "offline"
            launch { vm.refreshReaderHtml(visit, old) { true } }
            runCurrent()
            assertEquals(1, host.fake.operations("loadMessage").size)
            host.fake.failures.remove("loadMessage")
            when (change) {
                "collapse" -> { visit.closedBody(old); visit.openedBody(old) }
                "replace" -> host.fake.deliver(old.copy(body = "Other purchase", revision = "new"))
                "manual" -> { vm.loadMessage(visit, old) { true }; runCurrent() }
                "disabled" -> host.fake.answers["readerImages"] = Json.parseToJsonElement(
                    """{"always":false,"formatted":false,"senders":[]}""")
            }
            host.fake.sync = { SyncResult(false, 0) }
            vm.sync.refreshAccount(owner); runCurrent()
            launch { vm.refreshReaderHtml(visit, vm.messages.single()) { true } }
            runCurrent()
            if (change == "replace") assertEquals("Other purchase", vm.messages.single().body)
            assertEquals(change, if (change == "manual") 2 else 1, host.fake.operations("loadMessage").size)
        }
    }

    private suspend fun checkBlocked(host: TestHost, prefs: ImagePreferences, message: Message, onceOnly: Boolean = false) {
        host.fake.answers["readerImages"] = buildJsonObject {
            put("allowed", false); put("onceOnly", onceOnly)
        }
        assertTrue(prefs.check(message) { true })
    }

    @Test fun explicitImageChoicesSurviveLeavingWithoutLoadingPictures() = runTest {
        for (forAccount in listOf(false, true)) {
            val host = testHost()
            val vm = reader(host, hydrated)
            val visit = requireNotNull(vm.visit)
            val message = vm.messages.single()
            val body = requireNotNull(visit.openBody(message))
            val prefs = vm.imagePreferences(owner, visit)
            checkBlocked(host, prefs, message)
            host.fake.answers["readerImages"] = Json.parseToJsonElement(if (forAccount)
                """{"always":true,"senders":[]}""" else """{"always":false,"senders":["store@example.org"]}""")
            val screen = launch(start = CoroutineStart.UNDISPATCHED) {
                vm.allowRemoteImages(prefs, message, body, prefs.revocation, forAccount) { true }
                awaitCancellation()
            }
            assertTrue(prefs.busy)
            screen.cancel()
            vm.closeThread()
            runCurrent()
            assertFalse(prefs.busy)
            assertNull(prefs.settings)
            assertNull(vm.notice)
            val calls = host.fake.operations("readerImages")
            assertEquals(2, calls.size)
            assertEquals(buildJsonObject {
                put("op", "readerImages"); put("accountId", owner.id)
                if (forAccount) {
                    put("action", "setMailbox"); put("always", true)
                } else {
                    put("action", "allowSender"); put("messageId", message.id); put("version", layout.version)
                }
            }, calls.last())
            assertTrue(host.fake.operations("loadMessage").isEmpty())
        }
    }

    @Test fun dismissedReaderReportsImageWriteFailureAndKeepsSavedState() = runTest {
        val host = testHost()
        val vm = reader(host, hydrated)
        val visit = requireNotNull(vm.visit)
        val message = vm.messages.single()
        val body = requireNotNull(visit.openBody(message))
        val prefs = vm.imagePreferences(owner, visit)
        prefs.status()
        val saved = requireNotNull(prefs.settings)
        checkBlocked(host, prefs, message)
        host.fake.failures["readerImages"] = "storage"
        vm.allowRemoteImages(prefs, message, body, prefs.revocation, forAccount = false) { true }
        runCurrent()
        assertTrue(prefs.imageChangeFailed(message))
        assertFalse(prefs.imageChangeFailed(message.copy(id = "other")))
        assertFalse(prefs.imageChangeFailed(message.copy(pictures = message.pictures?.copy(version = "replacement"))))
        assertSame(saved, prefs.settings)
        assertNull(vm.notice)
        vm.allowRemoteImages(prefs, message, body, prefs.revocation, forAccount = true) { true }
        vm.closeThread()
        runCurrent()
        assertSame(saved, prefs.settings)
        assertEquals("Couldn’t update remote image settings.", vm.notice?.text)
    }

    @Test fun imageMenuRequiresTheSameExpansionVisitMessageAndPolicy() = runTest {
        val host = testHost()
        val vm = reader(host, hydrated)
        val visit = requireNotNull(vm.visit)
        val message = vm.messages.single()
        val body = requireNotNull(visit.openBody(message))
        val prefs = vm.imagePreferences(owner, visit)
        val version = prefs.revocation
        fun tap(shown: Message = message, visible: Boolean = true) {
            for (forAccount in listOf(false, true)) {
                vm.allowRemoteImages(prefs, shown, body, version, forAccount) { visible }
                assertFalse(prefs.busy)
            }
        }
        tap()
        checkBlocked(host, prefs, message, onceOnly = true)
        tap()
        checkBlocked(host, prefs, message)
        tap(visible = false)
        tap(message.copy(revision = "replacement"))
        tap(message.copy(pictures = layout.copy(sender = "other@example.org")))
        tap(message.copy(accountId = "other"))
        vm.show(Place.Settings)
        tap()
        val settings = vm.imagePreferences(owner)
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":true,"senders":[]}""")
        settings.status()
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"senders":[]}""")
        vm.setMailboxImages(settings, false)
        vm.back()
        assertTrue(prefs.revoking)
        tap()
        runCurrent()
        checkBlocked(host, prefs, message)
        tap() // The policy was rechecked but this menu predates the revocation.
        visit.closedBody(message)
        visit.openedBody(message)
        vm.allowRemoteImages(prefs, message, body, prefs.revocation, true) { true }
        val reopened = requireNotNull(visit.openBody(message))
        vm.open(key)
        runCurrent()
        vm.allowRemoteImages(prefs, message, reopened, prefs.revocation, false) { true }
        runCurrent()
        val writes = host.fake.operations("readerImages").filter {
            it["action"] != JsonPrimitive("status") && it["action"] != JsonPrimitive("policy")
        }
        assertEquals(JsonPrimitive(false), writes.single()["always"])
    }

    @Test fun newArrivalAndChangedMailboxCannotUseTheReaderMenu() = runTest {
        val host = testHost()
        val vm = reader(host, hydrated)
        val visit = requireNotNull(vm.visit)
        val prefs = vm.imagePreferences(owner, visit)
        val original = vm.messages.single()
        val body = requireNotNull(visit.openBody(original))
        checkBlocked(host, prefs, original)
        val other = vm.imagePreferences(owner.copy(email = "other@example.org"), visit)
        vm.allowRemoteImages(other, original, body, other.revocation, true) { true }
        host.fake.deliver(hydrated.copy(id = "arrival", at = NOW + 1))
        vm.show(Place.Settings)
        val settings = vm.imagePreferences(owner)
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"senders":[]}""")
        settings.status()
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"formatted":false,"senders":[]}""")
        vm.setFormatted(settings, false)
        vm.back()
        runCurrent()
        val arrival = vm.messages.single { it.id == "arrival" }
        visit.openedBody(arrival)
        assertTrue(prefs.arrivedLater(arrival))
        val expansion = requireNotNull(visit.openBody(arrival))
        for (forAccount in listOf(false, true)) {
            vm.allowRemoteImages(prefs, arrival, expansion, prefs.revocation, forAccount) { true }
        }
        runCurrent()
        assertEquals(listOf("policy", "status", "setFormatted").map { JsonPrimitive(it) },
            host.fake.operations("readerImages").map { it["action"] })
    }

    @Test fun formattingFailuresStayInlineUntilDismissedAndNeverReloadTheThread() = runTest {
        val host = testHost()
        val vm = reader(host, hydrated)
        vm.show(Place.Settings)
        val prefs = vm.imagePreferences(owner)
        prefs.status()
        val saved = requireNotNull(prefs.settings)
        val reads = host.fake.operations("thread").size
        host.fake.failures["readerImages"] = "storage"
        vm.setFormatted(prefs, true)
        runCurrent()
        assertTrue(prefs.failed)
        assertNull(vm.notice)
        assertSame(saved, prefs.settings)
        vm.setFormatted(prefs, true)
        prefs.dialogClosed = true
        runCurrent()
        assertEquals("Couldn’t update formatting settings.", vm.notice?.text)
        vm.notice = null
        prefs.dialogClosed = false
        vm.removeFormattedSender(prefs, old.from)
        vm.back()
        runCurrent()
        assertFalse(prefs.busy)
        assertSame(saved, prefs.settings)
        assertEquals("Couldn’t update formatting settings.", vm.notice?.text)
        assertEquals(reads, host.fake.operations("thread").size)
    }

    // Hold one dispatch, letting other work (including the foreground poll) proceed.
    private class HeldEdit : CoroutineDispatcher() {
        var holdNext = false
        var holdWhen: (() -> Boolean)? = null
        private var edit: Runnable? = null
        override fun dispatch(context: CoroutineContext, block: Runnable) {
            if (holdNext || holdWhen?.invoke() == true) {
                holdNext = false
                holdWhen = null
                edit = block
            } else block.run()
        }
        fun release() = checkNotNull(edit).also { edit = null }.run()
    }

    @Test fun oneFailedLocalReadKeepsTheFormattingReceiptWithoutAnotherDownload() = runTest {
        for (permanent in listOf(false, true)) {
            val host = testHost()
            val vm = reader(host)
            val visit = requireNotNull(vm.visit)
            val reads = host.fake.operations("thread").size
            host.google.beforeSilent = {
                host.fake.deliver(hydrated)
                if (permanent) host.fake.lostReplies += "thread" else host.fake.loseReply += "thread"
            }
            val load = launch { vm.refreshReaderHtml(visit, old) { true } }
            runCurrent()
            assertTrue(load.isCompleted)
            assertEquals(1, host.fake.operations("loadMessage").size)
            assertEquals(reads + 2, host.fake.operations("thread").size)
            if (permanent) {
                assertEquals("storage", vm.threadProblem)
                assertNull(vm.messages.single().readerHtml)
                host.fake.lostReplies.clear()
                vm.retryThread(visit)
                runCurrent()
                assertNull(vm.threadProblem)
                assertTrue(visit.openedWith(vm.messages.single()))
                assertEquals(1, host.fake.operations("loadMessage").size)
            } else {
                assertNull(vm.threadProblem)
                assertEquals(hydrated.readerHtml, vm.messages.single().readerHtml)
                assertTrue(visit.openedWith(vm.messages.single()))
            }
        }
    }

    @Test fun retryAfterStorageFailureRequiresTheSameLayoutAndExpansion() = runTest {
        for (collapse in listOf(false, true)) {
            val host = testHost()
            val vm = reader(host)
            val visit = requireNotNull(vm.visit)
            host.google.beforeSilent = {
                host.fake.deliver(hydrated)
                host.fake.lostReplies += "thread"
            }
            launch { vm.refreshReaderHtml(visit, old) { true } }
            runCurrent()
            assertEquals("storage", vm.threadProblem)
            if (collapse) {
                visit.closedBody(old)
                visit.openedBody(old)
            } else {
                host.fake.deliver(hydrated.copy(pictures = layout.copy(version = "replacement")))
            }
            host.fake.lostReplies.clear()
            vm.retryThread(visit)
            runCurrent()
            assertNull(vm.threadProblem)
            assertEquals(hydrated.readerHtml, vm.messages.single().readerHtml)
            assertFalse(visit.openedWith(vm.messages.single()))
            assertEquals(1, host.fake.operations("loadMessage").size)
        }
    }

    @Test fun initialReadFailureRecoveredByWatchMarksOnlyTheOriginalOpen() = runTest {
        val host = testHost()
        host.fake.accounts += owner
        val unread = old.copy(unread = true, needsHtmlRefresh = false)
        host.fake.deliver(unread)
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false, markReadOnOpen = true), listOf(owner)) {}
        backgroundScope.launch { vm.foreground() }
        runCurrent()
        host.fake.loseReply += "thread"
        vm.open(key)
        runCurrent()
        assertEquals("storage", vm.threadProblem)
        assertTrue(host.fake.operations("markViewedRead").isEmpty())
        for (letter in listOf(unread, unread.copy(id = "late", at = NOW + 1))) {
            host.fake.deliver(letter)
            advanceTimeBy(2500)
            runCurrent()
            assertNull(vm.threadProblem)
            assertEquals(1, host.fake.operations("markViewedRead").size)
        }
    }

    @Test fun collapsingBeforeDispatchAllowsOnlyAnExplicitReopenToRetry() = runTest {
        val host = testHost()
        val vm = reader(host)
        val visit = requireNotNull(vm.visit)
        val gate = CompletableDeferred<Unit>()
        host.google.beforeSilent = { gate.await() }
        val first = launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertNotNull(vm.messageLoad)
        visit.closedBody(old)
        first.cancel()
        gate.complete(Unit)
        runCurrent()
        assertFalse(visit.canAutoRefresh(old))
        assertTrue(host.fake.operations("loadMessage").isEmpty())
        visit.openedBody(old)
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertEquals(1, host.fake.operations("loadMessage").size)
    }

    @Test fun aStoredFlagChangeCanResolveOneConflictBeforeTheWatchCatchesUp() = runTest {
        for (replace in listOf(false, true)) {
            val host = testHost()
            val receipt = old.copy(contentVersion = "same")
            val vm = reader(host, receipt)
            val visit = requireNotNull(vm.visit)
            val changed = receipt.copy(starred = true, revision = "starred", contentVersion = if (replace) "new" else "same")
            host.google.beforeSilent = {
                host.fake.deliver(changed)
                host.fake.failures["loadMessage"] = "conflict"
                host.google.beforeSilent = {
                    host.fake.deliver(changed.copy(revision = "changed-again"))
                }
            }
            launch { vm.refreshReaderHtml(visit, receipt) { true } }
            runCurrent()
            val requests = host.fake.operations("loadMessage")
            assertEquals(if (replace) 1 else 2, requests.size)
            assertEquals(JsonPrimitive("v1"), requests.first()["messageRevision"])
            if (!replace) assertEquals(JsonPrimitive("starred"), requests.last()["messageRevision"])
            assertFalse(visit.canAutoRefresh(vm.messages.single()))
        }
    }

    @Test fun cancellingAfterDispatchDoesNotAllowAnotherAutomaticRequest() = runTest {
        val main = HeldEdit()
        val host = TestHost(backgroundScope + main, StandardTestDispatcher(testScheduler)) { 0 }
        val vm = reader(host)
        val visit = requireNotNull(vm.visit)
        main.holdWhen = { host.fake.operations("loadMessage").isNotEmpty() }
        val refresh = launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertNull(main.holdWhen)
        refresh.cancel()
        runCurrent()
        main.release()
        runCurrent()
        assertFalse(visit.canAutoRefresh(old))
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertEquals(1, host.fake.operations("loadMessage").size)
    }

    @Test fun watchCanReadBeforeTheReceiptOrReplaceItsRereadOnlyForTheSameExpansion() = runTest {
        for (beforeReceipt in listOf(true, false)) for (collapse in listOf(false, true)) {
            val main = HeldEdit()
            val host = TestHost(backgroundScope + main, StandardTestDispatcher(testScheduler)) { 0 }
            val vm = reader(host)
            val visit = requireNotNull(vm.visit)
            val original = requireNotNull(visit.openBody(old))
            val reads = host.fake.operations("thread").size
            val formatted = hydrated.copy(contentVersion = "stored")
            host.fake.deliver(formatted)
            main.holdWhen = {
                if (beforeReceipt) host.fake.operations("loadMessage").isNotEmpty()
                else host.fake.operations("thread").size > reads
            }
            val refresh = launch { vm.refreshReaderHtml(visit, old) { visit.openBody(old) === original } }
            runCurrent()
            assertNull(main.holdWhen)
            assertFalse(refresh.isCompleted)
            assertNull(vm.messages.single().readerHtml)
            if (collapse) {
                visit.closedBody(old)
                visit.openedBody(old)
            }
            val watchReads = host.fake.operations("thread").size
            advanceTimeBy(2500)
            runCurrent()
            assertTrue(host.fake.operations("thread").size > watchReads)
            if (beforeReceipt) assertNull(vm.messages.single().readerHtml)
            else assertEquals(hydrated.readerHtml, vm.messages.single().readerHtml)
            main.release()
            runCurrent()
            assertTrue(refresh.isCompleted)
            assertNull(vm.messageLoad)
            assertEquals(hydrated.readerHtml, vm.messages.single().readerHtml)
            assertEquals(!collapse, visit.openedWith(vm.messages.single()))
            assertEquals(1, host.fake.operations("loadMessage").size)
            val plain = formatted.copy(readerHtml = null)
            visit.checkNewMessages(listOf(plain))
            assertEquals(!collapse, visit.openedWith(plain))
            visit.closedBody(plain)
            visit.openedBody(plain)
            assertFalse(visit.openedWith(plain))
        }
    }

    @Test fun queuedFormattingWaitsForTheImageSaveAndRechecksTheExpansion() = runTest {
        val second = old.copy(id = "second", at = NOW - 1)
        for (collapse in listOf(null, old, second)) {
            val io = HeldEdit()
            val host = TestHost(backgroundScope, io) { 0 }
            val picture = hydrated.copy(id = "picture", at = NOW - 2)
            host.fake.deliver(picture)
            host.fake.deliver(second)
            val vm = reader(host)
            val visit = requireNotNull(vm.visit)
            visit.openedBody(second)
            visit.openedBody(picture)
            val prefs = vm.imagePreferences(owner, visit)
            checkBlocked(host, prefs, picture)
            host.fake.answers["readerImages"] = Json.parseToJsonElement(
                """{"always":true,"formatted":true,"senders":[]}""")
            val gate = CompletableDeferred<Unit>()
            host.google.beforeSilent = { gate.await() }
            val first = launch { vm.refreshReaderHtml(visit, old) { true } }
            runCurrent()
            assertNotNull(vm.messageLoad)
            val waiting = launch { vm.refreshReaderHtml(visit, second) { true } }
            runCurrent()
            assertFalse(waiting.isCompleted)
            io.holdNext = true
            vm.allowRemoteImages(prefs, vm.messages.first { it.id == picture.id },
                requireNotNull(visit.openBody(picture)), prefs.revocation, true) { true }
            assertTrue(prefs.busy)
            // If the first row closes before authorization, the queued row must still wait for the save.
            if (collapse == old) visit.closedBody(old)
            gate.complete(Unit)
            runCurrent()
            Snapshot.sendApplyNotifications()
            runCurrent()
            assertEquals(collapse == old, first.isCompleted)
            if (collapse == old) assertNull(vm.messageLoad)
            assertEquals(collapse != old, visit.triedHtml(old))
            assertTrue(host.fake.operations("loadMessage").isEmpty())
            assertFalse(waiting.isCompleted)
            assertFalse(visit.triedHtml(second))
            if (collapse == second) {
                visit.closedBody(second)
                visit.openedBody(second)
            }
            io.release()
            runCurrent()
            Snapshot.sendApplyNotifications()
            runCurrent()
            assertTrue(first.isCompleted)
            assertTrue(waiting.isCompleted)
            assertFalse(prefs.busy)
            val loads = host.fake.operations("loadMessage")
            assertEquals(listOf(old, second).filterNot { it == collapse }.map { JsonPrimitive(it.id) },
                loads.map { it["messageId"] })
            assertEquals(collapse != second, visit.triedHtml(second))
            assertNull(vm.messageLoad)
        }
    }

    @Test fun claimedRefreshRechecksFormattingAfterAnotherSendersSave() = runTest {
        for (allowed in listOf(false, true)) {
            val io = HeldEdit()
            val host = TestHost(backgroundScope, io) { 0 }
            val plain = old.copy(id = "earlier", at = NOW - 1, from = "other@example.org",
                formatSender = "other@example.org", needsHtmlRefresh = false)
            host.fake.deliver(plain)
            val vm = reader(host)
            val visit = requireNotNull(vm.visit)
            visit.openedBody(plain)
            val gate = CompletableDeferred<Unit>()
            host.google.beforeSilent = { gate.await() }
            val refresh = launch { vm.refreshReaderHtml(visit, old) { true } }
            runCurrent()
            assertTrue(visit.triedHtml(old))
            val prefs = vm.imagePreferences(owner, visit)
            io.holdNext = true
            vm.allowFormattedSender(prefs, vm.messages.first())
            assertTrue(prefs.busy)
            gate.complete(Unit)
            runCurrent()
            assertFalse(refresh.isCompleted)
            assertTrue(host.fake.operations("loadMessage").isEmpty())
            host.fake.deliver(plain.copy(formatSender = null, canRequestHtml = true))
            host.fake.answers["readerImages"] = Json.parseToJsonElement(
                """{"always":false,"formatted":$allowed,"formattedSenders":["other@example.org"],"senders":[]}""")
            io.release()
            runCurrent()
            assertTrue(refresh.isCompleted)
            assertNull(vm.messageLoad)
            val expected = if (allowed) listOf(old.id, plain.id) else listOf(plain.id)
            assertEquals(expected.map { JsonPrimitive(it) }, host.fake.operations("loadMessage").map { it["messageId"] })
        }
    }

    @Test fun newVisitWaitsForOptOutWithoutBlockingOtherMailboxesOrReloadingTheOldVisit() = runTest {
        val io = HeldEdit()
        val host = TestHost(backgroundScope, io) { 0 }
        val other = owner.copy(id = "personal", email = "personal@example.org")
        val next = hydrated.copy(id = "next", threadId = "next")
        val otherMail = hydrated.copy(id = "other", accountId = other.id)
        host.fake.accounts += listOf(owner, other)
        listOf(hydrated, next, otherMail).forEach(host.fake::deliver)
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(owner, other)) {}
        vm.open(key)
        runCurrent()
        vm.show(Place.Settings)
        val prefs = vm.imagePreferences(owner)
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"formatted":true,"senders":[]}""")
        prefs.status()
        runCurrent()
        io.holdNext = true
        vm.setFormatted(prefs, false)
        assertTrue(prefs.busy)
        assertFalse(io.holdNext)
        prefs.dialogClosed = true
        vm.back()
        vm.open(key)
        runCurrent()
        assertTrue(vm.messages.isEmpty())
        vm.open(ThreadKey(other.id, otherMail.threadId))
        runCurrent()
        assertEquals(otherMail.id, vm.messages.single().id)
        vm.open(ThreadKey(owner.id, next.threadId))
        runCurrent()
        assertTrue(vm.messages.isEmpty())
        assertEquals(2, host.fake.operations("thread").size)
        assertEquals(1, host.fake.operations("readerImages").size)

        host.fake.deliver(next.copy(readerHtml = null, formatSender = old.from))
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"formatted":false,"senders":[]}""")
        io.release()
        runCurrent()
        assertFalse(prefs.busy)
        assertEquals(next.id, vm.messages.single().id)
        assertNull(vm.messages.single().readerHtml)
        assertEquals(old.from, vm.messages.single().formattingOffer())
        assertEquals(3, host.fake.operations("thread").size)
        assertEquals(JsonPrimitive(false), host.fake.operations("readerImages").last()["formatted"])
        assertTrue(host.fake.operations("loadMessage").isEmpty())
    }

    @Test fun readerSavePrecedesBothSettingsStatusAndTheReopenedThread() = runTest {
        val io = HeldEdit()
        val host = TestHost(backgroundScope, io) { 0 }
        val vm = reader(host, old.copy(needsHtmlRefresh = false, formatSender = old.from))
        val visit = requireNotNull(vm.visit)
        val shown = vm.messages.single()
        val prefs = vm.imagePreferences(owner, visit)
        io.holdNext = true
        vm.allowFormattedSender(prefs, shown)
        assertTrue(prefs.busy)
        vm.show(Place.Settings)
        val dialog = vm.imagePreferences(owner)
        assertNotSame(prefs, dialog)
        val status = launch { vm.readDisplay(dialog) }
        runCurrent()
        assertFalse(status.isCompleted)
        assertTrue(host.fake.operations("readerImages").isEmpty())
        host.fake.deliver(hydrated)
        io.release()
        runCurrent()
        assertTrue(status.isCompleted)
        assertEquals(listOf(old.from), dialog.settings?.formattedSenders)
        assertEquals(listOf("setFormattedSender", "status").map { JsonPrimitive(it) },
            host.fake.operations("readerImages").map { it["action"] })
        assertEquals(hydrated.readerHtml, vm.messages.single().readerHtml)
        assertTrue(host.fake.operations("loadMessage").isEmpty())
    }

    @Test fun formattingSaveDoesNotReloadAReopenedVisit() = runTest {
        val host = testHost()
        val vm = reader(host, hydrated)
        vm.show(Place.Settings)
        val prefs = vm.imagePreferences(owner)
        prefs.status()
        val reads = host.fake.operations("thread").size
        host.fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"formatted":true,"senders":[]}""")
        vm.setFormatted(prefs, true)
        vm.back()
        vm.open(key)
        runCurrent()
        assertEquals(JsonPrimitive("setFormatted"), host.fake.operations("readerImages").last()["action"])
        assertEquals(reads + 1, host.fake.operations("thread").size)
        assertNull(vm.notice)
    }

    @Test fun earlierSearchOpensBothRowsWithoutDelegatingAutomaticRefreshToTheLatestOrAnArrival() {
        val match = old.copy(id = "match", at = NOW - 1)
        val latest = old.copy(pictures = layout)
        val hit = SearchMatch(match.id, match.at, match.folder, true, "subject", match.subject)
        val visit = ThreadVisit(key, true, hit)
        visit.checkNewMessages(listOf(match, latest))
        assertTrue(visit.canAutoRefresh(match))
        val first = requireNotNull(visit.openBody(latest))
        assertTrue(visit.openedWith(latest))
        assertFalse(visit.canAutoRefresh(latest))
        visit.closedBody(latest)
        assertFalse(visit.openedWith(latest))
        visit.openedBody(latest)
        assertNotSame(first, visit.openBody(latest))
        assertTrue(visit.openedWith(latest))

        val arrival = latest.copy(id = "later", at = NOW + 1)
        val changed = latest.copy(contentVersion = "replacement")
        visit.checkNewMessages(listOf(match, changed, arrival))
        assertNull(visit.openBody(latest))
        assertFalse(visit.openedWith(changed))
        assertFalse(visit.canAutoRefresh(changed))
        assertNull(visit.openBody(arrival))
        visit.openedBody(arrival)
        assertNotNull(visit.openBody(arrival))
        assertFalse(visit.canAutoRefresh(arrival))
        assertFalse(visit.openedWith(arrival))
        visit.checkNewMessages(listOf(match, latest))
        assertFalse(visit.openedWith(latest))
        assertFalse(visit.canAutoRefresh(latest))
    }

    @Test fun formattingTapIsBoundToItsExpansionAndVisit() = runTest {
        val host = testHost()
        val vm = reader(host, old.copy(needsHtmlRefresh = false, formatSender = old.from))
        val visit = requireNotNull(vm.visit)
        val message = vm.messages.single()
        val body = requireNotNull(visit.openBody(message))
        val prefs = vm.imagePreferences(owner, visit)
        visit.closedBody(message)
        vm.allowFormattedSender(prefs, message, body)
        visit.openedBody(message)
        vm.allowFormattedSender(prefs, message, body)
        val reopened = requireNotNull(visit.openBody(message))
        vm.allowFormattedSender(prefs, message.copy(revision = "other"), reopened)
        vm.allowFormattedSender(vm.imagePreferences(owner.copy(email = "other@example.org"), visit), message, reopened)
        vm.open(key)
        runCurrent()
        vm.allowFormattedSender(prefs, message, reopened)
        runCurrent()
        assertTrue(host.fake.operations("readerImages").isEmpty())
        assertTrue(host.fake.operations("loadMessage").isEmpty())
    }

    @Test fun flagChangeBeforeDispatchCanLoadOnlyTheCurrentReceipt() = runTest {
        for (replaceBody in listOf(false, true)) {
            val host = testHost()
            val vm = reader(host)
            val visit = requireNotNull(vm.visit)
            val wait = CompletableDeferred<Unit>()
            host.google.beforeSilent = { wait.await() }
            val first = launch { vm.refreshReaderHtml(visit, old) { true } }
            runCurrent()
            assertNotNull(vm.messageLoad)
            val flagged = old.copy(revision = "starred", starred = true,
                body = if (replaceBody) "Different purchase" else old.body)
            host.fake.deliver(flagged)
            advanceTimeBy(2500)
            runCurrent()
            val current = vm.messages.single()
            assertEquals(flagged.revision, current.revision)
            // Replace the panel while the first request is still waiting for authorization.
            first.cancel()
            val retry = launch { vm.refreshReaderHtml(visit, current) { true } }
            runCurrent()
            assertTrue(host.fake.operations("loadMessage").isEmpty())
            host.fake.deliver(hydrated)
            wait.complete(Unit)
            runCurrent()
            Snapshot.sendApplyNotifications()
            runCurrent()
            assertTrue(retry.isCompleted)
            val requests = host.fake.operations("loadMessage")
            if (replaceBody) {
                assertTrue(requests.isEmpty())
                assertFalse(visit.openedWith(hydrated))
            } else {
                assertEquals(JsonPrimitive("starred"), requests.single()["messageRevision"])
                assertEquals(hydrated.readerHtml, vm.messages.single().readerHtml)
                assertTrue(visit.openedWith(vm.messages.single()))
            }
        }
    }

    @Test fun flagsKeepTheSameRenderingButNeverRetargetAProviderRequest() {
        val flagged = hydrated.copy(revision = "flagged", starred = true, unread = true)
        assertEquals(hydrated.readerContent(), flagged.readerContent())
        val load = MessageLoad(hydrated, automatic = true)
        assertTrue(load.sameBody(flagged))
        assertFalse(load.matches(flagged))
        val visit = ThreadVisit(key, false, null)
        visit.checkNewMessages(listOf(hydrated))
        assertTrue(visit.openedWith(flagged))
        for (replacement in listOf(hydrated.copy(accountId = "other"), hydrated.copy(threadId = "other"),
            hydrated.copy(id = "other"), hydrated.copy(at = NOW + 1), hydrated.copy(folder = "spam"),
            hydrated.copy(pictures = layout.copy(version = "changed")))) {
            assertNotEquals(hydrated.readerContent(), replacement.readerContent())
            assertFalse(load.sameBody(replacement))
            assertFalse(visit.openedWith(replacement))
        }
        for (replacement in listOf(hydrated.copy(body = "Coffee"), hydrated.copy(readerHtml = "<p>Other</p>"),
            hydrated.copy(contentVersion = "changed"), hydrated.copy(pictures = layout.copy(items = emptyList())))) {
            assertNotEquals(hydrated.readerContent(), replacement.readerContent())
        }
    }

    @Test fun cachedHtmlRequiresBothRefreshFlagsAndSenderPermission() {
        val receipt = hydrated.copy(needsHtmlRefresh = true, canRequestHtml = true)
        assertTrue(receipt.autoRefreshHtml())
        assertFalse(receipt.copy(needsHtmlRefresh = false).wantsReaderHtml())
        assertFalse(receipt.copy(canRequestHtml = false).wantsReaderHtml())
        assertFalse(receipt.copy(formatSender = old.from).wantsReaderHtml())
        for (folder in listOf("spam", "junk", "trash")) assertFalse(receipt.copy(folder = folder).autoRefreshHtml())
    }

    @Test fun olderLayoutsAllowManualRepairWithoutARefreshHint() {
        val receipt = hydrated.copy(canRequestHtml = true)
        for (version in 1..3) {
            val saved = receipt.copy(htmlVersion = version)
            assertTrue(saved.canLoad(owner))
            assertFalse(saved.autoRefreshHtml())
            assertTrue(saved.copy(needsHtmlRefresh = true).autoRefreshHtml())
            for (blocked in listOf(saved.copy(canRequestHtml = false),
                saved.copy(canRequestHtml = false, needsHtmlRefresh = true),
                saved.copy(formatSender = old.from), saved.copy(id = "smtp-copy:local"),
                saved.copy(folder = "drafts"), saved.copy(folder = "outbox"),
                saved.copy(labels = listOf("spoke:body-unavailable")))) {
                assertFalse(blocked.wantsReaderHtml())
            }
        }
        for (version in listOf(null, 0, 4, 99)) {
            val other = receipt.copy(htmlVersion = version)
            assertFalse(other.canLoad(owner))
            assertNull(other.copy(htmlRefreshIssue = "notFound").formattingProblem())
            assertTrue(other.copy(needsHtmlRefresh = true).autoRefreshHtml())
        }
    }

    @Test fun manualReceiptRequiresATapAndTheCurrentRevisionAndLayoutReceipt() = runTest {
        for (htmlVersion in 1..3) for (version in listOf(layout.version, "unrelated")) {
            val cached = old.copy(readerHtml = "<p>Tea</p>", htmlVersion = htmlVersion, needsHtmlRefresh = false,
                canRequestHtml = true, pictures = layout.copy(version = "layout-1"))
            val host = testHost()
            val vm = reader(host, cached)
            val visit = requireNotNull(vm.visit)
            val shown = vm.messages.single()
            assertEquals(htmlVersion, shown.htmlVersion)
            assertTrue(vm.canLoadMessage(visit, shown))
            assertFalse(visit.claimHtmlRefresh(shown))
            vm.refreshReaderHtml(visit, shown) { true }
            vm.loadMessage(visit, shown.copy(revision = "stale")) { true }
            runCurrent()
            assertFalse(visit.triedHtml(shown))
            assertTrue(host.fake.operations("loadMessage").isEmpty())

            val repaired = hydrated.copy(htmlVersion = 4, readerHtml = "<p>Tea</p><p>View order</p>")
            host.fake.answers["loadMessage"] = Json.parseToJsonElement(
                """{"more":false,"changed":1,"readerImageVersion":"$version"}""")
            host.fake.deliver(repaired)
            vm.loadMessage(visit, shown) { true }
            runCurrent()
            assertEquals(JsonPrimitive(shown.revision), host.fake.operations("loadMessage").single()["messageRevision"])
            val saved = vm.messages.single()
            assertEquals(repaired.readerContent(), saved.readerContent())
            assertEquals(version == layout.version, visit.openedWith(saved))
            assertFalse(saved.wantsReaderHtml())
        }
    }

    @Test fun cachedReceiptKeepsItsLayoutUntilVisibleRefreshReturnsTheExactVersion() = runTest {
        val host = testHost()
        val cached = old.copy(readerHtml = "<p>Tea</p>", canRequestHtml = true,
            pictures = layout.copy(version = "layout-1"))
        val repaired = hydrated.copy(readerHtml = """<p><a href="https://store.example.org/order">Tea</a></p>""")
        val vm = reader(host, cached)
        val visit = requireNotNull(vm.visit)
        vm.refreshReaderHtml(visit, cached) { false }
        assertTrue(host.fake.operations("loadMessage").isEmpty())

        val gate = CompletableDeferred<Unit>()
        host.google.beforeSilent = { gate.await() }
        val refresh = launch { vm.refreshReaderHtml(visit, cached) { true } }
        runCurrent()
        assertNotNull(vm.messageLoad)
        assertEquals(cached.readerHtml, vm.messages.single().readerHtml)
        assertEquals(cached.pictures, vm.messages.single().pictures)
        host.fake.deliver(repaired)
        gate.complete(Unit)
        runCurrent()
        assertTrue(refresh.isCompleted)
        assertEquals(JsonPrimitive(cached.revision), host.fake.operations("loadMessage").single()["messageRevision"])
        val saved = vm.messages.single()
        assertEquals(repaired.readerHtml, saved.readerHtml)
        assertEquals(layout, saved.pictures)
        assertTrue(visit.openedWith(saved))
        assertFalse(visit.openedWith(saved.copy(pictures = layout.copy(version = "other"))))
        assertFalse(saved.wantsReaderHtml())
    }

    @Test fun shortCopiesRequireATapAndAnExactImageReceipt() = runTest {
        val host = testHost()
        val short = old.copy(needsHtmlRefresh = false, canRequestHtml = true)
        val vm = reader(host, short)
        val visit = requireNotNull(vm.visit)
        val saved = vm.messages.single()
        assertTrue(saved.canRequestHtml)
        assertTrue(vm.canLoadMessage(visit, saved))
        assertFalse(saved.autoRefreshHtml())
        assertFalse(saved.copy(formatSender = old.from).canLoad(owner))
        assertFalse(saved.copy(id = "smtp-copy:local").canLoad(owner))
        assertFalse(saved.copy(readerHtml = "<p>Tea</p>").canLoad(owner))
        for (folder in listOf("spam", "junk", "trash")) assertFalse(old.copy(folder = folder).autoRefreshHtml())
        vm.refreshReaderHtml(visit, saved) { true }
        assertTrue(host.fake.operations("loadMessage").isEmpty())
        host.fake.deliver(hydrated)
        vm.loadMessage(visit, saved) { true }
        runCurrent()
        assertEquals(JsonPrimitive(old.id), host.fake.operations("loadMessage").single()["messageId"])
        assertTrue(visit.openedWith(vm.messages.single()))
        assertFalse(visit.openedWith(hydrated.copy(folder = "trash")))
        assertFalse(visit.openedWith(hydrated.copy(pictures = layout.copy(version = "other"))))
    }

    @Test fun senderChoiceAllowsOneRequestForTheSameCopyEvenAfterAnEarlierAttempt() = runTest {
        for (hint in listOf(false, true)) {
            val host = testHost()
            val plain = old.copy(formatSender = old.from, needsHtmlRefresh = false)
            val sibling = plain.copy(id = "sibling", at = NOW - 1)
            host.fake.deliver(sibling)
            val vm = reader(host, plain)
            val visit = requireNotNull(vm.visit)
            visit.openedBody(sibling)
            assertTrue(visit.claimHtmlRefresh(old))
            val prefs = vm.imagePreferences(owner, visit)
            val saved = old.copy(needsHtmlRefresh = hint, canRequestHtml = true, revision = "updated")
            host.fake.deliver(saved)
            host.fake.deliver(saved.copy(id = sibling.id, at = sibling.at))
            host.fake.deliver(saved.copy(id = "other", at = NOW + 1))
            vm.allowFormattedSender(prefs, vm.messages.last())
            runCurrent()
            assertFalse(visit.canAutoRefresh(vm.messages.first()))
            for (message in vm.messages) vm.refreshReaderHtml(visit, message) { true }
            val request = host.fake.operations("loadMessage").single()
            assertEquals(JsonPrimitive(old.id), request["messageId"])
            assertEquals(JsonPrimitive("updated"), request["messageRevision"])
            assertFalse(visit.canAutoRefresh(saved))
            assertEquals(0, prefs.changes)
        }
    }

    @Test fun watchReplacingSenderRereadRequestsOnlyTheTappedExpansionOnce() = runTest {
        val plain = old.copy(formatSender = old.from, needsHtmlRefresh = false)
        val saved = old.copy(revision = "updated", needsHtmlRefresh = false, canRequestHtml = true)
        for (replacement in listOf(saved, saved.copy(from = "other@example.org"), null)) {
            val main = HeldEdit()
            val host = TestHost(backgroundScope + main, StandardTestDispatcher(testScheduler)) { 0 }
            val vm = reader(host, plain)
            val visit = requireNotNull(vm.visit)
            val reads = host.fake.operations("thread").size
            host.fake.deliver(saved)
            main.holdWhen = { host.fake.operations("thread").size > reads }
            vm.allowFormattedSender(vm.imagePreferences(owner, visit), vm.messages.single())
            runCurrent()
            assertNull(main.holdWhen)
            assertTrue(requireNotNull(visit.openBody(plain)).manualOnly)
            assertTrue(host.fake.operations("loadMessage").isEmpty())
            if (replacement == null) {
                visit.closedBody(plain)
                visit.openedBody(plain)
            } else host.fake.deliver(replacement)
            advanceTimeBy(2500)
            runCurrent()
            assertTrue(host.fake.operations("thread").size > reads + 1)
            main.release()
            runCurrent()
            val loads = host.fake.operations("loadMessage")
            if (replacement == saved) {
                assertEquals(JsonPrimitive(saved.id), loads.single()["messageId"])
                assertEquals(JsonPrimitive(saved.revision), loads.single()["messageRevision"])
            } else assertTrue(loads.isEmpty())
        }
    }

    @Test fun senderChoiceCannotReloadAReplacementOrAnotherExpansion() = runTest {
        for (replacement in listOf(old.copy(body = "Replaced"), old.copy(from = "other@example.org"),
            old.copy(folder = "spam"), old.copy(at = NOW + 1), old)) {
            val host = testHost()
            val vm = reader(host, old.copy(formatSender = old.from, needsHtmlRefresh = false))
            val visit = requireNotNull(vm.visit)
            val original = vm.messages.single()
            host.fake.deliver(replacement)
            vm.allowFormattedSender(vm.imagePreferences(owner, visit), original)
            if (replacement == old) {
                visit.closedBody(original)
                visit.openedBody(original)
            }
            runCurrent()
            assertTrue(host.fake.operations("loadMessage").isEmpty())
        }
    }

    @Test fun exactRefreshedLayoutStillRequiresCurrentRemotePolicy() = runTest {
        val host = testHost()
        val vm = reader(host)
        val visit = requireNotNull(vm.visit)
        val prefs = vm.imagePreferences(owner, visit)
        host.fake.deliver(hydrated)
        host.fake.deliver(hydrated.copy(id = "different", at = NOW + 1))
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertEquals(JsonPrimitive(old.id), host.fake.operations("loadMessage").single()["messageId"])
        val saved = vm.messages.first()
        assertEquals(layout, saved.pictures)
        assertFalse(prefs.arrivedLater(saved))
        assertTrue(prefs.arrivedLater(vm.messages.last()))
        assertTrue(prefs.arrivedLater(saved.copy(pictures = layout.copy(version = "layout-3"))))
        assertTrue(prefs.arrivedLater(saved.copy(accountId = "other")))
        assertTrue(prefs.arrivedLater(saved.copy(threadId = "other")))
        assertNull(prefs.policy(saved))
        for ((allowed, onceOnly) in listOf(false to false, true to true, true to false)) {
            host.fake.answers["readerImages"] = buildJsonObject {
                put("allowed", allowed); put("onceOnly", onceOnly); put("data", "")
            }
            assertTrue(prefs.check(saved) { true })
            prefs.load(saved, 0, ImageAccess.Normal) { true }
            val loads = host.fake.operations("readerImages").filter { it["action"] == JsonPrimitive("load") }
            if (allowed && !onceOnly) {
                assertEquals(JsonPrimitive(false), loads.single()["once"])
                assertEquals(JsonPrimitive(layout.version), loads.single()["version"])
            } else assertTrue(loads.isEmpty())
        }
        visit.closedBody(saved)
        visit.openedBody(saved)
        assertTrue(prefs.arrivedLater(saved))
        assertNull(prefs.policy(saved))
    }

    @Test fun missingOrRacingVersionAndLeavingTheViewportNeverAdmitPictures() = runTest {
        for (version in listOf(null, "", "layout-1", "layout-2")) {
            val host = testHost()
            val vm = reader(host)
            val visit = requireNotNull(vm.visit)
            host.fake.answers["loadMessage"] = buildJsonObject {
                put("more", false); put("changed", 1)
                if (version != null) put("readerImageVersion", version)
            }
            host.fake.deliver(hydrated)
            launch {
                vm.refreshReaderHtml(visit, old) {
                    version != layout.version || host.fake.operations("loadMessage").isEmpty()
                }
            }
            runCurrent()
            assertEquals(1, host.fake.operations("loadMessage").size)
            assertEquals(layout, vm.messages.single().pictures)
            assertFalse(visit.openedWith(vm.messages.single()))
            assertFalse(visit.openedWith(hydrated.copy(pictures = layout.copy(version = "layout-1"))))
        }
    }

    @Test fun closedAndReopenedReaderCannotInheritPendingHydration() = runTest {
        val host = testHost()
        val vm = reader(host)
        val visit = requireNotNull(vm.visit)
        val wait = CompletableDeferred<Unit>()
        host.google.beforeSilent = { wait.await() }
        launch { vm.refreshReaderHtml(visit, old) { true } }
        runCurrent()
        assertNotNull(vm.messageLoad)
        vm.open(key)
        runCurrent()
        val next = requireNotNull(vm.visit)
        assertNotSame(visit, next)
        wait.complete(Unit)
        runCurrent()
        next.checkNewMessages(listOf(hydrated))
        assertFalse(next.openedWith(hydrated))
        assertTrue(host.fake.operations("loadMessage").isEmpty())
    }

    @Test fun persistedIssueKeepsSavedTextUntilManualRetry() = runTest {
        for ((code, reason) in mapOf("notFound" to "couldn’t find", "tooLarge" to "too large", "unavailable" to "unavailable")) {
            val host = testHost()
            val vm = reader(host)
            val visit = requireNotNull(vm.visit)
            host.fake.deliver(old.copy(htmlRefreshIssue = code))
            host.fake.failures["loadMessage"] = "unavailable"
            launch { vm.refreshReaderHtml(visit, old) { true } }
            runCurrent()
            assertEquals(old.body, vm.messages.single().body)
            assertTrue(requireNotNull(vm.messages.single().formattingProblem()).contains(reason))
            vm.open(key)
            runCurrent()
            val next = requireNotNull(vm.visit)
            val saved = vm.messages.single()
            assertTrue(saved.canLoad(owner))
            assertFalse(next.claimHtmlRefresh(saved))
            launch { vm.refreshReaderHtml(next, saved) { true } }
            runCurrent()
            assertEquals(1, host.fake.operations("loadMessage").size)
            host.fake.failures.remove("loadMessage")
            host.fake.deliver(hydrated)
            vm.loadMessage(next, saved) { true }
            runCurrent()
            assertEquals(2, host.fake.operations("loadMessage").size)
            assertNull(vm.messages.single().formattingProblem())
            assertTrue(next.openedWith(vm.messages.single()))
        }
    }

    @Test fun exactFormattingExceptionCanBeAddedAndRemovedWithoutAllowingImages() = runTest {
        val host = testHost()
        val sender = "Store+orders@example.org"
        val plain = old.copy(from = sender, needsHtmlRefresh = false, formatSender = sender,
            contentVersion = "cached", pictures = layout.copy(sender = sender))
        val vm = reader(host, plain)
        val visit = requireNotNull(vm.visit)
        val prefs = vm.imagePreferences(owner, visit)
        val shown = vm.messages.single()
        assertEquals(sender, shown.formattingOffer())
        assertNull(shown.copy(readerHtml = "<p>Tea</p>").formattingOffer())
        assertNull(shown.copy(formatSender = null).formattingOffer())
        assertNull(shown.copy(folder = "drafts").formattingOffer())
        val withException = Json.parseToJsonElement(
            """{"always":false,"formatted":false,"formattedSenders":["$sender"],"senders":["images@example.org"]}""")
        host.fake.answers["readerImages"] = withException
        vm.allowFormattedSender(prefs, shown.copy(formatSender = "other@example.org"))
        assertTrue(host.fake.operations("readerImages").isEmpty())
        host.fake.deliver(plain.copy(readerHtml = "<p>Tea</p>", formatSender = null, htmlVersion = 1, canRequestHtml = true))
        vm.allowFormattedSender(prefs, shown)
        runCurrent()
        val restored = vm.messages.single()
        assertNotNull(restored.readerHtml)
        assertTrue(vm.canLoadMessage(visit, restored))
        assertFalse(visit.canAutoRefresh(restored))
        vm.refreshReaderHtml(visit, restored) { true }
        assertTrue(host.fake.operations("loadMessage").isEmpty())
        assertTrue(visit.openedWith(vm.messages.single()))
        assertNull(visit.openBody(shown))
        assertNull(prefs.policy(vm.messages.single()))
        assertEquals(0, prefs.changes)
        assertEquals(listOf("images@example.org"), prefs.settings?.senders)
        assertFalse(requireNotNull(prefs.settings).always)
        vm.show(Place.Settings)
        val settings = vm.imagePreferences(owner)
        settings.status()
        assertEquals(listOf(sender), settings.settings?.formattedSenders)
        host.fake.deliver(plain)
        host.fake.answers["readerImages"] = Json.parseToJsonElement(
            """{"always":false,"formatted":false,"senders":["images@example.org"]}""")
        vm.removeFormattedSender(settings, sender)
        runCurrent()
        assertTrue(requireNotNull(settings.settings).formattedSenders.isEmpty())
        assertEquals(listOf("images@example.org"), settings.settings?.senders)
        assertSame(visit, vm.visit)
        assertEquals(sender, vm.messages.single().formattingOffer())
        assertTrue(visit.openedWith(vm.messages.single()))
        val writes = host.fake.operations("readerImages").filter { it["action"] != JsonPrimitive("status") }
        assertEquals(listOf(true, false).map { allowed -> buildJsonObject {
            put("op", "readerImages"); put("action", "setFormattedSender"); put("accountId", owner.id)
            put("sender", sender); put("allowed", allowed)
        } }, writes)
        assertTrue(host.fake.operations("loadMessage").isEmpty())
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(application = TestApp::class)
class ReaderDisplayEffectTest {
    @get:Rule val rule = createEmptyComposeRule()

    @Test fun queuedFormattingResumesWhenVisibilityReturnsBeforeTheNextFrame() {
        val scope = (RuntimeEnvironment.getApplication() as TestApp).host.scope
        val host = TestHost(scope, Dispatchers.Main.immediate) { 0 }
        val fake = host.fake.install(sample = false)
        fake.accounts.replaceAll { if (it.id == "work") it.copy(provider = Provider.gmail) else it }
        val owner = fake.accounts.first { it.id == "work" }
        val key = ThreadKey(owner.id, "quote")
        val message = fake.thread(key).last().copy(body = "Receipt", revision = "v1", imagesScanned = true,
            needsHtmlRefresh = true, attachments = emptyList())
        fake.deliver(message)
        fake.answers["readerImages"] = Json.parseToJsonElement("""{"formatted":true,"always":false,"senders":[]}""")
        fake.answers["loadMessage"] = Json.parseToJsonElement("""{"more":false,"changed":0}""")
        val vm = Mailbox(host, host.engine, scope, Settings(sample = false, markReadOnOpen = false), listOf(owner)) {}
        val gate = CompletableDeferred<Unit>()
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            var foreground = scope.launch { vm.foreground() }
            try {
                activity.onActivity {
                    vm.open(key)
                    host.google.beforeSilent = { gate.await() }
                    it.setContent { SpokeTheme { Conversation(vm, key, back = {}, commands = {}) } }
                }
                rule.waitForIdle()
                assertNotNull(vm.messageLoad)
                rule.mainClock.autoAdvance = false
                rule.runOnUiThread { foreground.cancel() }
                rule.mainClock.advanceTimeBy(1, ignoreFrameDuration = true)
                rule.runOnUiThread {
                    assertFalse(vm.visible)
                    gate.complete(Unit)
                }
                rule.mainClock.advanceTimeBy(1, ignoreFrameDuration = true)
                rule.runOnUiThread {
                    assertTrue(fake.operations("loadMessage").isEmpty())
                    foreground = scope.launch { vm.foreground() }
                }
                rule.mainClock.autoAdvance = true
                rule.waitForIdle()
                assertEquals(1, fake.operations("loadMessage").size)
            } finally {
                rule.mainClock.autoAdvance = true
                foreground.cancel()
                gate.complete(Unit)
            }
        }
    }

    @Test fun policyAndQueuedPicturesResumeWhenVisibilityReturnsBeforeTheNextFrame() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        val fake = FakeEngine().install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val message = fake.thread(ThreadKey(owner.id, "quote")).last().copy(body = "Menu",
            pictures = ReaderPictures("menu", items = listOf(
                ReaderPicture(0, "Tea", remote = true), ReaderPicture(0, "Coffee", remote = true))))
        val io = StandardTestDispatcher(TestCoroutineScheduler())
        val engine = Engine(fake, 1, io)
        val current = mutableStateOf(true)
        val reading = mutableStateOf(true)
        val prefs = ImagePreferences(engine, owner) { current.value }
        val vm = Mailbox(host, engine, host.scope, Settings(sample = false), listOf(owner)) {}
        fun calls(action: String) = fake.operations("readerImages").filter { it["action"] == JsonPrimitive(action) }
        fun interruptBeforeFrame(visible: MutableState<Boolean>) {
            rule.waitForIdle()
            rule.mainClock.autoAdvance = false
            try {
                rule.runOnUiThread {
                    visible.value = false
                    io.scheduler.runCurrent()
                }
                // Drain continuations without letting recomposition dispose the old effects.
                rule.mainClock.advanceTimeBy(1, ignoreFrameDuration = true)
                rule.runOnUiThread { visible.value = true }
            } finally {
                rule.mainClock.autoAdvance = true
            }
            rule.waitForIdle()
        }
        fake.answers["readerImages"] = Json.parseToJsonElement("""{"allowed":false,"onceOnly":true}""")
        try {
            ActivityScenario.launch(MainActivity::class.java).use { activity ->
                activity.onActivity {
                    it.setContent {
                        SpokeTheme {
                            IllustratedBody(vm, prefs, message, AnnotatedString(message.body), false, null) { reading.value }
                        }
                    }
                }
                interruptBeforeFrame(current)
                assertEquals(1, calls("policy").size)
                assertNull(prefs.policy(message))
                io.scheduler.runCurrent()
                rule.onNodeWithText("Load images once").performClick()
                assertEquals(2, calls("policy").size)
                interruptBeforeFrame(reading)
                assertTrue(calls("load").isEmpty())
                // The first load was refused at dispatch and the other waited behind it.
                // Real failures on their return must stop both until an explicit retry.
                fake.failures["readerImages"] = "storage"
                repeat(2) {
                    io.scheduler.runCurrent()
                    rule.waitForIdle()
                }
                rule.onAllNodesWithText("Retry image").assertCountEquals(2)
                val loads = calls("load")
                assertEquals(2, loads.size)
                assertEquals(setOf(JsonPrimitive(0), JsonPrimitive(1)), loads.map { it["index"] }.toSet())
                assertTrue(loads.all { it["once"] == JsonPrimitive(true) && it["version"] == JsonPrimitive("menu") })
            }
        } finally {
            runTest(io) { engine.close() }
        }
    }
}
