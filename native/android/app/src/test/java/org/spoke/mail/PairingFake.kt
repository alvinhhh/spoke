package org.spoke.mail

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.yield
import kotlinx.serialization.json.*

/** Made-up Macs, codes and invitations. */
internal val STUDIO = PairedDevice("a1b2c3d4e5f60718", "Studio Mac", NOW - 86_400, NOW - 60)
internal val TRAVEL = PairedDevice("0f1e2d3c4b5a6978", "Travel Mac", NOW)
internal const val PAIRING_CODE = "482915"
internal const val INVITATION = "spoke-pair-1,192.0.2.20:48972,c2FtcGxlLWtleQ,c2FtcGxlLXNlY3JldA,1797329400"

/**
 * The engine's pairing commands in memory, as crates/core/src/pairing answers them: what each command takes and needs,
 * when it waits, and which handles it spends. A test plays the Mac and its owner. Mail and drafts come from the shared fake.
 */
internal class FakePairing(private val fake: FakeEngine) {
    // Rust writes null where something is missing.
    private val codec = Json { encodeDefaults = true; ignoreUnknownKeys = true }
    val client = Pairing({ fake.accounts }, ::answer)
    val calls = mutableListOf<JsonObject>()
    fun asked(action: String) = calls.filter { it["action"] == JsonPrimitive(action) }
    /** Error codes to answer with instead, by action. */
    val failures = mutableMapOf<String, String>()
    /** Waiting commands whose caller gave up. */
    val abandoned = mutableListOf<String>()

    var enabled = false
    var device: PairedDevice? = null
    /** The Mac that a restart would bring back. */
    var stored: PairedDevice? = null
    val permitted = mutableSetOf<String>()
    var session = false; private set
    var reachability = Reachability.online
    fun pair(mac: PairedDevice = STUDIO) { enabled = true; device = mac; stored = mac }

    // The Mac and its owner

    /** The Mac that shows a code. */
    var mac = STUDIO
    /** Clear it to let a prompt expire, or to decline it on the Mac. */
    val prompts = mutableListOf<DesktopPrompt>()
    /** Set to keep a scan waiting for its connection. */
    var connection: CompletableDeferred<Unit>? = null
    private var typing: CompletableDeferred<Unit>? = null
    private var writing: CompletableDeferred<String>? = null
    fun typeCode() { checkNotNull(typing).complete(Unit) }
    fun refusePairing(code: String) { checkNotNull(typing).completeExceptionally(MailError(code)) }
    fun write(text: String) { checkNotNull(writing).complete(text) }
    fun refuseWriting(code: String) { checkNotNull(writing).completeExceptionally(MailError(code)) }
    /** The messages that a text is said to come from, if not the newest one. */
    var sources: List<String>? = null
    /** Changes the draft that comes back, as a faulty engine might. */
    var tamper: (Draft) -> Draft = { it }

    private class Request(
        val accountId: String, val draft: Draft, val saved: Draft?, val thread: List<Message>, val until: Long, val handles: MutableList<String>,
    ) {
        var text = ""
        var answer: CompletableDeferred<String>? = null
    }
    private val requests = mutableListOf<Request>()
    /** How many requests could still be used. */
    val open get() = requests.size
    private var count = 0
    private fun handle(kind: String) = "$kind-${++count}"

    private fun JsonObject.text(name: String) = getValue(name).jsonPrimitive.content
    private fun JsonObject.draft() = codec.decodeFromJsonElement<Draft>(getValue("draft"))
    private inline fun <reified T> json(value: T) = codec.encodeToJsonElement(value)
    private fun fail(action: String) { failures[action]?.let { throw MailError(it) } }

