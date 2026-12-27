package org.spoke.mail

import android.net.Uri
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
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
                        draft().revision, fake.now() + 900, emptyList()))
                }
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

    private class Fixture(scope: TestScope) {
        val host = scope.testHost()
        val fake = host.fake.install()
        val local = Local(fake)
        val runtime = Runtime()
        val engine = Engine(local, 1, StandardTestDispatcher(scope.testScheduler), deviceRuntime = runtime)
        val account = fake.accounts.first { it.id == "work" }
        val draft = Draft("synthetic", account.id, "quote", to = "friend@example.org", subject = "Question",
            body = "Original", attachments = listOf(Attachment("file.txt", "text/plain", "YQ==")), revision = 5)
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
        writer.accept()
        // Checking a draft can finish on a dispatcher outside the virtual test clock.
        val undo = f.notice.await()
        assertEquals("Undo", undo.action)
        assertNull(f.editor.deviceWriter)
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
