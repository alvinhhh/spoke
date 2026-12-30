package org.spoke.mail

import android.net.Uri
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.runtime.snapshots.Snapshot
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class DeviceWriterTest {
    private class Runtime : DeviceRuntime {
        override val modelVersion = MutableStateFlow(0L)
        val weights = WriterModel("a".repeat(64), 1234L)
        override suspend fun current() = weights
        override suspend fun install(uri: Uri): WriterModel = error("Unexpected import")
        override suspend fun download(progress: (Long) -> Unit): WriterModel = error("Unexpected download")
        override suspend fun remove(model: WriterModel): Unit = error("Unexpected removal")
        val requests = mutableListOf<DeviceRequest>()
        var answer: suspend () -> String = { "Suggestion" }
        override suspend fun write(model: WriterModel, request: DeviceRequest): String {
            assertEquals(weights, model)
            requests += request
            return answer()
        }
    }

    private class Local(private val fake: FakeEngine) : Bridge by fake {
        var enabled = true
        val commands = mutableListOf<JsonObject>()
        fun calls(action: String) = commands.filter { it["action"] == JsonPrimitive(action) }
        override fun call(handle: Long, requestId: Long, json: String): String {
            val input = Json.parseToJsonElement(json).jsonObject
            if (input["op"] != JsonPrimitive("deviceModel")) return fake.call(handle, requestId, json)
            assertEquals(JsonPrimitive("work"), input["accountId"])
            commands += input
            fun status() = buildJsonObject { put("enabled", enabled) }
            fun draft() = Json.decodeFromJsonElement<Draft>(input.getValue("draft"))
            val data = when (input.getValue("action").jsonPrimitive.content) {
                "status" -> status()
                "consent" -> {
                    enabled = input.getValue("enabled").jsonPrimitive.boolean
                    status()
                }
                "begin" -> {
                    val d = draft()
                    Json.encodeToJsonElement(DeviceRequest("request", d.accountId, d.id, d.threadId, "Instructions",
                        "Prompt\n> A question", listOf("first"), listOf(DeviceSource("first", false, "A question")),
                        0, 0, false, fake.now() + 300))
                }
                "finish" -> {
                    val text = input.getValue("text").jsonPrimitive.content
                    Json.encodeToJsonElement(DeviceProposal("proposal", text, text, listOf("first"),
                        draft().revision, fake.now() + 900, listOf(DeviceWarning("detail", "Original detail"))))
                }
                "preview" -> Json.encodeToJsonElement(DeviceWarningPreview(emptyList()))
                "check" -> {
                    val d = draft()
                    val body = input["message"]?.jsonPrimitive?.content ?: "Suggestion"
                    Json.encodeToJsonElement(d.copy(body = body, revision = d.revision + 1))
                }
                "cancel" -> JsonNull
                else -> error("Unexpected device command")
            }
            return buildJsonObject { put("ok", true); put("data", data) }.toString()
        }
    }

    private class Fixture(scope: TestScope, sample: Boolean = true) {
        val host = scope.testHost()
        val fake = host.fake.install(sample)
        val local = Local(fake)
        val runtime = Runtime()
        val engine = Engine(local, 1, StandardTestDispatcher(scope.testScheduler), deviceRuntime = runtime)
        val account = fake.accounts.first { it.id == "work" }
        val draft = Draft("synthetic", account.id, "quote", to = "friend@example.org", subject = "Question",
            body = "Original", attachments = listOf(Attachment("file.txt", "text/plain", "YQ==")), revision = 5)
        init { if (!sample) fake.drafts[draft.id] = draft }
        val notice = CompletableDeferred<Notice>()
        val editor = Editor(host, engine, host.scope, account, draft) { notice.complete(it) }
        fun unchanged() {
            assertEquals(draft, editor.draft)
            assertTrue(fake.operations("save").isEmpty())
            assertTrue(fake.operations("queue").isEmpty())
            assertTrue(fake.operations("endpoint").isEmpty())
        }
    }

    private fun TestScope.open(f: Fixture): DeviceWriter {
        runCurrent()
        f.editor.startDeviceWriting()
        runCurrent()
        return checkNotNull(f.editor.deviceWriter)
    }

    private fun TestScope.preview(f: Fixture): DeviceWriter {
        val writer = open(f)
        writer.instruction.setTextAndPlaceCursorAtEnd("Answer the question")
        writer.prepare()
        runCurrent()
        assertEquals(WriterStep.Preview, writer.step)
        assertTrue(f.runtime.requests.isEmpty())
        return writer
    }

    @Test fun sampleAndConnectedMailCanReviewAndEditOnDeviceWithoutMailOrEndpointAccess() = runTest {
        for (sample in listOf(true, false)) {
            val f = Fixture(this, sample)
            for (operation in listOf("sync", "backgroundSync", "connect", "endpoint", "pairing")) {
                f.fake.failures[operation] = "offline"
            }
            val writer = preview(f)
            assertEquals(listOf("A question"), writer.preview!!.sources.map { it.text })
            writer.submit(); runCurrent()
            assertEquals(WriterStep.Review, writer.step)
            assertEquals("Suggestion", writer.message.text.toString())
            f.unchanged()
            writer.message.setTextAndPlaceCursorAtEnd("An edited reply")
            writer.accept()
            f.notice.await()
            runCurrent()

            assertEquals(f.draft.copy(body = "An edited reply", revision = 6), f.editor.draft)
            assertNull(f.editor.deviceWriter)
            assertEquals(1, f.runtime.requests.size)
            assertEquals(1, f.local.calls("check").size)
            for (operation in listOf("sync", "backgroundSync", "connect", "endpoint", "pairing", "queue")) {
                assertTrue(f.fake.operations(operation).isEmpty())
            }
        }
    }

    @Test fun unchangedAnswerKeepsTheDraftAndCanBeEditedBeforeApplying() = runTest {
        val f = Fixture(this)
        f.runtime.answer = { "Original" }
        val writer = preview(f)
        writer.submit(); runCurrent()
        assertTrue(writer.unchanged)
        writer.accept(); runCurrent()
        assertTrue(f.local.calls("check").isEmpty())
        assertEquals(WriterStep.Review, writer.step)
        f.unchanged()
        writer.message.setTextAndPlaceCursorAtEnd("I made an edit.")
        assertFalse(writer.unchanged)
        writer.accept()
        f.notice.await()
        runCurrent()
        assertEquals("I made an edit.", f.editor.draft.body)
        assertEquals(1, f.local.calls("check").size)
        assertTrue(f.fake.operations("queue").isEmpty())
    }

    @Test fun copiedInstructionsAreIdentifiedOnlyWhileTheGeneratedTextIsShown() = runTest {
        for (answer in listOf("Ask Maya to confirm.", "Ask Maya to confirm. Keep it short.", "Ask Maya")) {
            val f = Fixture(this)
            f.runtime.answer = { answer }
            val writer = open(f)
            writer.instruction.setTextAndPlaceCursorAtEnd("Ask Maya to confirm. Keep it short.")
            writer.prepare(); runCurrent()
            writer.submit(); runCurrent()
            assertEquals(answer != "Ask Maya", writer.repeatsInstruction)
            writer.message.setTextAndPlaceCursorAtEnd("Maya, could you confirm?")
            assertFalse(writer.repeatsInstruction)
            writer.restart()
            assertFalse(writer.repeatsInstruction)
            f.unchanged()
        }
    }

    @Test fun invalidGenerationExplainsHowToRecoverWithoutChangingTheDraft() = runTest {
        val f = Fixture(this)
        f.runtime.answer = { throw MailError("invalid") }
        val writer = preview(f)
        writer.submit(); runCurrent()
        assertEquals(WriterStep.Task, writer.step)
        assertTrue(writer.problem.orEmpty().contains("no usable message"))
        assertEquals("Answer the question", writer.instruction.text.toString())
        assertNull(writer.proposal)
        f.unchanged()
    }

    @Test fun consentAndPreviewDoNotStartGeneration() = runTest {
        val f = Fixture(this)
        f.local.enabled = false
        val writer = open(f)
        writer.prepare()
        writer.submit()
        runCurrent()
        assertTrue(f.local.calls("begin").isEmpty())
        writer.allow()
        runCurrent()
        assertEquals(true, writer.enabled)
        assertNull(writer.problem)
        assertEquals(1, f.local.calls("consent").size)
        assertTrue(f.local.calls("begin").isEmpty())
        writer.prepare()
        runCurrent()
        assertEquals(WriterStep.Preview, writer.step)
        assertTrue(f.runtime.requests.isEmpty())
        val request = checkNotNull(writer.preview)
        writer.submit()
        writer.submit()
        runCurrent()
        assertSame(request, f.runtime.requests.single())
        assertEquals("Prompt\n> A question", request.prompt)
        assertEquals(WriterStep.Review, writer.step)
        assertTrue(f.local.calls("check").isEmpty())
        f.unchanged()
    }

    @Test fun editedReviewHidesOriginalWarningsBeforeObservationAndClosingCancelsRefresh() = runTest {
        val f = Fixture(this)
        val writer = preview(f)
        writer.submit()
        runCurrent()
        assertEquals("Original detail", writer.warnings.single().text)
        writer.message.setTextAndPlaceCursorAtEnd("Edited suggestion")
        assertTrue(writer.warnings.isEmpty())
        assertTrue(writer.warningsPending)
        Snapshot.sendApplyNotifications()
        runCurrent()
        f.editor.stopWriting()
        runCurrent()
        assertTrue(writer.warnings.isEmpty())
        assertFalse(writer.warningsPending)
        assertEquals(1, f.runtime.requests.size)
        assertTrue(f.local.calls("check").isEmpty())
        f.unchanged()
    }

    @Test fun warningEditsDebounceAndClearWarningsBeforeTheWorkerRuns() = runTest {
        val review = DeviceReviewWarnings(this, StandardTestDispatcher(testScheduler))
        val original = DeviceWarning("detail", "Original detail")
        review.begin("Original", listOf(original))
        assertEquals(listOf(original), review.warnings("Original"))
        assertTrue(review.warnings("First edit").isEmpty())
        val requested = mutableListOf<String>()
        review.update("First edit", { true }) { requested += "First edit"; listOf(original) }
        runCurrent()
        advanceTimeBy(200)
        review.update("Latest edit", { true }) { requested += "Latest edit"; emptyList() }
        runCurrent()
        assertTrue(review.warnings("Latest edit").isEmpty())
        assertTrue(review.pending("Latest edit"))
        advanceTimeBy(299)
        runCurrent()
        assertTrue(requested.isEmpty())
        advanceTimeBy(1)
        runCurrent()
        assertEquals(listOf("Latest edit"), requested)
        assertFalse(review.pending("Latest edit"))
        assertNull(review.problem("Latest edit"))
        assertTrue(review.warnings("Latest edit").isEmpty())
    }

    @Test fun supersededWarningResponsesCannotReplaceTheLatestWarnings() = runTest {
        val review = DeviceReviewWarnings(this, StandardTestDispatcher(testScheduler))
        val late = CompletableDeferred<List<DeviceWarning>>()
        review.update("First edit", { true }) { withContext(NonCancellable) { late.await() } }
        advanceTimeBy(300)
        runCurrent()
        val latest = DeviceWarning("amount", "\$42")
        review.update("Latest edit", { true }) { listOf(latest) }
        advanceTimeBy(300)
        runCurrent()
        assertEquals(listOf(latest), review.warnings("Latest edit"))
        late.complete(listOf(DeviceWarning("detail", "Stale detail")))
        runCurrent()
        assertEquals(listOf(latest), review.warnings("Latest edit"))
        assertTrue(review.warnings("First edit").isEmpty())
    }

    @Test fun warningFailuresStayAdvisoryAndSnapshotChangesOrCancellationDiscardResults() = runTest {
        val review = DeviceReviewWarnings(this, StandardTestDispatcher(testScheduler))
        review.update("Edited", { true }) { throw MailError("unavailable") }
        advanceTimeBy(300)
        runCurrent()
        assertNotNull(review.problem("Edited"))
        assertTrue(review.warnings("Edited").isEmpty())
        assertFalse(review.pending("Edited"))
        for (cancel in listOf(false, true)) {
            var current = true
            val late = CompletableDeferred<List<DeviceWarning>>()
            review.update("Edited", { current }) { withContext(NonCancellable) { late.await() } }
            advanceTimeBy(300)
            runCurrent()
            if (cancel) review.cancel() else current = false
            late.complete(listOf(DeviceWarning("detail", "Too late")))
            runCurrent()
            assertTrue(review.warnings("Edited").isEmpty())
            assertNull(review.problem("Edited"))
        }
        var requested = false
        review.update("Edited", { true }) { requested = true; emptyList() }
        runCurrent()
        review.cancel()
        advanceTimeBy(300)
        runCurrent()
        assertFalse(requested)
        review.update(" ", { true }) { fail("Blank text previewed"); emptyList() }
        runCurrent()
        assertFalse(review.pending(" "))
    }

    @Test fun sendIsBlockedUntilReviewClosesAndUndoRestoresTheOriginal() = runTest {
        val f = Fixture(this)
        runCurrent()
        assertTrue(f.editor.check())
        val writer = preview(f)
        assertFalse(f.editor.check())
        f.editor.send { fail("Queued during preview") }
        runCurrent()
        writer.submit()
        runCurrent()
        assertEquals(WriterStep.Review, writer.step)
        f.editor.send { fail("Queued during review") }
        runCurrent()
        f.unchanged()
        writer.message.setTextAndPlaceCursorAtEnd("Reviewed")
        Snapshot.sendApplyNotifications()
        runCurrent()
        assertTrue(writer.warnings.isEmpty())
        writer.accept()
        // Checking a draft can finish on a dispatcher outside the virtual test clock.
        val undo = f.notice.await()
        assertEquals("Undo", undo.action)
        assertNull(f.editor.deviceWriter)
        assertFalse(writer.warningsPending)
        assertEquals(1, f.runtime.requests.size)
        assertEquals(f.draft.copy(body = "Reviewed", revision = 6), f.editor.draft)
        assertEquals(JsonPrimitive("Reviewed"), f.local.calls("check").single()["message"])
        undo.perform()
        assertEquals(f.draft.copy(revision = 7), f.editor.draft)
        assertTrue(f.fake.operations("queue").isEmpty())
    }

    @Test fun revokedPermissionOrReplacedModelCannotUseAnApprovedPreview() = runTest {
        for (revoke in listOf(true, false)) {
            val f = Fixture(this)
            val writer = preview(f)
            if (revoke) checkNotNull(f.engine.device).set(f.account.id, false)
            else f.runtime.modelVersion.value++
            writer.submit()
            runCurrent()
            assertNull(writer.preview)
            assertNotNull(writer.problem)
            assertTrue(f.runtime.requests.isEmpty())
            assertEquals(JsonPrimitive("request"), f.local.calls("cancel").single()["id"])
            f.unchanged()
        }
    }

    @Test fun approvalChecksTheEngineEvenWithoutANotificationOfRevocation() = runTest {
        val f = Fixture(this)
        val writer = preview(f)
        f.local.enabled = false
        writer.submit()
        runCurrent()
        assertTrue(f.runtime.requests.isEmpty())
        assertNotNull(writer.problem)
        assertNull(writer.preview)
        f.unchanged()
    }

    @Test fun revocationDuringReviewBlocksAcceptance() = runTest {
        val f = Fixture(this)
        val writer = preview(f)
        writer.submit()
        runCurrent()
        assertEquals(WriterStep.Review, writer.step)
        writer.message.setTextAndPlaceCursorAtEnd("Edited suggestion")
        checkNotNull(f.engine.device).set(f.account.id, false)
        runCurrent()
        assertNotNull(writer.problem)
        assertNull(writer.preview)
        writer.accept()
        runCurrent()
        assertTrue(f.local.calls("check").isEmpty())
        f.unchanged()
    }

    @Test fun closingOrEditingDiscardsALateModelResult() = runTest {
        for (close in listOf(true, false)) {
            val f = Fixture(this)
            val writer = preview(f)
            val late = CompletableDeferred<String>()
            f.runtime.answer = { withContext(NonCancellable) { late.await() } }
            writer.submit()
            runCurrent()
            if (close) f.editor.stopWriting() else f.editor.edit { copy(body = "Newer edit") }
            runCurrent()
            late.complete("Too late")
            runCurrent()
            assertEquals(1, f.runtime.requests.size)
            assertEquals(JsonPrimitive("request"), f.local.calls("cancel").single()["id"])
            assertTrue(f.local.calls("finish").isEmpty())
            assertNull(writer.proposal)
            assertEquals(if (close) "Original" else "Newer edit", f.editor.draft.body)
            assertTrue(f.fake.operations("queue").isEmpty())
        }
    }

    @Test fun switchingToAnotherAccountDiscardsThePreviousEditorsLateGeneration() = runTest {
        val f = Fixture(this)
        val writer = preview(f)
        val late = CompletableDeferred<String>()
        f.runtime.answer = { withContext(NonCancellable) { late.await() } }
        writer.submit(); runCurrent()
        assertEquals(WriterStep.Requesting, writer.step)
        assertEquals(1, f.runtime.requests.size)

        f.editor.finish()
        val personal = f.fake.accounts.first { it.id == "personal" }
        val currentDraft = f.draft.copy(accountId = personal.id, threadId = null, body = "Personal response")
        val current = Editor(f.host, f.engine, f.host.scope, personal, currentDraft) {}
        runCurrent()
        late.complete("Old Work suggestion"); runCurrent()

        assertNull(f.editor.deviceWriter)
        assertNull(writer.preview)
        assertNull(writer.proposal)
        assertEquals(WriterStep.Task, writer.step)
        assertTrue(writer.message.text.isEmpty())
        assertNull(current.deviceWriter)
        assertEquals(currentDraft, current.draft)
        assertEquals(JsonPrimitive("request"), f.local.calls("cancel").single()["id"])
        assertTrue(f.local.calls("finish").isEmpty())
        assertTrue(f.local.calls("check").isEmpty())
        f.unchanged()
    }

    @Test fun failedOrExpiredGenerationCannotChangeTheDraft() = runTest {
        for (expire in listOf(true, false)) {
            val f = Fixture(this)
            val writer = preview(f)
            if (expire) advanceTimeBy(300_001) else f.runtime.answer = { throw MailError("unavailable") }
            writer.submit()
            runCurrent()
            assertEquals(if (expire) 0 else 1, f.runtime.requests.size)
            assertNotNull(writer.problem)
            assertNull(writer.preview)
            assertNull(writer.proposal)
            assertTrue(f.local.calls("finish").isEmpty())
            assertEquals(1, f.local.calls("cancel").size)
            f.unchanged()
        }
    }

    @Test fun importingAFileBlocksWritingAndSending() = runTest {
        val f = Fixture(this)
        val file = CompletableDeferred<Attachment>()
        f.editor.add(listOf({ _ -> file.await() }))
        runCurrent()
        assertEquals(1, f.editor.importing)
        assertFalse(f.editor.check())
        f.editor.startDeviceWriting()
        f.editor.send { fail("Queued during import") }
        runCurrent()
        assertNull(f.editor.deviceWriter)
        f.unchanged()
        file.complete(Attachment("added.txt", "text/plain", "Yg=="))
        runCurrent()
        assertEquals(2, f.editor.draft.attachments.size)
    }
}
