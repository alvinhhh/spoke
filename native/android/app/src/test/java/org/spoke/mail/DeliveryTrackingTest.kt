package org.spoke.mail

import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.*
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

private const val SERVICE = "https://images.example.org"
private const val OTHER = "https://other.example.com"

@OptIn(ExperimentalCoroutinesApi::class)
class DeliveryTrackingTest {
    private class Setup(val host: TestHost, sample: Boolean) {
        val fake = host.fake.install(sample)
        val tracking = fake.tracking
        val client = host.engine.tracking
        val account = fake.accounts.first { it.id == "work" }
        val notices = mutableListOf<Notice>()
        /** The page in a window of its own. */
        fun window(scope: CoroutineScope = host.scope) = TrackingPages(host, client, scope).of(account).also { page -> page.load() }
        fun edit(draft: Draft) = Editor(host, host.engine, host.scope, account, draft) { notices += it }
        fun captured(editor: Editor) = tracking.queued["work" to editor.draft.id]
        fun calls(action: String) = fake.operations("tracking").filter { it["action"] == JsonPrimitive(action) }
        /** Everything the engine was asked, in order. */
        fun order() = fake.calls.map { ((it["action"] as? JsonPrimitive) ?: it.getValue("op")).jsonPrimitive.content }
    }
    private fun TestScope.setup(sample: Boolean = true) = Setup(testHost(), sample)
    /** Hold an engine call while the window still accepts taps. */
    private class DelayedIo : CoroutineDispatcher() {
        private val pending = ArrayDeque<Runnable>()
        var holding = false
        override fun dispatch(context: CoroutineContext, block: Runnable) {
            if (holding) pending.addLast(block) else block.run()
        }
        fun step() = pending.removeFirst().run()
        fun resume() {
            holding = false
            while (pending.isNotEmpty()) step()
        }
    }
    /** Run the preflight read, leaving the requested write in flight. */
    private fun TestScope.holdWrite(io: DelayedIo, change: () -> Unit) {
        io.holding = true
        change(); runCurrent()
        io.step(); runCurrent()
    }
    /** A new draft that is ready to be sent. */
    private suspend fun TestScope.compose(on: Setup): Editor {
        val editor = on.edit(on.host.engine.compose("work", Mode.new))
        editor.edit { copy(to = "maya@paper.example", subject = "Proofs", body = "Are these final?") }
        runCurrent()
        return editor
    }
    private fun settings(origin: String? = SERVICE, pixel: Boolean = false, receipt: Boolean = false) = TrackingSettings("work", true, origin, pixel, receipt)

    // Contract

    @Test fun everyActionSendsExactlyItsOwnFields() {
        for ((command, fields) in listOf(
            TrackingCommand.Status() to """{"action":"status"}""",
            TrackingCommand.Status("d") to """{"action":"status","draftId":"d"}""",
            TrackingCommand.Configure(SERVICE, pixel = true, receipt = false, spokeFooter = false, confirmed = true) to
                """{"action":"configure","origin":"$SERVICE","pixel":true,"receipt":false,"spokeFooter":false,"confirmed":true}""",
            // Without a service the origin is null, not left out.
            TrackingCommand.Configure(null, pixel = false, receipt = true, spokeFooter = true, confirmed = true) to
                """{"action":"configure","origin":null,"pixel":false,"receipt":true,"spokeFooter":true,"confirmed":true}""",
            TrackingCommand.Choose("d", null, pixel = false, receipt = true, spokeFooter = false) to
                """{"action":"choose","draftId":"d","origin":null,"pixel":false,"receipt":true,"spokeFooter":false}""",
            TrackingCommand.Events() to """{"action":"events"}""",
            TrackingCommand.Events(100) to """{"action":"events","offset":100}""",
            TrackingCommand.Refresh("e", SERVICE) to """{"action":"refresh","eventId":"e","origin":"$SERVICE"}""",
            TrackingCommand.Revoke("e", SERVICE) to """{"action":"revoke","eventId":"e","origin":"$SERVICE"}""",
        )) assertEquals(Json.parseToJsonElement(fields), command.fields)
    }

    @Test fun answersAboutSomethingElseAreRefused() = runTest {
        val it = setup(sample = false)
        suspend fun code(answer: String, call: suspend () -> Any): String? {
            it.fake.answers["tracking"] = Json.parseToJsonElement(answer)
            return runCatching { call() }.exceptionOrNull()?.code
        }
        fun settings(account: String = "work", sample: Boolean = false, receipt: Boolean = true) =
            """{"accountId":"$account","sample":$sample,"origin":null,"pixel":false,"receipt":$receipt}"""
        val wanted = TrackingSettings("work", sample = false, pixel = false, receipt = true)
        assertNull(code(settings()) { it.client.defaults(it.account) })
        assertEquals("wrongAccount", code(settings("personal")) { it.client.defaults(it.account) })
        assertEquals("wrongAccount", code(settings(sample = true)) { it.client.choice(it.account, "d") })
        assertEquals("internal", code(settings(receipt = false)) { it.client.choose(it.account, "d", wanted) })
        val image = it.tracking.image("e")
        fun event(id: String, origin: String = SERVICE) =
            """{"eventId":"$id","subject":"Proofs","origin":"$origin","createdAt":1,"expiresAt":2,"firstLoadAt":null,"state":"active"}"""
        assertNull(code(event("e")) { it.client.check(it.account, image) })
        assertEquals("internal", code(event("other")) { it.client.check(it.account, image) })
        assertEquals("internal", code(event("e", OTHER)) { it.client.stop(it.account, image) })
        assertEquals("internal", code(event("e")) { it.client.stop(it.account, image.copy(recipient = "may@paper.example")) })
        assertEquals("internal", code(event("e")) { it.client.check(it.account, image.copy(recipientCount = 3)) })
    }

    @Test fun changesOfServiceWaitForASyncButDraftsDoNot() = runBlocking {
        val (syncing, release) = List(2) { CountDownLatch(1) }
        val fake = FakeEngine().install()
        val engine = Engine(object : Bridge by fake {
            override fun call(handle: Long, requestId: Long, json: String): String {
                if ("\"op\":\"sync\"" in json) { syncing.countDown(); check(release.await(10, TimeUnit.SECONDS)) }
                return fake.call(handle, requestId, json)
            }
        }, 1)
        fun count(action: String) = fake.operations("tracking").count { it["action"] == JsonPrimitive(action) }
        val account = fake.accounts.first { it.id == "work" }
        withTimeout(20_000) {
            val sync = launch(Dispatchers.Default) { engine.sync("work", "token") }
            withContext(Dispatchers.IO) { check(syncing.await(10, TimeUnit.SECONDS)) }
            val seen = engine.tracking.defaults(account).settings
            val change = launch(Dispatchers.Default) { engine.tracking.configure(account, seen, seen.copy(receipt = true)) }
            while (count("status") < 2) delay(5)
            engine.tracking.choose(account, engine.compose("work", Mode.new).id, seen.copy(receipt = true))
            delay(100)
            // The engine would refuse it now, so it has not been asked yet.
            assertEquals(0, count("configure"))
            assertFalse(change.isCompleted)
            release.countDown()
            sync.join(); change.join()
            assertTrue(engine.tracking.defaults(account).settings.receipt)
        }
        engine.close()
    }

