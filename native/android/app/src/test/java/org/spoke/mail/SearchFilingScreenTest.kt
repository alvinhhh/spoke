package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import kotlinx.serialization.json.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class SearchFilingScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val fake get() = (RuntimeEnvironment.getApplication() as TestApp).host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var vm: Mailbox
    private lateinit var before: List<Message>

    @Before fun install() { fake.install() }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun add(id: String, folder: String, account: String = "work") {
        val seed = fake.thread(ThreadKey("work", "quote")).last()
        fake.deliver(seed.copy(accountId = account, threadId = id, id = "$account-$id-$folder",
            folder = folder, subject = "Larkspur $id", at = NOW + fake.messages.size, unread = false))
    }

    private fun start(folder: Folder) {
        before = fake.messages.toList()
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        activity.onActivity {
            vm = ViewModelProvider(it)[Shell::class.java].mailbox!!
            vm.choose("work", folder)
        }
        rule.waitForIdle()
    }

    private fun search() {
        rule.onNodeWithContentDescription("Search").performClick()
        rule.onNode(hasSetTextAction()).performTextInput("Larkspur")
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
        rule.waitForIdle()
        val request = fake.operations("list").last()
        assertEquals(JsonPrimitive("Larkspur"), request["query"])
        assertEquals(JsonPrimitive("work"), request["accountId"])
    }

    private fun row(id: String) = rule.onNode(hasText("Larkspur $id") and hasClickAction())
    private fun restore(id: String) = rule.onNodeWithContentDescription("Move to Inbox: Larkspur $id")

    private fun assertOnlyMove(id: String, folder: String) {
        rule.waitForIdle()
        val request = fake.operations("mutate").single()
        assertEquals(Json.encodeToJsonElement(listOf(ThreadKey("work", id))), request["keys"])
        val action = request.getValue("action").jsonObject
        assertEquals(JsonPrimitive("move"), action["kind"])
        assertEquals(JsonPrimitive(folder), action["folder"])
        val expected = before.map { if (it.accountId == "work" && it.threadId == id) it.copy(folder = folder) else it }
        assertEquals(expected.sortedBy { it.id }, fake.messages.sortedBy { it.id })
    }

    @Test fun searchFromDoneDoesNotOfferQuickRestoreForSentSpamOrTrash() {
        for (folder in listOf("sent", "spam", "trash")) add(folder, folder)
        start(Folder.archive)
        search()
        for (id in listOf("sent", "spam", "trash")) {
            val actions = row(id).fetchSemanticsNode().config[SemanticsActions.CustomActions]
            assertFalse(actions.any { it.label == "Move to Inbox" })
            restore(id).assertDoesNotExist()
            rule.runOnIdle {
                val result = vm.page!!.rows.single { it.threadId == id }
                assertFalse(vm.rowAction(result, Mutation.move("inbox")))
            }
        }
        row("sent").performClick()
        rule.waitForIdle()
        rule.runOnIdle { assertEquals("sent", vm.messages.single().folder) }
        rule.onNodeWithContentDescription("Move to Inbox").assertDoesNotExist()
        assertTrue(fake.operations("mutate").isEmpty())
        assertEquals(before, fake.messages)
    }

    @Test fun searchFromSpamOffersInboxReaderTheActualDestinationsAndMovesOnlyItsAccount() {
        add("order", "inbox")
        add("order", "inbox", "personal")
        add("other", "spam")
        start(Folder.spam)
        search()
        rule.runOnIdle {
            val spam = ThreadKey("work", "other")
            val inbox = ThreadKey("work", "order")
            vm.toggle(spam)
            assertEquals(listOf("Move to Inbox"), moveItems(vm, Target.Selection).map { it.text })
            vm.toggle(inbox)
            assertEquals(listOf("Move to Inbox", "Move to Spam"), moveItems(vm, Target.Selection).map { it.text })
            vm.stopSelecting()
        }
        row("order").performClick()
        rule.onNodeWithContentDescription("More").performClick()
        rule.onNodeWithText("Move to Inbox").assertDoesNotExist()
        rule.onNodeWithText("Move to Done").assertIsDisplayed()
        rule.onNodeWithText("Move to Spam").assertIsDisplayed().performClick()
        assertOnlyMove("order", "spam")
    }

    @Test fun sentLatestDoneConversationKeepsRestoreInFolderAndLoadedSearchReader() {
        add("mixed", "archive")
        add("mixed", "sent")
        start(Folder.archive)
        restore("mixed").assertIsDisplayed()
        search()
        row("mixed").performClick()
        rule.waitForIdle()
        rule.runOnIdle { assertEquals(listOf("archive", "sent"), vm.messages.map { it.folder }) }
        rule.onNodeWithContentDescription("Move to Inbox").assertIsDisplayed()
        assertTrue(fake.operations("mutate").isEmpty())
    }

    @Test fun searchFromInboxRestoresOnlyTheArchivedResult() {
        add("invoice", "archive")
        add("invoice", "archive", "personal")
        add("other", "inbox")
        add("other", "sent")
        start(Folder.inbox)
        search()
        rule.runOnIdle {
            val target = Target.One(ThreadKey("work", "invoice"))
            assertEquals(listOf("Move to Inbox", "Move to Spam"), moveItems(vm, target).map { it.text })
            val mixed = Target.One(ThreadKey("work", "other"))
            assertEquals(listOf("Move to Done", "Move to Spam"), moveItems(vm, mixed).map { it.text })
        }
        restore("invoice").assertIsDisplayed().performClick()
        assertOnlyMove("invoice", "inbox")
    }
}
