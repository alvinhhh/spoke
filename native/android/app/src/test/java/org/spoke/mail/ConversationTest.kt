package org.spoke.mail

import android.text.Spanned
import android.text.style.BackgroundColorSpan
import android.text.style.StyleSpan
import android.view.View
import android.widget.TextView
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.font.FontWeight
import androidx.core.view.allViews
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import java.time.ZoneOffset
import java.util.Locale
import java.util.concurrent.TimeUnit
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.put
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowDialog
import org.robolectric.shadows.ShadowLooper

/** What an open thread shows first, and which mailbox its reply bar names. All mail here is made up. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class ConversationTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val fake get() = (RuntimeEnvironment.getApplication() as TestApp).host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private val key = ThreadKey("work", "quote")
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun keepUnreadOnOpen() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        host.settings = host.settings.copy(markReadOnOpen = false)
    }

    private fun open(prepare: FakeEngine.() -> Unit = {}) {
        fake.install().prepare()
        activity = ActivityScenario.launch(MainActivity::class.java); rule.waitForIdle()
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        rule.waitForIdle()
    }
    /** Message [n] of a thread, older than the sample's two when [n] is negative. */
    private fun FakeEngine.add(n: Int, unread: Boolean = false, folder: String = "inbox") {
        val last = thread(key).first { it.id == "q2" }
        deliver(last.copy(id = "n$n", senderName = "Sender $n", body = "Body $n", unread = unread, folder = folder,
            attachments = emptyList(), at = last.at + n * if (n < 0) 100_000 else 1))
    }
    private fun header(sender: String, state: String) = rule.onNode(hasText(sender) and hasClickAction() and hasStateDescription(state))
    private val reply get() = rule.onNode(hasText("Reply") and hasClickAction())
    private val replyToLatest get() = rule.onNode(hasText("Reply to latest") and hasClickAction())
    private val openDraft get() = rule.onNodeWithText("Continue draft")
    private val goToLatest get() = rule.onNodeWithContentDescription("Go to latest message")
    private val backToMatch get() = rule.onNodeWithContentDescription("Back to earlier match")
    private fun arrive(change: FakeEngine.() -> Unit) {
        fake.change()
        ShadowLooper.idleMainLooper(6_000, TimeUnit.MILLISECONDS); rule.waitForIdle()
    }

    @Test fun forwardHasItsOwnTitleAndPreservesTheReceivingMailbox() {
        open()
        rule.onNode(hasText("Forward") and hasClickAction()).performClick()
        rule.waitForIdle()
        rule.onNodeWithText("Forward").assertIsDisplayed().assertHasNoClickAction()
        rule.onNodeWithText("New message").assertDoesNotExist()
        rule.onNodeWithText("Work").assertIsDisplayed()
        val request = fake.operations("compose").single()
        assertEquals(JsonPrimitive("forward"), request["mode"])
        assertEquals(JsonPrimitive("work"), request["accountId"])
        assertEquals(JsonPrimitive("quote"), request["threadId"])
    }

    @Test fun continuingADraftNamesTheMailboxAndLeavesReplyAvailable() {
        val alias = "print@northwind.example"
        open {
            accounts.replaceAll { if (it.id == key.accountId) it.copy(aliases = listOf(alias)) else it }
            deliver(thread(key).last().copy(to = listOf(alias)))
            drafts["held"] = Draft("held", key.accountId, key.threadId, to = "other@example.org")
        }
        reply.assertIsDisplayed().assertTextEquals("Reply").assert(!hasContentDescription("Reply", substring = true))
        rule.onNodeWithText("Reply all").assertDoesNotExist()
        rule.onNodeWithText("Account: Work").assertDoesNotExist()
        openDraft.assertIsDisplayed().assertHasClickAction().assertIsEnabled().assertTextEquals("Continue draft", "Work")
        rule.onNodeWithText("Open draft").assertDoesNotExist()
        rule.onNodeWithText("other@example.org", substring = true).assertDoesNotExist()
        reply.performClick()
        rule.waitForIdle()
        val request = fake.operations("beginReply").single()
        assertEquals(JsonPrimitive("reply"), request["mode"])
        assertNull(request["sender"])
        assertEquals("other@example.org", fake.drafts.getValue("held").to)
    }

    @Test fun openDraftShowsTheSavedMessageWithEditableRecipients() {
        val held = Draft("held", key.accountId, key.threadId, to = "other@example.org", cc = "copy@example.org",
            bcc = "private@example.org", body = "Check these prices.", revision = 4)
        open { drafts[held.id] = held }
        openDraft.assertIsEnabled().performClick()
        rule.waitForIdle()
        rule.onNodeWithText("Check saved recipients").assertIsDisplayed()
        rule.onNodeWithText("To: ${held.to}").assertIsDisplayed()
        rule.onNodeWithText("Cc: ${held.cc}").assertIsDisplayed()
        rule.onNodeWithText("Bcc: ${held.bcc}").assertIsDisplayed()
        rule.onNodeWithText("Draft saved").assertDoesNotExist()
        rule.onNodeWithText("New reply").assertDoesNotExist()
        rule.onNodeWithText("Edit draft").performClick()
        rule.waitForIdle()
        assertEquals(2, fake.operations("openThreadDraft").size)
        rule.onNodeWithText("Draft saved").assertIsDisplayed()
        rule.onNodeWithText("From alex@northwind.example", substring = true).assertIsDisplayed()
        for ((label, value) in listOf("To" to held.to, "Cc" to held.cc, "Bcc" to held.bcc, "Message" to held.body)) {
            rule.onNode(hasContentDescription(label) and hasSetTextAction()).assertIsEnabled().assert(hasText(value))
        }
        assertTrue(fake.operations("beginReply").isEmpty())
        assertTrue(fake.operations("compose").isEmpty())
    }

    @Test fun chooseByPreviewWithinThisConversationAndReviewOnlyTheSelectedDraft() {
        val held = Draft("held", key.accountId, key.threadId, to = "saved@example.org", subject = "Saved quote",
            body = "First offer", revision = 2)
        open {
            drafts[held.id] = held
            changedRecipients += held.id
            drafts["other"] = held.copy(id = "other", body = "Second offer", cc = "copy@example.org", bcc = "private@example.org",
                attachments = listOf(Attachment("one.txt", "text/plain")))
            drafts["different"] = held.copy(id = "different", threadId = "different", body = "Another thread")
            drafts["personal"] = held.copy(id = "personal", accountId = "personal", body = "Another account")
        }
        openDraft.performClick()
        rule.onNodeWithText("Choose a draft").assertIsDisplayed()
        rule.onNodeWithText(held.subject).assertIsDisplayed().assertHasNoClickAction()
        rule.onNodeWithText("alex@northwind.example").assertIsDisplayed()
        rule.onNode(hasText("Work") and hasAnyAncestor(isDialog())).assertIsDisplayed()
        rule.onNodeWithText("Another thread").assertDoesNotExist()
        rule.onNodeWithText("Another account").assertDoesNotExist()
        rule.onNodeWithText("Bcc: private@example.org").assertHasClickAction()
        rule.onNodeWithText("Cc: copy@example.org").assert(hasText("Second offer"))
        rule.onNodeWithContentDescription("Has files", substring = true).assert(hasText("Second offer"))
        rule.onNodeWithText("Second offer").assertHasClickAction()
        rule.onNodeWithText("First offer").performClick()
        rule.onNodeWithText("Check saved recipients").assertIsDisplayed()
        rule.onNodeWithText("To: ${held.to}").assertIsDisplayed()
        rule.onNodeWithText(held.subject).assertIsDisplayed()
        rule.onNodeWithText("First offer").assertIsDisplayed()
        rule.onNodeWithText("From: alex@northwind.example").assertIsDisplayed()
        rule.onNodeWithText("Other drafts").performClick()
        rule.onNodeWithText("Second offer").assertHasClickAction()
        rule.onNodeWithText("First offer").performClick()
        rule.onNodeWithText("Edit draft").performClick()
        rule.waitForIdle()
        rule.onNode(hasContentDescription("Message") and hasSetTextAction()).assert(hasText(held.body))
        val calls = fake.operations("openThreadDraft")
        assertEquals(3, calls.size)
        assertTrue(calls.all { it["draftId"] == JsonPrimitive("held") && it["requireSingle"] == JsonPrimitive(false) })
        for (op in listOf("openDraft", "beginReply", "compose", "queue", "save")) assertTrue(fake.operations(op).isEmpty())
    }

    @Config(qualifiers = "w411dp-h680dp-420dpi")
    @Test fun largeRecipientReviewGivesEditItsOwnRowBeforeOtherDrafts() {
        RuntimeEnvironment.setFontScale(2f)
        val held = Draft("held", key.accountId, key.threadId, to = "saved@example.org", subject = "Saved quote",
            body = "First offer", revision = 2)
        open {
            drafts[held.id] = held
            changedRecipients += held.id
            drafts["other"] = held.copy(id = "other", body = "Second offer")
        }
        openDraft.performClick()
        rule.onNode(hasScrollToIndexAction() and hasAnyAncestor(isDialog())).performScrollToNode(hasText(held.body))
        rule.onNodeWithText(held.body).performClick()
        val edit = rule.onNodeWithText("Edit draft").assertIsDisplayed().assertIsEnabled().getBoundsInRoot()
        val other = rule.onNodeWithText("Other drafts").assertIsDisplayed()
        val bounds = other.getBoundsInRoot()
        val cancel = rule.onNodeWithText("Cancel").assertIsDisplayed().getBoundsInRoot()
        assertTrue(edit.bottom <= cancel.top && edit.bottom <= bounds.top)
        assertTrue(edit.left < bounds.left && edit.right >= bounds.right)
        other.performClick()
        rule.onNodeWithText("Choose a draft").assertIsDisplayed()
        assertEquals(1, fake.operations("openThreadDraft").size)
    }

    @Test fun anotherReplyOffersTheThreadPickerAndKeepsDistinctSubjects() {
        open {
            val draft = Draft("held", key.accountId, key.threadId, subject = "Re: Quote", body = "First offer", revision = 2)
            drafts[draft.id] = draft
            drafts["other"] = draft.copy(id = "other", subject = "Re: Quote update", body = "Second offer")
            answers["beginReply"] = Json.encodeToJsonElement(ReplyStart(
                Draft("new", key.accountId, key.threadId), false, false, OtherReply.drafts))
        }
        reply.performClick()
        rule.onNodeWithText("New reply").assertIsDisplayed().assertHasClickAction()
        rule.onNodeWithText("Open saved reply").performClick()
        rule.onNodeWithText("Re: Quote").assert(hasText("First offer"))
        rule.onNodeWithText("Re: Quote update").assert(hasText("Second offer"))
        rule.onNodeWithText("Cancel").performClick()
        reply.assertIsDisplayed()
        assertTrue(fake.operations("compose").isEmpty())
        assertTrue(fake.operations("openThreadDraft").isEmpty())
    }

    @Test fun unverifiedParentShowsOnlyTheSavedContextAndScrollableRecipientsAtLargeType() {
        RuntimeEnvironment.setFontScale(2f)
        val held = Draft("held", key.accountId, key.threadId, subject = "Saved quote", body = "Private footer",
            to = "saved@example.org", cc = "copy@example.org", bcc = "hidden@example.org", revision = 2)
        val context = ReplyContext("studio@northwind.example", false, "Saved excerpt")
        open {
            drafts[held.id] = held
            answers["openThreadDraft"] = Json.encodeToJsonElement(ReplyStart(held, true, true, replyContext = context))
        }
        openDraft.performClick()
        rule.onNodeWithText("Couldn’t compare these addresses with the latest message.").assertIsDisplayed()
        rule.onNodeWithText("The saved recipients differ from a new reply.").assertDoesNotExist()
        rule.onNodeWithText("From: ${context.sender}").performScrollTo().assertIsDisplayed()
        rule.onNodeWithText("Bcc: ${held.bcc}").performScrollTo().assertIsDisplayed()
        rule.onNodeWithText(context.preview).performScrollTo().assertIsDisplayed()
        rule.onNodeWithText(held.body).assertDoesNotExist()
        rule.onNodeWithText("Other drafts").assertDoesNotExist()
        rule.onNodeWithText("Edit draft").assertIsDisplayed()
        rule.onNodeWithText("Cancel").assertIsDisplayed().performClick()
        reply.assertIsDisplayed()
    }

    @Test fun draftPickerPagesStayInTheThreadAndCloseOnRotation() {
        open {
            repeat(21) {
                drafts["option$it"] = Draft("option$it", key.accountId, key.threadId, body = "Option $it", revision = 3)
            }
        }
        openDraft.performClick()
        rule.onNodeWithText("Option 20").assertIsDisplayed()
        rule.onNodeWithText("Next").performClick()
        rule.onNodeWithText("Option 0").assertIsDisplayed()
        rule.onNodeWithText("Next").assertDoesNotExist()
        rule.onNodeWithText("Previous").performClick()
        rule.onNodeWithText("Option 20").assertIsDisplayed()
        activity.recreate(); rule.waitForIdle()
        rule.onNodeWithText("Choose a draft").assertDoesNotExist()
        openDraft.assertIsDisplayed().assertIsEnabled()
        assertTrue(fake.operations("openThreadDraft").isEmpty())
    }

    @Test fun aStalePickerRowOffersDraftsAndOutbox() {
        val held = Draft("held", key.accountId, key.threadId, body = "Old version", revision = 2)
        open {
            drafts[held.id] = held
            drafts["other"] = held.copy(id = "other", body = "Another option")
        }
        openDraft.performClick()
        rule.onNodeWithText("Old version").assertIsDisplayed()
        fake.drafts[held.id] = held.copy(body = "Update", revision = 3)
        rule.onNodeWithText("Old version").performClick()
        rule.onNodeWithText("Couldn’t open this draft").assertIsDisplayed()
        rule.onNodeWithText("Open Drafts").assertHasClickAction()
        rule.onNodeWithText("Open Outbox").performClick()
        rule.onNodeWithText("Nothing waiting to send").assertIsDisplayed()
        assertTrue(fake.operations("openDraft").isEmpty())
        assertTrue(fake.operations("compose").isEmpty())
    }

    @Test fun aDraftInAnotherMailboxDoesNotChangeTheReplyAction() {
        open { drafts["held"] = Draft("held", "personal", key.threadId) }
        reply.assertIsDisplayed()
        openDraft.assertDoesNotExist()
    }

    @Test fun replyAllDependsOnCompleteAddresses() {
        val message = fake.install().thread(key).first()
        val account = fake.accounts.first { it.id == key.accountId }
        val direct = message.copy(to = listOf(account.email.uppercase()), cc = emptyList(), bcc = emptyList())
        assertTrue(direct.directTo(account))
        assertFalse(direct.copy(to = listOf("other-" + account.email)).directTo(account))
        assertFalse(direct.copy(from = account.email).directTo(account))
        assertFalse(direct.copy(cc = listOf("studio@example.org")).directTo(account))
        assertFalse(direct.copy(to = listOf(account.email, "studio@example.org")).directTo(account))
    }

    @Test fun sharingSkipsDraftsAndNeverAddsOtherMail() {
        val delivered = fake.install().thread(key)
        val draft = delivered.last().copy(folder = "drafts", body = "Private notes")
        assertEquals(delivered.last().body, (delivered + draft).textForSharing(key))
        assertNull(listOf(draft).textForSharing(key))
        assertNull(delivered.textForSharing(key.copy(accountId = "personal")))
        assertNull(delivered.textForSharing(key.copy(threadId = "different")))
        assertNull(listOf(delivered.last().copy(labels = listOf("spoke:body-unavailable"))).textForSharing(key))
    }

    @Test fun latestIsTheNewestMailThatIsNotADraft() {
        val one = fake.install().thread(key).first()
        fun thread(vararg folders: String) = folders.mapIndexed { index, folder -> one.copy(id = "$index", folder = folder) }
        assertEquals(-1, latestIndex(emptyList()))
        assertEquals(1, latestIndex(thread("inbox", "sent", "drafts")))
        assertEquals(1, latestIndex(thread("drafts", "drafts")))
        assertEquals(listOf(0, 0, 0, 3, 4, 5), listOf(0, 1, 3, 4, 5, 6).map { count -> foldSize(List(count) { one.copy(id = "$it") }) })
    }

    @Test fun shortThreadOpensAtTheCorrectionAndItsFile() {
        open()
        rule.onNodeWithText("The new quote is USD 650", substring = true).assertIsDisplayed()
        rule.onNodeWithText("print-quote.txt").assertIsDisplayed()
        val earlier = header("Maya Patel", "Collapsed")
        earlier.assertIsDisplayed().performClick()
        rule.onAllNodes(hasText("Maya Patel") and hasStateDescription("Expanded")).assertCountEquals(2)
        rule.onAllNodes(hasText("Maya Patel") and hasStateDescription("Expanded")).onFirst().performClick()
        header("Maya Patel", "Collapsed").assertIsDisplayed()
    }

    @Test fun searchHighlightsAreInertAndRespectUtf16AndTheLocalDate() {
        val clock = Clock(ZoneOffset.UTC, Locale.US, true) { if (it == "Hm") "HH:mm" else "MMM d" }
        val match = SearchMatch("q1", NOW - 60, "sent", true, "filename", "🌻 800 https://example.org", listOf(
            SearchHighlight(0, 1), SearchHighlight(1, 1), SearchHighlight(-1, 3), SearchHighlight(3, Int.MAX_VALUE),
            SearchHighlight(0, 2), SearchHighlight(3, 3),
        ))
        val shown = match.preview(Color.Black)
        assertEquals("Sent · File · ${match.text}", shown.text)
        assertEquals(listOf("🌻", "800"), shown.spanStyles.map { shown.text.substring(it.start, it.end) })
        assertTrue(shown.spanStyles.all { it.item.fontWeight == FontWeight.SemiBold && it.item.color == Color.Black })
        assertTrue(shown.getLinkAnnotations(0, shown.length).isEmpty())
        val body = match.copy(folder = "inbox", field = "body", at = NOW - 86_400)
        assertEquals("10:04", clock.earlier(match.at, NOW, NOW))
        assertEquals("Dec 14", clock.earlier(body.at, NOW, NOW))
        assertEquals(match.text, body.preview(Color.Black).text)
        assertEquals(match.text, body.copy(earlier = false).preview(Color.Black).text)
    }

    @Test fun providerMatchShowsPlainTextAndLocatesTheMessage() {
        val text = "Gmail match · Message text unavailable"
        val hit = SearchMatch("q1", NOW, "inbox", false, "provider", text)
        assertEquals(text, hit.preview(Color.Black).text)

        val old = fake.install().thread(key).first().copy(at = NOW - 60, folder = "sent", body = text)
        val range = SearchHighlight(0, 5)
        val earlier = hit.copy(messageId = old.id, at = old.at, folder = old.folder, earlier = true,
            highlights = listOf(range), bodyRange = range)
        val shown = earlier.preview(Color.Black)
        assertEquals("Sent · $text", shown.text)
        assertTrue(shown.spanStyles.isEmpty())
        assertTrue(earlier.identifies(key, old))
        assertNull(earlier.bodyHit(key, old))

        val row = Row(key.accountId, key.threadId, old.sender, old.subject, " $text\n", NOW,
            false, false, 2, false, "other", "", "inbox")
        assertNull(row.previewFor(earlier))
        assertNull(row.copy(preview = "  ").previewFor(earlier))
        assertEquals("USD 650", row.copy(preview = "USD 650").previewFor(earlier))
    }

    @Test fun quotedBodyLabelPreservesHighlightOffsetsAndDefaultsToAbsent() {
        val hit = Json.decodeFromString<SearchMatch>(
            """{"messageId":"q2","at":1,"folder":"inbox","earlier":false,"field":"body","text":"🌻 USD 800"}""")
        assertFalse(hit.quoted)
        assertEquals(hit.text, hit.preview(Color.Black).text)
        val shown = hit.copy(quoted = true, highlights = listOf(SearchHighlight(7, 3))).preview(Color.Black)
        assertEquals("Quoted text · 🌻 USD 800", shown.text)
        val span = shown.spanStyles.single()
        assertEquals("800", shown.text.substring(span.start, span.end))
    }

    private fun openResult(message: Message, excerpt: String, context: String, hasDraft: Boolean = false,
                           quoted: Boolean = false, expectLatest: Boolean = context == "Earlier") {
        fake.deliver(message)
        val latest = fake.thread(key).last()
        val hit = SearchMatch(message.id, message.at, message.folder, message.folder != "drafts" && message.id != latest.id,
            "body", excerpt, listOf(SearchHighlight(excerpt.indexOf("800"), 3)), SearchHighlight(message.body.indexOf("800"), 3),
            quoted = quoted)
        val row = Row(key.accountId, key.threadId, latest.sender, latest.subject, "The new quote is USD 650", latest.at,
            false, false, fake.thread(key).size, true, "other", "", latest.folder, hasDraft = hasDraft, searchMatch = hit)
        fake.answers["list"] = Json.encodeToJsonElement(Page(listOf(row), false, false, false, 1))
        activity = ActivityScenario.launch(MainActivity::class.java); rule.waitForIdle()
        val preview = rule.onNodeWithText(row.preview)
        val previewsEnabled = (RuntimeEnvironment.getApplication() as TestApp).host.settings.preview != InboxPreview.None
        if (previewsEnabled) preview.assertIsDisplayed() else preview.assertDoesNotExist()
        rule.onNodeWithContentDescription("Search").performClick()
        rule.onNode(hasSetTextAction()).performTextInput("800")
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS); rule.waitForIdle()
        val earlier = rule.onNodeWithText("Earlier match ·", substring = true)
        if (hit.earlier) earlier.assertIsDisplayed() else earlier.assertDoesNotExist()
        if (expectLatest && previewsEnabled) preview.assertIsDisplayed() else preview.assertDoesNotExist()
        val result = rule.onNode(hasText(excerpt, substring = true) and hasClickAction())
            .assert(hasText(latest.sender)).assert(hasContentDescription("Search match, $context", substring = true))
        val label = hasText("Latest ", substring = true)
        val spoken = hasContentDescription("Latest message,", substring = true)
        result.assert(if (expectLatest) label and spoken else label.not() and spoken.not())
        val snippet = hasContentDescription(row.preview, substring = true)
        result.assert(if (expectLatest && previewsEnabled) snippet else snippet.not())
        if (quoted) result.assert(hasText("Quoted text · $excerpt", substring = true))
            .assert(hasContentDescription("Quoted text", substring = true))
        if (message.folder == "drafts") result.assert(hasText("Draft").not())
        result.performClick()
        rule.waitForIdle()
    }

    private fun assertHighlighted(body: String) {
        val text = rule.onNodeWithText(body).assertIsDisplayed().fetchSemanticsNode().config[SemanticsProperties.Text].single()
        val highlight = text.spanStyles.single { it.item.background != Color.Unspecified }
        assertEquals(body.indexOf("800"), highlight.start)
        assertEquals("800", text.text.substring(highlight.start, highlight.end))
        assertTrue(text.getLinkAnnotations(0, text.length).isEmpty())
    }

    @Test fun bodyMatchOpensFormattedAndPictureOffersReviewBeforePlainTextRevealsMatch() {
        keepUnreadOnOpen()
        val url = "https://store.example.org/orders/23?item=tea&size=2"
        val body = "Estimate USD 800"
        val receipt = fake.install().thread(key).first().copy(body = body, webLinks = emptyList(),
            readerHtml = """<a data-spoke-link="7">Track order<img src="spoke-image://local/0"></a>""",
            pictures = ReaderPictures("receipt", items = listOf(ReaderPicture(body.length, "Order picture", true))),
            formattedLinks = listOf(FormattedLink(7, "store.example.org", url)))
        openResult(receipt, body, "Earlier")
        rule.waitUntil(5_000) { rule.onAllNodesWithText("Track order").fetchSemanticsNodes().isNotEmpty() }
        rule.onNodeWithText(body).assertDoesNotExist()
        rule.onNodeWithText(url).assertDoesNotExist()
        rule.onNodeWithText("Order picture").assertHasClickAction().performClick()
        rule.onNode(hasText("Review link") and hasAnyAncestor(isDialog())).assertIsDisplayed()
        rule.onNode(hasText(url) and hasAnyAncestor(isDialog())).assertIsDisplayed()
        rule.onNode(hasText("Cancel") and hasAnyAncestor(isDialog())).performClick()
        rule.onNodeWithText("Show plain text to see match").performClick()
        assertHighlighted(body)
        rule.onNodeWithText("Track order").assertDoesNotExist()
        rule.onNodeWithText("Order picture").assertHasNoClickAction()
        rule.onNodeWithText("Show formatted email").performClick()
        rule.onNodeWithText("Track order").assertIsDisplayed()
        rule.onNodeWithText(body).assertDoesNotExist()
    }

    @Test fun searchStillIdentifiesTheMatchingMessageWithInboxPreviewsHidden() {
        val host = (RuntimeEnvironment.getApplication() as TestApp).host
        host.settings = host.settings.copy(preview = InboxPreview.None)
        val earlier = fake.install().thread(key).first().copy(body = "Estimate USD 800")
        openResult(earlier, earlier.body, "Earlier")
        // Both the matching message and the latest one can be from the same sender.
        rule.onNode(hasText(earlier.sender) and hasText("Earlier match") and hasClickAction())
            .assertIsDisplayed().assert(hasStateDescription("Expanded"))
        assertHighlighted(earlier.body)
        replyToLatest.assertIsDisplayed().assert(hasText("Work"))
    }

    @Test fun jumpsKeepTheOriginalHitAndOnlyFollowNewMailOnRequest() {
        fake.install()
        (-15..-1).forEach { fake.add(it) }
        val old = fake.thread(key).first().copy(body = "Estimate USD 800")
        openResult(old, old.body, "Earlier")
        header(old.sender, "Expanded").assertIsDisplayed().assert(hasText("Earlier match"))
        assertHighlighted(old.body)
        replyToLatest.assertIsDisplayed().assert(hasText("Work"))
        reply.assertDoesNotExist()
        rule.onNodeWithText("Forward latest").assertIsDisplayed()
        rule.onNode(hasScrollToIndexAction()).performScrollToIndex(9)
        arrive { add(1) }
        header("Sender -8", "Collapsed").assertIsDisplayed()
        replyToLatest.assertIsDisplayed()
        goToLatest.performClick()
        header("Sender 1", "Expanded").assertIsDisplayed().assert(hasText("Latest"))
        goToLatest.assertDoesNotExist()
        backToMatch.assertIsDisplayed()
        replyToLatest.assertIsDisplayed().assert(hasText("Work"))
        reply.assertDoesNotExist()
        rule.onNodeWithText("Forward latest").assertIsDisplayed()
        arrive {
            (2..12).forEach { add(it) }
            add(13, folder = "drafts")
        }
        header("Sender 1", "Expanded").assertIsDisplayed().assert(hasText("Latest").not())
        backToMatch.performClick()
        header(old.sender, "Expanded").assertIsDisplayed().assert(hasText("Earlier match"))
        assertHighlighted(old.body)
        replyToLatest.assertIsDisplayed().assert(hasText("Work"))
        goToLatest.performClick()
        header("Sender 12", "Expanded").assertIsDisplayed().assert(hasText("Latest"))
        rule.onNodeWithText("Body 13").assertDoesNotExist()
    }

    @Test fun jumpsReopenCollapsedMessagesAndUnfoldTheQuotedHit() {
        keepUnreadOnOpen()
        fake.install()
        (-15..-1).forEach { fake.add(it) }
        val old = fake.thread(key).first().copy(body = "Thanks\r\n\r\n> Estimate USD 800")
        openResult(old, "Estimate USD 800", "Earlier", quoted = true)
        assertHighlighted(old.body)
        rule.onNodeWithText("Hide quoted text").performClick()
        header(old.sender, "Expanded").performClick()
        header(old.sender, "Collapsed").assertIsDisplayed()
        rule.onNode(hasScrollToIndexAction()).performScrollToIndex(0)
        rule.onNodeWithText("Hide 16 earlier messages").performClick()
        rule.onNodeWithText("Show 16 earlier messages").assertIsDisplayed()
        header("Maya Patel", "Unread, Expanded").assert(hasText("Latest")).performClick()
        header("Maya Patel", "Unread, Collapsed").assertIsDisplayed()
        goToLatest.performClick()
        header("Maya Patel", "Unread, Expanded").assertIsDisplayed().assert(hasText("Latest"))
        rule.onNodeWithText("The new quote is USD 650", substring = true).assertIsDisplayed()
        backToMatch.performClick()
        header(old.sender, "Expanded").assertIsDisplayed().assert(hasText("Earlier match"))
        assertHighlighted(old.body)
        rule.onNodeWithText("Hide quoted text").performClick()
        rule.onNodeWithText("Show quoted text").assertIsDisplayed()
        goToLatest.performClick()
        backToMatch.performClick()
        assertHighlighted(old.body)
    }

    @Test fun invalidatedHitRemovesTheReturnActionAndLatestLabels() {
        val old = fake.install().thread(key).first().copy(body = "Estimate USD 800")
        openResult(old, old.body, "Earlier")
        goToLatest.performClick()
        backToMatch.assertIsDisplayed()
        arrive { deliver(old.copy(body = "Updated")) }
        backToMatch.assertDoesNotExist()
        goToLatest.assertDoesNotExist()
        rule.onNodeWithText("Earlier match").assertDoesNotExist()
        rule.onNodeWithText("Latest").assertDoesNotExist()
        replyToLatest.assertDoesNotExist()
        reply.assertIsDisplayed().assert(hasText("Work"))
        rule.onNodeWithText("Forward").assertIsDisplayed()
    }

    @Test fun onlyNewDeliveredMailChangesTheReplyLabelWhileReadingAHit() {
        RuntimeEnvironment.setFontScale(2f)
        val hit = fake.install().thread(key).last().copy(body = "Estimate USD 800")
        openResult(hit, hit.body, "Estimate")
        reply.assertIsDisplayed()
        arrive { add(2, folder = "drafts") }
        reply.assertIsDisplayed()
        replyToLatest.assertDoesNotExist()
        rule.onNodeWithText("Latest").assertDoesNotExist()
        rule.onNodeWithContentDescription("Go to latest message").assertDoesNotExist()
        arrive { add(1) }
        rule.onNodeWithText("Account: Work").assertIsDisplayed()
        replyToLatest.assertIsDisplayed().assertIsEnabled()
        rule.onNodeWithText("Forward latest").assertIsDisplayed()
        rule.onNodeWithContentDescription("Go to latest message").assertIsDisplayed()
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("Sender 1"))
        header("Sender 1", "Expanded").assert(hasText("Latest"))
        rule.onNodeWithText("Body 2").assertDoesNotExist()
    }

    @Test fun earlierHitNamesTheLatestTargetForGroupAndAlternateAddressActions() {
        (RuntimeEnvironment.getApplication() as TestApp).host.settings = Settings(sample = false)
        fake.install(sample = false)
        fake.accounts.replaceAll { if (it.id == key.accountId) it.copy(provider = Provider.gmail) else it }
        val (old, latest) = fake.thread(key)
        fake.deliver(latest.copy(cc = listOf("studio@example.org")))
        openResult(old.copy(body = "Estimate USD 800"), "Estimate USD 800", "Earlier", hasDraft = true)
        rule.onNode(hasText(old.sender) and hasText("Earlier match")).assertIsDisplayed()
        rule.onNode(hasText(latest.sender) and hasText("Latest")).assertIsDisplayed()
        openDraft.assertIsDisplayed().assertHasClickAction().assertIsEnabled()
        replyToLatest.assertIsDisplayed()
        rule.onNode(hasText("Reply all to latest") and hasClickAction()).assertIsDisplayed()
        rule.onNode(hasContentDescription("More") and hasClickAction()).performClick()
        for (action in listOf("Reply to latest", "Reply all to latest", "Forward latest")) {
            rule.onNodeWithText("$action from another address…").performScrollTo().assertIsDisplayed().assertIsEnabled()
        }
        assertTrue(fake.operations("beginReply").isEmpty())
    }

    @Test fun anOpenMenuDoesNotReplyToVisibleMailThatArrivedAfterIt() {
        (RuntimeEnvironment.getApplication() as TestApp).host.settings = Settings(sample = false)
        fake.install(sample = false)
        fake.accounts.replaceAll { if (it.id == key.accountId) it.copy(provider = Provider.gmail) else it }
        fake.gmailAlternates[key.accountId] = listOf("prints@press.example")
        activity = ActivityScenario.launch(MainActivity::class.java); rule.waitForIdle()
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        rule.waitForIdle()
        fun choose() = rule.onNodeWithText("Reply from another address…").performScrollTo().performClick()
        val more = rule.onNode(hasContentDescription("More") and hasClickAction())
        more.performClick()
        arrive { add(1) }
        // The arrival is already on screen behind the menu, so only the held target can refuse this.
        activity.onActivity { assertFalse(ViewModelProvider(it)[Shell::class.java].mailbox!!.visit!!.hasNewMessage) }
        rule.onNodeWithText("Body 1").assertExists()
        choose(); rule.waitForIdle()
        assertTrue(fake.operations("beginReply").isEmpty())
        rule.onNodeWithText("Send from").assertDoesNotExist()
        rule.onNodeWithText("This conversation changed. Check the latest message.").assertIsDisplayed()
        rule.onNodeWithText("Body 1").assertIsDisplayed()
        // The menu opened now names the message that arrived.
        more.performClick()
        choose(); rule.waitForIdle()
        rule.onNodeWithText("Send from").assertIsDisplayed()
        rule.onNodeWithText("prints@press.example").performClick()
        rule.waitForIdle()
        assertEquals(Json.encodeToJsonElement(ComposeSource("n1", fake.composeSource(key).version)),
            fake.operations("beginReply").single()["expectedSource"])
    }

    @Test fun latestHitInAQuoteKeepsTheOriginalOffsetsAndCanBeHiddenAgain() {
        val latest = fake.install().thread(key).last().copy(body = "🌻\r\nThanks\r\n\r\n> Estimate 800 https://example.org")
        openResult(latest, "Estimate 800", "Quoted text", quoted = true, expectLatest = true)
        assertHighlighted(latest.body)
        rule.onNodeWithContentDescription("Go to latest message").assertDoesNotExist()
        rule.onNodeWithText("Latest").assertDoesNotExist()
        rule.onNodeWithText("Hide quoted text").performClick()
        rule.onNodeWithText(latest.body).assertDoesNotExist()
        rule.onNodeWithText("Show quoted text").performClick()
        assertHighlighted(latest.body)
    }

    @Test fun longBodyHighlightsSurviveTheNativeScrollingView() {
        val latest = fake.install().thread(key).last().copy(body = "Estimate 800" + "\n".repeat(600) + "End")
        openResult(latest, "Estimate 800", "Estimate")
        activity.onActivity {
            val text = it.window.decorView.reader().text as Spanned
            val mark = text.getSpans(0, text.length, BackgroundColorSpan::class.java).single()
            assertEquals("800", text.subSequence(text.getSpanStart(mark), text.getSpanEnd(mark)).toString())
        }
    }

    @Test fun draftMatchKeepsTheDeliveredPreviewAndLabelsTheUnsentPassageOnce() {
        val latest = fake.install().thread(key).last()
        val draft = latest.copy(id = "unsent", folder = "drafts", at = latest.at - 1, body = "Private USD 800")
        openResult(draft, draft.body, "Draft", hasDraft = true, expectLatest = true)
    }

    @Test fun draftOnlyResultLabelsTheExcerptAndNeverOpensDeliveredMailOrAReply() {
        val latest = fake.install().thread(key).last().copy(folder = "drafts", subject = "Unsent quote", body = "Private 800")
        fake.messages.clear()
        openResult(latest, latest.body, "Draft", hasDraft = true)
        rule.onNodeWithText("Draft").assertIsDisplayed()
        openDraft.assertDoesNotExist()
        rule.onNodeWithText(latest.subject).assertIsDisplayed()
        rule.onNodeWithText("No sent or received messages.").assertIsDisplayed()
        rule.onNodeWithText(latest.body).assertDoesNotExist()
        reply.assertDoesNotExist()
        replyToLatest.assertDoesNotExist()
        rule.onNodeWithText("Latest").assertDoesNotExist()
        rule.onNodeWithContentDescription("Go to latest message").assertDoesNotExist()
    }

    private fun FakeEngine.offer(text: String, version: String = "one", preview: Boolean = true) {
        val message = thread(key).first { it.id == "q2" }
        deliver(message.copy(attachmentInfo = listOf(AttachmentInfo(text.toByteArray().size.toLong(), version, preview))))
        answers["previewAttachment"] = buildJsonObject { put("text", text) }
    }

    private fun View.reader() = allViews.filterIsInstance<TextView>().single { it.isTextSelectable }
    private fun previewDialog() = checkNotNull(ShadowDialog.getLatestDialog())

    @Test fun textPreviewOpensOnlyOnRequestAndClosesWhenTheFileChanges() {
        val text = "400 copies — USD 650\r\n👨🏾‍💻 e\u0301 https://example.org\n"
        open {
            offer(text)
        }
        val preview = rule.onNodeWithContentDescription("Preview print-quote.txt")
        preview.assertHasClickAction()
        rule.onNodeWithContentDescription("Save print-quote.txt").assertHasClickAction()
        assertTrue(fake.operations("previewAttachment").isEmpty())
        preview.performClick()
        val first = rule.runOnIdle {
            previewDialog().also {
                val reader = it.window!!.decorView.reader()
                assertTrue(reader.isShown)
                assertEquals(text, reader.text.toString())
                assertTrue(reader.urls.isEmpty())
                assertFalse(reader.linksClickable)
                assertNull(reader.keyListener)
                assertFalse(reader.isSaveEnabled)
                assertFalse(reader.isSaveFromParentEnabled)
            }
        }
        rule.onNodeWithText("Close").performClick()
        rule.runOnIdle { assertFalse(first.isShowing) }
        preview.performClick()
        val second = rule.runOnIdle { previewDialog().also { assertTrue(it.isShowing) } }
        arrive { offer(text, "two", false) }
        rule.runOnIdle { assertFalse(second.isShowing) }
        preview.assertDoesNotExist()
        rule.onNodeWithText("Save").assertHasClickAction()
        assertEquals(2, fake.operations("previewAttachment").size)
        assertTrue(fake.operations("attachment").isEmpty())
    }

    @Test fun textPreviewScrollsAtTheByteLimitWithLargeType() {
        RuntimeEnvironment.setFontScale(2f)
        val text = "\n".repeat(256 * 1024)
        open { offer(text) }
        rule.onNodeWithContentDescription("Preview print-quote.txt").performScrollTo().performClick()
        rule.runOnIdle {
            val reader = previewDialog().window!!.decorView.reader()
            assertEquals(text.length + 1, reader.lineCount)
            assertTrue(reader.height > 0 && reader.canScrollVertically(1))
            reader.scrollTo(0, reader.layout.height - reader.height)
            assertTrue(reader.canScrollVertically(-1))
        }
        rule.onNodeWithText("Close").assertIsDisplayed().performClick()
    }

    @Test fun emptyPreviewHasAnExplicitEmptyState() {
        open { offer("") }
        rule.onNodeWithContentDescription("Preview print-quote.txt").performClick()
        rule.onNodeWithText("Empty file").assertIsDisplayed()
        rule.onNodeWithText("Close").performClick()
    }

    @Test fun longBodiesKeepTheirFormattingAndFinalParagraph() {
        val text = "First" + "\n".repeat(12_000) + "Last"
        open {
            val message = thread(key).first { it.id == "q2" }
            deliver(message.copy(body = text, bodyRuns = listOf(BodyRun(0, 5, 1))))
        }
        activity.onActivity {
            val reader = it.window.decorView.reader()
            assertTrue(reader.canScrollVertically(1))
            assertEquals(text, reader.text.toString())
            assertEquals(1, (reader.text as Spanned).getSpans(0, 5, StyleSpan::class.java).size)
        }
    }

    @Test fun reportedAppAndAutomationAppearOnlyOnTheirOwnExpandedMessage() {
        open {
            val (earlier, latest) = thread(key)
            deliver(earlier.copy(senderName = "Updates", sentWith = "Unknown Mailer/9", autoSubmitted = true))
            deliver(latest.copy(senderName = "Riley", sentWith = "chatGpt", autoSubmitted = false))
        }
        val app = "Reported mail app · ChatGPT"
        header("Riley", "Expanded").assert(hasText(app)).assert(!hasText("Automated message")).performClick()
        rule.onNodeWithText(app).assertDoesNotExist()
        rule.onNodeWithText("Automated message").assertDoesNotExist()
        header("Updates", "Collapsed").performClick()
        header("Updates", "Expanded").assert(hasText("Automated message"))
        rule.onNodeWithText("Unknown Mailer", substring = true).assertDoesNotExist()
        rule.onNodeWithText("Reported mail app", substring = true).assertDoesNotExist()
        header("Riley", "Collapsed").performClick()
        header("Riley", "Expanded").assert(hasText(app))
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun reportedAppAndAutomationStayReadableWhenRecipientsAreFolded() {
        RuntimeEnvironment.setFontScale(2f)
        open { deliver(thread(key).last().copy(sentWith = "thunderbird", autoSubmitted = true)) }
        val app = rule.onNodeWithText("Reported mail app · Thunderbird", useUnmergedTree = true)
        app.performScrollTo().assertIsDisplayed()
        rule.onNodeWithText("Automated message", useUnmergedTree = true).performScrollTo().assertIsDisplayed()
        rule.onNodeWithContentDescription("Show recipients").performScrollTo().performClick()
        app.performScrollTo().assertIsDisplayed()
        rule.onNodeWithText("The new quote is USD 650", substring = true).performScrollTo().assertIsDisplayed()
        reply.assertIsEnabled()
    }

    @Test fun earlierUnreadMailSaysSoWhileCollapsed() {
        keepUnreadOnOpen()
        open { add(-1, unread = true) }
        header("Sender -1", "Collapsed").assert(hasText("Unread")).assert(hasText("Body -1"))
    }

    @Test fun longThreadFoldsItsOldestMailInPlace() {
        keepUnreadOnOpen()
        open { (-6..-1).forEach { add(it, unread = it == -5) } }
        rule.onNodeWithText("The new quote is USD 650", substring = true).assertIsDisplayed()
        rule.onNodeWithText("Sender -6").assertDoesNotExist()
        val fold = rule.onNode(hasText("Show 7 earlier messages") and hasClickAction())
        fold.assert(hasText("1 unread")).performClick()
        val top = header("Sender -6", "Collapsed").assertIsDisplayed().getBoundsInRoot().top
        assertTrue(top < header("Sender -5", "Collapsed").getBoundsInRoot().top)
        rule.onNode(hasText("Hide 7 earlier messages") and hasClickAction()).performClick()
        rule.onNodeWithText("Sender -6").assertDoesNotExist()
    }

    @Test fun newMailOpensWithoutClosingWhatIsBeingRead() {
        open()
        arrive { add(1, unread = true) }
        val list = rule.onNode(hasScrollToIndexAction())
        for (sender in listOf("Sender 1", "Maya Patel")) list.performScrollToNode(hasText(sender) and hasStateDescription("Expanded"))
        arrive { (2..5).forEach { add(it) } }
        list.performScrollToIndex(0)
        rule.onNodeWithText("earlier messages", substring = true).assertDoesNotExist()
    }

    @Test fun replyNamesTheMailbox() {
        open()
        reply.assertIsDisplayed().assert(hasText("Work"))
        rule.onNodeWithText("Account: ", substring = true).assertDoesNotExist()
    }

    @Test fun replyShowsTheWholeAddressWhenMailboxesShareAName() {
        val address = "alex.print.production.and.distribution@northwind.example"
        open {
            accounts.replaceAll { it.copy(email = if (it.id == key.accountId) address else "sam@northwind.example") }
            deliver(thread(key).last().copy(to = listOf(address)))
            drafts["held"] = Draft("held", key.accountId, key.threadId)
        }
        rule.onNodeWithText("Account: $address").assertIsDisplayed()
        reply.assertIsDisplayed().assert(hasText(address, substring = true).not())
        openDraft.assertIsDisplayed().assertIsEnabled()
    }

    @Test fun replyBarStaysUsableAtTheLargestTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        open { drafts["held"] = Draft("held", key.accountId, key.threadId) }
        rule.onNodeWithText("Account: Work").assertIsDisplayed()
        reply.assertIsDisplayed()
        rule.onNode(hasText("Forward") and hasClickAction()).assertIsDisplayed()
        openDraft.assertIsDisplayed().assertIsEnabled()
    }

    @Test fun oneMailboxNeedsNoName() {
        open { accounts.removeAll { it.id == "personal" }; messages.removeAll { it.accountId == "personal" } }
        reply.assertIsDisplayed().assert(hasText("Work").not())
        rule.onNodeWithText("Account: ", substring = true).assertDoesNotExist()
    }
}
