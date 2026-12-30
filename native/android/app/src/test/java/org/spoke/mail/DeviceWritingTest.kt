package org.spoke.mail

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class DeviceWritingTest {
    private val draft = Draft("draft", "account", "conversation", to = "a@example.org", cc = "b@example.org",
        bcc = "c@example.org", subject = "Question", body = "Original\n\n-- \nSignature",
        attachments = listOf(Attachment("file.txt", "text/plain", "ZmlsZQ==")),
        sendAt = 6_000_000_000, remindAt = 6_000_000_100, revision = 7_000_000_000)
    private val account = draft.accountId
    private val preview = Json.parseToJsonElement("""{
        "requestId":"request","accountId":"account","draftId":"draft","threadId":"conversation",
        "instructions":"Exact instructions\n","prompt":"Exact prompt\n> First\n> Second",
        "sourceIds":["one","two"],"sources":[
            {"id":"one","own":true,"text":"First"},{"id":"two","own":false,"text":"Second"}],
        "omitted":3,"withheld":1,"shortened":true,"expiresAt":6000000000
    }""").jsonObject
    private val review = Json.parseToJsonElement("""{
        "proposalId":"proposal","text":"Suggestion\n\n-- \nSignature","message":"Suggestion",
        "sourceIds":["one","two"],"revision":7000000000,"expiresAt":6000001000,
        "warnings":[{"kind":"detail","text":"Thursday"}]
    }""").jsonObject
    private val updated = draft.copy(body = "Suggestion\n\n-- \nSignature", revision = draft.revision + 1)
    private val calls = mutableListOf<JsonObject>()
    private val replies = mutableMapOf<String, JsonElement>(
        "status" to buildJsonObject { put("enabled", false) }, "consent" to buildJsonObject { put("enabled", true) },
        "begin" to preview, "finish" to review, "check" to Json.encodeToJsonElement(updated), "cancel" to JsonNull,
        "preview" to buildJsonObject { put("warnings", review.getValue("warnings")) },
    )
    private var failure: String? = null
    private val bridge = object : Bridge by FakeEngine() {
        override fun call(handle: Long, requestId: Long, json: String): String {
            val command = Json.parseToJsonElement(json).jsonObject
            assertEquals(JsonPrimitive("deviceModel"), command["op"])
            assertEquals(JsonPrimitive(account), command["accountId"])
            calls += command
            return buildJsonObject {
                put("ok", failure == null)
                if (failure == null) put("data", replies.getValue(command.getValue("action").jsonPrimitive.content))
                else put("error", failure)
            }.toString()
        }
    }
    private val client = DeviceWriting(Engine(bridge, 1))
    private suspend fun start() = client.begin(account, draft, "write", "Ask for the date")
    private suspend fun suggest() = client.finish(account, start(), draft, "Whole response\n")
    private suspend fun rejects(code: String = "conflict", block: suspend () -> Unit) {
        try { block(); fail("Expected rejection") }
        catch (e: MailError) { assertEquals(code, e.code) }
    }
    private fun JsonObject.changing(name: String, value: JsonElement) = JsonObject(this + (name to value))

    @Test fun warningAboutTheOriginalIsDifferentFromAnAddedDetail() = runBlocking {
        val original = Json.parseToJsonElement("""[{"kind":"originalDetail","text":"Friday"}]""")
        replies["finish"] = review.changing("warnings", original)
        val warning = suggest().warnings.single()
        assertEquals("Check original detail", writingWarningLabel(warning.kind))
        assertEquals("Friday", warning.text)
        assertEquals("Check detail", writingWarningLabel("detail"))
    }

    @Test fun consentAndCancellationOnlyTouchTheLocalDeviceModel() = runBlocking {
        assertFalse(client.enabled(account))
        client.consent(account, true)
        assertEquals(JsonPrimitive(true), calls.last()["enabled"])
        rejects { client.consent(account, false) }
        client.cancel(account, "request")
        client.cancel(account, "proposal")
        assertEquals(listOf("request", "proposal"), calls.takeLast(2).map { it.getValue("id").jsonPrimitive.content })
        failure = "denied"
        rejects("denied") { start() }
    }

    @Test fun generationUsesOnlyFileMetadataAndCheckKeepsAllDraftFields() = runBlocking {
        val request = start()
        assertEquals("Exact instructions\n", request.instructions)
        assertEquals("Exact prompt\n> First\n> Second", request.prompt)
        assertEquals(listOf("First", "Second"), request.sources.map { it.text })
        assertEquals(listOf(true, false), request.sources.map { it.own })
        assertEquals(1, request.withheld)
        assertEquals(3, request.omitted)
        assertTrue(request.shortened)
        assertEquals(6_000_000_000L, request.expiresAt)
        val proposal = client.finish(account, request, draft, "Whole response\n")
        assertEquals("detail", proposal.warnings.single().kind)
        assertEquals("Thursday", proposal.warnings.single().text)
        assertEquals(JsonPrimitive(true), calls.first()["compact"])
        assertEquals(JsonPrimitive("Ask for the date"), calls.first()["instruction"])
        assertEquals(JsonPrimitive("write"), calls.first()["task"])
        assertEquals(JsonPrimitive("Whole response\n"), calls.last()["text"])
        assertEquals(JsonPrimitive("request"), calls.last()["requestId"])
        for (call in calls) {
            val sent = Json.decodeFromJsonElement<Draft>(call.getValue("draft"))
            assertEquals(draft.copy(attachments = draft.attachments.map { it.copy(data = "") }), sent)
        }
        assertEquals(updated, client.check(account, proposal, draft, proposal.message))
        val check = calls.last()
        assertEquals(draft, Json.decodeFromJsonElement<Draft>(check.getValue("draft")))
        assertEquals(JsonPrimitive("proposal"), check["proposalId"])
        assertFalse("message" in check)
        assertEquals(listOf("begin", "finish", "check"), calls.map { it.getValue("action").jsonPrimitive.content })
    }

    @Test fun editedMessageAndLaterScheduleUseTheLatestCompleteDraft() = runBlocking {
        val proposal = suggest()
        val current = draft.copy(subject = "Edited", sendAt = null, revision = draft.revision + 1)
        val expected = current.copy(body = "Edited answer\n\n-- \nSignature", revision = current.revision + 1)
        replies["check"] = Json.encodeToJsonElement(expected)
        assertEquals(expected, client.check(account, proposal, current, "Edited answer"))
        assertEquals(JsonPrimitive("Edited answer"), calls.last()["message"])
        assertEquals(expected, client.check(account, suggest(), current, expected.body))
    }

    @Test fun warningPreviewUsesTheCompleteOriginalSnapshotWithoutConsumingTheProposal() = runBlocking {
        val proposal = suggest()
        val before = draft.copy()
        val result = client.preview(account, proposal, draft, "Reviewed Thursday")
        assertEquals("Thursday", result.warnings.single().text)
        val command = calls.last()
        assertEquals(JsonPrimitive("preview"), command["action"])
        assertEquals(JsonPrimitive("proposal"), command["proposalId"])
        assertEquals(JsonPrimitive("Reviewed Thursday"), command["message"])
        assertEquals(draft, Json.decodeFromJsonElement<Draft>(command.getValue("draft")))
        assertEquals(before, draft)
        client.preview(account, proposal, draft, proposal.message)
        assertFalse("message" in calls.last())
        assertEquals(updated, client.check(account, proposal, draft, proposal.message))
        assertEquals(listOf("begin", "finish", "preview", "preview", "check"),
            calls.map { it.getValue("action").jsonPrimitive.content })
    }

    @Test fun warningPreviewRejectsWrongIdentitiesAndMalformedWarnings() = runBlocking {
        val proposal = suggest()
        val count = calls.size
        for (other in listOf(draft.copy(id = "different"), draft.copy(threadId = null),
            draft.copy(accountId = "different"), draft.copy(revision = draft.revision - 1))) {
            rejects { client.preview(other.accountId, proposal, other, "Edited") }
        }
        rejects("wrongAccount") { client.preview("other", proposal, draft, "Edited") }
        rejects("invalid") { client.preview(account, proposal, draft, " ") }
        assertEquals(count, calls.size)
        for (warnings in listOf(
            List(13) { DeviceWarning("detail", "Date") },
            listOf(DeviceWarning("", "Date")), listOf(DeviceWarning("detail", " ")),
            listOf(DeviceWarning("detail", "x".repeat(81))),
        )) {
            replies["preview"] = Json.encodeToJsonElement(DeviceWarningPreview(warnings))
            rejects { client.preview(account, proposal, draft, "Edited") }
        }
        replies["preview"] = buildJsonObject { put("warnings", JsonArray(emptyList())) }
        assertTrue(client.preview(account, proposal, draft, "Edited").warnings.isEmpty())
    }

    @Test fun mismatchedExcerptsAndUnrelatedThreadsAreRejected() = runBlocking {
        for ((key, value) in listOf("accountId" to "other", "draftId" to "other", "threadId" to "other",
            "requestId" to "", "instructions" to "", "prompt" to "")) {
            replies["begin"] = preview.changing(key, JsonPrimitive(value))
            rejects { start() }
        }
        replies["begin"] = preview.changing("sourceIds", Json.encodeToJsonElement(listOf("two", "one")))
        rejects { start() }
        val first = preview.getValue("sources").jsonArray.first().jsonObject
        replies["begin"] = preview.changing("sourceIds", Json.encodeToJsonElement(listOf("one", "one")))
            .changing("sources", JsonArray(listOf(first, first)))
        rejects { start() }
        replies["begin"] = preview.changing("sources", JsonArray(listOf(first.changing("text", JsonPrimitive(" ")),
            preview.getValue("sources").jsonArray.last())))
        rejects { start() }
        replies["begin"] = preview
        rejects { client.begin(account, draft, "shorten", "") }
        replies["begin"] = preview.changing("threadId", JsonNull)
        rejects { client.begin(account, draft.copy(threadId = null), "write", "New mail") }
    }

    @Test fun badRevisionSourceAndWarningListsCannotReachReview() = runBlocking {
        replies["finish"] = review.changing("revision", JsonPrimitive(draft.revision - 1))
        rejects { suggest() }
        replies["finish"] = review.changing("sourceIds", Json.encodeToJsonElement(listOf("one")))
        rejects { suggest() }
        val warning = review.getValue("warnings").jsonArray.single()
        replies["finish"] = review.changing("warnings", JsonArray(List(13) { warning }))
        rejects { suggest() }
        replies["finish"] = review.changing("text", JsonPrimitive("Different message"))
        rejects { suggest() }
    }

    @Test fun localIdentityAndRevisionFailuresDoNotCallTheEngine() = runBlocking {
        val request = start()
        val proposal = client.finish(account, request, draft, "Suggestion")
        val count = calls.size
        rejects("wrongAccount") { client.begin("other", draft, "write", "") }
        rejects("invalid") { client.begin(account, draft, "send", "") }
        rejects("invalid") { client.check(account, proposal, draft, " ") }
        rejects("invalid") { client.finish(account, request, draft, "x".repeat(16_385)) }
        for (other in listOf(draft.copy(id = "different"), draft.copy(threadId = null),
            draft.copy(accountId = "different"), draft.copy(revision = draft.revision - 1))) {
            rejects { client.finish(other.accountId, request, other, "Suggestion") }
            rejects { client.check(other.accountId, proposal, other, "Suggestion") }
        }
        assertEquals(count, calls.size)
    }

    @Test fun malformedEditsCannotChangeRecipientsFilesOrTheAcceptedAnswer() = runBlocking {
        for (bad in listOf(updated.copy(id = "different"), updated.copy(accountId = "different"),
            updated.copy(threadId = null), updated.copy(bcc = ""), updated.copy(attachments = emptyList()),
            updated.copy(remindAt = null), updated.copy(sendAt = null), updated.copy(body = "Unexpected answer"),
            updated.copy(revision = draft.revision), updated.copy(revision = draft.revision + 2))) {
            replies["check"] = Json.encodeToJsonElement(bad)
            rejects { client.check(account, suggest(), draft, "Suggestion") }
        }
    }
}