    // Settings of a mailbox

    @Test fun onlyTheExactOfferFromANonSampleMailboxIsAvailable() = runTest {
        val sample = setup()
        sample.tracking.hostedOrigins["work"] = HOSTED_SERVICE
        assertNull(sample.client.defaults(sample.account).hostedOrigin)
        val it = setup(sample = false)
        val reply = Json.encodeToJsonElement(TrackingSettings("work", false, pixel = false, receipt = false)).jsonObject
        assertNull(it.client.defaults(it.account).hostedOrigin)
        for (bad in listOf(JsonNull, JsonPrimitive(""), JsonPrimitive("http://spoke-open.alvinhua.ng"),
            JsonPrimitive("$HOSTED_SERVICE.example.org"), JsonPrimitive("$HOSTED_SERVICE/"), JsonPrimitive(42))) {
            it.fake.answers["tracking"] = JsonObject(reply + ("hostedOrigin" to bad))
            val status = it.client.defaults(it.account)
            assertNull(status.hostedOrigin)
            assertNull(status.settings.origin)
            assertFalse(status.settings.pixel)
        }
        it.fake.answers.clear()
        val page = it.window(); runCurrent()
        assertNull(page.hostedOrigin)
        it.tracking.hostedOrigins["work"] = HOSTED_SERVICE
        page.load(); runCurrent()
        assertEquals(HOSTED_SERVICE, page.hostedOrigin)
        it.tracking.hostedOrigins.clear()
        page.load(); runCurrent()
        assertNull(page.hostedOrigin)
        assertTrue(it.calls("configure").isEmpty())
    }

    @Test fun serviceOfferNeverTravelsWithReceiptsDraftOptionsOrRestoredDelivery() = runTest {
        val it = setup(sample = false)
        val engine = it.host.engine
        it.tracking.hostedOrigins["work"] = HOSTED_SERVICE
        val seen = it.client.defaults(it.account).settings
        val saved = it.client.configure(it.account, seen, seen.copy(receipt = true))
        assertEquals(HOSTED_SERVICE, saved.hostedOrigin)
        assertEquals(FakeTracking.Saved(receipt = true), it.tracking.defaults["work"])
        val draft = engine.save(engine.compose("work", Mode.new).copy(subject = "Only a draft", revision = 1))
        val expected = Json.parseToJsonElement("""{"accountId":"work","sample":false,"origin":null,"pixel":false,"receipt":true,"spokeFooter":true}""")
        // Even an unexpected offer in a draft reply must stay out of its saved options.
        it.fake.answers["tracking"] = JsonObject(expected.jsonObject + ("hostedOrigin" to JsonPrimitive(HOSTED_SERVICE)))
        val choice = it.client.choice(it.account, draft.id)
        it.fake.answers.remove("tracking")
        assertEquals(saved.settings, it.client.choose(it.account, draft.id, choice))
        engine.discard("work", draft.id, draft.revision)
        engine.recoverDraft(draft, it.account.email, "restore-proof", restoreDelivery = choice, undoDiscard = true)
        assertEquals(expected, it.fake.operations("recoverDraft").single()["restoreDelivery"])
        assertTrue(it.fake.calls.none { call -> "hostedOrigin" in call || HOSTED_SERVICE in call.toString() })
    }

    @Test fun sampleOpensUseConfirmedLocalConfigurationAndKeepReceiptsIndependent() = runTest {
        val it = setup()
        val page = it.window(); runCurrent()
        page.requestReceipts(true); runCurrent()
        page.showSampleOpens(true); runCurrent()
        assertEquals(settings(pixel = true, receipt = true), page.settings)
        assertEquals(TrackingCommand.Configure(SERVICE, true, true, spokeFooter = true, confirmed = true).fields,
            JsonObject(it.calls("configure").last().filterKeys { key -> key != "op" && key != "accountId" }))
        page.showSampleOpens(false); runCurrent()
        assertEquals(settings(pixel = false, receipt = true), page.settings)
        assertEquals(JsonPrimitive(false), it.calls("configure").last()["pixel"])
        page.showSampleOpens(true); runCurrent()
        assertEquals(settings(pixel = true, receipt = true), page.settings)
        assertTrue(it.calls("refresh").isEmpty() && it.calls("revoke").isEmpty())
    }

    @Test fun sampleOpensCannotConfigureARealAccount() = runTest {
        val it = setup(sample = false)
        val page = it.window(); runCurrent()
        val before = page.settings
        page.showSampleOpens(true); runCurrent()
        assertEquals(before, page.settings)
        assertTrue(it.calls("configure").isEmpty())
    }

    @Test fun receiptsNeedNoServiceAndStayWhenItIsDisconnected() = runTest {
        val it = setup()
        val page = it.window(); runCurrent()
        page.requestReceipts(true); runCurrent()
        assertEquals(settings(origin = null, receipt = true), page.settings)
        var done = 0
        page.connect("HTTPS://Images.Example.org/", pixel = true) { done++ }; runCurrent()
        assertEquals(settings(pixel = true, receipt = true), page.settings)
        page.trackImages(false); runCurrent()
        assertEquals(settings(receipt = true), page.settings)
        page.disconnect { done++ }; runCurrent()
        assertEquals(settings(origin = null, receipt = true), page.settings)
        assertEquals(2, done)
        assertTrue(it.calls("configure").all { call -> call["confirmed"] == JsonPrimitive(true) && "origin" in call })
        assertEquals(setOf("work"), it.tracking.defaults.keys)
    }

    @Test fun serviceTracksOnlyWhatWasChosenForIt() = runTest {
        val it = setup()
        val page = it.window(); runCurrent()
        page.requestReceipts(true); runCurrent()
        page.connect(SERVICE, pixel = false) {}; runCurrent()
        assertEquals(settings(receipt = true), page.settings)
        page.trackImages(true); runCurrent()
        assertEquals(settings(pixel = true, receipt = true), page.settings)
        // The next service does not inherit that.
        page.connect(OTHER, pixel = false) {}; runCurrent()
        assertEquals(settings(OTHER, receipt = true), page.settings)
        assertEquals(FakeTracking.Saved(OTHER, receipt = true), it.tracking.defaults["work"])
        assertEquals(listOf(false, true, false), it.calls("configure").drop(1).map { call -> call.getValue("pixel").jsonPrimitive.boolean })
    }

    @Test fun refusedAddressChangesNothing() = runTest {
        val it = setup()
        val page = it.window(); runCurrent()
        for (address in listOf("http://images.example.org", "images.example.org", "$SERVICE/v1", "https://")) {
            var done = false
            page.connect(address, pixel = true) { done = true }; runCurrent()
            assertFalse(address, done)
            assertEquals("invalid", page.unsaved)
            assertEquals(settings(origin = null), page.settings)
            assertNull(page.saving)
        }
        assertTrue(it.tracking.defaults.isEmpty())
    }

