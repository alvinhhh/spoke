package org.spoke.mail

import android.app.Application
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Exercise the same Android Uri checks as the reader without starting an activity or copying anything. */
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class)
class MessageLinksTest {
    private val visit = ThreadVisit(ThreadKey("work", "thread"), false, null)
    private val prefix = "  📎\r\nSee "
    private val host = "press.example.com"
    private val address = "https://Press.example.com/print/%2Fbrief?set=2&ref=a+b#proofs"

    private fun message(url: String = address, domain: String = host) = Message(
        accountId = "work", id = "note", threadId = "thread", from = "person@example.com", senderName = "",
        to = emptyList(), cc = emptyList(), subject = "", body = "$prefix$url  ", at = 1,
        unread = false, starred = false, folder = "inbox", labels = emptyList(), attachments = emptyList(),
        revision = "1", webLinks = listOf(WebLink(prefix.length, url.length, domain, url)),
    )

    private fun withQuotedLink(): Message {
        val first = message()
        val intro = first.body + "\r\n\r\n> "
        val second = "https://$host/second"
        return first.copy(body = intro + second, bodyRuns = listOf(BodyRun(prefix.length, address.length, 1)),
            webLinks = first.webLinks + WebLink(intro.length, second.length, host, second))
    }

    private fun LinkAnnotation.tap() {
        val action = this as LinkAnnotation.Clickable
        requireNotNull(action.linkInteractionListener).onClick(action)
    }

    @Test fun tappingSecondLiteralScopesConfirmationAndKeepsOverviewNumbering() {
        val source = withQuotedLink()
        val thread = listOf(source)
        val review = MessageLinkReview(visit, source)
        val text = review.annotate(AnnotatedString(source.body), Color.Blue) { review.show(visit, thread, it) }
        val actions = text.getLinkAnnotations(0, text.length)
        assertEquals(source.webLinks.map { it.url }, actions.map { text.text.substring(it.start, it.end) })
        assertTrue(actions.all { it.item is LinkAnnotation.Clickable &&
            it.item.styles?.style?.textDecoration == TextDecoration.Underline })
        assertNull(review.session)
        actions.last().item.tap()
        val single = requireNotNull(review.session)
        assertEquals(1..1, single.indices)
        assertNull(review.destination(single, 0, visit, thread))
        assertEquals(source.webLinks.last().url, review.destination(single, 1, visit, thread)?.toString())
        actions.first().item.tap()
        assertSame(single, review.session)
        review.close(single)
        review.show(visit, thread)
        val overview = requireNotNull(review.session)
        assertEquals(0..1, overview.indices)
        review.close(single)
        assertSame(overview, review.session)
        assertNull(review.destination(single, 1, visit, thread))
        assertEquals(address, review.destination(overview, 0, visit, thread)?.toString())
    }

    @Test fun collapsedCrLfBodyKeepsOriginalRangesFormattingAndSearchHighlight() {
        val source = withQuotedLink()
        val normalized = splitQuote(source.body).first
        val boundary = source.body.beforeQuote(normalized)
        assertEquals(prefix.length + address.length, boundary)
        val hit = SearchHighlight(source.body.indexOf("brief"), 5)
        val visible = source.visibleBody(boundary, hit, Color.Yellow)
        val review = MessageLinkReview(visit, source, boundary)
        val text = review.annotate(visible, Color.Blue) { fail() }
        assertEquals(prefix + address, text.text)
        assertEquals(visible.spanStyles, text.spanStyles)
        assertEquals(FontWeight.SemiBold, text.spanStyles.first().item.fontWeight)
        assertEquals(hit.start, text.spanStyles.single { it.item.background == Color.Yellow }.start)
        val range = text.getLinkAnnotations(0, text.length).single()
        assertEquals(prefix.length, range.start)
        assertEquals(boundary, range.end)
        review.show(visit, listOf(source), 1)
        assertNull(review.session)
        for (inexact in listOf(normalized, visible.text.dropLast(1), visible.text.replace("See", "New"))) {
            val inert = review.annotate(AnnotatedString(inexact), Color.Blue) { fail() }
            assertTrue(inert.getLinkAnnotations(0, inert.length).isEmpty())
        }
    }