    /** Optional fields end in a question mark. The engine refuses any other field, and a command that lacks one it needs. */
    private val fields = mapOf(
        "status" to "", "enable" to "", "disable" to "", "pause" to "", "poll" to "", "reachability" to "",
        "permission" to "accountId enabled? deviceId?", "remove" to "deviceId", "scan" to "invitation", "approveDesktop" to "promptId", "decline" to "promptId",
        "prepare" to "accountId draft instruction", "approveRequest" to "accountId draft requestId", "sendRequest" to "accountId draft approvalId",
        "apply" to "accountId draft proposalId message?", "dismiss" to "accountId handle",
    )
    private fun inspect(command: JsonObject) {
        val known = fields[command.text("action")]?.split(' ')?.filter { it.isNotEmpty() } ?: throw MailError("invalid")
        val given = command.keys - setOf("op", "action")
        val needed = known.filterNot { it.endsWith('?') }
        if (command["op"] != JsonPrimitive("pairing") || !given.containsAll(needed) || !known.map { it.removeSuffix("?") }.containsAll(given))
            throw MailError("invalid")
    }

    private fun status() = buildJsonObject {
        put("enabled", enabled); put("devices", json(listOfNotNull(device.takeIf { enabled }))); put("address", JsonNull)
    }
    private fun forget(code: String, ends: (Request) -> Boolean) {
        val ended = requests.filter(ends)
        requests.removeAll(ended)
        ended.forEach { it.answer?.completeExceptionally(MailError(code)) }
    }
    private fun pause() {
        session = false
        prompts.clear()
        typing?.completeExceptionally(MailError("cancelled"))
        forget("cancelled") { true }
    }
    /** Waits for the other person, but no longer than the engine would. */
    private suspend fun <T : Any> CompletableDeferred<T>.answered(action: String, seconds: Long): T =
        try { withTimeoutOrNull(seconds * 1000) { await() } ?: throw MailError("expired") }
        catch (e: CancellationException) { abandoned += action; throw e }

    /** Spends a handle, even if its request no longer fits the draft. */
    private fun take(command: JsonObject, handle: String): Request {
        val request = requests.find {
            it.accountId == command.text("accountId") && it.handles.last() == command.text(handle) && it.answer?.isActive != true
        } ?: throw MailError("unavailable")
        requests -= request
        recheck(request, command.draft())
        return request
    }
    private fun mailbox(id: String): Account {
        val account = fake.accounts.singleOrNull { it.id == id } ?: throw MailError("wrongAccount")
        if (!account.sample && account.provider == Provider.gmail) throw MailError("denied")
        return account
    }
    private fun checkDraft(id: String, draft: Draft) {
        val account = mailbox(id)
        if (draft.accountId != id || id !in permitted) throw MailError("denied")
        if (draft.id in fake.outbox || !account.sample && fake.drafts[draft.id] != draft) throw MailError("conflict")
    }
    private fun recheck(request: Request, draft: Draft) {
        checkDraft(request.accountId, draft)
        if (draft != request.draft || fake.drafts[draft.id] != request.saved || fake.thread(checkNotNull(draft.key)) != request.thread)
            throw MailError("conflict")
        if (fake.now() >= request.until) throw MailError("unavailable")
    }