    @Test fun quickOptOutWinsWhileTheFirstSaveIsInFlight() = runTest {
        val io = DelayedIo()
        val it = Setup(TestHost(backgroundScope, io) { 0 }, sample = false)
        it.tracking.connect("work", pixel = false)
        val page = it.window(); runCurrent()
        holdWrite(io) { page.trackImages(true) }
        advanceTimeBy(100); runCurrent()
        assertFalse(page.slow)
        assertEquals(true, page.saving?.pixel)
        page.trackImages(false)
        io.resume(); runCurrent()
        assertEquals(false, it.tracking.defaults["work"]?.pixel)
        assertEquals(false, page.settings?.pixel)
        assertNull(page.saving)
        assertNull(page.unsaved)
        assertEquals(listOf(true, false), it.calls("configure").map { call -> call.getValue("pixel").jsonPrimitive.boolean })
    }

    @Test fun aDraftOpenedDuringAnOptOutNeverInheritsTheIntermediateOptIn() = runTest {
        val io = DelayedIo()
        val it = Setup(TestHost(backgroundScope, io) { 0 }, sample = false)
        it.tracking.connect("work", pixel = false)
        val page = it.window(); runCurrent()
        val draft = it.host.engine.compose("work", Mode.new)
        holdWrite(io) { page.trackImages(true) }
        page.trackImages(false)
        page.requestReceipts(true)
        page.includeFooter(false)
        val editor = it.edit(draft); runCurrent()
        val second = it.window(); runCurrent()
        io.step(); runCurrent() // Only the intermediate opt-in has reached storage.
        assertEquals(true, it.tracking.defaults["work"]?.pixel)
        assertNull(editor.tracking.shown)
        assertNull(second.shown)
        io.resume(); runCurrent()
        assertEquals(TrackingSettings("work", false, SERVICE, pixel = false, receipt = true, spokeFooter = false), editor.tracking.shown)
        assertEquals(page.settings, editor.tracking.shown)
        assertEquals(page.settings, second.shown)
        assertEquals(2, it.calls("configure").size)
    }

    @Test fun aSlowSwitchSaveDoesNotBlockOtherMailboxesOrAllowAServiceChange() = runTest {
        val io = DelayedIo()
        val it = Setup(TestHost(backgroundScope, io) { 0 }, sample = false)
        it.tracking.connect("work")
        val page = it.window(); runCurrent()
        holdWrite(io) { page.requestReceipts(true) }
        advanceTimeBy(500); runCurrent()
        assertTrue(page.slow && page.canToggle)
        assertFalse(page.canEditService)
        page.connect(OTHER, pixel = true) { fail("A pending choice changed service") }
        page.trackImages(false)
        assertEquals(false, page.shown?.pixel)
        io.holding = false // Let a different mailbox read while the first write is still waiting.
        val other = it.fake.accounts.first { owner -> owner.id != "work" }
        val draft = async { it.client.choice(other, "other-draft") }
        runCurrent()
        assertTrue(draft.isCompleted)
        assertEquals(other.id, draft.await().accountId)
        assertEquals(true, it.tracking.defaults["work"]?.pixel)
        io.resume(); runCurrent()
        assertEquals(FakeTracking.Saved(SERVICE, pixel = false, receipt = true), it.tracking.defaults["work"])
        assertTrue(page.canEditService)
        assertFalse(page.slow)
    }

    @Test fun failedOptOutWaitsForReadbackAndNeverReplaysThePendingChoice() = runTest {
        val io = DelayedIo()
        val it = Setup(TestHost(backgroundScope, io) { 0 }, sample = false)
        it.tracking.connect("work", pixel = false)
        val page = it.window(); runCurrent()
        holdWrite(io) { page.trackImages(true) }
        page.trackImages(false)
        var writes = 0
        it.tracking.before = { action ->
            if (action == "configure" && ++writes == 2) {
                it.tracking.failures["status"] = "storage"
                throw MailError("storage")
            }
        }
        io.resume(); runCurrent()
        assertEquals("storage", page.unsaved)
        assertEquals("storage", page.unread)
        assertNull(page.saving)
        assertNull(page.shown)
        assertFalse(page.canToggle || page.canEditService || page.slow)
        page.requestReceipts(true); runCurrent()
        it.tracking.failures.clear()
        page.load(); runCurrent()
        assertEquals(2, writes)
        assertTrue(page.canToggle && page.canEditService)
        assertEquals(true, page.shown?.pixel)
        assertEquals(false, page.shown?.receipt)
        page.trackImages(false); runCurrent()
        assertNull(page.unsaved)
        assertEquals(FakeTracking.Saved(SERVICE), it.tracking.defaults["work"])
    }

    @Test fun aQueuedSwitchCannotRestoreAServiceChangedBetweenWrites() = runTest {
        val io = DelayedIo()
        val it = Setup(TestHost(backgroundScope, io) { 0 }, sample = false)
        it.tracking.connect("work", pixel = false)
        val page = it.window(); runCurrent()
        holdWrite(io) { page.requestReceipts(true) }
        page.trackImages(true)
        io.step(); runCurrent()
        it.tracking.connect("work", OTHER, pixel = false)
        io.resume(); runCurrent()
        assertEquals("conflict", page.unsaved)
        assertNull(page.saving)
        assertEquals(OTHER, page.shown?.origin)
        assertEquals(false, page.shown?.pixel)
        assertEquals(1, it.calls("configure").size)
        assertEquals(FakeTracking.Saved(OTHER), it.tracking.defaults["work"])
    }

    @Test fun outdatedWindowCannotBringBackAServiceThatWasRemoved() = runTest {
        val it = setup()
        it.tracking.connect("work")
        val (first, second) = List(2) { _ -> it.window() }; runCurrent()
        first.disconnect {}; runCurrent()
        second.requestReceipts(true); runCurrent()
        assertEquals("conflict", second.unsaved)
        assertEquals(1, it.calls("configure").size)
        // It shows what is true now, and works from there.
        assertEquals(settings(origin = null), second.settings)
        second.requestReceipts(true); runCurrent()
        assertNull(second.unsaved)
        assertEquals(FakeTracking.Saved(receipt = true), it.tracking.defaults["work"])
    }

    // Drafts

    @Test fun olderRepliesDefaultToAFooterButCannotSilentlyIgnoreAnOptOut() = runTest {
        val it = setup(sample = false)
        it.fake.answers["tracking"] = Json.parseToJsonElement(
            """{"accountId":"work","sample":false,"origin":null,"pixel":false,"receipt":false}""")
        assertTrue(it.client.defaults(it.account).settings.spokeFooter)
        val editor = compose(it)
        assertTrue(editor.tracking.shown!!.spokeFooter)
        editor.tracking.includeFooter(false); runCurrent()
        assertEquals("internal", editor.tracking.problem)
        assertFalse(editor.tracking.saved)
        editor.send {}; runCurrent()
        assertTrue(it.fake.operations("queue").isEmpty())
        it.fake.answers.remove("tracking")
        editor.tracking.retry(); runCurrent()
        assertTrue(editor.tracking.saved)
        editor.send {}; runCurrent()
        assertEquals(FakeTracking.Saved(spokeFooter = false), it.captured(editor))
    }