    @Test fun staleInlineActionsCannotStartOrReviveReview() {
        val source = withQuotedLink()
        var visible = true
        var active = ThreadVisit(visit.key, false, null)
        var thread = listOf(source)
        val review = MessageLinkReview(visit, source) { visible }
        val text = review.annotate(AnnotatedString(source.body), Color.Blue) { review.show(active, thread, it) }
        val tap = text.getLinkAnnotations(0, text.length).last().item
        tap.tap()
        assertNull(review.session)
        active = visit
        for (other in listOf(source.copy(accountId = "home"), source.copy(id = "other"), source.copy(at = 2),
            source.copy(revision = "2"), source.copy(folder = "drafts"), source.copy(webLinks = emptyList()),
            source.copy(labels = listOf("spoke:body-unavailable")))) {
            thread = listOf(other)
            tap.tap()
            assertNull(review.session)
        }
        thread = listOf(source)
        visible = false
        tap.tap()
        assertNull(review.session)
        visible = true
        tap.tap()
        val token = requireNotNull(review.session)
        visible = false
        assertNull(review.destination(token, 1, visit, thread))
        review.dispose()
        visible = true
        tap.tap()
        assertNull(review.session)
        assertNull(review.destination(token, 1, visit, thread))
    }

    @Test fun partialTokensDraftsAndUnavailableBodiesStayInert() {
        val original = message("https://$host")
        val literal = original.body.trimEnd()
        val invalid = listOf(".elsewhere.com", "/path", "?query", "#fragment", "...", "…").map {
            original.copy(body = literal + it)
        } + listOf(original.copy(folder = "drafts"), original.copy(labels = listOf("spoke:body-unavailable")),
            original.copy(body = literal.replace("See ", "See<")))
        for (source in invalid) {
            val review = MessageLinkReview(visit, source)
            assertTrue(review.links.isEmpty())
            val text = review.annotate(AnnotatedString(source.body), Color.Blue) { fail() }
            assertTrue(text.getLinkAnnotations(0, text.length).isEmpty())
        }
        val wrapped = original.copy(body = literal.replace("See ", "See<") + ">.")
        assertEquals(original.webLinks, MessageLinkReview(visit, wrapped).links)
    }

    @Test fun metadataIsOptionalAndNeverInferredOrLogged() {
        val original = message()
        val old = Json.encodeToString(original.copy(webLinks = emptyList()))
        assertFalse(old.contains("webLinks"))
        val plain = Json.decodeFromString<Message>(old)
        assertTrue(MessageLinkReview(visit, plain).links.isEmpty())
        val encoded = Json.encodeToString(original)
        assertTrue(encoded.contains("\"webLinks\""))
        assertEquals(original, Json.decodeFromString<Message>(encoded))
        assertFalse(original.toString().contains("example.com"))
        assertFalse(original.webLinks.toString().contains("example.com"))
    }

    @Test fun untrimmedUtf16RangesRetainExactCaseEscapesAndOrder() {
        val first = message()
        val next = "https://press.example.com"
        val second = WebLink(first.body.length, next.length, host, next)
        val both = first.copy(body = first.body + next, webLinks = first.webLinks + second)
        val collapsed = MessageLinkReview(visit, both, first.body.length)
        assertEquals(first.webLinks, collapsed.links)
        collapsed.show(visit, listOf(both))
        val stamp = requireNotNull(collapsed.session)
        assertEquals(address, collapsed.destination(stamp, 0, visit, listOf(both)).toString())
        assertNull(collapsed.destination(stamp, 1, visit, listOf(both)))
        assertTrue(MessageLinkReview(visit, both, prefix.length).links.isEmpty())
        assertTrue(MessageLinkReview(visit, both.copy(labels = listOf("spoke:body-unavailable"))).links.isEmpty())
        val review = MessageLinkReview(visit, both)
        val thread = listOf(both)
        review.show(visit, thread)
        val token = requireNotNull(review.session)
        assertEquals(address, review.destination(token, 0, visit, thread)?.toString())
        assertEquals(next, review.destination(token, 1, visit, thread)?.toString())
        assertNull(review.destination(token, 2, visit, thread))
        assertTrue(MessageLinkReview(visit, both.copy(webLinks = both.webLinks.reversed())).links.isEmpty())
        val duplicate = first.copy(body = first.body + address,
            webLinks = first.webLinks + first.webLinks.single().copy(start = first.body.length))
        assertTrue(MessageLinkReview(visit, duplicate).links.isEmpty())
    }

