package org.spoke.mail

import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class EngineTest {
    private class Fake(val respond: (JsonObject) -> String) : Bridge {
        val called = CountDownLatch(1)
        val canceled = CountDownLatch(1)
        val closed = AtomicBoolean()
        val canceledId = AtomicLong()
        val ids = mutableSetOf<Long>()
        override fun open(directory: String, key: String) = 1L
        override fun call(handle: Long, requestId: Long, json: String): String {
            check(handle == 1L && !closed.get() && requestId > 0L)
            synchronized(ids) { check(ids.add(requestId)) }
            called.countDown()
            return respond(Json.parseToJsonElement(json).jsonObject)
        }
        override fun cancel(handle: Long, requestId: Long) {
            check(!closed.get())
            canceledId.set(requestId)
            canceled.countDown()
        }
        override fun close(handle: Long) { check(!closed.getAndSet(true)) }
    }
    private fun ok(data: String) = """{"ok":true,"data":$data}"""

    @Test fun savedSearchWirePreservesOwnersAndSendsTheExpectedQueryOnRemoval() = runBlocking {
        val calls = mutableListOf<JsonObject>()
        val engine = Engine(Fake { request ->
            calls += request
            if (request.getValue("op").jsonPrimitive.content == "savedSearches")
                ok("""[{"name":"Quotes","query":"estimate","accountIds":["a:b","c:🌻"]},
                    {"name":"Studio","query":"ceramics","accountIds":["c:🌻"]}]""")
            else ok("null")
        }, 1)
        val owners = setOf("c:🌻", "a:b")
        val saved = engine.savedSearches(owners)
        assertEquals(listOf(SavedSearch("Quotes", "estimate", owners), SavedSearch("Studio", "ceramics", setOf("c:🌻"))), saved)
        engine.editSavedSearch(saved.first(), remove = false)
        engine.editSavedSearch(saved.last(), remove = true)
        assertEquals(Json.parseToJsonElement("""[
            {"op":"savedSearches"},
            {"op":"editSavedSearch","accountIds":["a:b","c:🌻"],"name":"Quotes","query":"estimate","remove":false},
            {"op":"editSavedSearch","accountIds":["c:🌻"],"name":"Studio","query":"ceramics","remove":true}
        ]"""), JsonArray(calls))
        engine.close()
    }

    @Test fun savedSearchWireRejectsMalformedOrAmbiguousOwnersBeforePublishingTheBatch() = runBlocking {
        val owners = setOf("home", "studio", "work")
        fun row(ids: String, text: String = "quote") = """{"name":"Quotes","query":"$text","accountIds":$ids}"""
        val work = row("""["work"]""")
        val home = row("""["home"]""")
        val all = row("""["work","home","studio"]""")
        var response = "[$work,$home]"
        val engine = Engine(Fake { ok(response) }, 1)
        assertEquals(listOf(setOf("work"), setOf("home")), engine.savedSearches(owners).map { it.accounts })
        for (bad in listOf(
            row("[]"), row("""[""]"""), row("""["gone"]"""), row("""["work","work"]"""),
            row("""["work","home"]"""), row("""["work","home","gone"]"""),
            row("""["home","work","studio","work"]"""), "$work,$work", "$all,$home",
            "$work," + row("""["work"]""", "changed"), row("null"), row("[null]"), row(""""work""""),
            row("""["home"]""", " "), row("[1]"), row("""[{"id":"work"}]"""),
            """{"name":"Quotes","query":"quote"}""",
        )) {
            response = "[$bad]"
            assertTrue(bad, runCatching { engine.savedSearches(owners) }.exceptionOrNull() is MailError)
        }
        engine.close()
    }

    @Test fun searchEvidenceIsOptionalAndSeparateFromTheNewestMail() = runBlocking {
        val row = """{"accountId":"work","threadId":"quote","sender":"Robin","subject":"Revised quote",
            "preview":"Now 650","at":1790100000,"unread":false,"starred":false,"count":2,
            "hasAttachments":false,"category":"other","reason":"","folder":"inbox"}"""
        val match = """{"messageId":"q1","at":1790000000,"folder":"sent","earlier":true,
            "field":"body","text":"🌻 800","highlights":[{"start":3,"length":3}],"bodyRange":{"start":20,"length":3}}"""
        val engine = Engine(Fake { request ->
            val result = if (request.getValue("query").jsonPrimitive.content.isBlank()) row
                else row.dropLast(1) + ""","searchMatch":$match}"""
            ok("""{"rows":[$result],"more":false,"incomplete":false,"offline":false,"version":2}""")
        }, 1)
        val ordinary = engine.list().rows.single()
        assertNull(ordinary.searchMatch)
        val result = engine.list(query = "800").rows.single()
        assertEquals(ordinary, result.copy(searchMatch = null))
        assertEquals(SearchMatch("q1", 1790000000, "sent", true, "body", "🌻 800", listOf(SearchHighlight(3, 3)),
            SearchHighlight(20, 3)), result.searchMatch)
        assertFalse(result.toString().contains("🌻"))
        engine.close()
    }

    @Test fun suggestedFileNamesStayLocalAndReadable() {
        assertEquals("report.pdf", safeFileName("../../report\u202e.pdf"))
        assertEquals("report.pdf", safeFileName("folder\\report.pdf"))
        assertEquals("attachment", safeFileName("../.."))
        assertEquals(180, safeFileName("a".repeat(500)).length)
    }

    @Test fun previewNeedsAnExplicitVersionedOfferAndUsesTheSaveIdentity() = runBlocking {
        val legacy = Json.decodeFromString<AttachmentInfo>("""{"bytes":23,"version":"one"}""")
        val offer = Json.decodeFromString<AttachmentInfo>("""{"bytes":23,"version":"two","canPreviewText":true}""")
        val file = Attachment("same.txt", "text/plain")
        val message = FakeEngine().install().readerThread(ThreadKey("work", "quote")).last()
            .copy(attachments = listOf(file, file), attachmentInfo = listOf(legacy, offer))
        val caller = Thread.currentThread()
        val fake = Fake { request ->
            assertNotSame(caller, Thread.currentThread())
            val op = request.getValue("op").jsonPrimitive.content
            assertEquals(buildJsonObject {
                put("op", op); put("accountId", "work"); put("messageId", message.id)
                put("index", 1); put("fileVersion", "two")
            }, request)
            when (op) {
                "previewAttachment" -> ok("""{"text":"400 copies — USD 650\n"}""")
                "attachment" -> ok(Json.encodeToJsonElement(file).toString())
                else -> error("unexpected call")
            }
        }
        val engine = Engine(fake, 1)
        assertEquals("conflict", runCatching { engine.previewAttachment(message, 0) }.exceptionOrNull()?.code)
        val incomplete = message.copy(attachmentInfo = listOf(offer))
        assertEquals("conflict", runCatching { engine.previewAttachment(incomplete, 0) }.exceptionOrNull()?.code)
        assertTrue(fake.ids.isEmpty())
        assertEquals("400 copies — USD 650\n", engine.previewAttachment(message, 1).text)
        assertEquals(file, engine.attachment(message, 1))
        engine.close()
        assertEquals(2, fake.ids.size)
    }

    @Test fun threadAcceptsOnlyKnownReportedAppNamesAndReadsAutomationIndependently() = runBlocking {
        val key = ThreadKey("work", "quote")
        val message = FakeEngine().install().readerThread(key).last().copy(body = "Forwarded text\nX-Mailer: Claude")
        val legacy = Json.encodeToJsonElement(message).jsonObject
        var reply = legacy
        val engine = Engine(Fake { ok("[$reply]") }, 1)
        try {
            val old = engine.thread(key).single()
            assertNull(old.reportedMailApp)
            assertFalse(old.autoSubmitted == true)
            for ((wire, name) in listOf("claude" to "Claude", "chatGpt" to "ChatGPT", "codex" to "Codex",
                "appleMail" to "Apple Mail", "outlook" to "Outlook", "thunderbird" to "Thunderbird",
                "ChatGPT" to null, "Other app/4" to null, null to null)) {
                for (automatic in listOf(true, false)) {
                    reply = JsonObject(legacy + mapOf("sentWith" to JsonPrimitive(wire), "autoSubmitted" to JsonPrimitive(automatic)))
                    val decoded = engine.thread(key).single()
                    assertEquals(name, decoded.reportedMailApp)
                    assertEquals(automatic, decoded.autoSubmitted)
                    assertEquals(message.body, decoded.body)
                }
            }
        } finally { engine.close() }
    }

    @Test fun exactWireFieldsAndOpaqueIds() = runBlocking {
        val key = ThreadKey("a:b", "c:🌻")
        val fake = Fake { request ->
            when (request.getValue("op").jsonPrimitive.content) {
                "list" -> {
                    assertFalse(request.containsKey("accountId"))
                    assertEquals(2, request.getValue("limit").jsonPrimitive.int)
                    assertEquals(4, request.getValue("offset").jsonPrimitive.int)
                    assertEquals("needsReply", request.getValue("view").jsonPrimitive.content)
                    ok("""{"rows":[],"more":true,"incomplete":true,"offline":false,"version":6000000000}""")
                }
                "mutate" -> {
                    assertEquals(Json.encodeToJsonElement(listOf(key)), request["keys"])
                    assertEquals(Json.parseToJsonElement("""{"kind":"read","value":false}"""), request["action"])
                    ok("""{"receipt":"r1","changed":1}""")
                }
                "undo" -> { assertEquals(JsonPrimitive("r1"), request["receipt"]); ok("null") }
                "save" -> ok(request["draft"].toString())
                else -> error("unexpected call")
            }
        }
        val engine = Engine(fake, 1)
        val page = engine.list(view = Folder.needsReply, limit = 2, offset = 4)
        assertTrue(page.incomplete && page.more)
        assertEquals(6_000_000_000L, page.version)
        engine.undo(engine.mutate(listOf(key), Mutation.read(false)).receipt)
        val draft = Draft("draft", key.accountId, key.threadId, body = "Café 🌻", revision = 1)
        assertEquals(draft, engine.save(draft))
        engine.close()
        assertEquals(4, fake.ids.size)
    }

    @Test fun mailServersUseExactlyTheAgreedFields() = runBlocking {
        val known = """{"provider":"imap","email":"name@icloud.com","username":"name","incomingHost":"imap.mail.me.com","incomingPort":993,
            "smtpUsername":"name@icloud.com","smtpHost":"smtp.mail.me.com","smtpPort":587,"startTls":true}"""
        fun account(id: String, provider: String) = """{"id":"$id","provider":"$provider","email":"name@icloud.com","name":"","aliases":[],"signature":"","sample":false}"""
        var connected = account("imap-1", "imap")
        val requests = mutableListOf<JsonObject>()
        val engine = Engine(Fake { request ->
            requests += request
            when (request.getValue("op").jsonPrimitive.content) {
                "mailSettings" -> ok(if (requests.size == 1) """{"provider":"imap","settings":$known,"restriction":null}""" else """{"provider":null,"settings":null,"restriction":"bridge"}""")
                "prepareStandard" -> ok("""{"account":$connected,"receipt":${if ("expectedId" in request) "\"r1\"" else "null"}}""")
                "resumeStandard" -> ok("null")
                "serverSettings" -> ok(known)
                else -> ok("""{"more":true,"changed":3,"incomplete":true}""")
            }
        }, 1)
        val servers = engine.mailSettings("name@icloud.com").settings!!
        assertEquals(MailSettings(restriction = "bridge"), engine.mailSettings("name@pm.me"))
        val fresh = engine.prepareStandard(servers, "secret")
        assertEquals(Provider.imap, fresh.account.provider)
        assertNull(fresh.receipt)
        val retry = engine.prepareStandard(servers, "secret", "imap-1")
        engine.resumeStandard(retry.account.id, requireNotNull(retry.receipt))
        assertEquals(servers, engine.serverSettings("imap-1"))
        assertEquals(SyncResult(more = true, changed = 3, incomplete = true), engine.syncStandard("imap-1", "secret", background = false))
        assertEquals(listOf("""{"op":"mailSettings","email":"name@icloud.com"}""", """{"op":"mailSettings","email":"name@pm.me"}""",
            """{"op":"prepareStandard","settings":$known,"appPassword":"secret"}""",
            """{"op":"prepareStandard","settings":$known,"appPassword":"secret","expectedId":"imap-1"}""",
            """{"op":"resumeStandard","accountId":"imap-1","receipt":"r1"}""",
            """{"op":"serverSettings","accountId":"imap-1"}""",
            """{"op":"syncStandard","accountId":"imap-1","appPassword":"secret","background":false}""").map(Json::parseToJsonElement), requests)
        requests.clear()
        val pair = """{"incoming":"same","outgoing":"same"}"""
        val separate = ServerPasswords("same", "same")
        engine.prepareStandard(servers, separate, "imap-1")
        engine.syncStandard("imap-1", separate, background = true)
        assertEquals(listOf(
            """{"op":"prepareStandard","settings":$known,"appPassword":$pair,"expectedId":"imap-1"}""",
            """{"op":"syncStandard","accountId":"imap-1","appPassword":$pair,"background":true}""").map(Json::parseToJsonElement), requests)
        // An old shared password can contain arbitrary JSON and must stay a string.
        engine.syncStandard("imap-1", ServerPasswords.restore(pair), background = false)
        assertEquals(JsonPrimitive(pair), requests.last()["appPassword"])
        val upgraded = servers.copy(incomingPort = 143, incomingStartTls = true, smtpPort = 465, startTls = false)
        engine.prepareStandard(upgraded, "secret")
        val sent = requests.last().getValue("settings").jsonObject
        assertEquals(JsonPrimitive(true), sent["incomingStartTls"])
        assertEquals(JsonPrimitive(false), sent["startTls"])
        assertEquals(JsonPrimitive(143), sent["incomingPort"])
        assertEquals(upgraded, Json.decodeFromJsonElement(MailServerSettings.serializer(), sent))
        for ((id, provider) in listOf("imap-2" to "imap", "imap-1" to "pop3", "imap-1" to "gmail")) {
            connected = account(id, provider)
            try { engine.prepareStandard(servers, "secret", "imap-1"); fail() } catch (e: MailError) { assertEquals("wrongAccount", e.code) }
        }
    }

    @Test fun rejectsDraftsOfAnotherAccount() = runBlocking {
        val engine = Engine(Fake { ok("""{"id":"r","accountId":"personal","threadId":"quote","revision":9}""") }, 1)
        val draft = Draft("r", "work", "quote")
        for (call in listOf<suspend () -> Any>({ engine.compose("work", Mode.reply, "quote") }, { engine.openDraft("work", "r") },
            { engine.save(draft) }, { engine.applySuggestion("p", draft) })) {
            assertEquals("wrongAccount", runCatching { call() }.exceptionOrNull()?.code)
        }
        engine.close()
    }

    @Test fun threadDraftPagesValidateBoundsVersionsAndPreviewText() = runBlocking {
        val key = ThreadKey("work", "quote")
        val copies = "📎".repeat(500) + "…"
        val row = DraftRow("held", "work", NOW, "Notes", "", false, preview = " One\n\u202etwo ", revision = 3,
            hasCc = true, hasBcc = true, ccPreview = copies, bccPreview = " Hidden\n\u202ecopy ")
        var page = DraftPage(listOf(row), false)
        val engine = Engine(Fake { ok(Json.encodeToJsonElement(page).toString()) }, 1)
        val hidden = engine.threadDraftRows(key).rows.single()
        assertNull(hidden.preview)
        assertNull(hidden.ccPreview)
        assertNull(hidden.bccPreview)
        val visible = engine.threadDraftRows(key, 200, 10_000, true).rows.single()
        assertEquals("One two", visible.preview)
        assertEquals(copies, visible.ccPreview)
        assertEquals("Hidden copy", visible.bccPreview)
        assertFalse(visible.toString().contains("Hidden"))
        assertNull(engine.draftRows("work", true).single().bccPreview)
        page = DraftPage(listOf(row.copy(ccPreview = copies + "…", bccPreview = "x".repeat(501))), false)
        val oversized = engine.threadDraftRows(key, includePreview = true).rows.single()
        assertNull(oversized.ccPreview)
        assertNull(oversized.bccPreview)
        for ((limit, offset) in listOf(0 to 0, 201 to 0, 1 to -1, 1 to 10_001)) {
            assertTrue(runCatching { engine.threadDraftRows(key, limit, offset, true) }.isFailure)
        }
        for (bad in listOf(DraftPage(emptyList(), true), DraftPage(listOf(row, row), false),
            DraftPage(listOf(row.copy(id = " ")), false), DraftPage(listOf(row.copy(revision = null)), false),
            DraftPage(listOf(row.copy(revision = -1)), false))) {
            page = bad
            assertEquals("conflict", runCatching { engine.threadDraftRows(key) }.exceptionOrNull()?.code)
        }
        engine.close()
    }

    @Test fun threadDraftReadsRejectMismatchedRowsAndDrafts() = runBlocking {
        val key = ThreadKey("work", "quote")
        val row = DraftRow("held", "work", NOW, "Notes", "", false, revision = 3)
        val draft = Draft("held", "work", "quote", revision = 3)
        var opened = ReplyStart(draft, true, false)
        var reads = 0
        val engine = Engine(Fake { request ->
            if (request["op"] == JsonPrimitive("threadDraftRows")) {
                ok(Json.encodeToJsonElement(DraftPage(listOf(row, row.copy(accountId = "personal")), false)).toString())
            } else {
                reads++
                ok(Json.encodeToJsonElement(opened).toString())
            }
        }, 1)
        assertEquals("wrongAccount", runCatching { engine.threadDraftRows(key) }.exceptionOrNull()?.code)
        for (bad in listOf(row.copy(accountId = "personal"), row.copy(revision = null), row.copy(revision = -1), row.copy(id = ""))) {
            assertTrue(runCatching { engine.openThreadDraft(key, bad, requireSingle = true) }.exceptionOrNull() is MailError)
        }
        assertEquals(0, reads)
        val context = ReplyContext("alias@example.org", false, "Visible\nexcerpt")
        opened = ReplyStart(draft, true, true, replyContext = context)
        val received = engine.openThreadDraft(key, row, true)
        assertEquals(context.sender, received.replyContext!!.sender)
        assertFalse(received.replyContext.parentVerified)
        assertEquals("Visible excerpt", received.savedPreview())
        assertFalse(received.replyContext.toString().contains(context.sender))
        assertFalse(received.replyContext.toString().contains("Visible"))
        for (bad in listOf(draft.copy(id = "other"), draft.copy(accountId = "personal"),
            draft.copy(threadId = "other"), draft.copy(threadId = null), draft.copy(revision = 4))) {
            opened = ReplyStart(bad, true, false)
            assertEquals(if (bad.revision == 4L) "conflict" else "wrongAccount",
                runCatching { engine.openThreadDraft(key, row, requireSingle = true) }.exceptionOrNull()?.code)
        }
        for (bad in listOf(ReplyStart(draft, false, false), ReplyStart(draft, true, false, OtherReply.drafts),
            ReplyStart(draft, true, false, replyContext = ReplyContext("", true, "")))) {
            opened = bad
            assertEquals("conflict", runCatching { engine.openThreadDraft(key, row, requireSingle = false) }.exceptionOrNull()?.code)
        }
        engine.close()
    }

    @Test fun recoveredDraftMustBeANewUnscheduledCopyWithTheSameOrNoThread() = runBlocking {
        val old = Draft("old", "work", "quote", to = "pat@example.org", cc = "cc@example.org", bcc = "bcc@example.org",
            subject = "Proofs", body = "Changes", attachments = listOf(Attachment("a.txt", "text/plain", "QQ==")),
            sendAt = NOW + 300, remindAt = NOW + 600, revision = 17)
        val copy = old.copy(id = "new", sendAt = null, remindAt = null, revision = 1)
        val sender = "studio@northwind.example"
        var answer = copy
        val engine = Engine(Fake { request ->
            assertEquals(setOf("op", "draft", "sender"), request.keys)
            assertEquals(JsonPrimitive("recoverDraft"), request["op"])
            assertEquals(JsonPrimitive(sender), request["sender"])
            assertEquals(old, Json.decodeFromJsonElement<Draft>(request.getValue("draft")))
            ok(Json.encodeToJsonElement(answer).toString())
        }, 1)
        for (valid in listOf(copy, copy.copy(threadId = null))) {
            answer = valid
            assertEquals(valid, engine.recoverDraft(old, sender))
        }
        for (invalid in listOf(copy.copy(accountId = "personal"), copy.copy(threadId = "other"))) {
            answer = invalid
            assertEquals("wrongAccount", runCatching { engine.recoverDraft(old, sender) }.exceptionOrNull()?.code)
        }
        for (invalid in listOf(copy.copy(id = " "), copy.copy(id = old.id), copy.copy(revision = 2),
            copy.copy(sendAt = old.sendAt), copy.copy(remindAt = old.remindAt), copy.copy(body = ""),
            copy.copy(to = ""), copy.copy(cc = ""), copy.copy(bcc = ""), copy.copy(subject = ""), copy.copy(attachments = emptyList()))) {
            answer = invalid
            assertEquals("internal", runCatching { engine.recoverDraft(old, sender) }.exceptionOrNull()?.code)
        }
        engine.close()
    }

    @Test fun beginReplyRejectsAnUnrelatedDraftOrInconsistentFlags() = runBlocking {
        val key = ThreadKey("work", "quote")
        val draft = Draft("saved", key.accountId, key.threadId, revision = 2)
        val fresh = draft.copy(revision = 0)
        var result = ReplyStart(fresh, resumed = false, recipientsChanged = true)
        val engine = Engine(Fake { ok(Json.encodeToJsonElement(result).toString()) }, 1)
        assertEquals("internal", runCatching { engine.beginReply(key, Mode.reply) }.exceptionOrNull()?.code)
        for (invalid in listOf(
            ReplyStart(fresh.copy(id = " "), false, false), ReplyStart(draft.copy(id = ""), true, false),
            ReplyStart(draft, false, false),
            ReplyStart(draft.copy(revision = -1), true, false), ReplyStart(draft.copy(revision = -1), false, false),
            ReplyStart(draft, true, false, OtherReply.drafts),
        )) {
            result = invalid
            assertEquals("internal", runCatching { engine.beginReply(key, Mode.reply) }.exceptionOrNull()?.code)
        }
        result = ReplyStart(fresh, true, false)
        assertTrue(engine.beginReply(key, Mode.reply).resumed)
        for (other in listOf(draft.copy(accountId = "personal"), draft.copy(threadId = "other"), draft.copy(threadId = null))) {
            result = ReplyStart(other, resumed = true, recipientsChanged = false)
            assertEquals("wrongAccount", runCatching { engine.beginReply(key, Mode.replyAll) }.exceptionOrNull()?.code)
        }
        engine.close()
    }

    @Test fun otherReplyMustBeKnownAndCannotDescribeAResumedDraft() = runBlocking {
        val key = ThreadKey("work", "quote")
        val draft = Draft("fresh", key.accountId, key.threadId)
        fun response(other: String, resumed: Boolean = false, changed: Boolean = false) =
            ok("""{"draft":${Json.encodeToJsonElement(draft)},"resumed":$resumed,"recipientsChanged":$changed,"otherReply":"$other"}""")
        var result = ok(Json.encodeToJsonElement(ReplyStart(draft, false, false)).toString())
        val engine = Engine(Fake { result }, 1)
        assertNull(engine.beginReply(key, Mode.reply).otherReply)
        for (reason in listOf("drafts", "outbox", "uncertain", "withdrawn")) {
            result = response(reason)
            assertEquals(reason, engine.beginReply(key, Mode.replyAll).otherReply?.name)
        }
        for (invalid in listOf(response("unknown"), response(""), response("drafts", resumed = true),
            response("outbox", changed = true), response("uncertain", resumed = true, changed = true))) {
            result = invalid
            assertEquals("internal", runCatching { engine.beginReply(key, Mode.reply) }.exceptionOrNull()?.code)
        }
        for (invalid in listOf(draft.copy(id = ""), draft.copy(revision = 4))) {
            result = ok(Json.encodeToJsonElement(invalid).toString())
            assertEquals("internal", runCatching { engine.compose("work", Mode.reply, "quote") }.exceptionOrNull()?.code)
        }
        engine.close()
    }

    @Test fun originalRejectsUnrelatedMessagesDraftsAndInvalidCounts() = runBlocking {
        val key = ThreadKey("work", "quote")
        val message = FakeEngine().install().readerThread(key).last()
        var result = ReplySource(message, 2)
        val engine = Engine(Fake { ok(Json.encodeToJsonElement(result).toString()) }, 1)
        assertEquals("2 newer messages in this conversation", engine.replySource(key, "saved").notice)
        result = ReplySource(message, 0)
        assertNull(engine.replySource(key, "saved").notice)
        for (other in listOf(message.copy(accountId = "personal"), message.copy(threadId = "other"))) {
            result = ReplySource(other, 0)
            assertEquals("wrongAccount", runCatching { engine.replySource(key, "saved") }.exceptionOrNull()?.code)
        }
        for (invalid in listOf(
            ReplySource(message.copy(folder = "drafts"), 0), ReplySource(message, -1),
            ReplySource(message.copy(bcc = listOf("hidden@example.com")), 0),
            ReplySource(message.copy(attachments = listOf(Attachment("note.txt", "text/plain", "YQ=="))), 0),
        )) {
            result = invalid
            assertEquals("internal", runCatching { engine.replySource(key, "saved") }.exceptionOrNull()?.code)
        }
        engine.close()
    }

    @Test fun cancelledOriginalCannotReplaceAnotherDraftInTheSameThread() = runBlocking {
        val key = ThreadKey("work", "quote")
        val messages = FakeEngine().install().readerThread(key)
        val release = CountDownLatch(1)
        val fake = Fake { request ->
            val old = request["draftId"] == JsonPrimitive("first")
            if (old) check(release.await(5, TimeUnit.SECONDS))
            val source = if (old) ReplySource(messages.first(), 1) else ReplySource(messages.last(), 0)
            ok(Json.encodeToJsonElement(source).toString())
        }
        val engine = Engine(fake, 1)
        var visible: ReplySource? = null
        val pending = launch(start = CoroutineStart.UNDISPATCHED) { visible = engine.replySource(key, "first") }
        try {
            assertTrue(fake.called.await(3, TimeUnit.SECONDS))
            pending.cancel()
            visible = engine.replySource(key, "second")
        } finally {
            release.countDown()
            pending.join()
            engine.close()
        }
        assertEquals(ReplySource(messages.last(), 0), visible)
    }

    @Test fun noRawDiagnostics() = runBlocking {
        val engine = Engine(Fake { """{"ok":false,"error":"private diagnostic"}""" }, 1)
        val error = runCatching { engine.accounts() }.exceptionOrNull()!!
        assertFalse(error.description().contains("private"))
        engine.close()
    }

    @Test fun cancellationReachesJniAndCloseDrainsActiveCalls() = runBlocking {
        val release = CountDownLatch(1)
        val fake = Fake { check(release.await(5, TimeUnit.SECONDS)); ok("[]") }
        val engine = Engine(fake, 1)
        val result = async(start = CoroutineStart.UNDISPATCHED) { engine.accounts() }
        assertTrue(fake.called.await(3, TimeUnit.SECONDS))
        result.cancel()
        assertTrue(fake.canceled.await(3, TimeUnit.SECONDS))
        assertEquals(1L, fake.canceledId.get())
        val closing = async(start = CoroutineStart.UNDISPATCHED) { engine.close() }
        assertFalse(fake.closed.get())
        release.countDown()
        closing.await()
        result.join()
        assertTrue(fake.closed.get() && result.isCancelled)
        engine.close()
        assertTrue(runCatching { engine.accounts() }.exceptionOrNull() is CancellationException)
    }

    @Test fun slowRefreshAllowsAnotherMailboxThroughButKeepsItsOwnSendInOrder() = runBlocking {
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val calls = java.util.Collections.synchronizedList(mutableListOf<String>())
        val fake = Fake { request ->
            val id = request.getValue("accountId").jsonPrimitive.content
            calls += id
            if (id == "home" && request["op"] == JsonPrimitive("sync")) {
                entered.countDown()
                check(release.await(8, TimeUnit.SECONDS))
            }
            ok("""{"more":false,"changed":0}""")
        }
        val engine = Engine(fake, 1)
        val first = async(start = CoroutineStart.UNDISPATCHED) { engine.sync("home", "fixture") }
        try {
            assertTrue(entered.await(3, TimeUnit.SECONDS))
            val same = async(start = CoroutineStart.UNDISPATCHED) { engine.backgroundSync("home", "fixture") }
            // Closing a window requests cancellation. Its native call can still be in flight.
            first.cancel()
            assertTrue(fake.canceled.await(3, TimeUnit.SECONDS))
            withTimeout(3_000) { engine.sync("work", "fixture") }
            assertEquals(listOf("home", "work"), calls)
            release.countDown()
            first.join()
            assertTrue(first.isCancelled)
            same.await()
            assertEquals(listOf("home", "work", "home"), calls)
        } finally {
            release.countDown()
            engine.close()
        }
    }

    @Test fun slowRefreshDoesNotBlockLocalActions() = runBlocking {
        val release = CountDownLatch(1)
        val fake = Fake { request ->
            if (request["op"] == JsonPrimitive("sync")) {
                check(release.await(4, TimeUnit.SECONDS)); ok("""{"more":false,"changed":0}""")
            } else ok("""{"receipt":"u","changed":1}""")
        }
        val engine = Engine(fake, 1)
        val job = async(start = CoroutineStart.UNDISPATCHED) { engine.sync("work", "fixture") }
        assertTrue(fake.called.await(2, TimeUnit.SECONDS))
        withTimeout(2000) { engine.mutate(listOf(ThreadKey("work", "quote")), Mutation.archive) }
        release.countDown()
        job.await()
        engine.close()
    }

    @Test fun suggestionOmitsAttachmentContentsAndKeepsDraftIntact() = runBlocking {
        val file = Attachment("private.pdf", "application/pdf", "YWJj")
        val draft = Draft("reply", "work", "quote", body = "Original", attachments = listOf(file), revision = 8)
        val engine = Engine(Fake { request ->
            val input = request.getValue("draft").jsonObject
            assertTrue(input.getValue("attachments").jsonArray.isEmpty())
            assertEquals(JsonPrimitive(8), input["revision"])
            assertEquals(JsonPrimitive("work"), request["accountId"])
            ok("""{"proposalId":"p","text":"Proposed\n\n-- \nAlex","message":"Proposed","sourceIds":["second"],"revision":8,"expiresAt":900}""")
        }, 1)
        val result = engine.suggest(draft, "Shorten")
        assertEquals("Original", draft.body)
        assertEquals(listOf(file), draft.attachments)
        assertEquals(Proposal("p", "Proposed", listOf("second"), 8, 900), result)
        engine.close()
    }

    @Test fun appliedSuggestionCarriesTheWholeDraftAndMustBeNewer() = runBlocking {
        val draft = Draft("reply", "work", "quote", body = "Original", attachments = listOf(Attachment("a.txt", "text/plain", "YWJj")), revision = 8)
        var revision = 9
        val engine = Engine(Fake { request ->
            assertEquals(listOf("applySuggestion", "work", "p", "Edited"),
                listOf("op", "accountId", "proposalId", "editedBody").map { request.getValue(it).jsonPrimitive.content })
            val input = request.getValue("draft").jsonObject
            assertEquals(1, input.getValue("attachments").jsonArray.size)
            ok(JsonObject(input + mapOf("body" to JsonPrimitive("Edited"), "revision" to JsonPrimitive(revision))).toString())
        }, 1)
        assertEquals(draft.copy(body = "Edited", revision = 9), engine.applySuggestion("p", draft, "Edited"))
        revision = 8
        assertEquals("conflict", runCatching { engine.applySuggestion("p", draft, "Edited") }.exceptionOrNull()?.code)
        engine.close()
    }

    @Test fun readsEveryPageOfDrafts() = runBlocking {
        val requests = mutableListOf<JsonObject>()
        val engine = Engine(Fake { request ->
            requests += request
            val offset = request.getValue("offset").jsonPrimitive.int
            val rows = (offset until minOf(offset + 200, 450)).joinToString {
                """{"id":"d$it","accountId":"work","updated":5,"revision":1,"subject":"","to":"","hasAttachments":false}"""
            }
            ok("""{"rows":[$rows],"more":${offset < 400}}""")
        }, 1)
        val metadata = engine.draftRows()
        assertEquals(450, metadata.size)
        assertTrue(metadata.all { it.preview == null && !it.hasCc && !it.hasBcc })
        assertTrue(requests.all { "includePreview" !in it && "accountId" !in it })
        requests.clear()
        assertEquals(450, engine.draftRows("work", includePreview = true).size)
        assertEquals(listOf(0, 200, 400), requests.map { it.getValue("offset").jsonPrimitive.int })
        assertTrue(requests.all { it["includePreview"] == JsonPrimitive(true) && it["accountId"] == JsonPrimitive("work") })
        engine.close()
    }

    @Test fun draftExcerptsAreOptionalBoundedAndRestrictedToTheRequestedMailbox() = runBlocking {
        val limit = "📎".repeat(160)
        val rows = listOf("First\r\n\u202eidea", "\u2066 \n", limit, limit + "x").mapIndexed { i, text ->
            DraftRow("$i", "work", 5, "Proofs", "Pat", false, text, hasCc = true, hasBcc = true)
        }
        val result = ok(Json.encodeToJsonElement(DraftPage(rows, false)).toString())
        val engine = Engine(Fake { result }, 1)
        assertTrue(engine.draftRows().all { it.preview == null })
        val visible = engine.draftRows("work", includePreview = true)
        assertEquals(listOf("First idea", null, limit, null), visible.map { it.preview })
        assertTrue(visible.all { it.hasCc && it.hasBcc })
        assertFalse(visible.toString().contains("First"))
        assertEquals("wrongAccount", runCatching { engine.draftRows("personal", includePreview = true) }.exceptionOrNull()?.code)
        engine.close()
    }

    @Test fun outboxReadsOptionalAddressesAndReplyDetails() = runBlocking {
        val fake = FakeEngine().install()
        val engine = Engine(fake, 1)
        val item = """"accountId":"work","draftId":"d","subject":"Subject","due":$NOW,"state":"queued","ticket":"t""""
        fake.answers["outbox"] = Json.parseToJsonElement(
            """[{$item},{$item,"threadId":"quote","doneAfterSend":true,"toPreview":"maya@paper.example"},
                {$item,"fromPreview":"  Proofs\tDesk <alias@paper.example>  "},{$item,"needsSignIn":true}]""")
        val plain = Outbox("work", "d", "Subject", NOW, "queued", "t")
        val rows = engine.outbox()
        assertEquals(plain, rows[0])
        assertEquals(plain.copy(threadId = "quote", doneAfterSend = true, toPreview = "maya@paper.example"), rows[1])
        assertNull(rows[1].fromLine)
        assertNull(plain.copy(fromPreview = " \t\n ").fromLine)
        assertEquals("From: Proofs Desk <alias@paper.example>", rows[2].fromLine)
        assertFalse(rows[0].needsSignIn)
        assertEquals(plain.copy(needsSignIn = true), rows[3])
        assertTrue(rows[0].sameSend(rows[3]))
        assertFalse(rows.toString().contains("paper.example"))
        engine.close()
    }

    @Test fun reschedulingSendsOneTicketedRequestAndChecksWhatComesBack() = runBlocking {
        val item = Outbox("work", "d", "Subject", NOW + 60, "queued", "old", threadId = "quote", doneAfterSend = true,
            toPreview = "maya@paper.example", fromPreview = "alias@paper.example")
        val moved = item.copy(due = NOW + 3600, ticket = "new", toPreview = null, fromPreview = null)
        var answer = moved
        val requests = mutableListOf<JsonObject>()
        val engine = Engine(Fake { requests += it; ok(Json.encodeToJsonElement(answer).toString()) }, 1)
        assertEquals(moved, engine.rescheduleSend(item, NOW + 3600))
        assertEquals(buildJsonObject {
            put("op", "rescheduleSend"); put("accountId", "work"); put("draftId", "d"); put("ticket", "old"); put("until", NOW + 3600)
        }, requests.single())
        for ((wrong, code) in listOf(
            moved.copy(accountId = "personal") to "wrongAccount", moved.copy(draftId = "other") to "wrongAccount",
            moved.copy(state = "sending") to "internal", moved.copy(due = item.due) to "internal",
            moved.copy(ticket = "") to "internal", moved.copy(ticket = "old") to "internal",
            moved.copy(threadId = "different") to "internal", moved.copy(doneAfterSend = false) to "internal",
        )) {
            answer = wrong
            assertEquals(code, runCatching { engine.rescheduleSend(item, NOW + 3600) }.exceptionOrNull()?.code)
        }
        val before = requests.size
        assertEquals("conflict", runCatching { engine.rescheduleSend(item.copy(ticket = ""), NOW + 3600) }.exceptionOrNull()?.code)
        assertEquals(before, requests.size)
        engine.close()
    }

    @Test fun waitingRepliesMatchOnlyTheirOwnAccountAndThread() {
        val reply = Outbox("work", "d", "Subject", NOW, "queued", "t", threadId = "quote")
        val sooner = reply.copy(draftId = "sooner", due = NOW - 60)
        val others = listOf(reply.copy(accountId = "personal"), reply.copy(threadId = "other"), reply.copy(threadId = null),
            reply.copy(state = "submitted"))
        // A reply that is going out, was refused or may have arrived still needs to be seen.
        val unsettled = listOf("sending", "uncertain", "failed").map { reply.copy(state = it) }
        assertEquals(listOf(sooner, reply) + unsettled, (others + reply + sooner + unsettled).waitingReplies(ThreadKey("work", "quote")))
        assertTrue(others.waitingReplies(ThreadKey("work", "quote")).isEmpty())
    }

    @Test fun overviewPagesOnlyTheSelectedDraftsAndKeepsOtherAccountsDeliveryWarnings() = runBlocking {
        val fake = FakeEngine().install()
        val engine = Engine(fake, 1)
        repeat(401) { fake.drafts["d$it"] = Draft("d$it", "work", body = "Line\n$it", revision = 1) }
        fake.drafts["home"] = Draft("home", "personal", body = "Home", revision = 1)
        val queued = Outbox("personal", "sent", "Subject", NOW, "uncertain", "ticket")
        fake.outbox["sent"] = queued
        val issues = DeliveryIssues(emptyList(), listOf(UncertainSend("personal", "sent", "id", false)), emptyList())
        fake.issues["personal"] = issues
        val view = engine.mailboxOverview("work", includePreview = true)
        assertEquals((400 downTo 0).map { "Line $it" }, view.drafts.map { it.preview })
        assertEquals(listOf(queued), view.outbox)
        assertEquals(issues, view.delivery["personal"])
        val first = fake.operations("mailboxOverview").single()
        assertFalse("accountId" in first)
        assertEquals(JsonPrimitive("work"), first["draftAccountId"])
        val rest = fake.operations("draftRows")
        assertEquals(listOf(200, 400), rest.map { it.getValue("offset").jsonPrimitive.int })
        assertTrue(rest.all { it["accountId"] == JsonPrimitive("work") })
        assertTrue(fake.calls.all { it["limit"] == JsonPrimitive(200) && it["includePreview"] == JsonPrimitive(true) })
        assertEquals(3, fake.calls.size)
        engine.close()
    }

    @Test fun overviewRejectsMismatchedAccountsAndStripsUnrequestedPreviews() = runBlocking {
        val row = DraftRow("d", "work", 5, "Subject", "Pat", false, "Private")
        var issues = DeliveryIssues(emptyList(), emptyList(), emptyList())
        val engine = Engine(Fake {
            val overview = MailboxOverview(DraftPage(listOf(row), false), mapOf("work" to issues), emptyList())
            ok(Json.encodeToJsonElement(overview).toString())
        }, 1)
        assertNull(engine.mailboxOverview().drafts.single().preview)
        assertEquals("wrongAccount", runCatching { engine.mailboxOverview("personal", true) }.exceptionOrNull()?.code)
        issues = issues.copy(uncertain = listOf(UncertainSend("personal", "d", "id", false)))
        assertEquals("wrongAccount", runCatching { engine.mailboxOverview() }.exceptionOrNull()?.code)
        engine.close()
    }

    @Test fun staleSearchCannotPublishAfterCancellation() = runBlocking {
        val release = CountDownLatch(1)
        val fake = Fake { request ->
            val slow = request["query"] == JsonPrimitive("slow")
            if (slow) check(release.await(5, TimeUnit.SECONDS))
            val version = if (slow) 1 else 2
            ok("""{"rows":[],"more":false,"incomplete":false,"offline":false,"version":$version}""")
        }
        val engine = Engine(fake, 1)
        val visible = AtomicLong(0)
        val stale = launch(start = CoroutineStart.UNDISPATCHED) {
            visible.set(engine.list("work", query = "slow").version)
        }
        assertTrue(fake.called.await(3, TimeUnit.SECONDS))
        stale.cancel()
        visible.set(engine.list("personal", query = "new").version)
        release.countDown()
        stale.join()
        assertEquals(2L, visible.get())
        engine.close()
    }

    @Test fun accountScopedListsRejectForeignData() = runBlocking {
        val fake = Fake { request ->
            if (request["op"] == JsonPrimitive("list"))
                ok("""{"rows":[{"accountId":"work","threadId":"t","sender":"","subject":"","preview":"","at":1,"unread":false,"starred":false,
                    "count":1,"hasAttachments":false,"category":"","reason":"","folder":"inbox"}],"more":false,"incomplete":false,"offline":false,"version":1}""")
            else ok("""[{"accountId":"work","draftId":"a","subject":"","due":5,"state":"uncertain","ticket":"sample-ticket"}]""")
        }
        val engine = Engine(fake, 1)
        assertEquals("wrongAccount", runCatching { engine.list("personal") }.exceptionOrNull()?.code)
        assertEquals("wrongAccount", runCatching { engine.outbox("personal") }.exceptionOrNull()?.code)
        engine.close()
    }
}