    /** What [client] calls. A test can put itself in between to hold an answer back. */
    suspend fun answer(command: JsonObject): JsonElement {
        calls += command
        yield() // The engine never answers on the main thread.
        inspect(command)
        val action = command.text("action")
        if (!session && action !in setOf("status", "enable", "disable", "pause", "permission")) throw MailError("unavailable")
        // These two have done part of their work when they fail.
        if (action !in setOf("disable", "remove")) fail(action)
        return when (action) {
            "status" -> { session = enabled; status() }
            "enable" -> { enabled = true; session = true; status() }
            "pause" -> { pause(); JsonNull }
            "disable" -> { pause(); enabled = false; permitted.clear(); fail(action); device = null; stored = null; JsonNull }
            "permission" -> {
                val id = command.text("accountId")
                if (command["enabled"] != JsonPrimitive(false)) mailbox(id)
                when (command["enabled"]) {
                    JsonPrimitive(true) -> {
                        if (!enabled) throw MailError("unavailable")
                        if (command["deviceId"] != null && command.text("deviceId") != device?.id) throw MailError("conflict")
                        permitted += id
                    }
                    JsonPrimitive(false) -> { permitted -= id; forget("cancelled") { it.accountId == id } }
                    else -> {}
                }
                buildJsonObject { put("enabled", id in permitted) }
            }
            "remove" -> {
                if (typing != null || device?.id.let { it != null && it != command.text("deviceId") }) throw MailError("conflict")
                device = null
                permitted.clear()
                forget("unavailable") { true }
                fail(action)
                stored = null
                status()
            }
            "reachability" -> json(reachability)
            "poll" -> JsonObject(status() + ("prompts" to json(prompts.toList())))
            "scan" -> {
                if (prompts.isNotEmpty()) throw MailError("conflict")
                val prompt = DesktopPrompt(handle("prompt"), "desktop", mac.name, PAIRING_CODE, device)
                // The Mac can have answered just before someone gave up. Then the prompt is open all the same.
                try { connection?.answered(action, 60) } finally { if (session) prompts += prompt }
                json(prompt)
            }
            "approveDesktop" -> {
                val prompt = prompts.find { it.promptId == command.text("promptId") } ?: throw MailError("conflict")
                permitted.clear()
                // It stays listed with its code until this ends.
                try { CompletableDeferred<Unit>().also { typing = it }.answered(action, 120) } finally { prompts -= prompt; typing = null }
                forget("unavailable") { true }
                pair(mac)
                json(mac)
            }
            "decline" -> {
                val prompt = prompts.find { it.promptId == command.text("promptId") } ?: throw MailError("conflict")
                val approval = typing
                if (approval == null) prompts -= prompt else approval.completeExceptionally(MailError("cancelled"))
                JsonNull
            }
            "prepare" -> {
                val draft = command.draft()
                val account = mailbox(command.text("accountId"))
                checkDraft(account.id, draft)
                val thread = fake.thread(draft.key ?: throw MailError("invalid"))
                val wish = command.text("instruction")
                if (wish.toByteArray().size > 1024) throw MailError("tooLarge")
                val target = device ?: throw MailError("notPaired")
                forget("cancelled") { it.draft.id == draft.id }
                val request = Request(account.id, draft, fake.drafts[draft.id], thread, fake.now() + 900, mutableListOf(handle("request")))
                requests += request
                val excerpts = thread.map { PairedExcerpt(it.from == account.email, it.body) }
                json(PairedRequest(request.handles.last(), target, PairedBrief(wish, excerpts), request.until))
            }
            "approveRequest" -> {
                val request = take(command, "requestId")
                request.handles += handle("approval")
                requests += request
                buildJsonObject { put("approvalId", request.handles.last()) }
            }
            "sendRequest" -> {
                val request = take(command, "approvalId")
                val answer = CompletableDeferred<String>().also { writing = it; request.answer = it }
                requests += request
                try { request.text = answer.answered(action, request.until - fake.now()) } finally { requests -= request }
                recheck(request, command.draft())
                request.handles += handle("proposal")
                requests += request
                json(PairedProposal(request.handles.last(), request.text, BodyParts(request.draft.body).with(request.text),
                    sources ?: listOf(request.thread.last().id), listOf(EndpointWarning("amount", "USD 700")), request.until))
            }
            "apply" -> {
                val request = take(command, "proposalId")
                val text = command["message"]?.jsonPrimitive?.content ?: request.text
                json(tamper(request.draft.copy(body = BodyParts(request.draft.body).with(text), revision = request.draft.revision + 1)))
            }
            "dismiss" -> { forget("cancelled") { it.accountId == command.text("accountId") && command.text("handle") in it.handles }; JsonNull }
            else -> throw MailError("invalid")
        }
    }
}
