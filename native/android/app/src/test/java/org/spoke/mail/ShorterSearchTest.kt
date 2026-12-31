package org.spoke.mail

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

private const val ORIGINAL = "photo credit corrections"
private const val RELATED = "is:related $ORIGINAL"
private const val SHORTER = "photo credit"
private val emptySearchPage = Page(emptyList(), false, false, false, 1)
private val suggestedPage = Json.parseToJsonElement(
    """{"rows":[],"more":false,"incomplete":false,"offline":false,"version":1,"shorterQuery":"photo credit"}""")

@OptIn(ExperimentalCoroutinesApi::class)
class ShorterSearchTest {
    @Test fun removesExactlyOneWordInOrderFromAnExplicitRelatedSearch() {
        val search = SearchTokens(RELATED)
        assertTrue(search.canShortenTo(SHORTER))
        assertTrue(search.canShortenTo("credit corrections"))
        assertTrue(search.canShortenTo("photo corrections"))
        assertTrue(SearchTokens("$ORIGINAL IS:RELATED").canShortenTo(SHORTER))
        assertTrue(SearchTokens("Photo is:related  cover credit proof").canShortenTo("Photo credit proof"))
        assertTrue(SearchTokens("is:related photo photo credit").canShortenTo(SHORTER))
        val limit = "print proof for " + "a".repeat(32)
        assertTrue(SearchTokens("is:related $limit corrections").canShortenTo(limit))
        val over = limit + "b"
        assertFalse(SearchTokens("is:related $over corrections").canShortenTo(over))
        assertFalse(SearchTokens("is:related photo credit").canShortenTo("photo"))
        assertFalse(SearchTokens("$RELATED for print proofs").canShortenTo("$ORIGINAL for print"))
        for (words in listOf("", "photo", ORIGINAL, "credit photo", "unrelated words", "photo photo",
            "photo  credit", "photo\ncredit", "photo 123", "is:related photo")) {
            assertFalse(words, search.canShortenTo(words))
        }
    }

    @Test fun evenTheDroppedWordMustBePlainAndCannotBeAnotherFilter() {
        for (query in listOf(ORIGINAL, "\"is:related\" $ORIGINAL", "$RELATED IS:RELATED", "is:related \"photo credit\" corrections")) {
            assertFalse(query, SearchTokens(query).canShortenTo(SHORTER))
        }
        for (extra in listOf("is:related", "from:", "from:Alex", "subject:cover", "is:unread", "has:attachment",
            "\"proof\"", "\"open", "2026", "proof2", "on", "café", "press-kit")) {
            assertFalse(extra, SearchTokens("is:related $SHORTER $extra").canShortenTo(SHORTER))
        }
    }

    @Test fun oldActionsCannotReplaceEditsOrRunInAnotherAccountOrPage() = runTest {
        val host = testHost()
        val fake = host.fake.install(sample = false)
        fake.answers["list"] = suggestedPage
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), fake.accounts.toList()) {}
        vm.narrow("work")
        vm.openSearch()
        vm.search(RELATED, 0)
        runCurrent()
        val page = vm.page!!
        val original = vm.shorterSearch(page)!!
        // A partial filter has not triggered another list request, but the field has changed.
        assertTrue(vm.editSearch(RELATED, "$RELATED from:"))
        assertSame(page, vm.page)
        assertNull(vm.shorterSearch(page))
        original.action()
        assertEquals("$RELATED from:", vm.query)
        vm.search(RELATED, 0)
        val work = vm.shorterSearch(page)!!
        vm.narrow("personal")
        runCurrent()
        work.action()
        assertEquals(RELATED, vm.query)
        assertEquals("personal", vm.filter)
        val personal = vm.shorterSearch(vm.page!!)!!
        fake.answers["list"] = Json.encodeToJsonElement(emptySearchPage.copy(version = 2))
        vm.reload()
        runCurrent()
        assertNull(vm.shorterSearch(vm.page!!))
        personal.action()
        runCurrent()
        assertEquals(RELATED, vm.query)
        assertTrue(fake.operations("list").none { it["query"] == JsonPrimitive(SHORTER) })
        assertTrue(fake.operations("remoteSearch").isEmpty())
    }
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class ShorterSearchScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val fake get() = (RuntimeEnvironment.getApplication() as TestApp).host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var vm: Mailbox

    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun start(query: String, response: JsonElement) {
        fake.install()
        fake.deliver(fake.thread(ThreadKey("work", "quote")).last().copy(id = "proof", threadId = "proof",
            subject = "Photo credit for the cover"))
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        fake.answers["list"] = response
        activity.onActivity {
            vm = ViewModelProvider(it)[Shell::class.java].mailbox!!
            vm.narrow("work")
            vm.openSearch()
            vm.search(query, 0)
        }
        rule.waitForIdle()
    }

    private fun action(label: String) = rule.onNode(hasText(label) and hasClickAction())

    @Test fun relatedMissOffersOneLocalSearchOnlyOnTap() {
        start(ORIGINAL, Json.encodeToJsonElement(emptySearchPage.copy(canTryRelated = true)))
        fake.answers["list"] = suggestedPage
        action("Try related results").assertIsDisplayed().performClick()
        val shorter = action("Try “$SHORTER”").assertIsDisplayed().assertHeightIsAtLeast(48.dp)
        action("Try related results").assertDoesNotExist()
        action("Clear filters").assertDoesNotExist()
        rule.onNode(hasSetTextAction()).assertTextEquals(RELATED)
        assertTrue(fake.operations("list").none { it["query"] == JsonPrimitive(SHORTER) })
        fake.answers.remove("list")
        shorter.performTouchInput { click() }
        rule.onNode(hasSetTextAction()).assertTextEquals(SHORTER)
        action("Photo credit for the cover").assertIsDisplayed()
        shorter.assertDoesNotExist()
        rule.runOnIdle {
            assertTrue(vm.searching)
            assertEquals("work", vm.filter)
            assertEquals(TextRange(SHORTER.length), vm.searchInput.selection)
            assertFalse(vm.editSearch(RELATED, "$RELATED!"))
        }
        val request = fake.operations("list").last()
        assertEquals(JsonPrimitive(SHORTER), request["query"])
        assertEquals(JsonPrimitive("work"), request["accountId"])
        assertEquals(JsonPrimitive(0), request["offset"])
        assertTrue(fake.operations("remoteSearch").isEmpty())
        rule.onNodeWithContentDescription("Close search").performClick()
        rule.runOnIdle { assertFalse(vm.searching); assertEquals("work", vm.filter) }
    }

    @Test fun olderPagesWithoutASuggestionStillClearFilters() {
        start(RELATED, Json.encodeToJsonElement(emptySearchPage))
        action("Try “$SHORTER”").assertDoesNotExist()
        action("Clear filters").assertIsDisplayed().performClick()
        rule.onNode(hasSetTextAction()).assertTextEquals(ORIGINAL)
        action("Clear filters").assertDoesNotExist()
        assertTrue(fake.operations("remoteSearch").isEmpty())
    }
}