    @Test fun invalidRangesAndExcessMetadataLeaveTheBodyInert() {
        val original = message()
        val link = original.webLinks.single()
        for (bad in listOf(link.copy(start = -1), link.copy(start = link.start - 1),
            link.copy(start = Int.MAX_VALUE), link.copy(length = Int.MAX_VALUE), link.copy(length = 0),
            link.copy(length = link.length - 1), link.copy(url = address.lowercase()))) {
            assertTrue(MessageLinkReview(visit, original.copy(webLinks = listOf(bad))).links.isEmpty())
        }
        fun many(count: Int): Message {
            val text = StringBuilder()
            val links = List(count) { index ->
                val url = "https://$host/$index"
                WebLink(text.length, url.length, host, url).also { text.append(url).append(' ') }
            }
            return original.copy(body = text.toString(), webLinks = links)
        }
        assertEquals(32, MessageLinkReview(visit, many(32)).links.size)
        assertTrue(MessageLinkReview(visit, many(33)).links.isEmpty())
        assertEquals(1, MessageLinkReview(visit, message(address.padEnd(2048, 'x'))).links.size)
        assertTrue(MessageLinkReview(visit, message(address.padEnd(2049, 'x'))).links.isEmpty())
    }

    @Test fun onlyExactHttpsAuthoritiesAndPrintableAsciiPassBothParsers() {
        for (url in listOf("http://$host", "javascript:alert(1)", "https://other.example.com/",
            "https://name:pw@$host", "https://@$host", "https://$host@other.example.com",
            "https://$host:443/", "https://$host:/", "https://$host:bad/", "https://%70ress.example.com",
            "https://$host\\@other.example.com", "https://$host/a b", "https://$host/\n", "https://$host/\u007f",
            "https://$host/é", "https://$host/%zz")) {
            assertTrue(MessageLinkReview(visit, message(url)).links.isEmpty())
        }
        for (domain in listOf("127.0.0.1", "0x7f.1", "[::1]", "localhost", "host.", "host..com", "-host.com",
            "host-.com", "host_name.com", "A.example.com", "é.example.com", "a".repeat(64) + ".com")) {
            assertTrue(MessageLinkReview(visit, message("https://$domain/", domain)).links.isEmpty())
        }
    }

    @Test fun actionsExpireOnDismissalReopeningOrSourceChange() {
        val original = message()
        val review = MessageLinkReview(visit, original)
        val thread = listOf(original)
        review.show(visit, thread)
        val token = requireNotNull(review.session)
        assertNull(review.destination(token, 0, null, thread))
        assertNull(review.destination(token, 0, ThreadVisit(visit.key, false, null), thread))
        assertNull(review.destination(token, 0, visit, emptyList()))
        assertNull(review.destination(token, 0, visit, thread + original))
        for (changed in listOf(original.copy(accountId = "home"), original.copy(threadId = "another"),
            original.copy(id = "new"), original.copy(revision = "2"), original.copy(body = original.body + "!"),
            original.copy(folder = "drafts"), original.copy(labels = listOf("spoke:body-unavailable")),
            original.copy(webLinks = emptyList()))) {
            assertNull(review.destination(token, 0, visit, listOf(changed)))
        }
        review.close()
        assertNull(review.destination(token, 0, visit, thread))
        review.show(visit, thread)
        assertNull(review.destination(token, 0, visit, thread))
        assertNotNull(review.destination(requireNotNull(review.session), 0, visit, thread))
    }

    @Test fun aChangedListCannotRetargetAnExistingButton() {
        val first = message()
        val next = "https://press.example.com/second"
        val links = first.webLinks.toMutableList()
        val source = first.copy(body = first.body + next, webLinks = links)
        val review = MessageLinkReview(visit, source)
        review.show(visit, listOf(source))
        val token = requireNotNull(review.session)
        links[0] = WebLink(first.body.length, next.length, host, next)
        assertEquals(first.webLinks, review.links)
        assertNull(review.destination(token, 0, visit, listOf(source)))
    }
}
