package org.spoke.mail

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.security.SecureRandom
import java.util.Base64
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class SampleSmokeTest {
    @Test fun pagedInboxUndoAndDraftReopen() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        val directory = File(app.cacheDir, "smoke-" + UUID.randomUUID())
        val key = Base64.getEncoder().encodeToString(ByteArray(32).also { SecureRandom().nextBytes(it) })
        var engine = Engine.open(directory, key)
        try {
            assertTrue(engine.accounts().isEmpty())
            val accounts = engine.sample()
            assertEquals(2, accounts.size)
            assertTrue(accounts.all { it.sample })
            val inbox = engine.list(limit = 2)
            assertEquals(2, inbox.rows.size)
            val quote = inbox.rows.first().key
            assertEquals(ThreadKey("work", "quote"), quote)
            if (inbox.more) {
                val next = engine.list(limit = 2, offset = 2)
                assertTrue(next.rows.isNotEmpty() && next.rows.none { it.key == quote })
            }
            val messages = engine.thread(quote)
            assertTrue(messages.zipWithNext().all { (a, b) -> a.at <= b.at })
            assertTrue(messages.any { it.body.contains("650") })
            assertTrue(engine.list(query = "renewal").rows.any { it.key == ThreadKey("personal", "renewal") })
            assertTrue(engine.list("work", query = "renewal").rows.none { it.accountId != "work" })
            val receipt = engine.mutate(listOf(quote), Mutation.archive)
            assertTrue(engine.list().rows.none { it.key == quote })
            engine.undo(receipt.receipt)
            assertEquals(quote, engine.list().rows.first().key)
            val reply = engine.compose(quote.accountId, Mode.reply, quote.threadId)
            assertEquals(quote.accountId, reply.accountId)
            assertTrue(reply.to.isNotEmpty())
            val saved = engine.save(reply.copy(body = "Review USD 650 🌻", revision = reply.revision + 1))
            engine.close()
            engine = Engine.open(directory, key)
            assertEquals(saved, engine.drafts("work").single { it.id == saved.id })
            assertTrue(engine.drafts("personal").none { it.id == saved.id })
            val queued = engine.queue(saved)
            assertEquals("queued", queued.state)
            assertEquals(saved.body, engine.cancelSend(queued).body)
        } finally {
            engine.close()
            directory.deleteRecursively()
        }
        Unit
    }
}
