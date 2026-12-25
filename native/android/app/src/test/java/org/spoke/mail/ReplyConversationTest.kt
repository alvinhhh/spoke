package org.spoke.mail

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ReplyConversationTest {
    private val key = ThreadKey("work", "quote")
    private val op = "replyConversation"

    private suspend fun TestScope.openReply(host: TestHost): Editor {
        host.fake.install()
        host.fake.answers["identity"] = JsonPrimitive("studio@northwind.example")
        val draft = host.engine.compose(key.accountId, Mode.reply, key.threadId, "studio@northwind.example")
        val account = host.fake.accounts.first { it.id == key.accountId }
        val editor = Editor(host, host.engine, host.scope, account, draft) {}
        runCurrent()
        return editor
    }

    private fun FakeEngine.page(messages: List<Message>, more: Boolean = false) {
        answers[op] = Json.encodeToJsonElement(ReplyConversation(messages, more))
    }

    @Test fun pagesAreReadOnDemandWithoutChangingTheDraftOrOriginal() = runTest {
        val host = testHost()
        val editor = openReply(host)
        val fake = host.fake
        val latest = checkNotNull(editor.latest)
        editor.edit { copy(body = "Unsent text", attachments = listOf(Attachment("a.txt", "text/plain", "YQ=="))) }
        val draft = editor.draft
        assertTrue(fake.operations(op).isEmpty())
        assertEquals("studio@northwind.example", editor.from)
        val original = latest.copy(id = "earlier", at = latest.at - 10, body = "Earlier message")
        fake.answers["replySource"] = Json.encodeToJsonElement(ReplySource(original, 2))
        // U+10000 sorts after U+E000 in UTF-8 and before it in UTF-16.
        val first = latest.copy(id = "\uD800\uDC00", attachments = listOf(Attachment("file.pdf", "application/pdf")),
            attachmentInfo = listOf(AttachmentInfo(15, "v1")))
        val boundary = latest.copy(id = "\uE000 ")
        fake.page(listOf(first, boundary), more = true)
        val start = fake.calls.size
        val page = editor.conversation()
        assertEquals(listOf(first, boundary), page.messages)
        assertEquals(AttachmentInfo(15, "v1"), page.messages.first().fileAt(0))
        fake.page(listOf(original))
        val older = editor.conversation(checkNotNull(page.next))
        assertEquals(listOf(original), older.messages)
        assertNull(older.next)
        assertEquals(listOf(null, boundary.id).map { cursor -> buildJsonObject {
            put("op", op); put("accountId", key.accountId); put("threadId", key.threadId); put("draftId", draft.id)
            if (cursor != null) put("messageId", cursor)
        } }, fake.calls.drop(start))
        assertEquals(ReplySource(original, 2), editor.original())
        assertSame(latest, editor.latest)
        assertSame(draft, editor.draft)
        assertEquals("studio@northwind.example", editor.from)
        assertNull(fake.drafts[draft.id])
    }

    @Test fun malformedOrUnrelatedPagesNeverExposePartialResults() = runTest {
        val host = testHost()
        val editor = openReply(host)
        val message = checkNotNull(editor.latest).copy(id = "m")
        suspend fun rejected(code: String, page: List<Message>, before: ReplyCursor? = null) {
            host.fake.page(page)
            assertEquals(code, runCatching { editor.conversation(before) }.exceptionOrNull()?.code)
        }
        val older = message.copy(id = "a", at = message.at - 1)
        rejected("wrongAccount", listOf(message, older.copy(accountId = "other")))
        rejected("wrongAccount", listOf(message, older.copy(threadId = "other")))
        rejected("unavailable", emptyList())
        rejected("internal", listOf(message, older.copy(folder = "drafts")))
        rejected("internal", listOf(message.copy(bcc = listOf("hidden@example.com"))))
        rejected("internal", listOf(message.copy(attachments = listOf(Attachment("note.txt", "text/plain", "YQ==")))))
        rejected("internal", listOf(message.copy(id = " ")))
        rejected("internal", listOf(message, older.copy(id = message.id)))
        rejected("internal", List(9) { message.copy(id = it.toString(), at = message.at - it) })
        rejected("conflict", listOf(older, message))
        rejected("conflict", listOf(message, message.copy(id = "z")))
        val before = ReplyCursor(message.id, message.at)
        rejected("conflict", listOf(message.copy(at = older.at)), before)
        rejected("conflict", listOf(message.copy(id = "newer", at = message.at + 1)), before)
        host.fake.answers[op] = buildJsonObject { put("messages", JsonArray(emptyList())) }
        assertEquals("internal", runCatching { editor.conversation() }.exceptionOrNull()?.code)
        for (code in listOf("conflict", "unavailable")) {
            host.fake.failures[op] = code
            assertEquals(code, runCatching { editor.conversation(before) }.exceptionOrNull()?.code)
        }
        host.fake.failures.remove(op)
        host.fake.page(listOf(older))
        assertEquals(listOf(older), editor.conversation().messages)
    }

    @Test fun changedDraftAndClosedEditorRejectOutstandingPages() = runTest {
        val host = testHost()
        val editor = openReply(host)
        host.fake.page(listOf(checkNotNull(editor.latest)))
        val stale = async(start = CoroutineStart.UNDISPATCHED) { editor.conversation() }
        editor.edit { copy(body = "Changed") }
        runCurrent()
        assertTrue(stale.isCancelled)
        val closed = async(start = CoroutineStart.UNDISPATCHED) { editor.conversation() }
        editor.finish()
        runCurrent()
        assertTrue(closed.isCancelled)
        assertEquals(2, host.fake.operations(op).size)
        assertEquals("Changed", editor.draft.body)
    }
}
