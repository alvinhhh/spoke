package org.spoke.mail

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextRange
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

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class SnippetsScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val fake get() = (RuntimeEnvironment.getApplication() as TestApp).host.fake
    private lateinit var activity: ActivityScenario<MainActivity>
    private val row = Snippet("s1", "personal", 1, "Receipt", "  <b>Paid</b>\n{name}  ")
    private fun reply(vararg rows: Snippet) { fake.answers["snippets"] = Json.encodeToJsonElement(rows.toList()) }
    private fun tap(text: String) = rule.onNode(hasText(text) and hasClickAction()).performClick()
    private fun touch(label: String) = rule.onNode(hasContentDescription(label) and hasClickAction()).performClick()
    private fun draft(label: String) = rule.onNode(hasContentDescription(label) and hasSetTextAction())
    private fun field(label: String) = rule.onNode(hasText(label) and hasSetTextAction())
    private fun open() { touch("More"); tap("Insert snippet") }
    private fun start() {
        fake.install()
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        touch("Compose"); tap("alex@harbor.example")
        draft("Subject").performTextInput("Invoice")
        draft("Message").performTextReplacement("Before after")
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    @Test fun insertsLiteralTextAtCursorInOnlyThisDraft() {
        start()
        draft("Message").performTextInputSelection(TextRange(7))
        reply(row)
        open(); tap(row.name)
        draft("Message").assertTextContains("Before ${row.text}after")
        draft("Subject").assertTextContains("Invoice")
        assertEquals(JsonPrimitive("personal"), fake.operations("snippets").single()["accountId"])
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun addEditAndConfirmedDeleteReplaceTheListWithoutChangingTheDraft() {
        start()
        reply()
        open()
        rule.onNodeWithText("No snippets").assertIsDisplayed()
        tap("New snippet")
        field("Name").performTextInput(row.name)
        field("Text").performTextInput(row.text)
        reply(row)
        tap("Save")
        touch("Edit “Receipt”")
        field("Text").assertTextContains(row.text).performTextReplacement("Paid today")
        fake.failures["snippets"] = "invalid"
        tap("Save")
        rule.onNodeWithText("Use up to 80", substring = true).assertIsDisplayed()
        field("Text").assertTextContains("Paid today")
        fake.failures.remove("snippets")
        reply(row.copy(revision = 2, text = "Paid today"))
        tap("Save")
        touch("Delete “Receipt”"); tap("Cancel")
        assertFalse(fake.operations("snippets").any { it["action"] == JsonPrimitive("delete") })
        touch("Delete “Receipt”")
        reply()
        tap("Delete")
        rule.onNodeWithText("No snippets").assertIsDisplayed()
        tap("Close")
        draft("Message").assertTextContains("Before after")
        draft("Subject").assertTextContains("Invoice")
        val calls = fake.operations("snippets")
        assertEquals(listOf("list", "save", "save", "save", "delete"), calls.map { it.getValue("action").jsonPrimitive.content })
        assertEquals(JsonPrimitive(row.text), calls[1]["text"])
        assertEquals(JsonPrimitive(2), calls.last()["revision"])
        assertTrue(calls.all { it["accountId"] == JsonPrimitive(row.accountId) })
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun rejectsWrongMailboxAndAllowsListRetry() {
        start()
        reply(row.copy(accountId = "work"))
        open()
        rule.onNodeWithText(row.name).assertDoesNotExist()
        reply(row)
        tap("Try again")
        rule.onNodeWithText(row.name).assertIsDisplayed()
        tap("Close")
        draft("Message").assertTextContains("Before after")
    }
}
