package org.spoke.mail

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.security.SecureRandom
import java.util.Base64
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

/** The packaged engine, with sample mail in a folder and under a key that exist only for one test. */
@RunWith(AndroidJUnit4::class)
class SampleSmokeTest {
    private val directory = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "smoke-" + UUID.randomUUID())
    private val key = Base64.getEncoder().encodeToString(ByteArray(32).also { SecureRandom().nextBytes(it) })
    private val quote = ThreadKey("work", "quote")
    private lateinit var engine: Engine

    @Before fun open() = runBlocking {
        engine = Engine.open(directory, key)
        assertTrue(engine.accounts().isEmpty())
        val accounts = engine.sample()
        assertEquals(setOf("work", "personal"), accounts.map { it.id }.toSet())
        assertTrue(accounts.all { it.sample })
    }
    @After fun close() = runBlocking {
        if (::engine.isInitialized) engine.close()
        assertTrue(directory.deleteRecursively())
    }
    private suspend fun failure(action: suspend () -> Unit) = try { action(); null } catch (e: MailError) { e.code }

    @Test fun pagedInboxUndoAndDraftReopen() = runBlocking {
        val inbox = engine.list(limit = 2)
        assertEquals(2, inbox.rows.size)
        assertEquals(quote, inbox.rows.first().key)
        assertTrue(inbox.more)
        val next = engine.list(limit = 2, offset = 2)
        assertTrue(next.rows.isNotEmpty() && next.rows.none { it.key in inbox.rows.map { row -> row.key } })
        val messages = engine.thread(quote)
        assertTrue(messages.zipWithNext().all { (a, b) -> a.at <= b.at })
        assertTrue(messages.any { it.body.contains("650") })
        assertTrue(engine.list(query = "renewal").rows.any { it.key == ThreadKey("personal", "renewal") })
        assertTrue(engine.list("work", query = "renewal").rows.none { it.accountId != "work" })
        // The screen leaves out filters without a value, because the engine refuses them.
        assertEquals("invalid", failure { engine.list(query = "from:") })
        val receipt = engine.mutate(listOf(quote), Mutation.archive)
        assertTrue(engine.list().rows.none { it.key == quote })
        engine.undo(receipt.receipt)
        assertEquals(quote, engine.list().rows.first().key)

        val reply = engine.compose(quote.accountId, Mode.reply, quote.threadId)
        assertEquals("maya@paper.example" to "alex@northwind.example", reply.to to engine.identity(reply))
        val saved = engine.save(reply.copy(body = "Review USD 650 🌻", revision = reply.revision + 1))
        assertEquals("conflict", failure { engine.save(saved.copy(body = "Something else")) })
        engine.close()
        engine = Engine.open(directory, key)
        assertEquals(saved, engine.openDraft("work", saved.id))
        assertEquals(listOf("work" to saved.id), engine.draftRows().map { it.accountId to it.id })
        val queued = engine.queue(saved, engine.identity(saved))
        assertEquals("queued", queued.state)
        assertTrue(engine.draftRows().isEmpty())
        assertEquals(saved.body, engine.cancelSend(queued).body)
        assertTrue(engine.outbox().isEmpty())
        engine.discard("work", saved.id)
        assertEquals("unavailable", failure { engine.openDraft("work", saved.id) })
    }

    @Test fun suggestionIsStoredOnlyWhileItStillFits() = runBlocking {
        val draft = engine.compose(quote.accountId, Mode.reply, quote.threadId)
        assertEquals("denied", failure { engine.suggest(draft, "") })
        engine.setLocalAI("work", true)
        assertTrue(engine.status("work").localAI && !engine.status("personal").localAI)

        val dismissed = engine.suggest(draft, "")
        assertTrue(engine.thread(quote).map { it.id }.containsAll(dismissed.sourceIds) && dismissed.sourceIds.isNotEmpty())
        engine.cancelSuggestion("work", dismissed.proposalId)
        assertEquals("unavailable", failure { engine.applySuggestion(dismissed.proposalId, draft) })
        assertTrue(engine.draftRows().isEmpty())

        val stale = engine.suggest(draft, "")
        assertEquals("conflict", failure { engine.applySuggestion(stale.proposalId, draft.copy(body = "I wrote this" + draft.body, revision = draft.revision + 1)) })
        assertTrue(engine.draftRows().isEmpty())

        val used = engine.suggest(draft, "").let { engine.applySuggestion(it.proposalId, draft, "Yes, please go ahead.") }
        assertEquals("Yes, please go ahead." to draft.revision + 1, BodyParts(used.body).message to used.revision)
        assertEquals(used, engine.openDraft("work", used.id))
    }
}
