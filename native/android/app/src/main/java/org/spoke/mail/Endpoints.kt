package org.spoke.mail

import androidx.compose.runtime.mutableStateMapOf
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*
import java.net.URI
import java.net.URISyntaxException

internal enum class ModelProvider(val title: String, val custom: Boolean = false) {
    openai("OpenAI"), anthropic("Anthropic"), gemini("Gemini"), mistral("Mistral"), xai("xAI"),
    deepseek("DeepSeek"), ollama("Ollama"), lmStudio("LM Studio"),
    openaiCompatible("OpenAI compatible", true), anthropicCompatible("Anthropic compatible", true);

    val supportsLocal get() = custom || this == ollama || this == lmStudio
    val gmailApiBase get() = when (this) {
        openai -> "https://api.openai.com/v1"
        anthropic -> "https://api.anthropic.com/v1"
        else -> null
    }
}

internal val Account.gmailDirectOnly get() = !sample && provider == Provider.gmail

// Rust converts localhost to 127.0.0.1 before review. A saved local route must use a literal IP.
private fun isLoopback(base: String, input: Boolean): Boolean {
    val url = try { URI(base) } catch (_: URISyntaxException) { throw MailError("denied") }
    if (url.scheme?.lowercase() !in listOf("http", "https") || url.rawUserInfo != null ||
        url.rawQuery != null || url.rawFragment != null || url.port !in -1..65535 || url.port == 0) throw MailError("denied")
    val host = url.host ?: throw MailError("denied")
    if (host.equals("localhost", ignoreCase = true)) {
        if (!input) throw MailError("denied")
        return true
    }
    if (host == "[::1]") return true
    val octets = host.split('.')
    val local = octets.size == 4 && octets.first() == "127" &&
        octets.all { part -> part.toIntOrNull()?.let { it in 0..255 && it.toString() == part } == true }
    if (!local && !url.scheme.equals("https", ignoreCase = true)) throw MailError("denied")
    return local
}

private fun String.cloudModel() = contains(":cloud", ignoreCase = true) || contains("-cloud", ignoreCase = true)

@Serializable internal data class Endpoint(val provider: ModelProvider, val model: String, val baseUrl: String = "") {
    fun isLocal(input: Boolean = false): Boolean {
        val local = if (input && !provider.custom && baseUrl.isEmpty()) provider.supportsLocal
            else isLoopback(baseUrl, input)
        if ((!provider.custom && local != provider.supportsLocal) || (local && model.cloudModel())) throw MailError("denied")
        return local
    }

    fun isDirectApi(input: Boolean = false): Boolean {
        val address = provider.gmailApiBase ?: return false
        return baseUrl == address || (input && baseUrl.isEmpty())
    }

    // An unvalidated input may contain credentials.
    override fun toString() = provider.title
}

