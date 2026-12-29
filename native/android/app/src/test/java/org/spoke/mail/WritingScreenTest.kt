package org.spoke.mail

import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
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

/** The writing screens by themselves, so these tests do not depend on where the app puts them. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class WritingScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var vm: Mailbox
    private lateinit var writing: Writing
    private val opened = mutableListOf<Draft>()

    /** Puts [content] in a real window in place of the app. */
    private fun show(allowed: Boolean = true, content: @Composable () -> Unit) {
        fake.install()
        if (allowed) fake.assisted += "work"
        answer("getStyle", "null"); answer("getAI", """{"accountId":"work","predraft":{}}"""); answer("setPredraft", "null")
        vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), fake.accounts.toList()) {}
        writing = Writing(host, host.engine, host.scope, vm::account, { vm.notice = it }) { draft, _ -> opened += draft }
        activity = ActivityScenario.launch(MainActivity::class.java)
        activity.onActivity { it.setContent { SpokeTheme { Surface { content() } } } }
        rule.waitForIdle()
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun answer(op: String, json: String) { fake.answers[op] = Json.parseToJsonElement(json) }
    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun tap(text: String) = button(text).performClick()
    private fun field(label: String) = rule.onNode(hasText(label) and hasSetTextAction())
    private fun shown(text: String) = rule.onNodeWithText(text, substring = true).assertIsDisplayed()
    private fun gone(text: String) = rule.onNodeWithText(text, substring = true).assertDoesNotExist()
    @Composable private fun SettingsForWriting() {
        val page = writing.page
        if (page == null) Column { WritingSettings(vm, writing) } else WritingPage(vm, writing, page, remember { SnackbarHostState() })
    }

    @Test fun preparedReplyIsReadBeforeItBecomesADraft() {
        val key = ThreadKey("work", "quote")
        answer("predraft", """{"proposalId":"p","message":"Could you hold USD 700 for us?","sourceIds":["q2"],"warnings":[{"kind":"amount","text":"USD 700"}],"revision":0,"expiresAt":${NOW + 900}}""")
        show(allowed = false) {
            val clock = rememberClock()
            PrepareReply(vm, writing, vm.accounts.first(), key)
            LazyColumn { preparedReply(vm, writing, key, clock) }
        }
        vm.open(key); rule.waitForIdle()
        assertTrue(fake.operations("predraft").isEmpty())
        vm.allowSuggestions("work", true); rule.waitForIdle()
        shown("Prepared reply"); shown("Could you hold USD 700 for us?")
        // The thread names another price.
        shown("Check the amount “USD 700” against the latest message."); shown("Based on")
        assertTrue(fake.drafts.isEmpty() && fake.operations("compose").isEmpty())

        answer("applySuggestion", """{"id":"draft-1","accountId":"work","threadId":"quote","to":"maya@paper.example","body":"Could you hold USD 700 for us?","revision":1}""")
        tap("Use in a reply"); rule.waitForIdle()
        assertEquals(key, opened.single().key)
        gone("Prepared reply")
    }

    @Test fun preparedRepliesStartOnlyAfterTheyWereExplained() {
        show { SettingsForWriting() }
        button("Personal").assert(hasText("Turned off"))
        tap("Work")
        shown("alex@northwind.example")
        tap("Turn on prepared replies")
        shown("It becomes a draft only if you use it, and nothing is sent.")
        assertTrue(fake.operations("setPredraft").isEmpty())
        tap("Turn on")
        assertEquals(Json.parseToJsonElement("""{"op":"setPredraft","accountId":"work","enabled":true,"paused":false,"dailyLimit":10,"excludedSenders":[]}"""),
            fake.operations("setPredraft").single())

        answer("getAI", """{"accountId":"work","predraft":{"enabled":true,"dailyLimit":10,"excludedSenders":["paper.example"]}}""")
        activity.onActivity { writing.page?.load() }; rule.waitForIdle()
        shown("0 of 10 prepared today"); button("Pause").assertIsDisplayed(); shown("paper.example")
        tap("Leave out a sender")
        field("Address or domain").performTextInput("maya")
        tap("Add")
        shown("Enter an address, or a domain such as example.org.")
        assertEquals(1, fake.operations("setPredraft").size)
        field("Address or domain").performTextReplacement("maya@example.org")
        tap("Add")
        assertEquals(listOf("paper.example", "maya@example.org"),
            fake.operations("setPredraft").last().getValue("excludedSenders").jsonArray.map { it.jsonPrimitive.content })
    }

    @Test fun sentMessagesAreChosenOneByOne() {
        answer("style", """{"accountId":"work","recipient":"courier@port.example","greeting":"none","paragraphBreak":false,"examples":["none"]}""")
        show { SettingsForWriting() }
        tap("Work"); tap("Choose sent messages")
        shown("It keeps how they open, not their text.")
        shown("Could you confirm the delivery window on Monday?")
        button("Learn from these").assertIsNotEnabled()
        rule.onNode(hasText("Delivery window for proofs") and isToggleable()).assertIsOff().performClick().assertIsOn()
        tap("Learn from these")
        assertTrue(fake.operations("style").isEmpty())
        tap("Only courier@port.example")
        val request = fake.operations("style").single()
        assertEquals(listOf("w4"), request.getValue("messageIds").jsonArray.map { it.jsonPrimitive.content })
        assertEquals("courier@port.example", request.getValue("recipient").jsonPrimitive.content)
        shown("Turn off suggestions")
    }

    @Test fun describedSearchShowsFiltersForCorrection() {
        answer("searchFilters", """{"from":"maya","unread":true,"starred":false,"hasAttachment":false,"text":"about quote"}""")
        show { Column { DescribeSearch(vm, writing.search) } }
        tap("Describe a search")
        rule.onNode(hasSetTextAction()).performTextInput("unread from maya about quote")
        tap("Show filters")
        assertEquals("", vm.query)
        field("From").assertTextContains("maya")
        button("Unread").assertIsSelected().performClick().assertIsNotSelected()
        field("Words").performTextReplacement("quote")
        tap("Search")
        assertEquals("from:maya quote", vm.query)
    }

    @Test fun changingTheDescriptionRemovesTheOldSearch() {
        answer("searchFilters", """{"from":"maya","unread":true,"starred":false,"hasAttachment":false,"text":""}""")
        show { Column { DescribeSearch(vm, vm.writing.search) } }
        tap("Describe a search")
        field("Describe a search").performTextInput("unread from maya")
        tap("Show filters")
        field("From").assertTextContains("maya")
        rule.runOnIdle { vm.narrow(vm.filter) }
        field("Describe a search").assertTextContains("unread from maya")
        field("From").assertTextContains("maya")
        field("Describe a search").performTextReplacement("starred from lee")
        field("From").assertDoesNotExist()
        button("Search").assertDoesNotExist()
        field("Describe a search").performTextReplacement("unread from maya")
        button("Search").assertDoesNotExist()
        assertEquals("", vm.query)
    }

    @Test fun changingMailboxesDismissesConsentForThePreviousSearch() {
        show(allowed = false) { Column { DescribeSearch(vm, vm.writing.search) } }
        tap("Describe a search")
        field("Describe a search").performTextInput("unread")
        tap("Show filters")
        tap("alex@harbor.example")
        shown("Turn on suggestions?")
        rule.runOnIdle {
            vm.narrow("work")
            vm.narrow(null)
        }
        gone("Turn on suggestions?")
        assertEquals("", vm.writing.search.words)
        assertTrue(fake.assisted.isEmpty() && fake.operations("searchFilters").isEmpty())
    }

    @Test fun describedSearchAsksForConsentFirst() {
        answer("searchFilters", """{"from":null,"unread":true,"starred":false,"hasAttachment":false,"text":""}""")
        show(allowed = false) { Column { DescribeSearch(vm, writing.search) } }
        tap("Describe a search")
        rule.onNode(hasSetTextAction()).performTextInput("unread")
        tap("Show filters"); tap("alex@harbor.example")
        shown("Turn on suggestions?")
        assertTrue(fake.assisted.isEmpty() && fake.operations("searchFilters").isEmpty())
        tap("Turn on")
        assertEquals(setOf("personal"), fake.assisted)
        assertEquals("personal", fake.operations("searchFilters").single().getValue("accountId").jsonPrimitive.content)
        button("Unread").assertIsSelected()
    }
}
