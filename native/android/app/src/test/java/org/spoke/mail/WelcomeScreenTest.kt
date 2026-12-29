package org.spoke.mail

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import androidx.compose.ui.unit.width
import androidx.test.core.app.ActivityScenario
import kotlinx.coroutines.awaitCancellation
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonPrimitive
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The first screen, and what Settings and the address step show of the same choices. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class WelcomeScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private lateinit var activity: ActivityScenario<MainActivity>
    private fun start(prepare: TestHost.() -> Unit = {}) {
        host.settings = Settings(sample = false)
        host.fake.answers["pairing"] = Json.parseToJsonElement("""{"enabled":false,"devices":[]}""")
        host.prepare()
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun heading(text: String) = rule.onNode(hasText(text) and isHeading())
    private val access = "Spoke reads, organizes and sends mail. A copy stays on this device."
    private val choices = listOf("Sign in with Google", "Sign in with Microsoft", "Other email account")

    @Test fun welcomeOffersOnlyTheThreeAccountChoices() {
        start()
        val letter = rule.onNodeWithTag("welcome-letter").assertIsDisplayed()
            .assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.ContentDescription)).getBoundsInRoot()
        val title = heading("Spoke").assertIsDisplayed().getBoundsInRoot()
        assertTrue(letter.width in 180.dp..235.dp && letter.bottom < title.top)
        (letter.left + letter.right).assertIsEqualTo(title.left + title.right, "centered illustration", 2.dp)
        rule.onNodeWithText("Add account").assertDoesNotExist()
        rule.onNodeWithText(access).assertDoesNotExist()
        val places = choices.map { button(it).assertIsDisplayed().getBoundsInRoot() }
        assertTrue(title.bottom <= places.first().top)
        val (google, microsoft) = places
        (title.left + title.right).assertIsEqualTo(google.left + google.right, "centered heading", 2.dp)
        google.left.assertIsEqualTo(microsoft.left, "left edge", 1.dp)
        google.right.assertIsEqualTo(microsoft.right, "right edge", 1.dp)
        google.height.assertIsEqualTo(microsoft.height, "height", 1.dp)
        for (link in listOf("Privacy", "Support", "Paired computer")) {
            rule.onNodeWithText(link).assertDoesNotExist()
        }
        for ((above, below) in places.zipWithNext()) assertTrue("$above is not above $below", above.bottom <= below.top)
        noSamples()
    }

    @Test fun noMailboxStillAllowsRemovingAPreviouslyPairedComputer() {
        start {
            fake.answers["pairing"] = Json.parseToJsonElement(
                """{"enabled":true,"devices":[{"id":"a1b2c3d4","name":"Computer","pairedAt":1}]}"""
            )
        }
        rule.waitUntil(5_000) { host.fake.operations("pairing").size >= 2 }
        assertEquals(listOf("status", "pause"), host.fake.operations("pairing").map { it.getValue("action").jsonPrimitive.content })
        button("Paired computer").assertIsDisplayed().performClick()
        button("Remove this computer").performScrollTo().assertIsDisplayed()
        button("Turn off pairing").performScrollTo().assertIsDisplayed()
        button("Pair another computer").assertDoesNotExist()
        button("Scan code").assertDoesNotExist()
    }

    @OptIn(ExperimentalTestApi::class)
    @Test fun buildWithoutSignInsOpensServerSetupFromTheKeyboard() {
        start { google.available = false; microsoft.available = false }
        heading("Spoke").assertIsDisplayed()
        rule.onNodeWithText(access).assertDoesNotExist()
        rule.onNodeWithText("in this build", substring = true).assertDoesNotExist()
        for (choice in choices.take(2)) button(choice).assertDoesNotExist()
        val add = button("Add email account").assertIsDisplayed()
        noSamples()
        activity.onActivity { it.window.decorView.requestFocusFromTouch() }
        add.requestFocus().assertIsFocused().performKeyInput { pressKey(Key.Enter) }
        rule.onNode(hasText("Email address") and hasSetTextAction()).assertIsFocused()
    }

    @Test fun cancelAndBackBothRestoreTheChoicesWithoutConnecting() {
        start { google.asking = { awaitCancellation() } }
        repeat(2) { attempt ->
            button("Sign in with Google").performTouchInput { click() }
            rule.onNodeWithText("Waiting for Google…").assertIsDisplayed()
            rule.onNodeWithText(access).assertIsDisplayed()
            for (choice in choices) button(choice).assertDoesNotExist()
            if (attempt == 0) button("Cancel").performClick()
            else activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }
            for (choice in choices) button(choice).assertIsDisplayed()
            assertTrue(host.fake.operations("connect").isEmpty())
        }
    }

    @Test fun unexpectedFixtureCannotReachTheInboxOrComposerOnRetry() {
        start { fake.install() }
        repeat(2) {
            rule.onNodeWithText(MailError("wrongAccount").description).assertIsDisplayed()
            rule.onNodeWithContentDescription("Compose").assertDoesNotExist()
            noSamples()
            assertTrue(host.fake.operations("list").isEmpty())
            assertTrue(host.fake.operations("queue").isEmpty())
            button("Try again").performClick()
        }
    }

    @Test fun manualSetupCannotBypassAnUnavailableMicrosoftSignIn() {
        start { microsoft.available = false }
        button("Sign in with Google").assertIsDisplayed()
        button("Sign in with Microsoft").assertDoesNotExist()
        button("Other email account").assertIsDisplayed().performClick()
        rule.onNode(hasText("Email address") and hasSetTextAction()).performTextInput("sam@outlook.com")
        button("Continue").performClick()
        rule.onNodeWithText("This address requires Microsoft sign-in, which is unavailable.").assertIsDisplayed()
        button("Sign in with Microsoft").assertDoesNotExist()
        rule.onNode(hasText("App password") and hasSetTextAction()).assertDoesNotExist()
        assertTrue(host.fake.operations("connectStandard").isEmpty())
    }

    private fun noSamples() {
        for (text in listOf("sample", "fictional", "Use a real account", "Nothing is sent", "Simulate send")) {
            rule.onAllNodes(hasText(text, substring = true, ignoreCase = true), useUnmergedTree = true).assertCountEquals(0)
        }
        assertTrue(host.fake.operations("sample").isEmpty())
    }

    @Config(qualifiers = "w1024dp-h768dp-land-320dpi")
    @Test fun tabletCentersTheHeadingAndChoicesBesideTheLetter() {
        start()
        val letter = rule.onNodeWithTag("welcome-letter").assertIsDisplayed().getBoundsInRoot()
        val title = heading("Spoke").assertIsDisplayed().getBoundsInRoot()
        val buttons = choices.map { button(it).assertIsDisplayed().getBoundsInRoot() }
        assertTrue(letter.width in 300.dp..400.dp)
        assertTrue(title.bottom < buttons.first().top)
        for (place in buttons) {
            assertTrue(place.width in 316.dp..344.dp && place.left > letter.right)
            (title.left + title.right).assertIsEqualTo(place.left + place.right, "centered heading", 2.dp)
        }
        (letter.top + letter.bottom).assertIsEqualTo(title.top + buttons.last().bottom, "aligned columns", 2.dp)
    }

    @Config(qualifiers = "w800dp-h360dp-land-420dpi")
    @Test fun phoneOnItsSideShowsTheChoicesBesideTheIntroduction() {
        start()
        rule.onNodeWithTag("welcome-letter").assertDoesNotExist()
        val title = heading("Spoke").assertIsDisplayed().getBoundsInRoot()
        rule.onNodeWithText(access).assertDoesNotExist()
        for (choice in choices) {
            val place = button(choice).assertIsDisplayed().getBoundsInRoot()
            assertTrue("$choice starts at ${place.left}", place.left >= title.right)
        }
        noSamples()
    }

    @Config(qualifiers = "w320dp-h640dp-night-420dpi")
    @Test fun everyChoiceStaysReachableInTheDarkAtTheLargestTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        start()
        rule.onNodeWithTag("welcome-letter").assertDoesNotExist()
        rule.onNodeWithText(access).assertDoesNotExist()
        val google = button("Sign in with Google").getUnclippedBoundsInRoot()
        val microsoft = button("Sign in with Microsoft").getUnclippedBoundsInRoot()
        google.height.assertIsEqualTo(microsoft.height, "wrapped button heights", 1.dp)
        for (choice in choices) {
            val place = button(choice).performScrollTo().assertIsDisplayed().getBoundsInRoot()
            assertTrue("$choice is ${place.height} high", place.height >= 47.dp)
        }
    }

    @Test fun incompleteAddressIsMarkedOnItsOwnField() {
        start()
        button("Other email account").performClick()
        val field = rule.onNode(hasText("Email address") and hasSetTextAction())
        field.performTextInput("sam@studio")
        button("Continue").performClick()
        val refusal = "Enter a complete email address."
        field.assert(SemanticsMatcher.keyIsDefined(SemanticsProperties.Error))
        // It is said once, under the field, and not again above the button.
        rule.onAllNodesWithText(refusal, useUnmergedTree = true).assertCountEquals(1)
        field.performTextReplacement(FASTMAIL.email)
        button("Continue").performClick()
        rule.onNodeWithText("Spoke can read, organize and send mail. Drafts stay on this device.").assertIsDisplayed()
        rule.onNodeWithText(FASTMAIL.incomingHost).assertIsDisplayed()
        assertTrue(host.fake.operations("connectStandard").isEmpty())
    }

    @Test fun settingsNameHowEachMailboxIsReachedAndKeepItsActionsInView() {
        start { fake.install(sample = false) }
        rule.onNode(hasContentDescription("More") and hasClickAction()).performClick()
        button("Settings").performClick()
        noSamples()
        for (choice in listOf("Add Google account", "Add Microsoft account", "IMAP or POP3")) button(choice).assertExists()
        for ((name, address, company) in listOf(Triple("Northwind", "alex@northwind.example", "Microsoft"), Triple("Harbor", "alex@harbor.example", "Google"))) {
            rule.onNode(hasText(name) and hasText(address) and hasText(company)).assertIsDisplayed()
            button("Review $company access").assertIsDisplayed()
        }
        assertEquals(2, rule.onAllNodes(hasText("Sign in again") and hasClickAction()).fetchSemanticsNodes().size)
        assertEquals(2, rule.onAllNodes(hasText("Remove account") and hasClickAction()).fetchSemanticsNodes().size)
        // What covers every mailbox comes before the sections that have a line for each one.
        val shared = heading("Mail list").getUnclippedBoundsInRoot().top
        for (section in listOf("Suggestions", "Delivery tracking", "Auto-labels and cleanup", "Inbox Zero")) {
            assertTrue("$section is above Mail list", shared < heading(section).getUnclippedBoundsInRoot().top)
        }
    }
}
