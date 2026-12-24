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

    @Test fun suggestedFileNamesStayLocalAndReadable() {
        assertEquals("report.pdf", safeFileName("../../report\u202e.pdf"))
        assertEquals("report.pdf", safeFileName("folder\\report.pdf"))
        assertEquals("attachment", safeFileName("../.."))
        assertEquals(180, safeFileName("a".repeat(500)).length)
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

    @Test fun rejectsCrossAccountRepliesBeforeEditingOrRequestingSuggestions() = runBlocking {
        val fake = Fake { ok("""{"id":"r","accountId":"personal","threadId":"quote"}""") }
        val engine = Engine(fake, 1)
        val mismatch = runCatching { engine.compose("work", Mode.reply, "quote") }.exceptionOrNull()
        assertEquals("wrongAccount", (mismatch as MailError).code)
        val wrong = Draft("r", "personal", "quote")
        val denied = runCatching { engine.suggest(ThreadKey("work", "quote"), "Reply", wrong) }.exceptionOrNull()
        assertEquals("wrongAccount", (denied as MailError).code)
        assertEquals(1, fake.ids.size)
        engine.close()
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
            ok("""{"text":"Proposed","sourceIds":["second"],"revision":8}""")
        }, 1)
        val result = engine.suggest(ThreadKey("work", "quote"), "Shorten", draft)
        assertEquals("Original", draft.body)
        assertEquals(listOf(file), draft.attachments)
        assertEquals(listOf("second"), result.sourceIds)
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

    @Test fun accountScopedDraftsAndOutboxRejectForeignData() = runBlocking {
        val fake = Fake { request ->
            if (request["op"] == JsonPrimitive("drafts"))
                ok("""[{"accountId":"work","id":"a"}]""")
            else ok("""[{"accountId":"work","draftId":"a","subject":"","due":5,"state":"uncertain"}]""")
        }
        val engine = Engine(fake, 1)
        val drafts = runCatching { engine.drafts("personal") }.exceptionOrNull()
        val outbox = runCatching { engine.outbox("personal") }.exceptionOrNull()
        assertEquals("wrongAccount", (drafts as MailError).code)
        assertEquals("wrongAccount", (outbox as MailError).code)
        engine.close()
    }
}