    @Test fun mailboxAndDraftFootersAreIndependentWithNoImageService() = runTest {
        val it = setup(sample = false)
        it.tracking.hostedOrigins["work"] = HOSTED_SERVICE
        val page = it.window(); runCurrent()
        assertTrue(page.settings!!.spokeFooter)
        page.includeFooter(false); runCurrent()
        assertEquals(FakeTracking.Saved(spokeFooter = false), it.tracking.defaults["work"])
        val editor = compose(it)
        assertFalse(editor.tracking.shown!!.spokeFooter)
        val before = editor.draft
        editor.tracking.includeFooter(true); runCurrent()
        assertEquals(before, editor.draft)
        editor.close {}; runCurrent()
        val reopened = it.edit(it.host.engine.openDraft("work", before.id)); runCurrent()
        assertTrue(reopened.tracking.shown!!.spokeFooter)
        assertFalse(compose(it).tracking.shown!!.spokeFooter)
        assertTrue(it.calls("choose").all { call -> call["spokeFooter"] == JsonPrimitive(true) })
        assertTrue(it.calls("refresh").isEmpty() && it.calls("revoke").isEmpty())
        assertTrue(it.fake.operations("tracking").none { call -> "hostedOrigin" in call || HOSTED_SERVICE in call.toString() })
    }

    @Test fun footerChangesKeepImageAndReceiptChoicesAndSurviveAChangeOfService() = runTest {
        val it = setup(sample = false)
        it.tracking.connect("work", receipt = true)
        val page = it.window(); runCurrent()
        page.includeFooter(false); runCurrent()
        val off = FakeTracking.Saved(SERVICE, pixel = true, receipt = true, spokeFooter = false)
        assertEquals(off, it.tracking.defaults["work"])
        val editor = compose(it)
        editor.tracking.includeFooter(true); runCurrent()
        assertEquals(FakeTracking.Choice(SERVICE, receipt = true, spokeFooter = true), it.tracking.choices["work" to editor.draft.id])
        editor.tracking.includeFooter(false); runCurrent()
        page.includeFooter(true); runCurrent()
        editor.send {}; runCurrent()
        assertEquals(off, it.captured(editor))
        page.disconnect {}; runCurrent()
        assertEquals(off.copy(pixel = false), it.captured(editor))
        assertEquals(FakeTracking.Saved(receipt = true), it.tracking.defaults["work"])
    }

    @Test fun receiptChangesInheritTheMailboxFooterUntilTheDraftMakesItsOwnChoice() = runTest {
        val it = setup(sample = false)
        it.tracking.connect("work")
        val page = it.window(); runCurrent()
        val inherited = compose(it)
        val disabled = compose(it)
        val enabled = compose(it)
        disabled.tracking.includeFooter(false); runCurrent()
        enabled.tracking.includeFooter(false); runCurrent()
        enabled.tracking.includeFooter(true); runCurrent()
        for (editor in listOf(inherited, disabled, enabled)) {
            editor.tracking.requestReceipt(true); runCurrent()
            editor.close {}; runCurrent()
        }
        suspend fun checkSaved(editor: Editor, footer: Boolean) {
            val saved = it.client.choice(it.account, editor.draft.id)
            assertEquals(TrackingSettings("work", false, SERVICE, pixel = true, receipt = true, spokeFooter = footer), saved)
        }
        page.includeFooter(false); runCurrent()
        checkSaved(inherited, false)
        checkSaved(enabled, true)
        page.includeFooter(true); runCurrent()
        checkSaved(inherited, true)
        checkSaved(disabled, false)
    }

    @Test fun changingOtherDeliveryOptionsKeepsAnExistingFooterOptOut() = runTest {
        val it = setup(sample = false)
        it.tracking.defaults["work"] = FakeTracking.Saved(spokeFooter = false)
        val page = it.window(); runCurrent()
        page.requestReceipts(true); runCurrent()
        page.connect(SERVICE, pixel = false) {}; runCurrent()
        page.trackImages(true); runCurrent()
        val editor = compose(it)
        editor.tracking.trackImages(false); runCurrent()
        editor.tracking.requestReceipt(false); runCurrent()
        assertEquals(FakeTracking.Saved(SERVICE, pixel = true, receipt = true, spokeFooter = false), it.tracking.defaults["work"])
        assertEquals(FakeTracking.Choice(spokeFooter = false), it.tracking.choices["work" to editor.draft.id])
        for (call in it.calls("configure") + it.calls("choose")) assertEquals(JsonPrimitive(false), call["spokeFooter"])
    }

    @Test fun draftStartsFromItsMailboxAndKeepsItsOwnChoice() = runTest {
        val it = setup()
        it.tracking.connect("work")
        val editor = compose(it)
        val before = editor.draft
        assertEquals(settings(pixel = true), editor.tracking.shown)
        editor.tracking.trackImages(false); editor.tracking.requestReceipt(true); runCurrent()
        assertEquals(FakeTracking.Choice(receipt = true), it.tracking.choices["work" to before.id])
        // The message and its sender have nothing to do with it.
        assertEquals(before, editor.draft)
        assertEquals("alex@northwind.example", editor.from)
        editor.close {}; runCurrent()
        val again = it.edit(it.host.engine.openDraft("work", before.id)); runCurrent()
        assertEquals(settings(receipt = true), again.tracking.shown)
        assertEquals(settings(pixel = true), compose(it).tracking.shown)
        assertEquals(FakeTracking.Saved(SERVICE, pixel = true), it.tracking.defaults["work"])
    }

    @Test fun messageCanAskForAnImageThatItsMailboxLeavesOut() = runTest {
        val it = setup()
        it.tracking.connect("work", pixel = false)
        val editor = compose(it)
        assertEquals(settings(), editor.tracking.shown)
        editor.tracking.trackImages(true); runCurrent()
        editor.send {}; runCurrent()
        assertEquals(FakeTracking.Saved(SERVICE, pixel = true), it.captured(editor))
        // Only this message asked for it.
        assertEquals(FakeTracking.Saved(SERVICE), it.tracking.defaults["work"])
        assertEquals(settings(), compose(it).tracking.shown)
        // It does not follow the mailbox to another service either.
        val waiting = compose(it)
        waiting.tracking.trackImages(true); runCurrent()
        it.window().also { page -> runCurrent(); page.connect(OTHER, pixel = false) {} }; runCurrent()
        waiting.send {}; runCurrent()
        assertNull(it.captured(waiting))
        assertEquals(settings(OTHER), waiting.tracking.shown)
        waiting.send {}; runCurrent()
        assertEquals(FakeTracking.Saved(OTHER), it.captured(waiting))
    }

    @Test fun imagesCannotBeTrackedWithoutAService() = runTest {
        val it = setup()
        val editor = compose(it)
        editor.tracking.trackImages(true); editor.tracking.requestReceipt(true); runCurrent()
        assertEquals(settings(origin = null, receipt = true), editor.tracking.shown)
        assertNull(editor.tracking.problem)
        editor.send {}; runCurrent()
        assertEquals(FakeTracking.Saved(receipt = true), it.captured(editor))
    }

