package org.spoke.mail

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.Transient
import kotlinx.serialization.json.*

/** The exact reduced excerpts Rust put in the prompt. Do not look up the messages again. */
@Serializable internal class DeviceSource(val id: String, val own: Boolean, val text: String)
@Serializable internal class DeviceWarning(val kind: String, val text: String)

/** Paired and endpoint reviews keep the warnings returned with the original suggestion. */
internal fun writingReviewNote(edited: Boolean) = if (edited)
    "Warnings apply to the original suggestion."
else "Check details before using this text. Warnings can miss errors."

internal fun writingWarningLabel(kind: String) = when (kind) {
    "amount" -> "Check amount"
    "originalDetail" -> "Check original detail"
    "link" -> "Check link or address"
    "attachment" -> "No attachment"
    "placeholder" -> "Fill in"
    "commitment" -> "Check commitment"
    else -> "Check detail"
}

@Serializable internal data class DeviceRequest(
    val requestId: String, val accountId: String, val draftId: String, val threadId: String?,
    val instructions: String, val prompt: String, val sourceIds: List<String>, val sources: List<DeviceSource>,
    val omitted: Int, val withheld: Int, val shortened: Boolean, val expiresAt: Long,
    @Transient internal val revision: Long = 0,
) {
    override fun toString() = "DeviceRequest"
}

@Serializable internal data class DeviceProposal(
    val proposalId: String, val text: String, val message: String, val sourceIds: List<String>,
    val revision: Long, val expiresAt: Long, val warnings: List<DeviceWarning>,
    // Bind the answer to the approved request even though finish only returns a proposal ID.
    @Transient internal val accountId: String = "",
    @Transient internal val draftId: String = "",
    @Transient internal val threadId: String? = null,
) {
    override fun toString() = "DeviceProposal"
}

@Serializable private class DeviceConsent(val enabled: Boolean)
@Serializable internal class DeviceWarningPreview(val warnings: List<DeviceWarning>)

/** Only the local deviceModel commands. The caller runs the model and owns review and saving. */
internal class DeviceWriting(private val engine: Engine) {
    private val codec = Json { ignoreUnknownKeys = true; explicitNulls = false; encodeDefaults = true }

    private fun match(condition: Boolean) { if (!condition) throw MailError("conflict") }

    private suspend inline fun <reified T> call(
        accountId: String, action: String, noinline fields: JsonObjectBuilder.() -> Unit = {},
    ): T {
        if (accountId.isBlank()) throw MailError("wrongAccount")
        val reply = engine.deviceModel(accountId, action, fields)
        return try { codec.decodeFromJsonElement<T>(reply) }
        catch (_: IllegalArgumentException) { throw MailError("internal") }
    }

    suspend fun enabled(accountId: String) = call<DeviceConsent>(accountId, "status").enabled

    suspend fun consent(accountId: String, enabled: Boolean) {
        match(call<DeviceConsent>(accountId, "consent") { put("enabled", enabled) }.enabled == enabled)
    }

    private fun verify(accountId: String, draft: Draft) {
        if (draft.accountId != accountId) throw MailError("wrongAccount")
        match(draft.id.isNotBlank() && draft.revision >= 0)
    }

    private fun verify(accountId: String, proposal: DeviceProposal, draft: Draft) {
        verify(accountId, draft)
        match(proposal.accountId == accountId && proposal.draftId == draft.id && proposal.threadId == draft.threadId)
        match(proposal.proposalId.isNotBlank() && draft.revision >= proposal.revision && draft.revision < Long.MAX_VALUE)
    }

    private fun verify(warnings: List<DeviceWarning>) {
        match(warnings.size <= 12 && warnings.all { it.kind.isNotBlank() && it.text.isNotBlank() &&
            it.text.codePointCount(0, it.text.length) <= 80 })
    }

    private fun JsonObjectBuilder.preview(draft: Draft) {
        val files = draft.attachments.map { it.copy(data = "") }
        put("draft", codec.encodeToJsonElement(draft.copy(attachments = files)))
    }

    suspend fun begin(accountId: String, draft: Draft, task: String, instruction: String): DeviceRequest {
        verify(accountId, draft)
        if (WritingTask.entries.none { it.name == task }) throw MailError("invalid")
        val request = call<DeviceRequest>(accountId, "begin") {
            preview(draft); put("task", task); put("instruction", instruction)
            put("compact", true)
        }
        with(request) {
            match(this.accountId == draft.accountId && draftId == draft.id && threadId == draft.threadId)
            match(requestId.isNotBlank() && expiresAt > 0 && omitted >= 0 && withheld >= 0)
            match(instructions.isNotBlank() && prompt.isNotBlank() && instructions.length + prompt.length <= 32_768)
            // The full engine budget is an upper bound even if compact mode is unavailable.
            match(sources.size <= 200 && sources.size == sourceIds.size)
            match(sources.isEmpty() || (task == "write" && !threadId.isNullOrBlank()))
            match(sources.all { it.id.isNotBlank() && it.text.isNotBlank() })
            match(sources.map { it.id } == sourceIds && sourceIds.distinct().size == sourceIds.size)
            match(sources.sumOf { it.text.length.toLong() } <= 16_000)
        }
        return request.copy(revision = draft.revision)
    }

    suspend fun finish(accountId: String, request: DeviceRequest, draft: Draft, text: String): DeviceProposal {
        verify(accountId, draft)
        match(request.accountId == accountId && request.draftId == draft.id && request.threadId == draft.threadId)
        match(draft.revision >= request.revision)
        if (text.codePointCount(0, text.length) > 16_384) throw MailError("invalid")
        val proposal = call<DeviceProposal>(accountId, "finish") {
            preview(draft); put("requestId", request.requestId); put("text", text)
        }
        with(proposal) {
            match(proposalId.isNotBlank() && expiresAt > 0 && revision == draft.revision && sourceIds == request.sourceIds)
            match(message.isNotBlank() && this.text.startsWith(message))
            verify(warnings)
        }
        return proposal.copy(accountId = accountId, draftId = draft.id, threadId = draft.threadId)
    }

    suspend fun preview(accountId: String, proposal: DeviceProposal, draft: Draft, message: String): DeviceWarningPreview =
        withContext(Dispatchers.Default) {
            verify(accountId, proposal, draft)
            if (message.isBlank()) throw MailError("invalid")
            val result = call<DeviceWarningPreview>(accountId, "preview") {
                put("proposalId", proposal.proposalId)
                put("draft", codec.encodeToJsonElement(draft))
                if (message != proposal.message) put("message", message)
            }
            verify(result.warnings)
            result
        }

    suspend fun check(accountId: String, proposal: DeviceProposal, draft: Draft, message: String): Draft =
        withContext(Dispatchers.Default) {
            verify(accountId, proposal, draft)
            if (message.isBlank()) throw MailError("invalid")
            val updated = call<Draft>(accountId, "check") {
                put("proposalId", proposal.proposalId)
                put("draft", codec.encodeToJsonElement(draft))
                if (message != proposal.message) put("message", message)
            }
            // Rust keeps the signature and quote unless the edited message already includes them.
            val tail = proposal.text.removePrefix(proposal.message)
            val expected = if (message.trimEnd().endsWith(tail.trim())) message else message.trimEnd() + tail
            match(updated == draft.copy(body = expected, revision = draft.revision + 1))
            updated
        }

    suspend fun cancel(accountId: String, id: String) {
        if (id.isBlank()) throw MailError("invalid")
        match(call<JsonElement>(accountId, "cancel") { put("id", id) } == JsonNull)
    }
}