@Serializable internal data class EndpointStatus(
    val eligible: Boolean, val sampleOnly: Boolean, val enabled: Boolean,
    val endpoint: Endpoint? = null, val endpointId: String? = null, val loopback: Boolean, val localOnly: Boolean,
    val gmailDirectOnly: Boolean = false,
) {
    fun selected() = endpoint?.takeIf { eligible && enabled && !endpointId.isNullOrBlank() } ?: throw MailError("endpointOff")

    fun canReuseKeyFor(target: EndpointStatus) = eligible && enabled && target.eligible && endpoint != null &&
        endpointId != null && endpointId == target.endpointId && loopback == target.loopback &&
        target.endpoint != null && endpoint.provider == target.endpoint.provider && endpoint.baseUrl == target.endpoint.baseUrl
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
    fun matches(route: EndpointStatus) = route.eligible && route.enabled && endpointId == route.endpointId &&
        endpoint == route.endpoint && loopback == route.loopback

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

internal data class EndpointApproval(
    val confirmCloud: Boolean, val confirmBilling: Boolean, val confirmNoTraining: Boolean = false,
) {
    val complete get() = confirmCloud && confirmBilling
    fun requireComplete() { if (!complete) throw MailError("denied") }
}

/** One per store. Serialize selection and vault access across windows, never hold the lock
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
    private fun EndpointStatus.verified(account: Account): EndpointStatus {
        if (!eligible || sampleOnly != account.sample || localOnly || gmailDirectOnly != account.gmailDirectOnly) throw MailError("denied")
        requireMatch((endpoint != null) == (endpointId != null))
        if (endpoint == null) requireMatch(!enabled && !loopback)
        else {
            requireMatch(!endpointId.isNullOrBlank() && (!enabled || endpoint.model.isNotBlank()))
            if (loopback != endpoint.isLocal() || (gmailDirectOnly && !loopback && !endpoint.isDirectApi())) throw MailError("denied")
        }
        return this
    }
    fun selection(account: Account) = selections[account.id]?.takeIf {
        it.sampleOnly == account.sample && !it.localOnly && it.gmailDirectOnly == account.gmailDirectOnly
    }
    suspend fun status(account: Account) = access.withLock { readStatus(account) }
    private suspend fun readStatus(account: Account): EndpointStatus {
        val saved = call<EndpointStatus>(account, "status")
        if (!saved.eligible) selections.remove(account.id)
        // A blocked saved route can be compared for replacement or removal, never selected.
        if (!account.sample && !saved.eligible && !saved.enabled && saved.sampleOnly &&
            !saved.localOnly && saved.gmailDirectOnly == account.gmailDirectOnly && !saved.loopback && saved.endpoint != null &&
            !saved.endpoint.isLocal() && !saved.endpointId.isNullOrBlank()) {
            return saved
        }
        return saved.verified(account).also { selections[account.id] = it }
    }
    suspend fun inspect(account: Account, endpoint: Endpoint): EndpointStatus {
        val local = endpoint.isLocal(input = true)
        if (account.gmailDirectOnly && !local && !endpoint.isDirectApi(input = true)) throw MailError("denied")
        return call<EndpointStatus>(account, "inspect") { target(endpoint) }.verified(account).also {
            requireMatch(it.endpoint?.provider == endpoint.provider && it.endpoint.model == endpoint.model && it.loopback == local)
        }
    }

    /** Also runs after interrupted cleanup or removal from another window. Never reads a key. */
    suspend fun reconcile() = withContext(io) {
        access.withLock {
            val accounts = engine.accounts()
            selections.keys.retainAll(accounts.mapTo(mutableSetOf()) { it.id })
            val active = accounts.mapNotNull { account ->
                readStatus(account).takeIf { it.enabled }?.let { slot(account.id, it) }
            }
            keys.keepOnly(active.toSet())
        }
    }

    suspend fun remove(id: String, removeMailbox: suspend () -> Unit) = withContext(io) {
        access.withLock {
            withContext(NonCancellable) {
                try { removeMailbox() }
                catch (e: MailError) {
                    // The catalogue may already have committed before file deletion failed.
                    // Preserve the original failure and defer uncertain cleanup to reconcile.
                    if (e.code == "storage") try {
                        val accounts = engine.accountsForStore(sample = selections[id]?.sampleOnly == true)
                        if (accounts.none { it.id == id }) {
                            selections.remove(id)
                            forget(id)
                        }
                    } catch (_: Exception) { /* Retry on the next reconcile. */ }
                    throw e
                }
                selections.remove(id)
                forget(id)
            }
        }
    }

    suspend fun disconnect(account: Account, expected: EndpointStatus) = withContext(io) {
        access.withLock {
            requireMatch(readStatus(account) == expected)
            withContext(NonCancellable) {
                val cleared = call<EndpointStatus>(account, "disconnect").verified(account)
                requireMatch(!cleared.enabled && cleared.endpointId == null)
                selections[account.id] = cleared
                forget(account.id)
            }
        }
    }

    suspend fun setup(account: Account, previous: EndpointStatus, approved: EndpointStatus, key: String?, approval: EndpointApproval) = withContext(io) {
        approval.requireComplete()
        access.withLock {
            val candidate = approved.verified(account).endpoint ?: throw MailError("endpointOff")
            requireMatch(candidate.model.isNotBlank() && readStatus(account) == previous && inspect(account, candidate) == approved)
            val name = slot(account.id, approved)
            val reuse = previous.canReuseKeyFor(approved) && name in keys.ids() && key == null
            if ((key != null && key.isBlank()) || (!reuse && key == null && !approved.loopback)) throw MailError("endpointKey")
            withContext(NonCancellable) {
                val saved = call<EndpointStatus>(account, "setup") { target(candidate); confirm(approval) }.verified(account)
                requireMatch(saved == approved.copy(enabled = true))
                if (!reuse) try {
                    forget(account.id)
                    if (key != null) keys.write(name, key)
                } catch (_: Exception) {
                    // Never fall back to a previous key after a failed replacement.
                    selections[account.id] = call<EndpointStatus>(account, "disconnect").verified(account)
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
        if (!approved.eligible) throw MailError("denied")
        val candidate = approved.endpoint ?: throw MailError("endpointOff")
        val key = access.withLock {
            requireMatch(inspect(account, candidate) == approved)
            if (supplied != null && supplied.isBlank()) throw MailError("endpointKey")
            supplied ?: if (readStatus(account).canReuseKeyFor(approved)) readKey(account, approved)
                else if (approved.loopback) null else throw MailError("endpointKey")
        }
        val result = call<ModelList>(account, "discover") {
            target(candidate); put("endpointId", approved.endpointId); confirm(approval)
            if (key != null) put("apiKey", key)
        }
        requireMatch(result.endpointId == approved.endpointId)
        if (approved.loopback) result.models.filterNot { it.cloudModel() } else result.models
    }

    suspend fun preview(account: Account, draft: Draft, task: WritingTask, instruction: String): RequestPreview {
        requireMatch(draft.accountId == account.id)
        val route = status(account)
        route.selected()
        return call<RequestPreview>(account, "preview") {
            put("endpointId", route.endpointId); put("draft", codec.encodeToJsonElement(draft))
            put("task", task.name); put("instruction", instruction)
        }.also {
            requireMatch(it.matches(route) && selection(account) == route)
            requireMatch(it.matches(draft) && (task == WritingTask.write || it.sources.isEmpty()))
        }
    }

    suspend fun submit(account: Account, preview: RequestPreview, draft: Draft, approval: EndpointApproval) = withContext(io) {
        approval.requireComplete()
        val needsNoTraining = account.gmailDirectOnly && !preview.loopback
        if (needsNoTraining && !approval.confirmNoTraining) throw MailError("denied")
        requireMatch(draft.accountId == account.id && preview.matches(draft))
        val key = access.withLock {
            val route = readStatus(account)
            requireMatch(preview.matches(route))
            readKey(account, route)
        }
        call<EndpointProposal>(account, "submit") {
            put("endpointId", preview.endpointId); put("requestId", preview.requestId); confirm(approval)
            if (needsNoTraining) put("confirmNoTraining", approval.confirmNoTraining)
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
        engine.endpoint(account.id, "cancel") { put("id", id) }
    }
}