    @Test fun messageIsQueuedWithWhatIsOnScreen() = runTest {
        val it = setup()
        it.tracking.connect("work")
        val editor = compose(it)
        editor.tracking.requestReceipt(true)
        // Nothing chosen while the message is on its way out counts for it.
        it.tracking.before = { action -> if (action == "choose" && editor.busy) editor.tracking.trackImages(false) }
        var queued = 0
        editor.send { queued++ }; runCurrent()
        assertEquals(1, queued)
        assertEquals(FakeTracking.Saved(SERVICE, pixel = true, receipt = true), it.captured(editor))
        assertEquals(settings(pixel = true, receipt = true), editor.tracking.shown)
        assertEquals(listOf("save", "choose", "queue"), it.order().takeLast(3))
    }

    @Test fun messageIsNotSentWhenItsChoiceCannotBeStored() = runTest {
        val it = setup()
        it.tracking.connect("work")
        val editor = compose(it)
        val before = editor.draft
        it.tracking.failures["choose"] = "storage"
        var queued = 0
        editor.send { queued++ }; runCurrent()
        assertEquals(0, queued)
        assertTrue(it.fake.operations("queue").isEmpty())
        assertEquals("Not sent. Delivery options not saved. ${MailError("storage").description}", it.notices.single().text)
        assertEquals("storage", editor.tracking.problem)
        assertEquals(before, editor.draft)
        assertEquals("alex@northwind.example", editor.from)
        assertFalse(editor.busy)
        it.tracking.failures.clear()
        editor.tracking.retry(); runCurrent()
        assertNull(editor.tracking.problem)
        // Only a person sends it.
        assertTrue(it.fake.operations("queue").isEmpty())
        editor.send { queued++ }; runCurrent()
        assertEquals(1, queued)
    }

    @Test fun anotherServiceIsNeverUsedUnseen() = runTest {
        val it = setup()
        it.tracking.connect("work")
        val editor = compose(it)
        val plain = compose(it)
        editor.tracking.requestReceipt(true); plain.tracking.trackImages(false); runCurrent()
        it.window().also { page -> runCurrent(); page.connect(OTHER, pixel = true) {} }; runCurrent()
        editor.send {}; runCurrent()
        assertTrue(it.fake.operations("queue").isEmpty())
        assertEquals("Not sent. The image service changed, so this message no longer has a tracked image.", it.notices.single().text)
        assertEquals(settings(OTHER, receipt = true), editor.tracking.shown)
        // It goes out as it is shown now.
        editor.send {}; runCurrent()
        assertEquals(FakeTracking.Saved(OTHER, receipt = true), it.captured(editor))
        // A message without an image loses nothing, so there is nothing to ask.
        plain.send {}; runCurrent()
        assertEquals(FakeTracking.Saved(OTHER), it.captured(plain))
        assertEquals(1, it.notices.size)
    }

    @Test fun choicesThatDidNotLoadKeepAMessageFromBeingSent() = runTest {
        val it = setup()
        // An engine without this command answers `invalid`. That must not read like a mistake in an address.
        for ((code, meaning) in listOf("storage" to "storage", "invalid" to "internal")) {
            it.tracking.failures["status"] = code
            val editor = compose(it)
            assertNull(editor.tracking.shown)
            assertFalse(editor.check())
            assertEquals("Delivery options did not load. ${MailError(meaning).description}", editor.tracking.trouble)
            it.tracking.failures.clear()
            editor.tracking.retry(); runCurrent()
            assertNull(editor.tracking.trouble)
            assertTrue(editor.check())
        }
    }

    @Test fun immediateSendAfterOptingOutCannotQueueAnEarlierChoice() = runTest {
        val io = DelayedIo()
        val it = Setup(TestHost(backgroundScope, io) { 0 }, sample = false)
        it.tracking.connect("work")
        val editor = compose(it)
        var writes = 0
        it.tracking.before = { action -> if (action == "choose" && ++writes > 1) throw MailError("storage") }
        io.holding = true
        editor.tracking.includeFooter(false); runCurrent()
        editor.tracking.trackImages(false)
        editor.send { fail("Queued stale delivery options") }; runCurrent()
        io.resume(); runCurrent()
        assertTrue(it.fake.operations("queue").isEmpty())
        assertTrue(it.notices.single().text.startsWith("Not sent. Delivery options not saved."))
        assertEquals(false, editor.tracking.shown?.pixel)
        assertEquals(false, editor.tracking.shown?.spokeFooter)
        it.tracking.before = {}
        editor.send {}; runCurrent()
        assertEquals(FakeTracking.Saved(SERVICE, pixel = false, spokeFooter = false), it.captured(editor))
        assertEquals(1, it.fake.operations("queue").size)
    }

    @Test fun closingWaitsForAReturnToOffAndReportsAFailedFinalWrite() = runTest {
        val io = DelayedIo()
        val it = Setup(TestHost(backgroundScope, io) { 0 }, sample = false)
        it.tracking.connect("work", pixel = false)
        val engine = it.host.engine
        val draft = engine.save(engine.compose("work", Mode.new).copy(subject = "Proofs", revision = 1))
        val editor = it.edit(draft); runCurrent()
        var writes = 0
        it.tracking.before = { action -> if (action == "choose" && ++writes > 1) throw MailError("storage") }
        io.holding = true
        editor.tracking.trackImages(true); runCurrent()
        editor.tracking.trackImages(false); runCurrent()
        var closed = false
        editor.close { closed = true }; runCurrent()
        assertFalse("The initial off value is no longer proof that the draft is saved", closed)
        io.step(); runCurrent()
        assertEquals(SERVICE, it.tracking.choices.getValue("work" to draft.id).imageOrigin)
        assertFalse(closed)
        io.resume(); runCurrent()
        assertFalse(closed)
        assertTrue(editor.unsaved)
        assertEquals("storage", editor.tracking.problem)
        assertEquals(false, editor.tracking.shown?.pixel)
        assertTrue(it.fake.operations("queue").isEmpty())
        it.tracking.before = {}
        editor.unsaved = false // Keep editing, then try again.
        editor.close { closed = true }; runCurrent()
        assertTrue(closed)
        val reopened = it.edit(engine.openDraft("work", draft.id)); runCurrent()
        assertEquals(false, reopened.tracking.shown?.pixel)
        assertEquals("Proofs", reopened.draft.subject)
    }

    @Test fun closingAsksFirstWhenAChoiceIsNotStored() = runTest {
        val it = setup()
        val editor = compose(it)
        it.tracking.failures["choose"] = "storage"
        editor.tracking.requestReceipt(true); runCurrent()
        assertEquals("storage", editor.tracking.problem)
        var closed = false
        editor.close { closed = true }; runCurrent()
        assertTrue(editor.unsaved && !closed)
        // The text itself is safe.
        assertNull(editor.problem)
        assertEquals("Are these final?", it.fake.drafts.getValue(editor.draft.id).body)
        it.tracking.failures.clear()
        editor.close { closed = true }; runCurrent()
        assertTrue(closed)
        assertEquals(FakeTracking.Choice(receipt = true), it.tracking.choices["work" to editor.draft.id])
    }

