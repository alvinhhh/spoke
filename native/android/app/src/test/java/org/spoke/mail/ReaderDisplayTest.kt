package org.spoke.mail

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.launch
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
        host.fake.deliver(old.copy(readerHtml = "<p>Tea</p>", needsHtmlRefresh = false))
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(owner)) {}
        vm.open(key)
        runCurrent()
        val visit = requireNotNull(vm.visit)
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
        host.fake.deliver(old.copy(needsHtmlRefresh = false))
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
        assertTrue(host.fake.operations("loadMessage").isEmpty())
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
        assertFalse(next.canAutoRefresh(old))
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

    @Test fun flagsKeepTheSameRenderingButNeverRetargetAProviderRequest() {
        val flagged = hydrated.copy(revision = "flagged", starred = true, unread = true)
        assertEquals(hydrated.readerContent(), flagged.readerContent())
        assertFalse(MessageLoad(hydrated).matches(flagged))
        val visit = ThreadVisit(key, false, null)
        visit.checkNewMessages(listOf(hydrated))
        assertTrue(visit.openedWith(flagged))
        for (replacement in listOf(hydrated.copy(accountId = "other"), hydrated.copy(threadId = "other"),
            hydrated.copy(id = "other"), hydrated.copy(at = NOW + 1), hydrated.copy(folder = "spam"),
            hydrated.copy(pictures = layout.copy(version = "changed")))) {
            assertNotEquals(hydrated.readerContent(), replacement.readerContent())
            assertFalse(visit.openedWith(replacement))
        }
        for (replacement in listOf(hydrated.copy(body = "Coffee"), hydrated.copy(readerHtml = "<p>Other</p>"),
            hydrated.copy(contentVersion = "changed"), hydrated.copy(pictures = layout.copy(items = emptyList())))) {
            assertNotEquals(hydrated.readerContent(), replacement.readerContent())
        }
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
        val plain = old.copy(from = sender, needsHtmlRefresh = false, formatSender = sender)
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
        host.fake.deliver(plain.copy(readerHtml = "<p>Tea</p>", formatSender = null))
        vm.allowFormattedSender(prefs, shown)
        runCurrent()
        assertNotNull(vm.messages.single().readerHtml)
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
        val writes = host.fake.operations("readerImages").filter { it["action"] != JsonPrimitive("status") }
        assertEquals(listOf(true, false).map { allowed -> buildJsonObject {
            put("op", "readerImages"); put("action", "setFormattedSender"); put("accountId", owner.id)
            put("sender", sender); put("allowed", allowed)
        } }, writes)
        assertTrue(host.fake.operations("loadMessage").isEmpty())
    }
}
