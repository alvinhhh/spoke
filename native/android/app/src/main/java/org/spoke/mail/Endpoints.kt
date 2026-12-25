package org.spoke.mail

import androidx.compose.runtime.mutableStateMapOf
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

internal enum class ModelProvider(val title: String, val custom: Boolean = false) {
    openai("OpenAI"), anthropic("Anthropic"), gemini("Gemini"), mistral("Mistral"), xai("xAI"),
    deepseek("DeepSeek"), ollama("Ollama"), lmStudio("LM Studio"),
    openaiCompatible("OpenAI compatible", true), anthropicCompatible("Anthropic compatible", true),
}

@Serializable internal data class Endpoint(val provider: ModelProvider, val model: String, val baseUrl: String = "") {
    // An unvalidated input may contain credentials.
    override fun toString() = provider.title
}

@Serializable internal data class EndpointStatus(
    val eligible: Boolean, val sampleOnly: Boolean, val enabled: Boolean,
    val endpoint: Endpoint? = null, val endpointId: String? = null, val loopback: Boolean,
) {
    fun selected() = endpoint?.takeIf { enabled && endpointId != null } ?: throw MailError("endpointOff")
}

internal enum class WritingTask(val title: String) {
    write("Write"), shorten("Shorten"), expand("Expand"), changeTone("Change tone"), translate("Translate")
}

/** A local copy of the excerpt in the approved prompt, never a lookup of the current mailbox. */
@Serializable internal class EndpointSource(val id: String, val own: Boolean, val text: String)

@Serializable internal class RequestPreview(
    val requestId: String, val expiresAt: Long, val endpoint: Endpoint, val endpointId: String,
    val loopback: Boolean, val instructions: String, val prompt: String, val sourceIds: List<String>,
    val omitted: Int, val withheld: Int, val shortened: Boolean,
    val accountId: String, val threadId: String?, val draftId: String, val sources: List<EndpointSource>,
) {
    fun matches(draft: Draft) = accountId == draft.accountId && threadId == draft.threadId && draftId == draft.id &&
        (sources.isEmpty() || !threadId.isNullOrBlank()) &&
        sources.all { it.id.isNotBlank() && it.text.isNotBlank() } &&
        sources.map { it.id } == sourceIds && sourceIds.distinct().size == sourceIds.size
}

@Serializable internal class EndpointWarning(val kind: String, val text: String)
@Serializable internal class EndpointProposal(
    val proposalId: String, val expiresAt: Long, val message: String, val text: String,
    val sourceIds: List<String>, val revision: Long, val warnings: List<EndpointWarning>,
)

@Serializable private class ModelList(val endpointId: String, val models: List<String>)

internal data class EndpointApproval(val confirmCloud: Boolean, val confirmBilling: Boolean) {
    val complete get() = confirmCloud && confirmBilling
    fun requireComplete() { if (!complete) throw MailError("denied") }
}

/** One per sample store. Serialize selection and vault access across windows, never hold the lock
 * over a provider request. The engine rechecks each ID before transmission and after the response. */
internal class Endpoints(private val engine: Engine, private val keys: Shelf, private val io: CoroutineDispatcher) {
    private val access = Mutex()
    private val selections = mutableStateMapOf<String, EndpointStatus>()
    private val codec = Json { ignoreUnknownKeys = true; explicitNulls = false; encodeDefaults = true }
    private fun requireMatch(matches: Boolean) { if (!matches) throw MailError("conflict") }
    private fun prefix(id: String) = "${id.length}:$id:"
    // The engine's endpointId incorporates the mailbox generation, provider and canonical base.
    private fun slot(id: String, route: EndpointStatus) = prefix(id) + (route.endpointId ?: throw MailError("endpointOff"))
    private fun forget(id: String) = keys.keepOnly(keys.ids().filterNot { it.startsWith(prefix(id)) }.toSet())

    private suspend inline fun <reified T> call(account: Account, action: String, noinline fields: JsonObjectBuilder.() -> Unit = {}): T {
        if (!account.sample) throw MailError("denied")
        return withContext(io) {
            val answer = engine.endpoint(account.id, action, fields)
            codec.decodeFromJsonElement<T>(answer)
        }
    }

    private fun JsonObjectBuilder.confirm(approval: EndpointApproval) {
        put("confirmCloud", approval.confirmCloud); put("confirmBilling", approval.confirmBilling)
    }
    private fun JsonObjectBuilder.target(endpoint: Endpoint) {
        put("endpoint", buildJsonObject {
            put("provider", endpoint.provider.name); put("model", endpoint.model)
            if (endpoint.provider.custom) put("baseUrl", endpoint.baseUrl)
        })
    }
    private fun EndpointStatus.verified(): EndpointStatus {
        if (!eligible || !sampleOnly) throw MailError("denied")
        requireMatch((endpoint != null) == (endpointId != null))
        return this
    }
    fun selection(account: Account) = selections[account.id]
    suspend fun status(account: Account) = call<EndpointStatus>(account, "status").verified().also { selections[account.id] = it }
    suspend fun inspect(account: Account, endpoint: Endpoint) =
        call<EndpointStatus>(account, "inspect") { target(endpoint) }.verified().also {
            requireMatch(it.endpoint?.provider == endpoint.provider && it.endpoint.model == endpoint.model)
        }