    @Test fun copyAndUndoKeepWhatAMessageAsksFor() = runTest {
        val it = setup()
        it.tracking.connect("work")
        val vm = Mailbox(it.host, it.host.engine, it.host.scope, Settings(sample = true), it.fake.accounts.toList()) {}
        vm.compose("work", Mode.new); runCurrent()
        val original = vm.editor!!
        original.edit { copy(to = "maya@paper.example", subject = "Proofs", body = "Are these final?") }
        original.tracking.trackImages(false); original.tracking.requestReceipt(true); original.tracking.includeFooter(false); runCurrent()
        // Someone changed the draft in another window.
        it.fake.drafts[original.draft.id] = original.draft.copy(body = "Other", revision = 9)
        vm.copyDraft(); runCurrent()
        val copy = vm.editor!!
        assertNotEquals(original.draft.id, copy.draft.id)
        assertEquals(copy.draft, it.fake.drafts[copy.draft.id])
        assertEquals("Other", it.fake.drafts[original.draft.id]?.body)
        assertEquals(1, it.fake.operations("recoverDraft").size)
        assertEquals(1, it.fake.operations("compose").size)
        assertTrue(it.fake.operations("save").isEmpty())
        assertEquals("Are these final?", copy.draft.body)
        val choice = settings(receipt = true).copy(spokeFooter = false)
        assertEquals(choice, copy.tracking.shown)
        assertEquals(FakeTracking.Choice(receipt = true, spokeFooter = false), it.tracking.choices["work" to copy.draft.id])
        vm.send(); runCurrent()
        assertNull(vm.editor)
        assertEquals(false, it.captured(copy)?.spokeFooter)
        assertEquals(JsonPrimitive(1L), it.fake.operations("queue").single()["expectedRevision"])
        vm.notice!!.perform(); runCurrent()
        assertEquals(copy.draft.id, vm.editor!!.draft.id)
        assertEquals(choice, vm.editor!!.tracking.shown)
    }

    // History

    @Test fun openingTheHistoryContactsNoService() = runTest {
        val it = setup(sample = false)
        it.tracking.images["work"] = listOf(it.tracking.image("b", load = NOW - 60), it.tracking.image("a", state = ImageState.unavailable))
        it.tracking.service = { error("contacted") }
        val page = it.window(); runCurrent()
        assertEquals(listOf("b", "a"), page.images!!.map { image -> image.eventId })
        advanceTimeBy(3_600_000); runCurrent()
        assertEquals(setOf("status", "events"), it.order().toSet())
    }

    @Test fun onlyTheLocalResultNamesTheCopyWhenCheckingOrStoppingAnImage() = runTest {
        val it = setup(sample = false)
        val first = it.tracking.image("a", "Proofs").copy(recipient = "jo@paper.example")
        val second = it.tracking.image("b", "Proofs").copy(recipient = "maya@paper.example")
        val group = it.tracking.image("c", "Proofs")
        it.tracking.images["work"] = listOf(first, second, group)
        val page = it.window(); runCurrent()
        assertEquals(listOf(first, second, group), page.images)
        it.tracking.service = { image -> image.copy(firstLoadAt = NOW - 30) }
        page.check(second); runCurrent()
        assertEquals(listOf(first, second.copy(firstLoadAt = NOW - 30), group), page.images)
        page.stop(first); runCurrent()
        assertEquals(listOf(first.copy(state = ImageState.revoked), second.copy(firstLoadAt = NOW - 30), group), page.images)
        for ((action, id) in listOf("refresh" to "b", "revoke" to "a")) {
            val request = it.calls(action).single()
            assertEquals(JsonPrimitive(id), request["eventId"])
            assertEquals(setOf("op", "accountId", "action", "eventId", "origin"), request.keys)
            assertFalse(request.toString().contains("@"))
        }
    }

    @Test fun confirmedStopFollowsTheActivatedCopyAndPreservesOtherFeedback() = runTest {
        val it = setup(sample = false)
        val first = it.tracking.image("a", "Proofs", ImageState.reserved).copy(recipient = "may@paper.example")
        val other = it.tracking.image("b", "Proofs").copy(recipient = "lee@paper.example")
        it.tracking.images["work"] = listOf(first, other)
        val page = it.window(); runCurrent()
        page.check(other); runCurrent()
        it.tracking.service = { throw MailError("offline") }
        page.check(other); runCurrent()
        val failure = page.failures.getValue("b")
        val checked = page.checked.getValue("b")
        val active = first.copy(state = ImageState.active)
        it.tracking.images["work"] = listOf(other, active)
        page.load(); runCurrent()
        it.tracking.service = { image -> image }
        page.stop(first); runCurrent()
        val request = it.calls("revoke").single()
        assertEquals(JsonPrimitive("work"), request["accountId"])
        assertEquals(JsonPrimitive("a"), request["eventId"])
        assertEquals(JsonPrimitive(first.origin), request["origin"])
        assertEquals(listOf(other, active.copy(state = ImageState.revoked)), page.images)
        assertSame(failure, page.failures["b"])
        assertEquals(checked, page.checked["b"])
    }

    @Test fun confirmedStopSurvivesALoadWhileQueuedButCheckRequiresTheExactRow() = runTest {
        // Let the window reload while the app's request is still queued.
        val requests = DelayedIo()
        val it = Setup(TestHost(backgroundScope + requests, DelayedIo()) { 0 }, sample = false)
        val first = it.tracking.image("a", "Proofs").copy(recipientCount = 2)
        val loaded = first.copy(firstLoadAt = NOW - 5)
        val page = it.window(backgroundScope); runCurrent()
        for (stop in listOf(false, true)) {
            it.tracking.images["work"] = listOf(first)
            page.load(); runCurrent()
            requests.holding = true
            if (stop) page.stop(first) else page.check(first)
            it.tracking.images["work"] = listOf(loaded)
            page.load(); runCurrent()
            assertEquals(loaded, page.images!!.single())
            assertEquals(stop, page.asking?.stop)
            assertTrue(it.calls("revoke").isEmpty())
            requests.resume(); runCurrent()
            assertNull(page.asking)
            if (!stop) {
                requests.holding = true
                page.check(first)
                assertNull(page.asking)
                requests.resume(); runCurrent()
                assertTrue(it.calls("refresh").isEmpty())
                assertNull(page.missedStop)
            }
        }
        assertEquals(JsonPrimitive("a"), it.calls("revoke").single()["eventId"])
        assertEquals(first.copy(state = ImageState.revoked), page.images!!.single())
    }

    @Test fun confirmedStopStillAppliesToAnImageReportedMissingByTheService() = runTest {
        val it = setup(sample = false)
        val first = it.tracking.image("a", "Proofs", load = NOW - 30)
        it.tracking.images["work"] = listOf(first)
        val page = it.window(); runCurrent()
        it.tracking.images["work"] = listOf(first.copy(state = ImageState.missing))
        page.load(); runCurrent()
        page.stop(first); runCurrent()
        assertEquals(JsonPrimitive("a"), it.calls("revoke").single()["eventId"])
        assertEquals(first.copy(state = ImageState.revoked, firstLoadAt = null), page.images!!.single())
    }

