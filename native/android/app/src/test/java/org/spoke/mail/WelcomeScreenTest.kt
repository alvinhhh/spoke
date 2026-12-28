package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import androidx.test.core.app.ActivityScenario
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
        host.prepare()
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun heading(text: String) = rule.onNode(hasText(text) and isHeading())
    private val access = "Spoke reads, organizes and sends mail for the account you choose, and keeps a copy on this device."
    private val choices = listOf("Add Google account", "Add Microsoft account", "Add other account", "Open sample mail")

    @Test fun providersComeFirstThenAnAddressThenSampleMail() {
        start()
        heading("Choose your email provider").assertIsDisplayed()
        val sentence = rule.onNodeWithText(access).assertIsDisplayed().getBoundsInRoot()
        val places = choices.map { button(it).assertIsDisplayed().getBoundsInRoot() }
        assertTrue(sentence.bottom <= places.first().top)
        for ((above, below) in places.zipWithNext()) assertTrue("$above is not above $below", above.bottom <= below.top)
        // Each of the other two says in its own row what it is for.
        button("Add other account").assert(hasText("iCloud, Yahoo and other IMAP or POP3 mail"))
        button("Open sample mail").assert(hasText("Try two fictional inboxes without signing in. Nothing is sent."))
    }

    @Test fun buildWithoutSignInsAsksForAnAccountInstead() {
        start { google.available = false; microsoft.available = false }
        heading("Add your email account").assertIsDisplayed()
        heading("Choose your email provider").assertDoesNotExist()
        val add = button("Add account").assertIsDisplayed().getBoundsInRoot()
        assertTrue(add.bottom <= button("Open sample mail").assertIsDisplayed().getBoundsInRoot().top)
    }

    @Config(qualifiers = "w800dp-h360dp-land-420dpi")
    @Test fun phoneOnItsSideShowsTheChoicesBesideTheIntroduction() {
        start()
        val sentence = rule.onNodeWithText(access).assertIsDisplayed().getBoundsInRoot()
        for (choice in choices.take(3)) {
            val place = button(choice).assertIsDisplayed().getBoundsInRoot()
            assertTrue("$choice starts at ${place.left}", place.left >= sentence.right)
        }
        button("Open sample mail").performScrollTo().assertIsDisplayed()
    }

    @Config(qualifiers = "w320dp-h640dp-night-420dpi")
    @Test fun everyChoiceStaysReachableInTheDarkAtTheLargestTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        start()
        rule.onNodeWithText(access).assertIsDisplayed()
        for (choice in choices) {
            val place = button(choice).performScrollTo().assertIsDisplayed().getBoundsInRoot()
            assertTrue("$choice is ${place.height} high", place.height >= 47.dp)
        }
    }

    @Test fun incompleteAddressIsMarkedOnItsOwnField() {
        start()
        button("Add other account").performClick()
        val field = rule.onNode(hasText("Email address") and hasSetTextAction())
        rule.onNodeWithText("Spoke looks up the mail servers for this address on this device.", useUnmergedTree = true).assertIsDisplayed()
        field.performTextInput("sam@studio")
        button("Continue").performClick()
        val refusal = "Enter a complete email address."
        field.assert(SemanticsMatcher.keyIsDefined(SemanticsProperties.Error))
        // It is said once, under the field, and not again above the button.
        rule.onAllNodesWithText(refusal, useUnmergedTree = true).assertCountEquals(1)
        field.performTextReplacement(FASTMAIL.email)
        button("Continue").performClick()
        rule.onNodeWithText(FASTMAIL.incomingHost).assertIsDisplayed()
        assertTrue(host.fake.operations("connectStandard").isEmpty())
    }

    @Test fun settingsNameHowEachMailboxIsReachedAndKeepItsActionsInView() {
        start { fake.install(sample = false) }
        rule.onNode(hasContentDescription("More") and hasClickAction()).performClick()
        button("Settings").performClick()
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
