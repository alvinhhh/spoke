package org.spoke.mail

import java.time.Instant
import kotlinx.serialization.json.*

/** A Tuesday morning, so weekdays in the sample mail stay believable. */
internal val NOW = Instant.parse("2026-12-15T10:05:00Z").epochSecond

/** Stands in for the Rust engine. It holds the shared sample mail in memory and follows docs/bindings.md. */
internal class FakeEngine(val now: () -> Long = { NOW }) : Bridge {
    private val codec = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = false }
    val calls = mutableListOf<JsonObject>()
    /** Error codes to answer with instead, by operation. */
    val failures = mutableMapOf<String, String>()
    /** Lose the next successful reply after the operation has taken effect. */
    val loseReply = mutableSetOf<String>()
    /** Lose every reply in a bounded failure scenario, including any immediate retry. */
    val lostReplies = mutableSetOf<String>()
    /** Fixed answers, by operation. */
    val answers = mutableMapOf<String, JsonElement>()
    /** Limit each subsequent mutation to this many requested conversations. */
    val mutationCounts = ArrayDeque<Int>()

    val accounts = mutableListOf<Account>()
    val messages = mutableListOf<Message>()
    val drafts = linkedMapOf<String, Draft>()
    private val newCompositions = mutableSetOf<Pair<String, String>>()
    val previouslySeparate = mutableSetOf<Pair<String, String>>()
    val changedRecipients = mutableSetOf<String>()
    private val recoveries = mutableMapOf<String, Pair<JsonObject, Draft>>()
    private val retired = mutableSetOf<String>()
    private val discarded = mutableMapOf<Pair<String, String>, FakeTracking.Choice>()
    private val replyParents = mutableMapOf<Pair<String, String>, String>()
    val gmailAlternates = mutableMapOf<String, List<String>>()
    val draftSenders = mutableMapOf<String, String>()
    val outbox = linkedMapOf<String, Outbox>()
    var includeToPreview = false
    val issues = mutableMapOf<String, DeliveryIssues>()
    val followUps = mutableMapOf<ThreadKey, List<FollowUp>>()
    private val followUpReceipts = mutableMapOf<String, Triple<ThreadKey, List<FollowUp>, List<FollowUp>>>()
    val assisted = mutableSetOf<String>()
    /** Answers a sync of the given mailbox. */
    var sync: (String) -> SyncResult = { SyncResult(more = false, changed = 0) }
    /** The app password that mail servers accept here. */
    var accepted = "abcd-efgh"
    var smtpPassword: String? = null
    private fun acceptsLogin(request: JsonObject): Boolean {
        val outgoing = smtpPassword ?: return request["appPassword"] == JsonPrimitive(accepted)
        return request["appPassword"] == buildJsonObject {
            put("incoming", accepted)
            put("outgoing", outgoing)
        }
    }
    val servers = mutableMapOf<String, MailServerSettings>()
    /** Mailboxes whose app password was refused. The engine does not try these again unasked. */
    val refused = mutableSetOf<String>()
    private val standardReceipts = mutableMapOf<String, String>()
    var standardSyncLogins = 0
        private set
    var retryAfter: Long? = null
    val lastSyncedAt = mutableMapOf<String, Long>()
    val inboxCheckedAt = mutableMapOf<String, Long>()
    var incomplete = false
    var offlineAccounts = emptySet<String>()
    val tracking = FakeTracking(this)
    val openActivity = FakeOpenActivity(this)

    val organization = FakeOrganization(this)

    private val searches = mutableMapOf<String, MutableMap<String, String>>()
    /** One edit call can commit several mailbox databases. */
    val savedSearchWrites = mutableListOf<String>()
    var failAfterFirstSearchWrite = false
    val snoozed = mutableMapOf<ThreadKey, Long>()
    private val groups = mutableMapOf<ThreadKey, String>()
    private val receipts = mutableMapOf<String, Pair<List<ThreadKey>, () -> Unit>>()
    private class Made(val basis: Draft, val thread: List<Message>, val text: String)
    var editWarnings = emptyList<DraftWarning>()
    private val proposals = mutableMapOf<String, Made>()
    private val history = mutableListOf<List<ThreadKey>>()
    private var lastMessageChange = 1
    private var ids = 0
    private var tickets = 0

    fun operations(name: String) = synchronized(this) { calls.filter { it.text("op") == name } }
    /** Mail that arrives by syncing. */
    fun deliver(message: Message) { messages.removeAll { it.id == message.id }; messages += message; changed(listOf(message.key)) }
    fun thread(key: ThreadKey) = messages.filter { it.key == key }.sortedBy { it.at }
    private fun latest(key: ThreadKey) = thread(key).lastOrNull { it.folder != "drafts" }
    fun readerThread(key: ThreadKey) = latest(key).let { latest ->
        thread(key).map { mail ->
            mail.copy(attachments = mail.attachments.map { it.copy(data = "") },
                composeVersion = if (mail.id == latest?.id) composeVersion(mail) else null)
        }
    }
    /** Everything a reply or forward copies. Reading, starring and filing leave it alone. */
    private fun composeVersion(mail: Message) = mail.run {
        "v" + listOf(from, replyTo, to, cc, subject, body, attachments, at, "spoke:body-unavailable" in labels).hashCode()
    }
    fun composeSource(key: ThreadKey) = latest(key)!!.let { ComposeSource(it.id, composeVersion(it)) }
    fun changed(keys: List<ThreadKey>) {
        history += keys
        lastMessageChange = history.size + 1
    }

    fun install(sample: Boolean = true) = apply {
        val blank = Json.parseToJsonElement("""{"senderName":"","to":[],"cc":[],"subject":"","body":"","unread":false,
            "starred":false,"labels":[],"attachments":[],"revision":"1"}""").jsonObject
        fun file(name: String) = checkNotNull(javaClass.getResource("/$name")).readText()
        accounts += codec.decodeFromString<List<Account>>(file("accounts.json")).map { it.copy(sample = sample) }
        messages += Json.parseToJsonElement(file("messages.json")).jsonArray.map { entry ->
            val mail = codec.decodeFromJsonElement<Message>(JsonObject(blank + entry.jsonObject))
            mail.copy(at = now() + mail.at, to = mail.to.ifEmpty { listOf(accounts.first { it.id == mail.accountId }.email) })
        }
    }

    override fun open(directory: String, key: String) = 1L
    override fun cancel(handle: Long, requestId: Long) {}
    override fun close(handle: Long) {}
    override fun call(handle: Long, requestId: Long, json: String): String = synchronized(this) {
        val request = Json.parseToJsonElement(json).jsonObject
        calls += request
        val op = request.text("op")
        try {
            failures[op]?.let { throw MailError(it) }
            val data = answers[op] ?: answer(op, request)
            if (loseReply.remove(op) || op in lostReplies) throw MailError("storage")
            buildJsonObject { put("ok", true); put("data", data) }
        } catch (e: MailError) { buildJsonObject { put("ok", false); put("error", e.code) } }.toString()
    }

    private val Message.key get() = ThreadKey(accountId, threadId)
    private fun JsonObject.maybe(name: String) = this[name]?.jsonPrimitive?.contentOrNull
    private fun JsonObject.text(name: String) = maybe(name) ?: throw MailError("invalid")
    private fun JsonObject.long(name: String) = this[name]?.jsonPrimitive?.long ?: throw MailError("invalid")
    private fun JsonObject.thread() = ThreadKey(text("accountId"), text("threadId"))
    private fun JsonObject.keys() = codec.decodeFromJsonElement<List<ThreadKey>>(getValue("keys"))
    private fun JsonObject.draft() = codec.decodeFromJsonElement<Draft>(getValue("draft"))
    private fun account(id: String) = accounts.find { it.id == id } ?: throw MailError("unavailable")
    private inline fun <reified T> json(value: T) = codec.encodeToJsonElement(value)
    private fun draftAnswer(draft: Draft): JsonElement {
        val key = draft.accountId to draft.id
        return buildJsonObject {
            json(draft).jsonObject.forEach { (name, value) -> put(name, value) }
            if (key in newCompositions) put("newComposition", true)
            if (key in previouslySeparate) put("wasSeparate", true)
        }
    }

    private fun copyAnswer(original: Draft, copy: Draft): JsonElement {
        if (original.accountId to original.id in previouslySeparate) previouslySeparate += copy.accountId to copy.id
        return draftAnswer(copy)
    }

    private fun savedSearches(): JsonArray {
        val groups = sortedMapOf<Pair<String, String>, MutableList<String>>(compareBy({ it.first }, { it.second }))
        for (owner in accounts.sortedBy { it.id }) {
            for ((name, query) in searches[owner.id].orEmpty()) {
                groups.getOrPut(name to query) { mutableListOf() }.add(owner.id)
            }
        }
        return buildJsonArray {
            for ((key, ids) in groups) {
                val choices = if (ids.size == accounts.size) listOf(ids) else ids.map { listOf(it) }
                for (choice in choices) add(buildJsonObject {
                    put("name", key.first); put("query", key.second); put("accountIds", json(choice))
                })
            }
        }
    }

    private fun editSavedSearch(request: JsonObject): JsonElement {
        val ids = codec.decodeFromJsonElement<List<String>>(request.getValue("accountIds"))
        val name = request.text("name")
        val query = request.text("query")
        val remove = request.getValue("remove").jsonPrimitive.boolean
        if (name.isBlank() || name.toByteArray().size > 120 || query.isBlank() ||
            ids.isEmpty() || ids.size != ids.toSet().size) throw MailError("invalid")
        val changes = ids.filter { id ->
            if (accounts.none { it.id == id }) throw MailError("wrongAccount")
            val stored = searches[id]?.get(name)
            if (stored != query && (remove || stored != null)) throw MailError("conflict")
            remove || stored == null
        }
        for (id in changes) {
            val saved = searches.getOrPut(id) { mutableMapOf() }
            if (remove) saved.remove(name) else saved[name] = query
            savedSearchWrites += id
            if (failAfterFirstSearchWrite) {
                failAfterFirstSearchWrite = false
                throw MailError("storage")
            }
        }
        return JsonNull
    }

    private fun answer(op: String, request: JsonObject): JsonElement = when (op) {
        "accounts" -> json(accounts)
        "confirmAddress" -> {
            val current = account(request.text("accountId"))
            if (current.email != request.text("previousAddress")) throw MailError("conflict")
            val updated = current.copy(email = request.text("newAddress"))
            accounts[accounts.indexOf(current)] = updated
            answers.remove("status")
            json(updated)
        }
        "list" -> list(request)
        "thread" -> json(readerThread(request.thread()).ifEmpty { throw MailError("unavailable") })
        "replySource" -> {
            val key = request.thread()
            val parent = replyParents[key.accountId to request.text("draftId")] ?: throw MailError("unavailable")
            val mail = readerThread(key).filter { it.folder != "drafts" }
            val index = mail.indexOfFirst { it.id == parent }
            if (index < 0) throw MailError("conflict")
            json(ReplySource(mail[index], newer = mail.lastIndex - index, earlier = index))
        }
        "attachment" -> json(messages.first { it.id == request.text("messageId") }.attachments[request.long("index").toInt()])
        "mutate" -> mutate(request.keys(), request.getValue("action").jsonObject, mutationCounts.removeFirstOrNull())
        "markViewedRead" -> {
            val key = request.thread()
            val viewed = request.getValue("messages").jsonArray.map {
                it.jsonObject.text("id") to it.jsonObject.text("revision")
            }.toSet()
            val before = thread(key).filter {
                it.unread && it.folder != "drafts" && (it.id to it.revision) in viewed
            }.associateBy { it.id }
            if (before.isEmpty()) receipt(emptyList(), 0) {} else {
                messages.replaceAll { if (it.key == key && it.id in before) it.copy(unread = false) else it }
                receipt(listOf(key), 1) {
                    messages.replaceAll { if (it.key == key) before[it.id] ?: it else it }
                }
            }
        }
        "snooze" -> {
            val keys = request.keys()
            val before = keys.associateWith { snoozed[it] ?: 0 }
            receipt(keys, keys.size) { snoozed += before }.also { keys.forEach { snoozed[it] = request.long("until") } }
        }
        "undo" -> {
            val (keys, revert) = receipts.remove(request.text("receipt")) ?: throw MailError("unavailable")
            revert(); organization.reversed(request.text("receipt")); changed(keys); JsonNull
        }
        "rules", "cleanupArchive", "achievements" -> organization.answer(op, request)
        "compose" -> compose(request)
        "beginReply" -> buildJsonObject {
            put("draft", compose(request))
            put("resumed", false)
            put("recipientsChanged", false)
        }
        "identity" -> json(draftSenders[request.draft().id] ?: account(request.text("accountId")).email)
        "senderOptions" -> {
            val mailbox = account(request.text("accountId"))
            if (!mailbox.usesGmailSenders) throw MailError("invalid")
            val addresses = listOf(mailbox.email) + gmailAlternates[mailbox.id].orEmpty()
            val previous = request.maybe("draftId")?.let { id ->
                if (drafts[id]?.accountId != mailbox.id) throw MailError("wrongAccount")
                draftSenders[id]?.takeUnless { it in addresses }
            }
            json(SenderOptions(mailbox.id, mailbox.email, addresses, previous))
        }
        "copyFromPrimary" -> {
            val id = request.text("draftId")
            val original = drafts[id] ?: throw MailError("unavailable")
            val mailbox = account(request.text("accountId"))
            val sender = request.text("sender")
            if (original.accountId != mailbox.id || sender != draftSenders[id] ||
                sender == mailbox.email || sender in gmailAlternates[mailbox.id].orEmpty()) throw MailError("wrongAccount")
            request.checkRevision(id)
            copyAnswer(original, save(original.copy(id = "copy-${++ids}", sendAt = null, remindAt = null, revision = 1)))
        }
        "recoverDraft" -> {
            val old = request.draft()
            val sender = request.text("sender")
            val recoveryId = request.maybe("recoveryId")
            val prior = recoveryId?.let { recoveries[it] }
            if (prior != null) {
                val (original, copy) = prior
                if (request != original || drafts[copy.id] != copy || copy.id in outbox) throw MailError("conflict")
                draftAnswer(copy)
            } else {
                val owner = account(old.accountId)
                if (sender !in owner.addresses && sender != draftSenders[old.id]) throw MailError("wrongAccount")
                val restore = request["restoreDelivery"]?.let { codec.decodeFromJsonElement<TrackingSettings>(it) }
                val key = owner.id to old.id
                val deleted = discarded[key]
                if (restore != null) {
                    if (restore.accountId != owner.id || restore.sample != owner.sample) throw MailError("wrongAccount")
                    if (recoveryId == null || deleted == null) throw MailError("invalid")
                }
                val parent = replyParents[key]
                val undo = request["undoDiscard"] == JsonPrimitive(true) && !recoveryId.isNullOrBlank() && deleted != null
                val keepThread = old.id !in retired || undo && messages.any { it.key == old.key && it.id == parent }
                val saved = save(old.copy(id = "copy-${++ids}", threadId = old.threadId.takeIf { keepThread },
                    sendAt = null, remindAt = null, revision = 1))
                if (saved.threadId != null && parent != null) replyParents[owner.id to saved.id] = parent
                draftSenders[saved.id] = sender
                if (old.id in retired) {
                    val origin = restore?.origin?.takeIf {
                        restore.pixel && it == deleted?.imageOrigin && it == tracking.defaults[owner.id]?.origin
                    }
                    val footer = deleted?.spokeFooter ?: tracking.defaults[owner.id]?.spokeFooter ?: true
                    val copyKey = owner.id to saved.id
                    tracking.choices[copyKey] = tracking.choice(copyKey, origin,
                        receipt = restore?.receipt == true && deleted?.receipt == true,
                        spokeFooter = footer && restore?.spokeFooter != false)
                }
                if (recoveryId != null) recoveries[recoveryId] = request to saved
                copyAnswer(old, saved)
            }
        }
        "save" -> {
            val draft = request.draft()
            val first = draft.id !in drafts
            if (drafts[draft.id] != draft) request.checkRevision(draft.id)
            val saved = save(draft)
            if (first) draft.key?.let { history += listOf(it) }
            draftAnswer(saved)
        }
        "mailboxOverview" -> {
            val scope = request.maybe("accountId")
            buildJsonObject {
                put("drafts", json(request.draftPage(request.maybe("draftAccountId") ?: scope)))
                put("delivery", json(accounts.filter { scope == null || it.id == scope }.associate { it.id to delivery(it.id) }))
                put("outbox", json(outbox.values.filter { scope == null || it.accountId == scope }))
                put("searches", buildJsonObject {})
            }
        }
        "draftRows" -> json(request.draftPage(request.maybe("accountId")))
        "draftCc" -> {
            val draft = waiting().find { it.id == request.text("draftId") } ?: throw MailError("conflict")
            if (draft.accountId != request.text("accountId")) throw MailError("wrongAccount")
            if (draft.revision != request.long("expectedRevision") || draft.cc.isBlank()) throw MailError("conflict")
            val cc = draft.cc
            buildJsonObject {
                put("accountId", draft.accountId); put("draftId", draft.id); put("revision", draft.revision)
                put("ccPreview", if (cc.codePointCount(0, cc.length) > 500) cc.substring(0, cc.offsetByCodePoints(0, 500)) + "…" else cc)
            }
        }
        "threadDraftRows" -> {
            val key = request.thread()
            json(request.draftPage(key.accountId, key.threadId))
        }
        "openThreadDraft" -> {
            val key = request.thread()
            val id = request.text("draftId")
            val draft = drafts[id] ?: throw MailError("conflict")
            val single = request["requireSingle"]?.jsonPrimitive?.booleanOrNull ?: throw MailError("invalid")
            val issues = delivery(key.accountId)
            if (draft.key != key || draft.revision != request.long("expectedRevision") || id in outbox ||
                single && waiting().count { it.key == key } != 1 ||
                issues.drafts.any { it.draftId == id && it.state == "unconfirmed" } ||
                issues.uncertain.any { it.draftId == id }) throw MailError("conflict")
            json(ReplyStart(draft, resumed = true, recipientsChanged = id in changedRecipients,
                replyContext = ReplyContext(draftSenders[id] ?: account(key.accountId).email, true, draft.body)))
        }
        "openDraft" -> draftAnswer(waiting().find { it.id == request.text("draftId") } ?: throw MailError("unavailable"))
        "keepLocal" -> { settle(request); draftAnswer(drafts.getValue(request.text("draftId"))) }
        "retryDraft" -> { settle(request); JsonNull }
        "discard" -> {
            val id = request.text("draftId")
            val key = request.text("accountId") to id
            if (key !in discarded || id in drafts) {
                request.checkRevision(id)
                if (id in outbox) throw MailError("conflict")
                discarded[key] = tracking.discard(key)
                settle(request); drafts -= id; retired += id
            }
            JsonNull
        }
        "deliveryIssues" -> json(delivery(account(request.text("accountId")).id))
        "queue", "queueAndDone", "queueSeparately" -> {
            val draft = request.draft()
            request.checkRevision(draft.id)
            val key = draft.accountId to draft.id
            val separateCount = if (op == "queueSeparately") {
                val count = recipients(draft.to).size
                if (key !in newCompositions || "acknowledgeGroup" in request ||
                    draft.threadId != null || draft.cc.isNotBlank() || draft.bcc.isNotBlank() ||
                    count !in 2..25 || request["recipientCount"] != JsonPrimitive(count)) throw MailError("invalid")
                if (!tracking.matches(draft, request["delivery"])) throw MailError("deliveryChanged")
                count
            } else null
            when (issues[draft.accountId]?.drafts?.find { it.draftId == draft.id }?.state) {
                "conflict" -> throw MailError("conflict")
                "missing" -> if (request["acknowledgeMissing"] != JsonPrimitive(true)) throw MailError("draftMissing")
            }
            if (separateCount == null && key in previouslySeparate &&
                (draft.cc.isNotBlank() || draft.bcc.isNotBlank() || recipients(draft.to).size != 1) &&
                (request["acknowledgeGroup"] != JsonPrimitive(true) || request["expectedRevision"] != JsonPrimitive(draft.revision)))
                throw MailError("groupConfirmationRequired")
            save(draft)
            if (separateCount != null) previouslySeparate += key
            tracking.capture(draft)
            val due = draft.sendAt?.let { maxOf(it, now() + 10) }
                ?: (now() + (request["undoSeconds"]?.jsonPrimitive?.int ?: 10))
            json(Outbox(draft.accountId, draft.id, draft.subject, due, "queued", "send-" + ++tickets,
                toPreview = draft.to.takeIf { includeToPreview }, separateCount = separateCount)
                .also { outbox[draft.id] = it })
        }
        "deliverySchedule" -> json(outbox.values.filter { it.state == "queued" }
            .groupBy { it.accountId }.mapValues { (_, items) -> maxOf(items.minOf { it.due }, retryAfter ?: 0L) })
        "outbox" -> json(outbox.values.filter { request.maybe("accountId") in setOf(null, it.accountId) })
        "cancelSend" -> {
            if (outbox[request.text("draftId")]?.ticket != request.text("ticket")) throw MailError("conflict")
            if (outbox[request.text("draftId")]?.state !in setOf("queued", "failed")) throw MailError("uncertain")
            outbox -= request.text("draftId"); draftAnswer(drafts.getValue(request.text("draftId")))
        }
        "rescheduleSend" -> {
            val item = outbox[request.text("draftId")]
            val until = request.long("until")
            if (item == null || item.accountId != request.text("accountId") || item.ticket != request.text("ticket") ||
                item.state != "queued") throw MailError("conflict")
            if (until < now() + 10 || drafts[item.draftId]?.remindAt?.let { until >= it } == true) throw MailError("invalid")
            drafts[item.draftId]?.let { drafts[item.draftId] = it.copy(sendAt = until) }
            json(item.copy(due = until, ticket = "send-" + ++tickets).also { outbox[item.draftId] = it })
        }
        "abandon" -> {
            if (request["confirmed"] != JsonPrimitive(true)) throw MailError("uncertain")
            outbox -= request.text("draftId"); draftAnswer(drafts.getValue(request.text("draftId")))
        }
        "tick" -> { outbox.values.filter { it.due <= now() && account(it.accountId).sample }.forEach(::sent); JsonNull }
        "changes" -> {
            val since = request.long("since").toInt()
            val version = history.size + 1
            val recent = history.drop((since - 1).coerceAtLeast(0))
            // A change without keys can concern any thread.
            json(Changes(version.toLong(), recent.flatten().distinct(), reset = since > version || recent.any { it.isEmpty() },
                draftMarkersOnly = since in lastMessageChange until version))
        }
        "remove" -> {
            val id = account(request.text("accountId")).id
            if (drafts.values.any { it.accountId == id } && request["discardUnsent"] != JsonPrimitive(true)) throw MailError("unsent")
            accounts.removeAll { it.id == id }; messages.removeAll { it.accountId == id }
            standardReceipts.remove(id); refused -= id
            drafts.values.removeAll { it.accountId == id }; outbox.values.removeAll { it.accountId == id }
            changed(emptyList()); JsonNull
        }
        // A test token names the mailbox it belongs to.
        "connect" -> {
            val id = request.text("token")
            if (request.maybe("expectedId").let { it != null && it != id }) throw MailError("wrongAccount")
            val account = Account(id, Provider.valueOf(request.text("provider")), "$id@example.org", id, emptyList(), "", false)
            if (accounts.none { it.id == id }) accounts += account
            json(accounts.first { it.id == id })
        }
        "checkReplies" -> {
            val mailbox = account(request.text("accountId"))
            val field = if (mailbox.provider.standard) "appPassword" else "token"
            if (mailbox.sample || request.keys != setOf("op", "accountId", field)) throw MailError("wrongAccount")
            if (mailbox.provider.standard && request.text(field) != accepted) throw MailError("unauthorized")
            json(sync(mailbox.id))
        }
        "sync", "backgroundSync", "remoteSearch" -> {
            if (account(request.text("accountId")).provider.standard) throw MailError("wrongAccount")
            json(sync(request.text("accountId")))
        }
        "mailSettings" -> json(route(request.text("email").trim()))
        "prepareStandard" -> {
            val wanted = codec.decodeFromJsonElement<MailServerSettings>(request.getValue("settings"))
            val id = "${wanted.provider}-${wanted.hashCode()}"
            if (request.maybe("expectedId").let { it != null && it != id } || accounts.any { it.email == wanted.email && it.id != id }) throw MailError("wrongAccount")
            if (!acceptsLogin(request)) throw MailError("unauthorized")
            val receipt = if (accounts.none { it.id == id }) {
                accounts += Account(id, wanted.provider, wanted.email, wanted.email, emptyList(), "", false)
                servers[id] = wanted
                null
            } else "standard-${++tickets}".also { standardReceipts[id] = it }
            buildJsonObject { put("account", json(account(id))); put("receipt", receipt) }
        }
        "resumeStandard" -> {
            val id = account(request.text("accountId")).id
            if (request.keys != setOf("op", "accountId", "receipt") || standardReceipts[id] != request.text("receipt")) throw MailError("conflict")
            standardReceipts.remove(id)
            refused -= id
            JsonNull
        }
        "serverSettings" -> json(servers[request.text("accountId")] ?: throw MailError("unavailable"))
        "syncStandard" -> {
            val id = account(request.text("accountId")).id
            if (id in refused) throw MailError("unauthorized")
            standardSyncLogins++
            if (!acceptsLogin(request)) refused += id
            if (id in refused) throw MailError("unauthorized")
            json(sync(id))
        }
        "setLocalAI" -> { if (request["enabled"] == JsonPrimitive(true)) assisted += request.text("accountId") else assisted -= request.text("accountId"); JsonNull }
        "suggest" -> suggest(request)
        "suggestionWarnings" -> {
            val made = proposals[request.text("proposalId")] ?: throw MailError("unavailable")
            require(made.basis.id == request.draft().id)
            json(editWarnings)
        }
        "applySuggestion" -> apply(request)
        "cancelSuggestion" -> { proposals.remove(request.text("proposalId")) ?: throw MailError("unavailable"); JsonNull }
        "summary" -> {
            if (request.text("accountId") !in assisted) throw MailError("denied")
            val mail = thread(request.thread()).last()
            val source = Summary.Source(mail.accountId, mail.threadId, mail.id, mail.revision)
            json(Summary("Maya Patel (maya@paper.example)\n- The new quote is USD 650.", listOf(mail.id), listOf(Summary.Fact(source))))
        }
        "status" -> {
            val id = request.text("accountId")
            val next = outbox.values.filter { it.accountId == id && it.state == "queued" }.minOfOrNull { it.due }
            json(Status(0, id in assisted, retryAfter, nextSendAt = next?.let { maxOf(it, retryAfter ?: 0L) },
                lastSyncedAt = lastSyncedAt[id], inboxCheckedAt = inboxCheckedAt[id]))
        }
        "retry" -> JsonNull
        "classify" -> {
            val category = request.maybe("category")
            if (category == null) groups -= request.thread() else groups[request.thread()] = category
            changed(listOf(request.thread())); JsonNull
        }
        "savedSearches" -> savedSearches()
        "editSavedSearch" -> editSavedSearch(request)
        "saveSearch" -> {
            val saved = searches.getOrPut(request.text("accountId")) { mutableMapOf() }
            val query = request.maybe("query")
            if (query == null) saved -= request.text("name") else saved[request.text("name")] = query
            JsonNull
        }
        "searches" -> json(searches[request.text("accountId")].orEmpty())
        "followUp" -> followUp(request)
        "tracking" -> tracking.answer(request)
        "openActivity" -> openActivity.answer(request)
        else -> throw MailError("invalid")
    }

    private fun followUp(request: JsonObject): JsonElement {
        val action = request.text("action")
        if (action == "undo") {
            val receipt = request.text("receipt")
            val (key, before, after) = followUpReceipts[receipt] ?: throw MailError("conflict")
            if (key.accountId != request.text("accountId") || followUps[key] != after) throw MailError("conflict")
            followUpReceipts.remove(receipt)
            followUps[key] = before
            changed(listOf(key))
            return json(FollowUpResult(key.threadId, "active"))
        }
        val key = request.thread()
        val before = followUps[key].orEmpty()
        if (action == "list") return json(before.sortedBy { it.due })
        val item = before.singleOrNull { it.draftId == request.text("draftId") && it.revision == request.text("revision") }
            ?: throw MailError("conflict")
        val receipt = "follow-up-${++ids}"
        val after = when (action) {
            "dismiss" -> before - item
            "reschedule" -> before - item + item.copy(due = request.long("due"), revision = "r$ids")
            else -> throw MailError("invalid")
        }
        followUpReceipts[receipt] = Triple(key, before, after)
        followUps[key] = after
        changed(listOf(key))
        return json(FollowUpResult(key.threadId, if (action == "dismiss") "dismissed" else "active", receipt))
    }

    private fun route(email: String): MailSettings {
        val domain = email.substringAfter('@', "")
        if (email.startsWith('@') || '.' !in domain) throw MailError("invalid")
        fun imap(host: String, smtp: String, port: Int, user: String = email) =
            MailServerSettings(Provider.imap, email, user, host, 993, email, smtp, port, startTls = port == 587)
        return when (domain) {
            "gmail.com" -> MailSettings(Provider.gmail, restriction = "oauth")
            "outlook.com" -> MailSettings(Provider.graph, restriction = "oauth")
            "pm.me" -> MailSettings(restriction = "bridge")
            "tuta.com" -> MailSettings(restriction = "closed")
            "fastmail.com" -> MailSettings(Provider.imap, imap("imap.fastmail.com", "smtp.fastmail.com", 465))
            "icloud.com" -> MailSettings(Provider.imap, imap("imap.mail.me.com", "smtp.mail.me.com", 587, email.substringBefore('@')))
            else -> MailSettings(settings = imap("", "", 465))
        }
    }

    private fun list(request: JsonObject): JsonElement {
        val limit = request.long("limit").toInt()
        val offset = request.long("offset").toInt()
        if (limit !in 1..200) throw MailError("invalid")
        val query = request.text("query").trim()
        if ("after:" in query && !Regex("""after:\d{4}-\d\d-\d\d""").containsMatchIn(query)) throw MailError("invalid")
        val view = when {
            query.isEmpty() -> request.text("view")
            query.equals("is:unread", ignoreCase = true) -> "unread"
            else -> "all"
        }
        val label = Regex("""label:(?:"([^"]+)"?|(\S+))""").find(query)
        val words = query.replace(label?.value.orEmpty(), "").trim().lowercase()
        val wanted = label?.run { groupValues[1] + groupValues[2] }
        val rows = messages.groupBy { it.key }.mapNotNull { (key, unsorted) ->
            val thread = unsorted.sortedBy { it.at }
            val last = thread.last()
            val category = groups[key] ?: when {
                "newsletter" in last.labels -> "newsletters"
                last.folder == "sent" -> "waiting"
                last.starred -> "important"
                '?' in last.body -> "needsReply"
                else -> "other"
            }
            val asleep = (snoozed[key] ?: 0) > now()
            val shown = when (view) {
                "inbox" -> thread.any { it.folder == "inbox" } && !asleep
                "unreadInbox" -> thread.any { it.folder == "inbox" } && thread.any { it.unread } && !asleep
                "all" -> thread.any { mail ->
                    words in "${mail.from} ${mail.senderName} ${mail.subject} ${mail.body}".lowercase() &&
                        (wanted == null || (mail.labels + organization.labels(mail)).any { it.equals(wanted, true) })
                }
                "starred" -> thread.any { it.starred }
                "unread" -> thread.any { it.unread }
                "snoozed" -> asleep
                "sent", "trash", "archive", "spam" -> thread.any { it.folder == view }
                "followUps" -> !followUps[key].isNullOrEmpty()
                else -> category == view
            }
            if (!shown || request.maybe("accountId").let { it != null && it != key.accountId }) null
            else Row(key.accountId, key.threadId, last.sender, last.subject, last.body.take(260).replace(Regex("\\s+"), " "), last.at,
                thread.any { it.unread }, thread.any { it.starred }, thread.size, thread.any { it.attachments.isNotEmpty() },
                category, if (key in groups) "You chose this group" else "The latest message contains a question", last.folder,
                hasDraft = drafts.values.any { it.key == key && it.id !in outbox },
                inInbox = thread.any { it.folder == "inbox" },
                followUp = if (view == "followUps") followUps.getValue(key).let { items ->
                    items.minBy { it.due }.copy(count = items.size)
                } else null)
        }
        val ordered = if (view == "followUps") rows.sortedBy { it.followUp!!.due } else rows.sortedByDescending { it.at }
        val scope = request.maybe("accountId")?.let { setOf(it) } ?: accounts.mapTo(mutableSetOf()) { it.id }
        val offline = scope.isNotEmpty() && offlineAccounts.containsAll(scope)
        return json(Page(ordered.drop(offset).take(limit), rows.size > offset + limit, incomplete, offline,
            version = history.size + 1L, offlineAccounts = if (offline) emptySet() else offlineAccounts.intersect(scope)))
    }

    fun mutate(requested: List<ThreadKey>, action: JsonObject, changedLimit: Int? = null): JsonElement {
        if (requested.isEmpty() || requested.size > 500) throw MailError("invalid")
        if (requested.any { key -> messages.none { it.key == key } }) throw MailError("unavailable")
        // The server accepted the full batch, but some rows may already be archived.
        val keys = if (changedLimit == null) requested else requested.take(changedLimit)
        if (keys.isEmpty()) return receipt(keys, 0) {}
        val value = action["value"] == JsonPrimitive(true)
        val before = messages.filter { it.key in keys }
        val after = before.map { mail ->
            when (action.text("kind")) {
                "archive" -> mail.copy(folder = if (mail.folder == "inbox") "archive" else mail.folder)
                "trash" -> mail.copy(folder = "trash")
                "move" -> mail.copy(folder = action.text("folder"))
                "read" -> mail.copy(unread = !value)
                "star" -> mail.copy(starred = value)
                "label" -> mail.copy(labels = if (value) (mail.labels + action.text("label")).distinct() else mail.labels - action.text("label"))
                else -> throw MailError("invalid")
            }
        }
        messages.removeAll(before); messages += after
        val moved = after.filter { it !in before }.map { it.key }.distinct()
        val left = before.zip(after).filter { (was, now) -> was.folder == "inbox" && now.folder != "inbox" }.map { (was) -> was.accountId }.distinct()
        return receipt(moved, moved.size, moved.takeIf { it.size != requested.size }) {
            messages.removeAll { it.key in moved }
            messages += before.filter { it.key in moved }
        }
            .also { organization.cleared(left, it.jsonObject.text("receipt")) }
    }
    private fun receipt(keys: List<ThreadKey>, count: Int, changedKeys: List<ThreadKey>? = null, revert: () -> Unit): JsonElement {
        val id = "receipt-${++ids}"
        if (count > 0) { receipts[id] = keys to revert; changed(keys) }
        return json(Receipt(id, count, changedKeys))
    }

    private fun delivery(id: String) = issues[id] ?: DeliveryIssues(emptyList(), emptyList(), emptyList())
    private fun JsonObject.draftPage(accountId: String?, threadId: String? = null): DraftPage {
        val preview = this["includePreview"] == JsonPrimitive(true)
        val offset = this["offset"]?.jsonPrimitive?.int ?: 0
        val limit = this["limit"]?.jsonPrimitive?.int ?: 100
        if (limit !in 1..200 || offset !in 0..10_000) throw MailError("invalid")
        val remaining = waiting().asReversed().filter {
            (accountId == null || it.accountId == accountId) && (threadId == null || it.threadId == threadId)
        }.drop(offset)
        return DraftPage(remaining.take(limit).map {
            DraftRow(it.id, it.accountId, now(), it.subject, it.to, it.attachments.isNotEmpty(),
                it.body.takeIf { preview }, it.cc.isNotBlank(), it.bcc.isNotBlank(), it.revision,
                it.cc.takeIf { text -> threadId != null && preview && text.isNotBlank() },
                it.bcc.takeIf { text -> threadId != null && preview && text.isNotBlank() })
        }, more = remaining.size > limit)
    }
    private fun waiting() = drafts.values.filter { it.id !in outbox }
    private fun settle(request: JsonObject) {
        issues.computeIfPresent(request.text("accountId")) { _, was -> was.copy(drafts = was.drafts.filterNot { it.draftId == request.text("draftId") }) }
    }
    private fun JsonObject.checkSource() {
        val source = this["expectedSource"]?.jsonObject ?: return
        val latest = latest(thread())
        if (latest?.id != source.text("id") || source.maybe("version").let { it != null && it != composeVersion(latest) })
            throw MailError("replyTargetChanged")
    }
    private fun compose(request: JsonObject): JsonElement {
        request.checkSource()
        val account = account(request.text("accountId"))
        val signature = if (account.signature.isEmpty()) "" else "\n\n-- \n${account.signature}"
        val draft = Draft("draft-${++ids}", account.id, body = signature)
        request.maybe("sender")?.let { draftSenders[draft.id] = it }
        if (request.text("mode") == "new") {
            newCompositions += account.id to draft.id
            return draftAnswer(draft)
        }
        val last = thread(request.thread()).last()
        val addresses = if (account.usesGmailSenders) listOf(account.email) + gmailAlternates[account.id].orEmpty() else account.addresses
        val own = if (account.usesGmailSenders) (last.to + last.cc).filter { it in addresses }.distinct()
            else last.to.filter { it in addresses }
        if (own.size > 1 && request.maybe("sender") == null) throw MailError("chooseSender")
        if (account.usesGmailSenders && own.size == 1 && request.maybe("sender") == null) draftSenders[draft.id] = own.single()
        return json(when (request.text("mode")) {
            "forward" -> draft.copy(subject = "Fwd: ${last.subject}", body = "$signature\n\n---------- Forwarded message ----------\n${last.body}", attachments = last.attachments)
            else -> draft.copy(threadId = last.threadId, to = last.from, subject = "Re: ${last.subject}",
                cc = if (request.text("mode") == "replyAll") (last.to + last.cc - addresses.toSet()).joinToString(", ") else "")
                .also { replyParents[account.id to draft.id] = last.id }
        })
    }
    private fun JsonObject.checkRevision(id: String) {
        val expected = this["expectedRevision"]?.jsonPrimitive?.long ?: return
        if (expected != (drafts[id]?.revision ?: -1L)) throw MailError("conflict")
    }
    private fun save(draft: Draft): Draft {
        val old = drafts[draft.id]
        if (draft.id in outbox || old != null && (old.revision > draft.revision || old.revision == draft.revision && old != draft)) throw MailError("conflict")
        return draft.also { drafts[it.id] = it }
    }
    /** A simulated delivery. */
    private fun sent(item: Outbox) {
        if (item.separateCount != null) {
            split(item).forEach(::sent)
            return
        }
        val draft = drafts.remove(item.draftId) ?: return
        retired += item.draftId
        outbox -= item.draftId
        deliver(Message(draft.accountId, "sent-${draft.id}", draft.threadId ?: draft.id, from = account(draft.accountId).email, senderName = "",
            to = listOf(draft.to), cc = emptyList(), subject = draft.subject, body = draft.body, at = now(), unread = false, starred = false,
            folder = "sent", labels = emptyList(), attachments = draft.attachments, revision = "1"))
    }

    /** The one group ticket expires as soon as the engine starts processing separate copies. */
    fun split(item: Outbox): List<Outbox> {
        check(item.separateCount != null && outbox[item.draftId] == item)
        val draft = drafts.remove(item.draftId)!!
        val entries = recipients(draft.to)
        check(entries.size == item.separateCount)
        outbox.remove(item.draftId)
        retired += item.draftId
        return entries.map { recipient ->
            val copy = draft.copy(id = "copy-${++ids}", to = recipient)
            drafts[copy.id] = copy
            item.copy(draftId = copy.id, ticket = "send-${++tickets}", toPreview = recipient, separateCount = null)
                .also { outbox[copy.id] = it }
        }
    }

    private fun suggest(request: JsonObject): JsonElement {
        val draft = request.draft()
        if (draft.accountId !in assisted) throw MailError("denied")
        val thread = draft.key?.let(::thread).orEmpty()
        val own = BodyParts(draft.body).message.trim()
        // The engine writes from fixed wording and refuses anything else.
        val text = when (request.text("instruction")) {
            "" -> if (thread.isEmpty()) throw MailError("unavailable") else "Thanks for the USD 650 quote. What time on Friday do you need a decision?"
            "shorten" -> own.substringBefore('.') + "."
            "ask for an invoice" -> "Could you please send an invoice?"
            else -> throw MailError("unavailable")
        }
        val id = "proposal-${++ids}"
        proposals[id] = Made(draft, thread, text)
        return json(Proposal(id, text, if (own.isEmpty()) thread.takeLast(1).map { it.id } else emptyList(), draft.revision, now() + 900))
    }
    private fun apply(request: JsonObject): JsonElement {
        val draft = request.draft()
        request.checkRevision(draft.id)
        val made = proposals[request.text("proposalId")] ?: throw MailError("unavailable")
        fun Draft.bound() = listOf(id, accountId, to, cc, bcc, body)
        val saved = drafts[draft.id]
        if (made.basis.bound() != draft.bound() || draft.key?.let(::thread).orEmpty() != made.thread ||
            saved != null && (saved.revision > draft.revision || saved.revision == draft.revision && saved != draft)) throw MailError("conflict")
        proposals -= request.text("proposalId")
        val text = request.maybe("editedBody") ?: made.text
        return json(save(draft.copy(body = BodyParts(draft.body).with(text), revision = draft.revision + 1)))
    }
}