    @Test fun confirmedStopRejectsAbsentRevokedAndReplacedCopiesBeforeAndAfterQueueing() = runTest {
        val requests = DelayedIo()
        val it = Setup(TestHost(backgroundScope + requests, DelayedIo()) { 0 }, sample = false)
        val first = it.tracking.image("a", "Proofs").copy(recipient = "may@paper.example")
        val group = first.copy(recipient = null, recipientCount = 2)
        val page = it.window(backgroundScope); runCurrent()
        for ((original, current) in listOf(
            first to null,
            first to first.copy(state = ImageState.revoked),
            first to first.copy(eventId = "b"),
            first to first.copy(origin = OTHER),
            first to first.copy(recipient = "lee@paper.example"),
            group to group.copy(recipientCount = 3),
        )) {
            it.tracking.images["work"] = listOf(original)
            page.load(); runCurrent()
            requests.holding = true
            page.stop(original)
            it.tracking.images["work"] = listOfNotNull(current)
            page.load(); runCurrent()
            assertNotNull(page.asking)
            assertEquals(listOfNotNull(current), page.images)
            requests.resume(); runCurrent()
            assertNull(page.asking)
            val missed = original.takeUnless { current?.state == ImageState.revoked }
            assertEquals(missed, page.missedStop)
            page.dismissMissedStop(original)
            requests.holding = true
            page.stop(original)
            assertNull(page.asking)
            assertEquals(missed, page.missedStop)
            page.dismissMissedStop(original)
            requests.resume(); runCurrent()
            assertTrue("Unexpected revoke for $current", it.calls("revoke").isEmpty())
            assertEquals(listOfNotNull(current), page.images)
        }
    }

    @Test fun replacingACopyClearsItsRetryAndRejectsActionsFromTheOldRow() = runTest {
        val it = setup(sample = false)
        val first = it.tracking.image("a", "Proofs").copy(recipient = "may@paper.example")
        val replacement = first.copy(recipient = "lee@paper.example")
        it.tracking.images["work"] = listOf(first)
        val page = it.window(); runCurrent()
        page.check(first); runCurrent()
        it.tracking.service = { throw MailError("offline") }
        page.stop(first); runCurrent()
        val pending = page.images!!.single()
        assertEquals(ImageState.removing, pending.state)
        assertTrue(page.failures.getValue("a").stop)
        it.tracking.images["work"] = listOf(replacement)
        page.load(); runCurrent()
        it.tracking.service = { image -> image }
        page.stop(pending); runCurrent()
        page.check(first); runCurrent()
        assertEquals(listOf(replacement), page.images)
        assertEquals(1, it.calls("revoke").size)
        assertEquals(1, it.calls("refresh").size)
        assertTrue(page.failures.isEmpty())
        assertTrue(page.checked.isEmpty())
    }

    @Test fun failedCheckKeepsTheLastResultUntilOneIsAnswered() = runTest {
        val it = setup(sample = false)
        it.tracking.images["work"] = listOf(it.tracking.image("a"))
        it.tracking.service = { throw MailError("offline") }
        val page = it.window(); runCurrent()
        val before = page.images!!.single()
        page.check(before); page.check(before); runCurrent()
        assertEquals(listOf(before), page.images)
        assertEquals("offline" to false, page.failures.getValue("a").run { code to stop })
        assertNull(page.checked["a"])
        advanceTimeBy(600_000); runCurrent()
        assertEquals(1, it.calls("refresh").size)
        it.tracking.service = { image -> image.copy(firstLoadAt = NOW + 30) }
        page.check(before); runCurrent()
        assertEquals(NOW + 30, page.images!!.single().firstLoadAt)
        assertTrue(page.failures.isEmpty())
        assertEquals(it.host.now(), page.checked["a"])
        // The service lost it. The load that was recorded still happened.
        it.tracking.service = { image -> image.copy(state = ImageState.missing) }
        page.check(page.images!!.single()); runCurrent()
        assertEquals(ImageState.missing to NOW + 30, page.images!!.single().run { state to firstLoadAt })
    }

    @Test fun unconfirmedStopIsShownAndCanBeRepeated() = runTest {
        val it = setup(sample = false)
        it.tracking.images["work"] = listOf(it.tracking.image("a", load = NOW - 60))
        it.tracking.service = { throw MailError("offline") }
        val page = it.window(); runCurrent()
        page.stop(page.images!!.single()); runCurrent()
        // The engine remembers it, so another window would show the same.
        assertEquals(ImageState.removing, page.images!!.single().state)
        assertEquals("offline" to true, page.failures.getValue("a").run { code to stop })
        assertNull(page.missedStop)
        it.tracking.service = { image -> image }
        page.stop(page.images!!.single()); runCurrent()
        assertEquals(ImageState.revoked to null, page.images!!.single().run { state to firstLoadAt })
        assertTrue(page.failures.isEmpty())
        assertEquals(2, it.calls("revoke").size)
    }

    @Test fun checkShowsWhatBecameOfAnImageInAnotherWindow() = runTest {
        val it = setup(sample = false)
        it.tracking.images["work"] = listOf(it.tracking.image("a"), it.tracking.image("b"))
        val (first, second) = List(2) { _ -> it.window() }; runCurrent()
        it.tracking.service = { throw MailError("offline") }
        // Without an answer at first, so there is an explanation that is no longer true afterwards.
        second.check(second.images!!.first()); runCurrent()
        assertEquals(setOf("a"), second.failures.keys.toSet())
        first.stop(first.images!!.first()); runCurrent()
        second.check(second.images!!.first()); runCurrent()
        // Its deletion can still be repeated here.
        assertEquals(listOf(ImageState.removing, ImageState.active), second.images!!.map { image -> image.state })
        assertTrue(second.failures.isEmpty())
        // The other one has expired by now.
        it.tracking.images["work"] = it.tracking.images.getValue("work").take(1)
        second.stop(second.images!!.last()); runCurrent()
        assertEquals(listOf("a"), second.images!!.map { image -> image.eventId })
        assertTrue(second.failures.isEmpty())
        assertEquals("b", second.missedStop?.eventId)
    }

    @Test fun confirmedStopKeepsBothFailuresDuringASlowReloadUntilEachIsResolved() = runTest {
        val reloads = DelayedIo()
        val it = Setup(TestHost(backgroundScope, DelayedIo()) { 0 }, sample = false)
        val first = it.tracking.image("a", "Proofs").copy(recipient = "may@paper.example")
        val second = it.tracking.image("b", "Proofs").copy(recipient = "lee@paper.example")
        it.tracking.images["work"] = listOf(first, second)
        val page = it.window(backgroundScope + reloads); runCurrent()
        reloads.holding = true
        it.tracking.failures["revoke"] = "unavailable"
        page.stop(first); runCurrent()
        assertTrue(page.reading)
        page.stop(second); runCurrent()
        assertEquals(2, it.calls("revoke").size)
        assertNull(page.missedStop)
        // Both failed copies remain actionable, now on different pages.
        val sent = List(199) { i -> it.tracking.image("n$i") }
        it.tracking.images["work"] = sent.take(100) + first + sent.drop(100) + second
        reloads.resume(); runCurrent()
        assertFalse(page.reading)
        assertEquals(listOf(first, second), page.images!!.filter { row -> row.subject == "Proofs" })
        assertEquals(2, page.missedStopCount)
        assertEquals(first, page.missedStop)
        it.tracking.failures.clear()
        page.stop(second); runCurrent()
        assertEquals(ImageState.revoked, page.images!!.last().state)
        assertEquals(1, page.missedStopCount)
        assertEquals(first, page.missedStop)
        it.tracking.images["work"] = listOf(first.copy(state = ImageState.revoked))
        page.load(); runCurrent()
        assertNull(page.missedStop)
    }

