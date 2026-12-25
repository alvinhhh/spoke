package org.spoke.mail

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

private fun JsonObject.field(name: String) = getValue(name).jsonPrimitive.content
private val JsonObject.action get() = field("action")
private val approvedEndpoint = EndpointApproval(confirmCloud = true, confirmBilling = true)
private val incompleteApprovals = listOf(
    EndpointApproval(confirmCloud = false, confirmBilling = false),
    EndpointApproval(confirmCloud = true, confirmBilling = false),
    EndpointApproval(confirmCloud = false, confirmBilling = true),
)

/** A synthetic provider behind the same JSON boundary as JNI. No network or platform vault. */
private class EndpointBridge(private val fake: FakeEngine) : Bridge by fake {
    private val codec = Json { explicitNulls = false; encodeDefaults = true }
    val calls = mutableListOf<JsonObject>()
    val cancellations = mutableListOf<Long>()
    var during: (String) -> Unit = {}
    var generation = 1
    var incorrectDraft = false
    var sources = emptyList<EndpointSource>()
    var sourceIds: List<String>? = null
    var proposalIds: List<String>? = null
    var previewDraft: Draft? = null
    private val saved = mutableMapOf<String, EndpointStatus>()
    private val off = EndpointStatus(true, true, false, null, null, false)
    override fun cancel(handle: Long, requestId: Long) { cancellations += requestId }
    override fun call(handle: Long, requestId: Long, json: String): String {
        val input = Json.parseToJsonElement(json).jsonObject
        if (input.field("op") != "endpoint") return fake.call(handle, requestId, json)
        calls += input
        val id = input.field("accountId")
        val current = saved[id] ?: off
        fun draft() = codec.decodeFromJsonElement<Draft>(input.getValue("draft"))
        val data = when (input.action) {
            "status" -> codec.encodeToJsonElement(current)
            "inspect", "setup" -> {
                val inputRoute = codec.decodeFromJsonElement<Endpoint>(input.getValue("endpoint"))
                val endpoint = inputRoute.copy(baseUrl = inputRoute.baseUrl.ifEmpty { "https://${inputRoute.provider.name}.example/v1" })
                val name = "$generation-$id-${endpoint.provider.name}-${endpoint.baseUrl.hashCode()}"
                val route = EndpointStatus(true, true, input.action == "setup" || endpoint == current.endpoint, endpoint, name,
                    endpoint.baseUrl.startsWith("http://127.0.0.1"))
                if (input.action == "setup") saved[id] = route
                codec.encodeToJsonElement(route)
            }
            "disconnect" -> { saved.remove(id); codec.encodeToJsonElement(off) }
            "discover" -> buildJsonObject {
                put("endpointId", input.field("endpointId"))
                put("models", buildJsonArray { add("sample-model") })
            }
            "preview" -> {
                val owner = previewDraft ?: draft()
                codec.encodeToJsonElement(RequestPreview("ticket", NOW + 180, current.selected(), current.endpointId!!,
                    current.loopback, "System\ninstructions", "Writing prompt\nunchanged", sourceIds ?: sources.map { it.id },
                    0, 0, false, owner.accountId, owner.threadId, owner.id, sources))
            }
            "submit" -> buildJsonObject {
                val proposal = EndpointProposal("proposal", NOW + 900, "Proposed", "Proposed\n-- \nSample",
                    proposalIds ?: sources.map { it.id }, draft().revision, listOf(EndpointWarning("amount", "USD 10")))
                codec.encodeToJsonElement(proposal).jsonObject.forEach { (name, value) -> put(name, value) }
                // Response text cannot supply or replace the approved excerpts.
                put("sources", codec.encodeToJsonElement(sources))
            }
            "check" -> {
                val before = draft()
                codec.encodeToJsonElement(before.copy(body = (input["message"]?.jsonPrimitive?.content ?: "Proposed") + "\n-- \nSample",
                    to = if (incorrectDraft) "other@example.org" else before.to, revision = before.revision + 1))
            }
            "cancel" -> JsonNull
            else -> error(input.action)
        }
        during(input.action)
        return buildJsonObject { put("ok", true); put("data", data) }.toString()
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class EndpointTest {
    private class Fixture(scope: TestScope, threadId: String? = null) {
        val host = scope.testHost()
        val fake = host.fake.install()
        val bridge = EndpointBridge(fake)
        val keys = FakeLedger().passwords
        val engine = Engine(bridge, 1, StandardTestDispatcher(scope.testScheduler), keys)
        val client = checkNotNull(engine.endpoints)
        val account = fake.accounts.first { it.id == "work" }
        val draft = Draft("sample-draft", account.id, threadId, to = "fiction@example.org", subject = "Plans", body = "Original",
            attachments = listOf(Attachment("sample.txt", "text/plain", "YQ==")), revision = 5)
        val editor = Editor(host, engine, host.scope, account, draft) {}
        val calls get() = bridge.calls
        suspend fun configure(model: String = "example", key: String? = "test-key", target: Account = account,
                              endpoint: Endpoint = Endpoint(ModelProvider.openai, model)) =
            client.setup(target, client.status(target), client.inspect(target, endpoint), key, approvedEndpoint)
    }

    private suspend fun TestScope.preview(f: Fixture, task: WritingTask = WritingTask.translate): EndpointWriter {
        f.configure()
        f.editor.startWriting()
        val writer = checkNotNull(f.editor.writer)
        writer.task = task
        writer.instruction.setTextAndPlaceCursorAtEnd("French")
        writer.prepare()
        runCurrent()
        assertEquals(WriterStep.Preview, writer.step)
        return writer
    }

    private val correction = listOf(
        EndpointSource("first", true, "I have USD 600."),
        EndpointSource("second", false, "Correction: USD 650."),
    )

    @Test fun reviewUsesOnlyApprovedExcerptsAndRevokesThemWhenTheConversationChanges() = runTest {
        val f = Fixture(this, "thread")
        f.bridge.sources = correction
        val writer = preview(f, WritingTask.write)
        f.bridge.sources = listOf(correction.first(), EndpointSource("second", false, "Unapproved text"))
        writer.submit(approvedEndpoint); runCurrent()
        val reviewed = checkNotNull(writer.reviewPreview)
        assertEquals(listOf("I have USD 600.", "Correction: USD 650."), reviewed.sources.map { it.text })
        assertEquals(listOf(true, false), reviewed.sources.map { it.own })
        assertFalse("sources" in f.calls.single { it.action == "submit" })
        writer.message.setTextAndPlaceCursorAtEnd("Confirmed USD 650.")
        writer.changed(); runCurrent()
        assertNull(writer.reviewPreview)
        assertEquals("Confirmed USD 650.", writer.message.text.toString())
        writer.accept(); runCurrent()
        assertFalse(f.calls.any { it.action == "check" })
        assertEquals(f.draft, f.editor.draft)
    }

    @Test fun previewRejectsUnrelatedMissingDuplicateOrUnorderedSources() = runTest {
        val f = Fixture(this, "thread")
        f.configure()
        suspend fun rejected(task: WritingTask = WritingTask.write) {
            assertEquals("conflict", runCatching { f.client.preview(f.account, f.draft, task, "") }.exceptionOrNull()?.code)
        }
        f.bridge.sources = correction
        for (other in listOf(f.draft.copy(accountId = "other"), f.draft.copy(threadId = "other"),
            f.draft.copy(id = "other"))) {
            f.bridge.previewDraft = other
            rejected()
        }
        f.bridge.previewDraft = null
        rejected(WritingTask.shorten)
        f.bridge.sourceIds = listOf("second", "first")
        rejected()
        f.bridge.sourceIds = listOf("first", "second")
        f.bridge.sources = correction.take(1)
        rejected()
        f.bridge.sourceIds = null
        f.bridge.sources = listOf(correction.first(), correction.first())
        rejected()
        assertFalse(f.calls.any { it.action == "submit" })
    }

    @Test fun missingChangedOrReorderedProposalSourcesDiscardTheProposal() = runTest {
        for (ids in listOf(listOf("first"), listOf("first", "unknown"), listOf("second", "first"))) {
            val f = Fixture(this, "thread")
            f.bridge.sources = correction
            val writer = preview(f, WritingTask.write)
            f.bridge.proposalIds = ids
            writer.submit(approvedEndpoint); runCurrent()
            assertNull(writer.reviewPreview)
            assertNull(writer.proposal)
            assertNotNull(writer.problem)
            assertEquals("ticket", f.calls.single { it.action == "cancel" }.field("id"))
            assertEquals(f.draft, f.editor.draft)
        }
    }

    @Test fun dismissedReviewClearsSourcesAndCannotRequestACheck() = runTest {
        val f = Fixture(this, "thread")
        f.bridge.sources = correction
        val writer = preview(f, WritingTask.write)
        writer.submit(approvedEndpoint); runCurrent()
        assertNotNull(writer.reviewPreview)
        f.editor.stopWriting()
        writer.accept(); runCurrent()
        assertNull(writer.reviewPreview)
        assertFalse(f.calls.any { it.action == "check" })
        assertEquals(f.draft, f.editor.draft)
    }

    @Test fun setupAndDiscoveryAreSeparateAndOnlyNetworkActionsReceiveAKey() = runTest {
        val f = Fixture(this)
        val inspected = f.client.inspect(f.account, Endpoint(ModelProvider.openai, ""))
        assertEquals(listOf("sample-model"), f.client.discover(f.account, inspected, "test-key", approvedEndpoint))
        assertTrue(f.keys.ids().isEmpty())
        val writer = preview(f)
        assertEquals("System\ninstructions", writer.preview!!.instructions)
        assertEquals("Writing prompt\nunchanged", writer.preview!!.prompt)
        assertFalse(f.calls.any { it.action == "submit" })
        assertTrue(f.calls.filter { it.action in setOf("inspect", "setup") }.all { "baseUrl" !in it.getValue("endpoint").jsonObject })
        writer.submit(approvedEndpoint); writer.submit(approvedEndpoint); runCurrent()
        assertEquals(WriterStep.Review, writer.step)
        assertEquals("USD 10", writer.proposal!!.warnings.single().text)
        assertEquals(f.draft, f.editor.draft)
        assertEquals("translate", f.calls.single { it.action == "preview" }.field("task"))
        assertEquals("French", f.calls.single { it.action == "preview" }.field("instruction"))
        assertEquals(1, f.calls.count { it.action == "submit" })
        writer.message.setTextAndPlaceCursorAtEnd("Revised")
        writer.accept(); runCurrent()
        assertEquals(f.draft.copy(body = "Revised\n-- \nSample", revision = 6), f.editor.draft)
        assertEquals("Revised", f.calls.single { it.action == "check" }.field("message"))
        for (call in f.calls) {
            if (call.action in setOf("discover", "submit")) assertEquals("test-key", call.field("apiKey"))
            else assertFalse("apiKey" in call)
            if (call.action in setOf("setup", "discover", "submit")) {
                assertEquals(JsonPrimitive(true), call["confirmCloud"])
                assertEquals(JsonPrimitive(true), call["confirmBilling"])
            }
            if (call.action in setOf("preview", "submit", "check"))
                assertEquals("YQ==", call.getValue("draft").jsonObject.getValue("attachments").jsonArray.single().jsonObject.field("data"))
        }
        assertTrue(f.fake.operations("queue").isEmpty())
        assertTrue(f.fake.operations("save").isEmpty())
    }

    @Test fun realMailCannotOpenWriterOrUseTheEndpointApi() = runTest {
        val f = Fixture(this)
        val real = f.account.copy(sample = false)
        val editor = Editor(f.host, f.engine, f.host.scope, real, f.draft) {}
        editor.startWriting()
        assertNull(editor.writer)
        assertEquals("denied", runCatching { f.client.status(real) }.exceptionOrNull()?.code)
        assertTrue(f.calls.isEmpty())
    }

    @Test fun setupRejectsEachMissingApprovalBeforeChangingTheEndpointOrVault() = runTest {
        val f = Fixture(this)
        val previous = f.client.status(f.account)
        val candidate = f.client.inspect(f.account, Endpoint(ModelProvider.openai, "example"))
        val before = f.calls.toList()
        for (approval in incompleteApprovals) {
            assertEquals("denied", runCatching {
                f.client.setup(f.account, previous, candidate, "test-key", approval)
            }.exceptionOrNull()?.code)
            assertEquals(before, f.calls)
            assertTrue(f.keys.ids().isEmpty())
        }
    }

    @Test fun discoveryRejectsEachMissingApprovalBeforeReadingTheKeyOrCallingTheEngine() = runTest {
        val f = Fixture(this)
        val route = f.configure()
        f.keys.unreadable += f.keys.ids()
        val before = f.calls.toList()
        for (approval in incompleteApprovals) {
            assertEquals("denied", runCatching {
                f.client.discover(f.account, route, null, approval)
            }.exceptionOrNull()?.code)
            assertEquals(before, f.calls)
        }
    }

    @Test fun submissionRejectsEachMissingApprovalBeforeReadingTheKeyOrCallingTheEngine() = runTest {
        val f = Fixture(this)
        f.configure()
        val request = f.client.preview(f.account, f.draft, WritingTask.shorten, "")
        f.keys.unreadable += f.keys.ids()
        val before = f.calls.toList()
        for (approval in incompleteApprovals) {
            assertEquals("denied", runCatching {
                f.client.submit(f.account, request, f.draft, approval)
            }.exceptionOrNull()?.code)
            assertEquals(before, f.calls)
        }
    }

    @Test fun writerPassesEachMissingApprovalAndRequiresANewPreviewAfterDenial() = runTest {
        for (approval in incompleteApprovals) {
            val f = Fixture(this)
            val writer = preview(f)
            writer.submit(approval); runCurrent()
            assertFalse(f.calls.any { it.action == "submit" })
            assertEquals(WriterStep.Task, writer.step)
            assertNull(writer.preview)
            assertNotNull(writer.problem)
            writer.submit(approvedEndpoint); runCurrent()
            assertFalse(f.calls.any { it.action == "submit" })
        }
    }

    @Test fun endpointReplacementInvalidatesTheWriterPreviewBeforeSubmission() = runTest {
        val f = Fixture(this)
        val writer = preview(f)
        f.configure(model = "replacement", key = null)
        writer.submit(approvedEndpoint); runCurrent()
        assertFalse(f.calls.any { it.action == "submit" })
        assertEquals(WriterStep.Task, writer.step)
        assertNull(writer.preview)
        assertNotNull(writer.problem)
    }

    @Test fun modelReusesKeyButReplacementDisconnectAndRemovalRetireOnlyMatchingSecrets() = runTest {
        val f = Fixture(this)
        val other = f.fake.accounts.first { it.id != f.account.id }
        f.configure(key = "other-key", target = other)
        f.configure()
        val before = f.keys.secrets.toMap()
        f.configure(model = "new", key = null)
        assertEquals(before, f.keys.secrets)
        val replaced = f.configure(key = "replacement", endpoint = Endpoint(ModelProvider.anthropic, "other"))
        assertEquals(setOf("other-key", "replacement"), f.keys.secrets.values.toSet())
        f.client.disconnect(f.account, replaced)
        assertEquals(listOf("other-key"), f.keys.secrets.values.toList())
        f.engine.remove(other.id, true)
        assertTrue(f.keys.ids().isEmpty())
    }

    @Test fun staleGenerationAndChangedModelNeverReadOrTransmitTheOldKey() = runTest {
        val f = Fixture(this)
        val writer = preview(f)
        val prior = f.client.status(f.account)
        val candidate = f.client.inspect(f.account, prior.selected())
        f.bridge.generation++
        assertEquals("conflict", runCatching { f.client.setup(f.account, prior, candidate, null, approvedEndpoint) }.exceptionOrNull()?.code)
        f.configure(model = "new", key = "second")
        f.keys.unreadable += f.keys.ids()
        assertEquals("conflict", runCatching { f.client.submit(f.account, writer.preview!!, f.draft, approvedEndpoint) }.exceptionOrNull()?.code)
        assertFalse(f.calls.any { it.action == "submit" })
        f.keys.write("orphan", "old")
        f.client.reconcile()
        assertEquals(listOf("second"), f.keys.secrets.values.toList())
    }

    @Test fun loopbackUsesNoKeyAndStillRequiresBothApprovals() = runTest {
        val f = Fixture(this)
        val route = f.configure(key = null, endpoint = Endpoint(ModelProvider.openaiCompatible, "local", "http://127.0.0.1:1234/v1"))
        assertEquals(listOf("sample-model"), f.client.discover(f.account, route, null, approvedEndpoint))
        val preview = f.client.preview(f.account, f.draft, WritingTask.shorten, "")
        assertTrue(preview.loopback)
        f.client.submit(f.account, preview, f.draft, approvedEndpoint)
        for (call in f.calls.filter { it.action in setOf("setup", "discover", "submit") }) {
            assertFalse("apiKey" in call)
            assertEquals(JsonPrimitive(true), call["confirmCloud"])
            assertEquals(JsonPrimitive(true), call["confirmBilling"])
        }
    }

    @Test fun loopbackRejectsEachMissingApprovalForSetupDiscoveryAndSubmission() = runTest {
        val f = Fixture(this)
        val route = f.configure(key = null,
            endpoint = Endpoint(ModelProvider.openaiCompatible, "local", "http://127.0.0.1:1234/v1"))
        val request = f.client.preview(f.account, f.draft, WritingTask.shorten, "")
        val before = f.calls.toList()
        for (approval in incompleteApprovals) {
            assertEquals("denied", runCatching {
                f.client.setup(f.account, route, route, null, approval)
            }.exceptionOrNull()?.code)
            assertEquals("denied", runCatching {
                f.client.discover(f.account, route, null, approval)
            }.exceptionOrNull()?.code)
            assertEquals("denied", runCatching {
                f.client.submit(f.account, request, f.draft, approval)
            }.exceptionOrNull()?.code)
            assertEquals(before, f.calls)
            assertTrue(f.keys.ids().isEmpty())
        }
    }

    @Test fun editsDuringSubmissionCancelTheNativeCallAndDiscardLateResults() = runTest {
        val f = Fixture(this)
        val writer = preview(f)
        f.bridge.during = { if (it == "submit") f.editor.edit { copy(subject = "New subject") } }
        writer.submit(approvedEndpoint); runCurrent()
        assertTrue(f.bridge.cancellations.isNotEmpty())
        assertEquals("ticket", f.calls.single { it.action == "cancel" }.field("id"))
        assertEquals(WriterStep.Task, writer.step)
        assertNull(writer.proposal)
        assertEquals("New subject", f.editor.draft.subject)
        assertEquals("Original", f.editor.draft.body)
    }

    @Test fun expiredApprovalAndDismissedProposalCannotBeUsed() = runTest {
        val f = Fixture(this)
        val writer = preview(f)
        advanceTimeBy(180_001)
        writer.submit(approvedEndpoint); runCurrent()
        assertFalse(f.calls.any { it.action == "submit" })
        assertNotNull(writer.problem)
        assertEquals("ticket", f.calls.single { it.action == "cancel" }.field("id"))
    }

    @Test fun editsDuringCheckAndUnexpectedDraftFieldsCannotReplaceTheEditor() = runTest {
        for (racing in listOf(true, false)) {
            val f = Fixture(this)
            val writer = preview(f)
            writer.submit(approvedEndpoint); runCurrent()
            writer.message.setTextAndPlaceCursorAtEnd("Keep this suggestion")
            f.bridge.incorrectDraft = !racing
            f.bridge.during = { if (racing && it == "check") f.editor.edit { copy(body = "Newer") } }
            writer.accept(); runCurrent()
            assertEquals(if (racing) "Newer" else "Original", f.editor.draft.body)
            assertEquals("Keep this suggestion", writer.message.text.toString())
            assertNotNull(writer.problem)
            writer.accept(); runCurrent()
            assertEquals(1, f.calls.count { it.action == "check" })
            assertTrue(f.fake.operations("queue").isEmpty())
        }
    }
}
