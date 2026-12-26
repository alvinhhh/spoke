package org.spoke.mail

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.encodeToJsonElement
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ReplyReferenceTest {
    private val key = ThreadKey("work", "quote")

    private suspend fun TestScope.openReply(host: TestHost): Editor {
        host.fake.install()
        host.fake.answers["identity"] = JsonPrimitive("studio@northwind.example")
        val draft = host.engine.compose(key.accountId, Mode.reply, key.threadId, "studio@northwind.example")
        val account = host.fake.accounts.first { it.id == key.accountId }
        val editor = Editor(host, host.engine, host.scope, account, draft) {}
        runCurrent()
        return editor
    }

    @Test fun newerMailChangesTheActionButNeverSuppliesTheQuoteOrFiles() = runTest {
        val host = testHost()
        val editor = openReply(host)
        val draft = editor.draft
        val latest = checkNotNull(editor.latest)
        val source = latest.copy(id = "outside-window", senderName = "Sam", body = "First\r\nSecond\r\n\r\nOn Friday Sam wrote:\r\n> History",
            attachments = listOf(Attachment("sample.txt", "text/plain")), attachmentInfo = listOf(AttachmentInfo(12, "v1", true)))
        for ((count, action) in listOf(1 to "View 1 newer message", 2 to "View 2 newer messages")) {
            host.fake.answers["replySource"] = Json.encodeToJsonElement(ReplySource(source, count))
            val reference = checkNotNull(editor.replyReference(editor.replyVersion))
            assertEquals(action, reference.conversationAction(editor.conversationAction))
            assertEquals("First\nSecond", reference.excerpt)
            assertEquals(source, reference.message)
            assertEquals(AttachmentInfo(12, "v1", true), reference.message.fileAt(0))
        }
        host.fake.answers["replySource"] = Json.encodeToJsonElement(ReplySource(latest, 0))
        val current = checkNotNull(editor.replyReference(editor.replyVersion))
        assertEquals(editor.conversationAction, current.conversationAction(editor.conversationAction))
        assertEquals("View 1 earlier message", ReplyReference(ReplySource(latest, 0, 1)).conversationAction("Review"))
        assertEquals("View 9 earlier messages", ReplyReference(ReplySource(latest, 0, 9)).conversationAction("Review"))
        assertSame(draft, editor.draft)
        assertTrue(host.fake.operations("attachment").isEmpty())
        assertTrue(host.fake.operations("previewAttachment").isEmpty())
    }

    @Test fun unreadableOrUnrelatedSourceNeverFallsBackToTheThread() = runTest {
        val host = testHost()
        val editor = openReply(host)
        val latest = checkNotNull(editor.latest)
        for (source in listOf(ReplySource(latest.copy(accountId = "personal"), 0),
            ReplySource(latest.copy(threadId = "elsewhere"), 0), ReplySource(latest.copy(folder = "drafts"), 0),
            ReplySource(latest.copy(attachments = listOf(Attachment("a", "text/plain", "YQ=="))), 0),
            ReplySource(latest, -1), ReplySource(latest, 0, -1))) {
            host.fake.answers["replySource"] = Json.encodeToJsonElement(source)
            assertNull(editor.replyReference(editor.replyVersion))
        }
        for (error in listOf("unavailable", "conflict", "wrongAccount")) {
            host.fake.failures["replySource"] = error
            assertNull(editor.replyReference(editor.replyVersion))
        }
        assertSame(latest, editor.latest)
    }

    @Test fun typingKeepsTheParentButRefreshAndCloseInvalidateOutstandingReads() = runTest {
        val host = testHost()
        val editor = openReply(host)
        val source = checkNotNull(editor.latest)
        host.fake.answers["replySource"] = Json.encodeToJsonElement(ReplySource(source, 0))
        val version = editor.replyVersion
        val typing = async(start = CoroutineStart.UNDISPATCHED) { editor.replyReference(version) }
        editor.edit { copy(body = "Unsent") }
        assertEquals(source, typing.await()?.message)
        val stale = async(start = CoroutineStart.UNDISPATCHED) { editor.replyReference(version) }
        host.fake.deliver(source.copy(id = "new", at = source.at + 1, body = "Newer"))
        editor.threadChanged()
        assertNull(stale.await())
        assertNull(editor.replyReference(version))
        host.fake.answers["replySource"] = Json.encodeToJsonElement(ReplySource(source, 1))
        assertEquals(1, editor.replyReference(editor.replyVersion)?.newer)
        val closing = async(start = CoroutineStart.UNDISPATCHED) { editor.replyReference(editor.replyVersion) }
        editor.finish()
        assertNull(closing.await())
    }

    @Test fun longQuotedHistoryDoesNotTruncateAShortAnswer() {
        val history = "> Earlier message\r\n".repeat(200)
        assertEquals("Yes.", replyExcerpt("Yes.\r\n\r\nOn Friday Sam wrote:\r\n$history"))
        assertEquals("Yes.", replyExcerpt("Yes.\n> " + "x".repeat(3000)))
        assertEquals("", replyExcerpt(history))
        assertEquals("A\nB\nC\nD\nE…", replyExcerpt("A\nB\nC\nD\nE\nF\n$history"))
        assertEquals("x".repeat(280) + "…", replyExcerpt("x".repeat(281) + "\n$history"))
    }

    @Test fun leadingSpaceHasASeparateBoundFromQuoteParsing() = runTest {
        val latest = checkNotNull(openReply(testHost()).latest)
        fun preview(body: String) = ReplyReference(ReplySource(latest.copy(body = body), 0)).excerpt
        val padding = " \t\r\n".repeat(600)
        assertEquals("Yes.", preview(padding + "Yes.\n> Earlier message"))
        assertEquals("Quoted text", preview(padding + "> Earlier message"))
        assertEquals("No message text", preview(padding))
        assertEquals("Message preview unavailable", preview(" ".repeat(10000) + "Yes."))
    }

    @Test fun partialBodyKeepsTheAvailableTextAndShowsOneWarning() = runTest {
        val latest = checkNotNull(openReply(testHost()).latest)
        fun partial(body: String) = ReplyReference(ReplySource(latest.copy(
            body = body, labels = latest.labels + "spoke:body-unavailable"
        ), 0))
        val reference = partial("Available text\n> Quoted text")
        assertEquals("Available text", reference.excerpt)
        assertEquals("Part of this message is unavailable.", reference.bodyWarning)
        assertNull(ReplyReference(ReplySource(latest, 0)).bodyWarning)
        for (body in listOf("", "> Quoted text")) {
            val missing = partial(body)
            assertEquals("Message text unavailable", missing.excerpt)
            assertNull(missing.bodyWarning)
        }
    }

    @Test fun excerptBoundsLinesAndDoesNotSplitASurrogatePair() {
        assertEquals("A\nB\nC", replyExcerpt("A\r\n\r\nB\r\nC"))
        assertEquals("A\nB\nC\nD\nE…", replyExcerpt("A\nB\nC\nD\nE\nF"))
        assertEquals("A\nB", replyExcerpt("A\rB"))
        assertEquals("", replyExcerpt("> Earlier mail"))
        val prefix = "x".repeat(279)
        assertEquals("$prefix…", replyExcerpt(prefix + "\uD83D\uDE00" + "x".repeat(10000)))
        assertEquals("$prefix…", replyExcerpt(prefix + "e\u0301!"))
        assertEquals("A…", replyExcerpt("A\n" + " ".repeat(1533) + "\uD83D\uDE00"))
    }
}