    @Test fun offersWhatTheEngineAcceptsForEveryState() = runTest {
        val it = setup(sample = false)
        for (state in ImageState.entries) {
            val image = it.tracking.image("a", state = state)
            suspend fun accepted(request: suspend () -> TrackedImage): Boolean {
                it.tracking.images["work"] = listOf(image)
                return runCatching { request() }.isSuccess
            }
            assertEquals("check $state", accepted { it.client.check(it.account, image) }, state.canCheck)
            assertEquals("stop $state", accepted { it.client.stop(it.account, image) }, state.canStop)
        }
    }

    @Test fun sampleMailNeverLeadsToARequest() = runTest {
        val it = setup()
        it.tracking.connect("work")
        val image = it.tracking.image("a")
        it.tracking.images["work"] = listOf(image)
        val page = it.window(); runCurrent()
        page.check(image); runCurrent()
        assertEquals("denied", page.failures.getValue("a").code)
        page.stop(image); runCurrent()
        assertTrue(it.calls("refresh").isEmpty() && it.calls("revoke").isEmpty())
    }

    @Test fun confirmedStopKeepsTheQueuedCopyReachableAfterSeveralNewPages() = runTest {
        val requests = DelayedIo()
        val it = Setup(TestHost(backgroundScope + requests, DelayedIo()) { 0 }, sample = false)
        val first = it.tracking.image("a", "Proofs", sent = NOW - 200).copy(recipient = "may@paper.example")
        it.tracking.images["work"] = listOf(first)
        val page = it.window(backgroundScope); runCurrent()
        requests.holding = true
        page.stop(first)
        // A tie at the end of a page is not proof that we have passed the target.
        val sent = List(200) { i -> it.tracking.image("n$i", "Proofs", sent = NOW - i - 1) }
        it.tracking.images["work"] = sent + first.copy(firstLoadAt = NOW - 10)
        page.load(); runCurrent()
        assertEquals(first.eventId, page.images!!.last().eventId)
        assertEquals(listOf(null, null, 100, 200), it.calls("events").map { call -> call["offset"]?.jsonPrimitive?.int })
        assertTrue(it.calls("revoke").isEmpty())
        requests.resume(); runCurrent()
        assertEquals(JsonPrimitive("a"), it.calls("revoke").single()["eventId"])
        assertEquals(sent + first.copy(state = ImageState.revoked), page.images)
    }

    @Test fun confirmedStopBoundsLookupsAndNeverExpandsHistoryForALostTarget() = runTest {
        val it = setup(sample = false)
        val target = it.tracking.image("a", "Proofs", sent = NOW - 60).copy(recipient = "may@paper.example")
        val newer = List(1_200) { i -> it.tracking.image("n$i", "Proofs", sent = NOW) }
        val first = newer.take(100)
        val page = it.window(); runCurrent()
        fun reload(history: List<TrackedImage>, reads: Int) {
            val before = it.calls("events").size
            it.tracking.images["work"] = history
            page.load(); runCurrent()
            assertEquals(reads, it.calls("events").size - before)
            assertNull(page.unlisted)
        }
        fun lost(history: List<TrackedImage>, reads: Int) {
            reload(listOf(target), 1)
            page.reviewStop(target)
            assertEquals(target, page.confirming)
            reload(history, reads)
            assertNull(page.confirming)
            assertNull(page.missedStop)
            assertEquals(history.take(100), page.images)
            assertTrue(page.more)
            page.stop(target); runCurrent()
            assertEquals(target, page.missedStop)
            page.dismissMissedStop(target)
            assertTrue(it.calls("revoke").isEmpty())
            reload(newer, 1)
        }
        lost(first + first + newer, 2) // Repeated page
        lost(first + newer.drop(100).map { row -> row.copy(createdAt = NOW - 61) }, 2)
        lost(first + target.copy(recipient = "lee@paper.example") + newer.drop(100), 2)
        lost(newer, 11) // Even a continuing stream of newer messages has a limit.
        val expiring = target.copy(expiresAt = NOW + 1)
        reload(listOf(expiring), 1)
        page.reviewStop(expiring)
        advanceTimeBy(1_000)
        reload(newer + expiring, 1)
        assertNull(page.confirming)
        reload(listOf(target), 1)
        page.reviewStop(target)
        page.cancelStop()
        reload(newer + target, 1)
        assertNull(page.confirming)
        assertNull(page.missedStop)
    }

    @Test fun longHistoryGrowsByPagesWithoutRepeatingAnImage() = runTest {
        val it = setup(sample = false)
        it.tracking.images["work"] = List(230) { index -> it.tracking.image("i$index", sent = NOW - index) }
        val page = it.window(); runCurrent()
        assertEquals(100 to true, page.images!!.size to page.more)
        assertFalse("offset" in it.calls("events").single())
        // A message goes out between the two pages and moves the rest down by one.
        it.tracking.before = { action ->
            if (action == "events" && "offset" in it.calls("events").last()) {
                it.tracking.before = {}
                it.tracking.images["work"] = listOf(it.tracking.image("new", sent = NOW + 1)) + it.tracking.images.getValue("work")
            }
        }
        page.loadMore(); page.loadMore(); runCurrent()
        assertEquals(List(199) { index -> "i$index" }, page.images!!.map { image -> image.eventId })
        assertEquals(listOf(null, null, 100), it.calls("events").map { call -> call["offset"]?.jsonPrimitive?.int })

        it.tracking.failures["events"] = "storage"
        page.loadMore(); runCurrent()
        assertEquals("storage", page.unlisted)
        assertEquals(199 to true, page.images!!.size to page.more)
        it.tracking.failures.clear()
        page.load(); runCurrent()
        assertNull(page.unlisted)
        assertEquals(listOf("new", "i0"), page.images!!.take(2).map { image -> image.eventId })
        assertEquals(231 to false, page.images!!.size to page.more)
    }

    @Test fun removalNoticesActiveImagesHoweverOldTheyAre() = runTest {
        val it = setup(sample = false)
        val page = it.window()
        val stopped = List(100) { index -> it.tracking.image("i$index", state = ImageState.revoked) }
        it.tracking.images["work"] = stopped + it.tracking.image("old", state = ImageState.removing)
        assertTrue(page.anyLive())
        it.tracking.images["work"] = stopped + it.tracking.image("old", state = ImageState.unavailable)
        assertFalse(page.anyLive())
    }
}
