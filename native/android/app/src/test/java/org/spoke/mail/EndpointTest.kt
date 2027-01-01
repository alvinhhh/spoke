package org.spoke.mail

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

private fun JsonObject.field(name: String) = getValue(name).jsonPrimitive.content
private val JsonObject.action get() = field("action")
private val approvedEndpoint = EndpointApproval(confirmCloud = true, confirmBilling = true)
private val localEndpoint = Endpoint(ModelProvider.openaiCompatible, "local", "http://127.0.0.1:1234/v1")
private val cloudMailboxes = listOf(Provider.graph, Provider.imap, Provider.pop3)
private val remoteEndpoint = Endpoint(ModelProvider.openaiCompatible, "text", "https://models.example/v1")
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
    val saved = mutableMapOf<String, EndpointStatus>()
    var adjust: (EndpointStatus) -> EndpointStatus = { it }
    var models = listOf("sample-model")
    override fun cancel(handle: Long, requestId: Long) { cancellations += requestId }
    override fun call(handle: Long, requestId: Long, json: String): String {
        val input = Json.parseToJsonElement(json).jsonObject
        if (input.field("op") != "endpoint") return fake.call(handle, requestId, json)
        calls += input
        val id = input.field("accountId")
        val account = fake.accounts.single { it.id == id }
        val gmail = !account.sample && account.provider == Provider.gmail
        val off = EndpointStatus(true, account.sample, false, loopback = false, localOnly = false, gmailDirectOnly = gmail)
        val current = saved[id] ?: off
        fun draft() = codec.decodeFromJsonElement<Draft>(input.getValue("draft"))
        val data = when (input.action) {
            "status" -> codec.encodeToJsonElement(adjust(current))
            "inspect", "setup" -> {
                val inputRoute = codec.decodeFromJsonElement<Endpoint>(input.getValue("endpoint"))
                val base = inputRoute.baseUrl.replace(Regex("(?i)^(https?://)localhost(?=[:/]|$)")) {
                    it.groupValues[1] + "127.0.0.1"
                }
                val endpoint = inputRoute.copy(baseUrl = base.ifEmpty {
                    when (inputRoute.provider) {
                        ModelProvider.openai -> if (gmail) "https://api.openai.com/v1" else "https://openai.example/v1"
                        ModelProvider.anthropic -> if (gmail) "https://api.anthropic.com/v1" else "https://anthropic.example/v1"
                        ModelProvider.ollama -> "http://127.0.0.1:11434/v1"
                        ModelProvider.lmStudio -> "http://127.0.0.1:1234/v1"
                        else -> "https://${inputRoute.provider.name}.example/v1"
                    }
                })
                val name = "$generation-$id-${endpoint.provider.name}-${endpoint.baseUrl.hashCode()}"
                val host = java.net.URI(endpoint.baseUrl).host
                val loopback = host.startsWith("127.") || host == "[::1]"
                val direct = endpoint.provider in listOf(ModelProvider.openai, ModelProvider.anthropic)
                val route = EndpointStatus(!gmail || loopback || direct, account.sample,
                    input.action == "setup" || (current.enabled && endpoint == current.endpoint), endpoint, name, loopback, localOnly = false, gmailDirectOnly = gmail)
                if (input.action == "setup") saved[id] = route
                codec.encodeToJsonElement(adjust(route))
            }
            "disconnect" -> { saved.remove(id); codec.encodeToJsonElement(off) }
            "discover" -> buildJsonObject {
                put("endpointId", input.field("endpointId"))
                put("models", codec.encodeToJsonElement(models))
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
    private class Fixture(scope: TestScope, threadId: String? = null, sample: Boolean = true, provider: Provider = Provider.gmail) {
        val host = scope.testHost()
        val fake = host.fake.install(sample)
        val bridge = EndpointBridge(fake)
        val keys = FakeLedger().passwords
        val engine = Engine(bridge, 1, StandardTestDispatcher(scope.testScheduler), keys)
        val client = checkNotNull(engine.endpoints)
        val account = fake.accounts.first { it.id == "work" }.copy(provider = provider)
        init { fake.accounts[fake.accounts.indexOfFirst { it.id == account.id }] = account }
        val draft = Draft("sample-draft", account.id, threadId, to = "fiction@example.org", subject = "Plans", body = "Original",
            attachments = listOf(Attachment("sample.txt", "text/plain", "YQ==")), revision = 5)
        init { if (!sample) fake.drafts[draft.id] = draft }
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

    @Test fun dismissedTaskCallbacksCannotPrepareRequestsOrAffectTheReplacementWriter() = runTest {
        val f = Fixture(this)
        f.configure()
        runCurrent()
        f.editor.startWriting()
        val dismissed = checkNotNull(f.editor.writer)
        f.editor.stopWriting()
        f.editor.startWriting()
        val replacement = checkNotNull(f.editor.writer)
        val before = f.calls.toList()

        dismissed.restart()
        dismissed.prepare(); runCurrent()
        dismissed.submit(approvedEndpoint); runCurrent()
        dismissed.accept(); runCurrent()

        assertEquals(before, f.calls)
        assertSame(replacement, f.editor.writer)
        assertEquals(WriterStep.Task, replacement.step)
        assertEquals(f.draft, f.editor.draft)
        assertTrue(f.fake.operations("queue").isEmpty())
    }

    @Test fun anImportStartedAfterPreviewBlocksSubmissionAndAcceptance() = runTest {
        for (review in listOf(false, true)) {
            val f = Fixture(this)
            val writer = preview(f)
            if (review) { writer.submit(approvedEndpoint); runCurrent() }
            val file = CompletableDeferred<Attachment>()
            f.editor.add(listOf({ _ -> file.await() }))
            assertEquals(1, f.editor.importing)
            val before = f.calls.toList()

            if (review) writer.accept() else writer.submit(approvedEndpoint)
            runCurrent()

            assertEquals(listOf("cancel"), f.calls.drop(before.size).map { it.action })
            assertNull(writer.preview)
            assertNotNull(writer.problem)
            assertEquals(f.draft, f.editor.draft)
            assertTrue(f.fake.operations("queue").isEmpty())
            f.editor.cancelImport()
        }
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

    @Test fun connectedWritingNeedsAnExplicitLocalSelectionPreviewAndHumanAcceptance() = runTest {
        val f = Fixture(this, "thread", sample = false)
        runCurrent()
        assertTrue(f.editor.canUseEndpoint)
        assertFalse(f.editor.canAskComputer)
        assertTrue(f.calls.isEmpty())
        f.editor.startWriting()
        val writer = checkNotNull(f.editor.writer)
        writer.prepare(); runCurrent()
        assertNotNull(writer.problem)
        assertEquals(listOf("status"), f.calls.map { it.action })
        val saved = f.configure(key = null, endpoint = localEndpoint)
        assertTrue(saved.gmailDirectOnly && !saved.localOnly && saved.eligible && saved.loopback && !saved.sampleOnly)
        f.bridge.sources = correction
        writer.prepare(); runCurrent()
        val request = checkNotNull(writer.preview)
        assertEquals(localEndpoint, request.endpoint)
        assertEquals("System\ninstructions", request.instructions)
        assertEquals("Writing prompt\nunchanged", request.prompt)
        assertFalse(f.calls.any { it.action == "submit" || it.action == "discover" })
        writer.submit(approvedEndpoint); runCurrent()
        assertSame(request, writer.reviewPreview)
        assertEquals(f.draft, f.editor.draft)
        assertFalse(f.calls.any { it.action == "check" })
        writer.message.setTextAndPlaceCursorAtEnd("Reviewed")
        writer.accept(); runCurrent()
        assertEquals(f.draft.copy(body = "Reviewed\n-- \nSample", revision = 6), f.editor.draft)
        assertEquals("ticket", f.calls.single { it.action == "cancel" }.field("id"))
        assertTrue(f.calls.none { "apiKey" in it })
        assertTrue(f.fake.operations("queue").isEmpty())
        assertTrue(f.fake.operations("save").isEmpty())
    }

    @Test fun gmailNeedsANewConfirmationBeforeSendingToEitherDirectApi() = runTest {
        for (provider in listOf(ModelProvider.openai, ModelProvider.anthropic)) {
            val f = Fixture(this, sample = false)
            val route = f.configure(endpoint = Endpoint(provider, "model"))
            assertTrue(route.gmailDirectOnly && !route.localOnly && !route.loopback)
            val preview = f.client.preview(f.account, f.draft, WritingTask.shorten, "")
            f.keys.unreadable += f.keys.ids()
            val before = f.calls.toList()
            for (approval in incompleteApprovals.map { it.copy(confirmNoTraining = true) } + approvedEndpoint) {
                assertEquals("denied", runCatching { f.client.submit(f.account, preview, f.draft, approval) }.exceptionOrNull()?.code)
            }
            assertEquals(before, f.calls)
            val confirmed = approvedEndpoint.copy(confirmNoTraining = true)
            for (bad in listOf(route.copy(gmailDirectOnly = false),
                route.copy(endpoint = checkNotNull(route.endpoint).copy(baseUrl = "https://proxy.example/v1")))) {
                f.bridge.adjust = { bad }
                assertEquals("denied", runCatching { f.client.submit(f.account, preview, f.draft, confirmed) }.exceptionOrNull()?.code)
            }
            f.bridge.adjust = { it }
            f.keys.unreadable.clear()
            val result = f.client.submit(f.account, preview, f.draft, confirmed)
            assertEquals("Proposed", result.message)
            val sent = f.calls.single { it.action == "submit" }
            assertEquals(true, sent.getValue("confirmNoTraining").jsonPrimitive.boolean)
            assertFalse(f.calls.any { it.action != "submit" && "confirmNoTraining" in it })
            assertEquals("Original", f.editor.draft.body)
        }
    }

    @Test fun gmailRejectsUnlistedCloudProvidersRemoteCustomHostsAndForwardedLocalModels() = runTest {
        val f = Fixture(this, sample = false)
        val invalid = listOf("https://mail.example/v1", "http://localhost.example:1234", "https://127.0.0.1.example",
            "https://10.0.2.2", "https://192.168.1.1", "https://[::2]", "https://127.0.0.1@other.example",
            "https://other.example@127.0.0.1", "http://127.1", "http://127.0.0.256", "http://127.0.0.1:0",
            "https://127.0.0.1?token=value").map { localEndpoint.copy(baseUrl = it) } +
            listOf(localEndpoint.copy(model = "model:cLoUd"), localEndpoint.copy(model = "model-CLOUD:latest"),
                Endpoint(ModelProvider.gemini, "model"), Endpoint(ModelProvider.openai, "model", "https://proxy.example/v1"),
                localEndpoint.copy(provider = ModelProvider.anthropic))
        for (candidate in invalid) {
            assertEquals("denied", runCatching { f.client.inspect(f.account, candidate) }.exceptionOrNull()?.code)
        }
        assertTrue(f.calls.isEmpty())
        for (endpoint in listOf(localEndpoint.copy(baseUrl = "http://[::1]:8080/v1"),
            localEndpoint.copy(baseUrl = "http://127.0.0.2/v1"), Endpoint(ModelProvider.ollama, "local"),
            Endpoint(ModelProvider.lmStudio, "local"))) {
            assertTrue(f.client.inspect(f.account, endpoint).loopback)
        }
        assertTrue(f.calls.all { it.action == "inspect" })
    }

    @Test fun localhostIsAcceptedOnlyAsInputAndReviewedAsALiteralAddress() = runTest {
        for (provider in Provider.entries) for (sample in listOf(true, false)) {
            val f = Fixture(this, sample = sample, provider = provider)
            for (scheme in listOf("http", "https")) {
                val target = localEndpoint.copy(baseUrl = "$scheme://LOCALHOST:1234/v1")
                val reviewed = f.client.inspect(f.account, target)
                assertTrue(reviewed.loopback)
                assertEquals("$scheme://127.0.0.1:1234/v1", reviewed.endpoint?.baseUrl)

                f.bridge.adjust = { it.copy(endpoint = target) }
                assertEquals("denied", runCatching { f.client.inspect(f.account, target) }.exceptionOrNull()?.code)
                f.bridge.adjust = { it.copy(endpoint = remoteEndpoint, loopback = false) }
                assertTrue(runCatching { f.client.inspect(f.account, target) }.isFailure)
                f.bridge.adjust = { it }
            }
        }
    }

    @Test fun providerMatrixKeepsSyntheticAndGmailPoliciesSeparateFromConnectedCloudMailboxes() = runTest {
        for (provider in Provider.entries) for (sample in listOf(true, false)) {
            val f = Fixture(this, sample = sample, provider = provider)
            val gmail = !sample && provider == Provider.gmail
            val off = f.client.status(f.account)
            assertEquals(EndpointStatus(true, sample, false, loopback = false, localOnly = false, gmailDirectOnly = gmail), off)
            for (modelProvider in ModelProvider.entries) {
                val candidate = if (modelProvider.custom) remoteEndpoint.copy(provider = modelProvider)
                    else Endpoint(modelProvider, "text")
                val local = modelProvider == ModelProvider.ollama || modelProvider == ModelProvider.lmStudio
                if (gmail && !local && modelProvider !in listOf(ModelProvider.openai, ModelProvider.anthropic)) {
                    assertEquals("denied", runCatching { f.client.inspect(f.account, candidate) }.exceptionOrNull()?.code)
                } else {
                    val route = f.client.inspect(f.account, candidate)
                    assertTrue(route.eligible && !route.enabled)
                    assertEquals(local, route.loopback)
                    assertEquals(sample, route.sampleOnly)
                    assertEquals(gmail, route.gmailDirectOnly)
                    assertFalse(route.localOnly)
                }
            }
            assertEquals(off, f.client.selection(f.account))
            assertTrue(f.calls.all { it.action in setOf("status", "inspect") })
            assertTrue(f.keys.ids().isEmpty())
            val local = f.configure(key = null, endpoint = localEndpoint.copy(baseUrl = "https://127.0.0.1:1234/v1"))
            assertTrue(local.enabled && local.loopback)
            assertEquals(gmail, local.gmailDirectOnly)
            assertEquals(sample, local.sampleOnly)
            f.bridge.models = listOf("text", "text:cloud", "other-CLOUD:latest")
            assertEquals(listOf("text"), f.client.discover(f.account, local, null, approvedEndpoint))
            for (model in f.bridge.models.drop(1)) {
                assertEquals("denied", runCatching {
                    f.client.inspect(f.account, localEndpoint.copy(model = model))
                }.exceptionOrNull()?.code)
            }
        }
    }

    @Test fun connectedCloudWritingNeedsPreviewApprovalAndHumanAcceptanceForEachProvider() = runTest {
        for (provider in cloudMailboxes) {
            val f = Fixture(this, sample = false, provider = provider)
            val writer = preview(f)
            val request = checkNotNull(writer.preview)
            assertEquals(f.account.id, request.accountId)
            assertEquals(Endpoint(ModelProvider.openai, "example", "https://openai.example/v1"), request.endpoint)
            assertFalse(request.loopback)
            assertEquals("System\ninstructions", request.instructions)
            assertEquals("Writing prompt\nunchanged", request.prompt)
            assertFalse(f.calls.any { it.action in setOf("discover", "submit") || "apiKey" in it })
            writer.submit(approvedEndpoint); runCurrent()
            assertSame(request, writer.reviewPreview)
            val call = f.calls.single { it.action == "submit" }
            assertEquals(request.endpointId, call.field("endpointId"))
            assertEquals(request.accountId, call.field("accountId"))
            assertEquals(request.requestId, call.field("requestId"))
            assertEquals("test-key", call.field("apiKey"))
            assertEquals(JsonPrimitive(true), call["confirmCloud"])
            assertEquals(JsonPrimitive(true), call["confirmBilling"])
            assertEquals(f.draft, f.editor.draft)
            writer.accept(); runCurrent()
            assertEquals(f.draft.copy(body = "Proposed\n-- \nSample", revision = 6), f.editor.draft)
            assertTrue(f.fake.operations("queue").isEmpty())
            assertTrue(f.fake.operations("save").isEmpty())
        }
    }

    @Test fun connectedCloudDeclinesStopSetupLookupAndSubmissionBeforeKeyAccess() = runTest {
        for (provider in cloudMailboxes) {
            val f = Fixture(this, sample = false, provider = provider)
            val off = f.client.status(f.account)
            val candidate = f.client.inspect(f.account, remoteEndpoint)
            assertEquals("endpointKey", runCatching {
                f.client.setup(f.account, off, candidate, null, approvedEndpoint)
            }.exceptionOrNull()?.code)
            assertEquals("endpointKey", runCatching {
                f.client.discover(f.account, candidate, null, approvedEndpoint)
            }.exceptionOrNull()?.code)
            assertTrue(f.calls.none { it.action in setOf("setup", "discover") })
            val saved = f.configure(endpoint = remoteEndpoint)
            val request = f.client.preview(f.account, f.draft, WritingTask.shorten, "")
            f.keys.unreadable += f.keys.ids()
            val before = f.calls.toList()
            for (approval in incompleteApprovals) {
                assertEquals("denied", runCatching {
                    f.client.setup(f.account, saved, saved, "different-key", approval)
                }.exceptionOrNull()?.code)
                assertEquals("denied", runCatching {
                    f.client.discover(f.account, saved, null, approval)
                }.exceptionOrNull()?.code)
                assertEquals("denied", runCatching {
                    f.client.submit(f.account, request, f.draft, approval)
                }.exceptionOrNull()?.code)
            }
            assertEquals(before, f.calls)
            assertEquals(listOf("test-key"), f.keys.secrets.values.toList())
        }
    }

    @Test fun connectedCloudRejectsPolicyDestinationAndIdentityMismatchesBeforeKeyAccess() = runTest {
        for (provider in cloudMailboxes) {
            val f = Fixture(this, sample = false, provider = provider)
            val route = f.configure(endpoint = remoteEndpoint)
            val request = f.client.preview(f.account, f.draft, WritingTask.shorten, "")
            f.keys.unreadable += f.keys.ids()
            for (bad in listOf(route.copy(sampleOnly = true), route.copy(localOnly = true),
                route.copy(eligible = false), route.copy(loopback = true), route.copy(endpoint = localEndpoint),
                route.copy(endpoint = remoteEndpoint.copy(baseUrl = "http://models.example/v1")),
                route.copy(loopback = true, endpoint = localEndpoint.copy(model = "text:cloud")))) {
                f.bridge.adjust = { bad }
                assertEquals("denied", runCatching {
                    f.client.submit(f.account, request, f.draft, approvedEndpoint)
                }.exceptionOrNull()?.code)
                assertEquals("denied", runCatching {
                    f.client.discover(f.account, route, null, approvedEndpoint)
                }.exceptionOrNull()?.code)
            }
            for (changed in listOf(route.copy(endpointId = "other"), route.copy(endpoint = remoteEndpoint.copy(model = "other")),
                route.copy(endpoint = remoteEndpoint.copy(baseUrl = "https://other.example/v1")))) {
                f.bridge.adjust = { changed }
                assertEquals("conflict", runCatching {
                    f.client.submit(f.account, request, f.draft, approvedEndpoint)
                }.exceptionOrNull()?.code)
                assertEquals("conflict", runCatching {
                    f.client.discover(f.account, route, null, approvedEndpoint)
                }.exceptionOrNull()?.code)
            }
            assertFalse(f.calls.any { it.action in setOf("submit", "discover") })
        }
    }

    @Test fun staleConnectedCloudRouteRequiresFreshSelectionAndKeyOrDisconnect() = runTest {
        for (provider in cloudMailboxes) {
            val f = Fixture(this, sample = false, provider = provider)
            val original = f.configure(endpoint = remoteEndpoint)
            val blocked = original.copy(eligible = false, enabled = false, sampleOnly = true)
            f.bridge.saved[f.account.id] = blocked
            f.calls.clear()
            f.keys.unreadable += f.keys.ids()
            assertEquals(blocked, f.client.status(f.account))
            assertNull(f.client.selection(f.account))
            assertEquals("endpointOff", runCatching {
                f.client.preview(f.account, f.draft, WritingTask.shorten, "")
            }.exceptionOrNull()?.code)
            assertEquals("denied", runCatching {
                f.client.discover(f.account, blocked, "fresh-key", approvedEndpoint)
            }.exceptionOrNull()?.code)
            assertEquals("denied", runCatching {
                f.client.setup(f.account, blocked, blocked, "fresh-key", approvedEndpoint)
            }.exceptionOrNull()?.code)
            val fresh = f.client.inspect(f.account, remoteEndpoint)
            assertFalse(fresh.enabled)
            assertEquals("endpointKey", runCatching {
                f.client.setup(f.account, blocked, fresh, null, approvedEndpoint)
            }.exceptionOrNull()?.code)
            assertEquals("endpointKey", runCatching {
                f.client.discover(f.account, fresh, null, approvedEndpoint)
            }.exceptionOrNull()?.code)
            assertTrue(f.calls.none { it.action in setOf("setup", "preview", "discover", "submit") })
            assertEquals(original, f.client.setup(f.account, blocked, fresh, "fresh-key", approvedEndpoint))
            assertEquals(listOf("fresh-key"), f.keys.secrets.values.toList())
            f.bridge.saved[f.account.id] = blocked
            f.client.disconnect(f.account, blocked)
            assertFalse(f.client.status(f.account).enabled)
            assertTrue(f.keys.ids().isEmpty())
        }
    }

    @Test fun cloudLookupAndDisconnectStayBoundToTheApprovedMailbox() = runTest {
        val f = Fixture(this, sample = false, provider = Provider.graph)
        val index = f.fake.accounts.indexOfFirst { it.id != f.account.id }
        val other = f.fake.accounts[index].copy(provider = Provider.imap)
        f.fake.accounts[index] = other
        val first = f.configure(endpoint = remoteEndpoint)
        val second = f.configure(target = other, endpoint = remoteEndpoint, key = "other-key")
        assertNotEquals(first.endpointId, second.endpointId)
        assertEquals("conflict", runCatching {
            f.client.discover(other, first, null, approvedEndpoint)
        }.exceptionOrNull()?.code)
        val lookup = f.client.inspect(f.account, remoteEndpoint.copy(model = ""))
        assertEquals(f.bridge.models, f.client.discover(f.account, lookup, null, approvedEndpoint))
        val call = f.calls.single { it.action == "discover" }
        assertEquals(first.endpointId, call.field("endpointId"))
        assertEquals(f.account.id, call.field("accountId"))
        assertEquals("test-key", call.field("apiKey"))
        assertFalse("draft" in call)
        f.editor.startWriting()
        val writer = checkNotNull(f.editor.writer)
        writer.prepare(); runCurrent()
        assertNotNull(writer.preview)
        f.client.disconnect(f.account, first)
        writer.submit(approvedEndpoint); runCurrent()
        assertNull(writer.preview)
        assertFalse(f.calls.any { it.action == "submit" })
        assertEquals(listOf("other-key"), f.keys.secrets.values.toList())
        assertEquals(second, f.client.selection(other))
    }

    @Test fun connectedRoutePolicyIsRecheckedBeforeReadingKeysOrTransmitting() = runTest {
        val f = Fixture(this, sample = false)
        val route = f.configure(endpoint = localEndpoint)
        val request = f.client.preview(f.account, f.draft, WritingTask.shorten, "")
        f.keys.unreadable += f.keys.ids()
        for (bad in listOf(route.copy(eligible = false), route.copy(sampleOnly = true),
            route.copy(gmailDirectOnly = false), route.copy(localOnly = true), route.copy(loopback = false),
            route.copy(endpoint = localEndpoint.copy(baseUrl = "https://remote.example/v1")),
            route.copy(endpoint = localEndpoint.copy(model = "text:cloud")))) {
            f.bridge.adjust = { bad }
            assertEquals("denied", runCatching { f.client.submit(f.account, request, f.draft, approvedEndpoint) }.exceptionOrNull()?.code)
            assertEquals("denied", runCatching { f.client.discover(f.account, route, null, approvedEndpoint) }.exceptionOrNull()?.code)
        }
        assertFalse(f.calls.any { it.action == "submit" || it.action == "discover" })
    }

    @Test fun blockedSavedRouteAllowsOnlyRemovalOrLocalReplacement() = runTest {
        val f = Fixture(this, sample = false)
        val other = f.fake.accounts.first { it.id != f.account.id }
        val prior = f.configure(endpoint = localEndpoint)
        f.keys.unreadable += f.keys.ids()
        f.configure(endpoint = localEndpoint, key = "other-key", target = other)
        val blocked = prior.copy(eligible = false, sampleOnly = true, enabled = false, loopback = false,
            endpoint = localEndpoint.copy(baseUrl = "https://remote.example/v1"))
        f.bridge.saved[f.account.id] = blocked
        f.calls.clear()
        val saved = f.client.status(f.account)
        assertEquals(blocked, saved)
        assertNull(f.client.selection(f.account))
        assertEquals("endpointOff", runCatching { f.client.preview(f.account, f.draft, WritingTask.write, "") }.exceptionOrNull()?.code)
        assertEquals("denied", runCatching { f.client.discover(f.account, saved, null, approvedEndpoint) }.exceptionOrNull()?.code)
        assertEquals("denied", runCatching { f.client.setup(f.account, saved, saved, null, approvedEndpoint) }.exceptionOrNull()?.code)
        assertFalse(f.calls.any { it.action in setOf("setup", "preview", "discover", "submit") })

        // Even an identical identifier cannot authorize reusing a disabled route's key.
        val target = f.client.inspect(f.account, localEndpoint)
        f.client.discover(f.account, target, null, approvedEndpoint)
        assertFalse("apiKey" in f.calls.single { it.action == "discover" })
        f.client.reconcile()
        assertEquals(listOf("other-key"), f.keys.secrets.values.toList())
        f.bridge.saved[f.account.id] = blocked.copy(endpointId = "changed")
        assertEquals("conflict", runCatching { f.client.disconnect(f.account, saved) }.exceptionOrNull()?.code)
        assertEquals("conflict", runCatching { f.client.setup(f.account, saved, target, null, approvedEndpoint) }.exceptionOrNull()?.code)
        f.client.disconnect(f.account, f.client.status(f.account))
        assertNull(f.client.status(f.account).endpoint)
        f.bridge.saved[f.account.id] = blocked
        assertEquals(localEndpoint, f.client.setup(f.account, saved, target, null, approvedEndpoint).selected())
    }

    @Test fun connectedRemovalRetiresKeysOnlyAfterConfirmedDeletionAndPreservesOtherReviews() = runTest {
        val f = Fixture(this, sample = false)
        runCurrent()
        val other = f.fake.accounts.first { it.id != f.account.id }
        f.configure(endpoint = localEndpoint)
        f.editor.startWriting()
        val writer = checkNotNull(f.editor.writer)
        writer.prepare(); runCurrent()
        val preview = checkNotNull(writer.preview)
        writer.submit(approvedEndpoint); runCurrent()
        assertSame(preview, writer.reviewPreview)
        f.configure(endpoint = localEndpoint, target = other, key = "other-key")
        f.fake.failures["remove"] = "storage"
        assertEquals("storage", runCatching { f.engine.remove(other.id, true) }.exceptionOrNull()?.code)
        assertEquals(setOf("test-key", "other-key"), f.keys.secrets.values.toSet())
        f.fake.failures.remove("remove")
        f.fake.loseReply += "remove"
        assertEquals("storage", runCatching { f.engine.remove(other.id, true) }.exceptionOrNull()?.code)
        assertNull(f.client.selection(other))
        assertEquals(listOf("test-key"), f.keys.secrets.values.toList())
        assertSame(preview, writer.reviewPreview)
        writer.accept(); runCurrent()
        assertEquals(1, f.calls.count { it.action == "check" })
        f.engine.remove(f.account.id, true)
        assertTrue(f.keys.ids().isEmpty())
    }

    @Test fun uncertainRemovalDefersCleanupUntilTheAccountListIsAvailable() = runTest {
        val f = Fixture(this, sample = false)
        val saved = f.configure(endpoint = localEndpoint)
        f.fake.loseReply += "remove"
        f.fake.failures["accounts"] = "offline"
        assertEquals("storage", runCatching { f.engine.remove(f.account.id, true) }.exceptionOrNull()?.code)
        assertEquals(saved, f.client.selection(f.account))
        assertEquals(listOf("test-key"), f.keys.secrets.values.toList())
        f.fake.failures.remove("accounts")
        f.client.reconcile()
        assertNull(f.client.selection(f.account))
        assertTrue(f.keys.ids().isEmpty())
    }

    @Test fun connectedLookupAndVaultStayBoundToTheMailbox() = runTest {
        val f = Fixture(this, sample = false)
        val other = f.fake.accounts.first { it.id != f.account.id }
        val route = f.configure(endpoint = localEndpoint)
        f.configure(endpoint = localEndpoint, key = "other-key", target = other)
        f.client.reconcile()
        assertEquals(setOf("test-key", "other-key"), f.keys.secrets.values.toSet())
        f.bridge.models = listOf("local", "remote:cloud", "model-CLOUD")
        assertEquals(listOf("local"), f.client.discover(f.account, route, null, approvedEndpoint))
        val discovery = f.calls.single { it.action == "discover" }
        assertEquals("test-key", discovery.field("apiKey"))
        assertFalse("draft" in discovery)
        assertEquals("conflict", runCatching { f.client.discover(other, route, null, approvedEndpoint) }.exceptionOrNull()?.code)
        assertEquals(1, f.calls.count { it.action == "discover" })
        f.client.disconnect(f.account, route)
        assertEquals(listOf("other-key"), f.keys.secrets.values.toList())
    }

    @Test fun connectedFailureCancelsThePreviewWithoutRetryOrFallback() = runTest {
        val f = Fixture(this, sample = false)
        f.configure(key = null, endpoint = localEndpoint)
        f.editor.startWriting()
        val writer = checkNotNull(f.editor.writer)
        writer.prepare(); runCurrent()
        f.bridge.during = { if (it == "submit") throw MailError("offline") }
        val before = f.calls.size
        writer.submit(approvedEndpoint); runCurrent()
        writer.submit(approvedEndpoint); runCurrent()
        assertEquals(listOf("status", "submit", "cancel"), f.calls.drop(before).map { it.action })
        assertEquals(WriterStep.Task, writer.step)
        assertNotNull(writer.problem)
        assertNull(writer.preview)
        assertNull(writer.proposal)
        assertEquals(f.draft, f.editor.draft)
        assertTrue(f.fake.operations("deviceModel").isEmpty())
        assertTrue(f.fake.operations("pairing").isEmpty())
    }

    @Test fun sampleAndConnectedProvidersReviewTheApprovedSourcesAndApplyOnlyTheEditedText() = runTest {
        for (sample in listOf(true, false)) for (provider in Provider.entries) {
            val f = Fixture(this, threadId = "quote", sample = sample, provider = provider)
            f.bridge.sources = correction
            f.configure(endpoint = if (f.account.gmailDirectOnly) localEndpoint else remoteEndpoint)
            runCurrent()
            f.editor.startWriting()
            val writer = checkNotNull(f.editor.writer)
            writer.prepare(); runCurrent()
            writer.submit(approvedEndpoint); runCurrent()
            assertEquals(listOf("I have USD 600.", "Correction: USD 650."), writer.reviewPreview!!.sources.map { it.text })
            assertEquals(f.draft, f.editor.draft)
            assertTrue(f.fake.operations("save").isEmpty())
            assertTrue(f.fake.operations("queue").isEmpty())

            writer.message.setTextAndPlaceCursorAtEnd("Please confirm USD 650.")
            writer.accept(); runCurrent()

            assertEquals(f.draft.copy(body = "Please confirm USD 650.\n-- \nSample", revision = 6), f.editor.draft)
            assertEquals("Please confirm USD 650.", f.calls.single { it.action == "check" }.field("message"))
            assertEquals(1, f.calls.count { it.action == "submit" })
            assertNull(f.editor.writer)
            assertTrue(f.fake.operations("queue").isEmpty())
        }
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
        for (sample in listOf(true, false)) checkLoopback(Fixture(this, sample = sample))
    }

    private suspend fun checkLoopback(f: Fixture) {
        val route = f.configure(key = null, endpoint = localEndpoint)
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
        for (sample in listOf(true, false)) checkMissingApprovals(Fixture(this, sample = sample))
    }

    private suspend fun checkMissingApprovals(f: Fixture) {
        val route = f.configure(key = null, endpoint = localEndpoint)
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
