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

    private val orderUrl = "https://$host/receipt/%2Forder?item=tea&size=2"
    private val order = FormattedLink(23, host, orderUrl)
    private fun receipt() = message().copy(
        body = "Tea, 2.45  ", webLinks = emptyList(), contentVersion = "body-1",
        readerHtml = """<a data-spoke-link="23">Track <b>order</b></a> or <a data-spoke-link="1">print</a>""" +
            """<a data-spoke-link="23"><img src="spoke-image://local/0"></a>""",
        pictures = ReaderPictures("picture-1", items = listOf(ReaderPicture(0, "Order", true))),
        formattedLinks = listOf(FormattedLink(1, host, "https://$host/print"), order),
    )

    private fun Message.document() = requireNotNull(parseReaderHtml(requireNotNull(readerHtml), setOf(0)))

    @Test fun sparseReceiptTextAndPictureReviewExactDestinationsMissingFromPlainText() {
        val source = receipt()
        val payload = Json.encodeToString(source)
        assertTrue(payload.contains("\"formattedLinks\":["))
        assertEquals(source, Json.decodeFromString<Message>(payload))
        assertFalse(source.formattedLinks.toString().contains(host))
        assertFalse(Json.encodeToString(message()).contains("formattedLinks"))
        assertTrue(MessageLinkReview(visit, source).links.isEmpty())
        val review = MessageLinkReview(visit, source, source.body.trimEnd().length, source.document())
        val thread = listOf(source)
        val bound = requireNotNull(review.receipt(Color.Blue) { review.show(visit, thread, it) })
        val text = (bound.blocks.first() as ReaderBlock.Line).text
        val actions = text.getLinkAnnotations(0, text.length)
        assertEquals(listOf("Track order", "print"), actions.map { text.text.substring(it.start, it.end) })
        assertTrue(actions.all { it.item is LinkAnnotation.Clickable })
        assertNull(review.session)
        actions.last().item.tap()
        val second = requireNotNull(review.session)
        assertEquals(1..1, second.indices)
        assertNull(review.destination(second, 0, visit, thread))
        assertEquals("https://$host/print", review.destination(second, 1, visit, thread)?.toString())
        review.close()
        val picture = requireNotNull((bound.blocks.last() as ReaderBlock.Picture).review)
        for (tap in listOf({ actions.first().item.tap() }, picture)) {
            tap()
            val token = requireNotNull(review.session)
            assertEquals(0..0, token.indices)
            assertEquals(orderUrl, review.destination(token, 0, visit, thread)?.toString())
            review.close()
            assertNull(review.destination(token, 0, visit, thread))
        }
    }

    @Test fun sameAddressInBothSourcesAndMultipleSlotsUsesOneReviewEntry() {
        val plain = message(orderUrl)
        val source = receipt().copy(body = plain.body, webLinks = plain.webLinks, formattedLinks = listOf(order.copy(slot = 1), order))
        val review = MessageLinkReview(visit, source, document = source.document())
        assertEquals(plain.webLinks, review.links)
        val doc = requireNotNull(review.receipt(Color.Blue) { review.show(visit, listOf(source), it) })
        val text = (doc.blocks.first() as ReaderBlock.Line).text
        assertEquals(listOf("review-0", "review-0"), text.getLinkAnnotations(0, text.length).map { (it.item as LinkAnnotation.Clickable).tag })
        val damaged = source.copy(webLinks = listOf(plain.webLinks.single().copy(start = 0)))
        val separate = MessageLinkReview(visit, damaged, document = damaged.document())
        assertEquals(listOf(order), separate.links)
        val body = separate.annotate(AnnotatedString(damaged.body), Color.Blue) { fail() }
        assertTrue(body.getLinkAnnotations(0, body.length).isEmpty())
    }

    @Test fun unmatchedAmbiguousAndInvalidReceiptMappingsHaveNoActionOrOverviewEntry() {
        val original = receipt()
        val bad = listOf(emptyList(), listOf(order, order.copy(url = "https://$host/other")),
            listOf(order.copy(slot = 2)), listOf(order.copy(slot = 32)), List(33) { order.copy(slot = it) },
            listOf(order.copy(host = "other.example.org")), listOf(order.copy(url = "http://$host")),
            listOf(order.copy(url = "https://$host:443/")), listOf(order.copy(url = "https://user@$host/")),
            listOf(order.copy(url = "https://$host/a/%2e./b")), listOf(order.copy(url = "https://$host/x%zz")),
            listOf(order.copy(url = orderUrl.padEnd(2049, 'x')))) +
            listOf("host.local", "test.localhost", "srv.internal", "host.onion", "127.0.0.1").map {
                listOf(order.copy(host = it, url = "https://$it/"))
            }
        for (entries in bad) {
            val source = original.copy(formattedLinks = entries)
            val review = MessageLinkReview(visit, source, document = source.document())
            assertTrue(review.links.isEmpty())
            val doc = requireNotNull(review.receipt(Color.Blue) { fail() })
            val text = (doc.blocks.first() as ReaderBlock.Line).text
            assertEquals("Track order or print", text.text)
            assertTrue(text.getLinkAnnotations(0, text.length).isEmpty())
            assertNull((doc.blocks.last() as ReaderBlock.Picture).review)
            review.show(visit, listOf(source))
            assertNull(review.session)
        }
        val other = original.copy(readerHtml = """<a data-spoke-link="23">Different label</a>""")
        assertTrue(MessageLinkReview(visit, other, document = original.document()).links.isEmpty())
    }

    @Test fun receiptReviewExpiresOnSourceVersionMappingOrVisibilityChange() {
        val links = mutableListOf(order)
        val source = receipt().copy(formattedLinks = links)
        var live = source
        var visible = true
        val review = MessageLinkReview(visit, source, document = source.document()) { visible }
        val bound = requireNotNull(review.receipt(Color.Blue) { review.show(visit, listOf(live), it) })
        val text = (bound.blocks.first() as ReaderBlock.Line).text
        val tap = text.getLinkAnnotations(0, text.length).single().item
        val picture = requireNotNull((bound.blocks.last() as ReaderBlock.Picture).review)
        for (changed in listOf(source.copy(readerHtml = null), source.copy(readerHtml = "<p>Order</p>"),
            source.copy(revision = "2"), source.copy(contentVersion = "body-2"), source.copy(at = 3),
            source.copy(pictures = source.pictures?.copy(version = "picture-2")), source.copy(folder = "outbox"),
            source.copy(formattedLinks = emptyList()), source.copy(formattedLinks = listOf(order.copy(slot = 1))),
            source.copy(formattedLinks = listOf(order.copy(host = "other.example.org"))),
            source.copy(formattedLinks = listOf(order.copy(url = orderUrl + "0"))))) {
            live = source
            tap.tap()
            val token = requireNotNull(review.session)
            live = changed
            assertNull(review.destination(token, 0, visit, listOf(live)))
            review.close()
            picture()
            assertNull(review.session)
        }
        live = source
        picture()
        val token = requireNotNull(review.session)
        visible = false
        assertNull(review.destination(token, 0, visit, listOf(live)))
        visible = true
        links[0] = order.copy(url = "https://$host/changed")
        assertNull(review.destination(token, 0, visit, listOf(live)))
        review.close()
        tap.tap()
        assertNull(review.session)
    }

    private fun interleaved(): Message {
        val second = "https://$host/second"
        val body = "$prefix$address 📬 $second\r\n<$address> $second\r\n\r\n> $address"
        val original = message()
        val first = original.webLinks.single()
        return original.copy(body = body, webLinks = listOf(
            first.copy(repeats = listOf(body.indexOf(address, prefix.length + 1), body.lastIndexOf(address))),
            WebLink(body.indexOf(second), second.length, host, second, listOf(body.lastIndexOf(second))),
        ))
    }

    @Test fun nextLineSeparatesBothCopiesOfTheSameAddress() {
        val source = message().copy(
            body = "\u0085$address\u0085$address\u0085",
            webLinks = listOf(WebLink(1, address.length, host, address, listOf(address.length + 2))),
        )
        val review = MessageLinkReview(visit, source)
        val text = review.annotate(AnnotatedString(source.body), Color.Blue) {}
        assertEquals(2, text.getLinkAnnotations(0, text.length).size)
    }

    @Test fun interleavedUtf16RepeatsReviewTheSameUniqueDestinationsInReadingOrder() {
        val source = interleaved()
        val thread = listOf(source)
        val review = MessageLinkReview(visit, source)
        val text = review.annotate(AnnotatedString(source.body), Color.Blue) { review.show(visit, thread, it) }
        val actions = text.getLinkAnnotations(0, text.length)
        val indices = listOf(0, 1, 0, 1, 0)
        assertEquals(indices.size, actions.size)
        assertNull(review.session)
        actions.forEachIndexed { position, range ->
            val index = indices[position]
            val url = source.webLinks[index].url
            assertEquals(url, text.text.substring(range.start, range.end))
            assertEquals("review-$index", (range.item as LinkAnnotation.Clickable).tag)
            range.item.tap()
            val token = requireNotNull(review.session)
            assertEquals(index..index, token.indices)
            assertEquals(url, review.destination(token, index, visit, thread)?.toString())
            assertNull(review.destination(token, 1 - index, visit, thread))
            review.close(token)
        }
        review.show(visit, thread)
        assertEquals(0..1, requireNotNull(review.session).indices)
        assertEquals(source.webLinks, review.links)
    }

    @Test fun hiddenAndPartiallyVisibleRepeatsAreNeverAnnotated() {
        val source = interleaved()
        val boundary = source.body.beforeQuote(splitQuote(source.body).first)
        val review = MessageLinkReview(visit, source, boundary)
        val visible = source.body.take(boundary)
        for (body in listOf(visible, source.body)) {
            val text = review.annotate(AnnotatedString(body), Color.Blue) { fail() }
            val actions = text.getLinkAnnotations(0, text.length)
            assertEquals(4, actions.size)
            assertEquals(boundary, actions.last().end)
        }
        val clipped = review.annotate(AnnotatedString(visible.dropLast(1)), Color.Blue) { fail() }
        assertEquals(3, clipped.getLinkAnnotations(0, clipped.length).size)
    }

    @Test fun staleRepeatTapsAndChangedNestedListsCannotAuthorizeActions() {
        val original = interleaved()
        val first = original.webLinks.first()
        val starts = first.repeats.toMutableList()
        val source = original.copy(webLinks = listOf(first.copy(repeats = starts), original.webLinks.last()))
        val review = MessageLinkReview(visit, source)
        var thread = listOf(source.copy(revision = "2"))
        val text = review.annotate(AnnotatedString(source.body), Color.Blue) { review.show(visit, thread, it) }
        val tap = text.getLinkAnnotations(0, text.length).last().item
        tap.tap()
        assertNull(review.session)
        thread = listOf(source)
        tap.tap()
        val token = requireNotNull(review.session)
        starts.removeAt(1) // Still valid metadata, but the tapped occurrence is gone.
        assertEquals(first, review.links.first())
        assertNull(review.destination(token, 0, visit, thread))
        review.close(token)
        tap.tap()
        assertNull(review.session)
    }

    @Test fun malformedRepeatsLeaveTheBodyInert() {
        val source = interleaved()
        val (first, second) = source.webLinks
        val (a, b) = first.repeats
        for (starts in listOf(listOf(-1), listOf(Int.MAX_VALUE), listOf(first.start), listOf(a, a),
            listOf(b, a), listOf(a + 1), listOf(second.start), listOf(second.repeats.single()))) {
            val bad = source.copy(webLinks = listOf(first.copy(repeats = starts), second))
            val review = MessageLinkReview(visit, bad)
            assertTrue(review.links.isEmpty())
            val text = review.annotate(AnnotatedString(bad.body), Color.Blue) { fail() }
            assertTrue(text.getLinkAnnotations(0, text.length).isEmpty())
        }
        for (suffix in listOf("/more", "?extra", "…")) {
            assertTrue(MessageLinkReview(visit, source.copy(body = source.body + suffix)).links.isEmpty())
        }
        val changedCase = source.body.replaceRange(b, b + address.length, address.lowercase())
        assertTrue(MessageLinkReview(visit, source.copy(body = changedCase)).links.isEmpty())
        val backwards = first.copy(start = a, repeats = listOf(first.start))
        assertTrue(MessageLinkReview(visit, source.copy(webLinks = listOf(backwards))).links.isEmpty())

        // Both literals match whole tokens in isolation, but their ranges intersect.
        val inner = "https://$host/inner"
        val outer = "https://$host/($inner)"
        val body = "$outer $outer"
        val overlap = message(outer).copy(body = body, webLinks = listOf(
            WebLink(0, outer.length, host, outer, listOf(outer.length + 1)),
            WebLink(body.lastIndexOf(inner), inner.length, host, inner),
        ))
        assertTrue(MessageLinkReview(visit, overlap).links.isEmpty())
    }

    @Test fun repeatLimitIsSharedAcrossAllUniqueLinks() {
        val body = StringBuilder()
        val links = List(32) { index ->
            val url = "https://$host/$index"
            WebLink(body.length, url.length, host, url).also { body.append(url).append(' ') }
        }.map { link ->
            link.copy(repeats = listOf(body.length)).also { body.append(link.url).append(' ') }
        }
        val source = message().copy(body = body.toString(), webLinks = links)
        val review = MessageLinkReview(visit, source)
        val text = review.annotate(AnnotatedString(source.body), Color.Blue) { fail() }
        assertEquals(32, review.links.size)
        assertEquals(64, text.getLinkAnnotations(0, text.length).size)
        val last = links.last()
        val excess = source.copy(body = source.body + last.url,
            webLinks = links.dropLast(1) + last.copy(repeats = last.repeats + source.body.length))
        assertTrue(MessageLinkReview(visit, excess).links.isEmpty())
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
        assertFalse(encoded.contains("\"repeats\""))
        assertEquals(original, Json.decodeFromString<Message>(encoded))
        val legacy = original.copy(body = original.body + address)
        val text = MessageLinkReview(visit, legacy).annotate(AnnotatedString(legacy.body), Color.Blue) { fail() }
        assertEquals(prefix.length, text.getLinkAnnotations(0, text.length).single().start)
        val repeated = interleaved()
        val payload = Json.encodeToString(repeated)
        assertTrue(payload.contains("\"repeats\":["))
        assertEquals(repeated, Json.decodeFromString<Message>(payload))
        assertFalse(repeated.webLinks.toString().contains("example.com"))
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
