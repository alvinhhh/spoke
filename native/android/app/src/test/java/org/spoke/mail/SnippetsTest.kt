package org.spoke.mail

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class SnippetsTest {
    private val row = Snippet("id:🌻", "work", 6_000_000_000L, "Thanks", "  <b>Thanks</b>\n\t{name}  ")
    private class Replies : Bridge by FakeEngine() {
        val calls = mutableListOf<JsonObject>()
        private val responses = ArrayDeque<String>()
        fun list(vararg rows: Snippet) {
            responses += buildJsonObject { put("ok", true); put("data", Json.encodeToJsonElement(rows.toList())) }.toString()
        }
        fun error(code: String) { responses += """{"ok":false,"error":"$code"}""" }
        override fun call(handle: Long, requestId: Long, json: String): String {
            calls += Json.parseToJsonElement(json).jsonObject
            return responses.removeFirst()
        }
    }

    @Test fun wireUsesTheExactAccountAndRevisionAndPreservesPlainText() = runBlocking {
        val replies = Replies().apply { list(); list(row); list(row.copy(revision = row.revision + 1)); list() }
        val engine = Engine(replies, 1)
        val updated = try {
            assertTrue(engine.snippets("work", SnippetCommand.List).isEmpty())
            val created = engine.snippets("work", SnippetCommand.Save(row.name, row.text)).single()
            assertEquals(row, created)
            val updated = engine.snippets("work", SnippetCommand.Save(row.name, row.text, created)).single()
            assertTrue(engine.snippets("work", SnippetCommand.Delete(updated)).isEmpty())
            updated
        } finally { engine.close() }

        fun expected(action: String, original: Snippet? = null) = buildJsonObject {
            put("op", "snippets"); put("accountId", "work"); put("action", action)
            if (action == "save") { put("name", row.name); put("text", row.text) }
            if (original != null) { put("id", original.id); put("revision", original.revision) }
        }
        assertEquals(row.revision + 1, updated.revision)
        assertEquals(listOf(expected("list"), expected("save"), expected("save", row), expected("delete", updated)), replies.calls)
    }

    @Test fun crossMailboxWritesNeverReachTheBridgeAndMixedListsAreRejected() = runBlocking {
        val replies = Replies().apply { list(row.copy(accountId = "other"), row) }
        val engine = Engine(replies, 1)
        try {
            for (command in listOf(SnippetCommand.Save("N", "T", row), SnippetCommand.Delete(row), SnippetCommand.List)) {
                try {
                    engine.snippets("other", command)
                    fail("Expected account validation")
                } catch (e: MailError) { assertEquals("wrongAccount", e.code) }
            }
            assertEquals(JsonPrimitive("list"), replies.calls.single()["action"])
        } finally { engine.close() }
    }

    @Test fun reloadKeepsTypedTextAndNeverAdvancesTheRevisionBeingEdited() = runBlocking {
        val newer = row.copy(revision = row.revision + 1, text = "Theirs")
        val replies = Replies().apply {
            list(row)
            error("conflict"); list(row)
            error("conflict"); list(newer)
            error("unavailable"); list()
        }
        val engine = Engine(replies, 1)
        try {
            val session = SnippetSession(engine, row.accountId)
            session.request(SnippetCommand.List)
            session.show(SnippetSession.Edit(row).apply { name = "Receipt"; text = "Mine" })
            val save = SnippetCommand.Save("Receipt", "Mine", row)
            session.request(save)
            assertNull(session.stale)
            assertEquals("A snippet already has this name.", session.problem)
            session.request(save)
            assertEquals(listOf(newer), session.rows)
            assertNotNull(session.stale)
            assertEquals(row, session.edit?.original)
            assertEquals("Mine", session.edit?.text)
            assertEquals("Receipt", session.edit?.name)
            session.show(null)
            session.request(SnippetCommand.Delete(newer))
            assertEquals(emptyList<Snippet>(), session.rows)
            assertNotNull(session.problem)
            assertEquals(listOf("list", "save", "list", "save", "list", "delete", "list"),
                replies.calls.map { it.getValue("action").jsonPrimitive.content })
        } finally { engine.close() }
    }

    @Test fun failedReloadDisablesStaleResultsUntilRetryAndKeepsEdits() = runBlocking {
        val replies = Replies().apply { list(row); error("unavailable"); error("storage"); list() }
        val engine = Engine(replies, 1)
        try {
            val session = SnippetSession(engine, row.accountId)
            session.request(SnippetCommand.List)
            session.show(SnippetSession.Edit(row).apply { text = "Unfinished" })
            session.request(SnippetCommand.Save(row.name, "Unfinished", row))
            assertNull(session.rows)
            assertNotNull(session.problem)
            assertFalse(session.busy)
            session.request(SnippetCommand.List)
            assertEquals("This snippet was deleted.", session.stale)
            assertEquals("Unfinished", session.edit?.text)
        } finally { engine.close() }
    }
}