    /** Also runs after interrupted cleanup or removal from another window. Never reads a key. */
    suspend fun reconcile() = withContext(io) {
        access.withLock {
            val active = engine.accounts().filter { it.sample }.mapNotNull { account ->
                status(account).takeIf { it.enabled }?.let { slot(account.id, it) }
            }
            keys.keepOnly(active.toSet())
        }
    }

    suspend fun remove(id: String, removeMailbox: suspend () -> Unit) = withContext(io) {
        access.withLock {
            withContext(NonCancellable) { removeMailbox(); selections.remove(id); forget(id) }
        }
    }

    suspend fun disconnect(account: Account, expected: EndpointStatus) = withContext(io) {
        access.withLock {
            requireMatch(status(account) == expected)
            withContext(NonCancellable) {
                val cleared = call<EndpointStatus>(account, "disconnect").verified()
                requireMatch(!cleared.enabled && cleared.endpointId == null)
                selections[account.id] = cleared
                forget(account.id)
            }
        }
    }

    suspend fun setup(account: Account, previous: EndpointStatus, approved: EndpointStatus, key: String?, approval: EndpointApproval) = withContext(io) {
        approval.requireComplete()
        access.withLock {
            val candidate = approved.endpoint ?: throw MailError("endpointOff")
            requireMatch(candidate.model.isNotBlank() && status(account) == previous && inspect(account, candidate) == approved)
            val name = slot(account.id, approved)
            val reuse = previous.enabled && previous.endpointId == approved.endpointId && name in keys.ids() && key == null
            if (!reuse && key.isNullOrBlank() && !approved.loopback) throw MailError("endpointKey")
            withContext(NonCancellable) {
                val saved = call<EndpointStatus>(account, "setup") { target(candidate); confirm(approval) }.verified()
                requireMatch(saved == approved.copy(enabled = true))
                if (!reuse) try {
                    forget(account.id)
                    if (key != null) keys.write(name, key)
                } catch (_: Exception) {
                    // Never fall back to a previous key after a failed replacement.
                    selections[account.id] = call<EndpointStatus>(account, "disconnect").verified()
                    throw MailError("endpointVault")
                }
                selections[account.id] = saved
                saved
            }
        }
    }

    private fun readKey(account: Account, route: EndpointStatus): String? {
        val name = slot(account.id, route)
        if (name in keys.ids()) return keys.read(name)
        if (route.loopback) return null
        throw MailError("endpointKey")
    }

    suspend fun discover(account: Account, approved: EndpointStatus, supplied: String?, approval: EndpointApproval): List<String> = withContext(io) {
        approval.requireComplete()
        val candidate = approved.endpoint ?: throw MailError("endpointOff")
        val key = access.withLock {
            requireMatch(inspect(account, candidate) == approved)
            supplied ?: if (status(account).endpointId == approved.endpointId) readKey(account, approved)
                else if (approved.loopback) null else throw MailError("endpointKey")
        }
        val result = call<ModelList>(account, "discover") {
            target(candidate); put("endpointId", approved.endpointId); confirm(approval)
            if (key != null) put("apiKey", key)
        }
        requireMatch(result.endpointId == approved.endpointId)
        result.models
    }

    suspend fun preview(account: Account, draft: Draft, task: WritingTask, instruction: String): RequestPreview {
        requireMatch(draft.accountId == account.id)
        val route = status(account)
        val destination = route.selected()
        return call<RequestPreview>(account, "preview") {
            put("endpointId", route.endpointId); put("draft", codec.encodeToJsonElement(draft))
            put("task", task.name); put("instruction", instruction)
        }.also {
            requireMatch(it.endpointId == route.endpointId && it.endpoint == destination && it.loopback == route.loopback)
            requireMatch(it.matches(draft) && (task == WritingTask.write || it.sources.isEmpty()))
        }
    }

    suspend fun submit(account: Account, preview: RequestPreview, draft: Draft, approval: EndpointApproval) = withContext(io) {
        approval.requireComplete()
        requireMatch(draft.accountId == account.id && preview.matches(draft))
        val key = access.withLock {
            val route = status(account)
            requireMatch(route.selected() == preview.endpoint && route.endpointId == preview.endpointId && route.loopback == preview.loopback)
            readKey(account, route)
        }
        call<EndpointProposal>(account, "submit") {
            put("endpointId", preview.endpointId); put("requestId", preview.requestId); confirm(approval)
            put("draft", codec.encodeToJsonElement(draft))
            if (key != null) put("apiKey", key)
        }.also { requireMatch(it.revision == draft.revision && it.sourceIds == preview.sourceIds) }
    }

    suspend fun check(account: Account, proposal: EndpointProposal, draft: Draft, message: String) = withContext(io) {
        requireMatch(draft.accountId == account.id && draft.revision == proposal.revision)
        call<Draft>(account, "check") {
            put("proposalId", proposal.proposalId); put("draft", codec.encodeToJsonElement(draft))
            if (message != proposal.message) put("message", message)
        }.also { requireMatch(it == draft.copy(body = it.body, revision = draft.revision + 1)) }
    }

    suspend fun cancel(account: Account, id: String) {
        if (account.sample) engine.endpoint(account.id, "cancel") { put("id", id) }
    }
}
