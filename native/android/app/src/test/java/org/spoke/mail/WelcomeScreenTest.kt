package org.spoke.mail

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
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

/** The first screen, from the address to the choices it leads to. */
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
    private fun field() = rule.onNode(hasText("Email address") and hasSetTextAction())
    private fun enter(address: String) {
        field().performTextReplacement(address)
        field().performImeAction()
    }
    private fun preview() = rule.onNodeWithTag("welcome-preview")
    private val title = "Set up email."
    private val summary = "Gmail, Outlook, iCloud, IMAP or POP3"
    private fun noChoices() { for (choice in choices + "Other sign-in options") button(choice).assertDoesNotExist() }
    private fun nothingSent() {
        for (operation in listOf("connect", "prepareStandard")) assertTrue(host.fake.operations(operation).isEmpty())
    }
    private val choices = listOf("Sign in with Google", "Sign in with Microsoft", "Use IMAP or POP3")

    @Test fun welcomeShowsAvailableServicesAboveTheFocusedAddress() {
        start()
        val name = rule.onNodeWithText("Spoke").assertIsDisplayed().getBoundsInRoot()
        val headline = heading(title).assertIsDisplayed().getBoundsInRoot()
        val sentence = rule.onNodeWithText(summary).assertIsDisplayed().getBoundsInRoot()
        val address = field().assertIsDisplayed().assertIsFocused().getBoundsInRoot()
        val next = button("Continue").assertIsDisplayed().assertIsNotEnabled().getBoundsInRoot()
        val preview = preview().assertIsDisplayed().getBoundsInRoot()
        for ((above, below) in listOf(name, headline, sentence, address, next, preview).zipWithNext()) {
            assertTrue("$above is not above $below", above.bottom <= below.top)
        }
        for (place in listOf(sentence, address, next)) headline.left.assertIsEqualTo(place.left, "left edge", 1.dp)
        address.right.assertIsEqualTo(next.right, "right edge", 1.dp)
        // One heading, and nothing to read out or press in the picture.
        rule.onAllNodes(isHeading()).assertCountEquals(1)
        rule.onAllNodes(hasTestTag("welcome-preview") or hasAnyAncestor(hasTestTag("welcome-preview")), useUnmergedTree = true)
            .assertAll(hasClickAction().not() and SemanticsMatcher.keyNotDefined(SemanticsProperties.ContentDescription)
                and SemanticsMatcher.keyNotDefined(SemanticsProperties.Text))
        noChoices()
        for (text in listOf("Add account", access, "Privacy", "Support", "Paired computer")) {
            rule.onNodeWithText(text).assertDoesNotExist()
        }
        noSamples()
    }

    @Test fun firstScreenColorsStayReadable() {
        fun contrast(a: Color, b: Color) = listOf(a.luminance(), b.luminance()).sortedDescending().let { (x, y) -> (x + 0.05f) / (y + 0.05f) }
        for ((palette, least) in listOf(LightPalette to 4.5f, DarkPalette to 4.5f, LightContrastPalette to 7f, DarkContrastPalette to 7f)) with(palette.welcome) {
            for (text in listOf(onBackground, onSurface, onSurfaceVariant, primary, error)) assertTrue(contrast(text, background) >= least)
            assertTrue(contrast(onSecondary, secondary) >= least)
            for (mark in listOf(palette.unreadMarker, secondary, outline)) assertTrue(contrast(mark, background) >= 3f)
            assertEquals(background, surface)
        }
        for (palette in listOf(LightPalette, DarkPalette)) assertEquals(Color(0xffd23e20) to Color.White, palette.welcome.run { secondary to onSecondary })
        assertEquals(Color(0xff080808), DarkPalette.welcome.background)
    }

    // About what a phone has left above its keyboard.
    @Config(qualifiers = "w411dp-h520dp-420dpi")
    @Test fun previewLeavesBeforeTheControlsDo() {
        start()
        preview().assertDoesNotExist()
        heading(title).assertIsDisplayed()
        rule.onNodeWithText(summary).assertIsDisplayed()
        field().assertIsDisplayed()
        button("Continue").assertIsDisplayed()
    }

    @Config(qualifiers = "w320dp-h340dp-420dpi")
    @Test fun smallestWindowKeepsTheNameAndTheControls() {
        start()
        preview().assertDoesNotExist()
        heading("Spoke").assertIsDisplayed()
        rule.onNodeWithText(title).assertDoesNotExist()
        rule.onNodeWithText(summary).assertDoesNotExist()
        field().assertIsDisplayed().assertIsFocused()
        button("Continue").assertIsDisplayed()
    }

    @Test fun customDomainIsLookedUpOnlyAfterContinueAndKeepsItsAddress() {
        start()
        field().performTextInput("sam@studio.example")
        assertTrue(host.fake.operations("mailSettings").isEmpty())
        noChoices()
        button("Continue").assertIsEnabled().performClick()
        assertEquals("sam@studio.example", host.fake.operations("mailSettings").single().getValue("email").jsonPrimitive.content)
        button("Continue").assertDoesNotExist()
        // The choices take the place of the sentence and the picture.
        rule.onNodeWithText(summary).assertDoesNotExist()
        preview().assertDoesNotExist()
        rule.onNodeWithText(access).assertIsDisplayed()
        val places = choices.map { button(it).assertIsDisplayed().getBoundsInRoot() }
        for ((above, below) in places.zipWithNext()) {
            assertTrue("$above is not above $below", above.bottom <= below.top)
            above.left.assertIsEqualTo(below.left, "left edge", 1.dp)
            above.right.assertIsEqualTo(below.right, "right edge", 1.dp)
            above.height.assertIsEqualTo(below.height, "height", 1.dp)
        }
        field().assertTextContains("sam@studio.example")
        // Typing over the address takes its choices away.
        field().performTextReplacement("sam@studio.examples")
        noChoices()
        button("Continue").assertIsEnabled().performClick()
        button("Use IMAP or POP3").performClick()
        heading("Mail servers").assertIsDisplayed()
        rule.onNodeWithText("sam@studio.examples").assertIsDisplayed()
        repeat(2) { activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }; rule.waitForIdle() }
        heading(title).assertIsDisplayed()
        rule.onNodeWithText(summary).assertIsDisplayed()
        preview().assertIsDisplayed()
        noChoices()
        field().assertTextContains("sam@studio.examples")
        assertEquals(null, host.google.asked)
        assertEquals(null, host.microsoft.asked)
        nothingSent()
    }

    @Test fun recognizedAddressShowsItsOwnSignInAndTheOtherOnRequest() {
        start()
        enter("sam@outlook.com")
        button("Sign in with Microsoft").assertIsDisplayed()
        button("Sign in with Google").assertDoesNotExist()
        button("Use IMAP or POP3").assertDoesNotExist()
        assertEquals(null, host.microsoft.asked)
        enter("sam@gmail.com")
        button("Sign in with Google").assertIsDisplayed()
        button("Sign in with Microsoft").assertDoesNotExist()
        button("Other sign-in options").performScrollTo().performClick()
        button("Sign in with Google").assertIsDisplayed()
        button("Use IMAP or POP3").assertDoesNotExist()
        button("Other sign-in options").assertDoesNotExist()
        assertEquals(null, host.google.asked)
        button("Sign in with Microsoft").assertIsDisplayed().performClick()
        assertEquals("sam@gmail.com", host.microsoft.asked)
        assertEquals(null, host.google.asked)
        field().assertTextContains("sam@gmail.com")
        nothingSent()
    }

    @Test fun knownServersAreShownFirstAndCanBeLeftForAProviderSignIn() {
        start()
        enter(FASTMAIL.email)
        rule.onNodeWithText(FASTMAIL.incomingHost).assertIsDisplayed()
        val password = rule.onNode(hasText("App password") and hasSetTextAction())
        password.performScrollTo().performTextInput("first")
        button("Other sign-in options").performScrollTo().performClick()
        field().assertTextContains(FASTMAIL.email)
        for (choice in choices) button(choice).assertIsDisplayed()
        button("Use IMAP or POP3").performClick()
        password.assertExists()
        button("Connect").assertIsNotEnabled()
        assertEquals(null, host.google.asked)
        nothingSent()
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

    @Test fun buildWithoutSignInsGoesFromTheAddressToItsServers() {
        start { google.available = false; microsoft.available = false }
        rule.onNodeWithText("iCloud, IMAP or POP3").assertIsDisplayed()
        rule.onNodeWithText(summary).assertDoesNotExist()
        heading(title).assertIsDisplayed()
        rule.onNodeWithText("in this build", substring = true).assertDoesNotExist()
        noSamples()
        field().assertIsFocused()
        enter("sam@studio.example")
        noChoices()
        rule.onNode(hasText("Incoming server") and hasSetTextAction()).assertIsFocused()
        activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }
        enter(FASTMAIL.email)
        rule.onNodeWithText(FASTMAIL.incomingHost).assertIsDisplayed()
        button("Other sign-in options").assertDoesNotExist()
        nothingSent()
    }

    @Test @Config(qualifiers = "w320dp-h420dp-320dpi")
    fun unavailableSignInCanReturnToTheAddressOnASmallPhone() {
        start { google.available = false; microsoft.available = false }
        enter("sam@gmail.com")
        noChoices()
        button("Edit address").performScrollTo().assertIsDisplayed().performClick()
        field().assertIsFocused().assertTextContains("sam@gmail.com")
        button("Edit address").assertDoesNotExist()
        assertEquals(1, host.fake.operations("mailSettings").size)
        enter("sam@studio.example")
        rule.onNode(hasText("Incoming server") and hasSetTextAction()).assertIsFocused()
        nothingSent()
    }

    @Test fun invalidPlayServicesLeavesAVisibleErrorAndWorkingAlternatives() {
        start { google.asking = { throw MailError("playServicesInvalid") } }
        val address = "sam@studio.example"
        val error = MailError("playServicesInvalid").description
        enter(address)
        button("Sign in with Google").performTouchInput { click() }
        rule.mainClock.advanceTimeBy(12_000)
        rule.onNodeWithText(error).assertIsDisplayed()
        field().assertTextContains(address)
        for (choice in choices) button(choice).assertIsDisplayed()
        button("Sign in with Microsoft").performClick()
        assertEquals(address, host.microsoft.asked)
        rule.onNodeWithText(error).assertDoesNotExist()
        nothingSent()
    }

    @Test fun googleWithoutAChooserOffersAndroidSettingsOnlyAfterATap() {
        start { google.asking = { throw MailError("googleAccount") } }
        enter("sam@gmail.com")
        button("Sign in with Google").performClick()
        rule.mainClock.advanceTimeBy(12_000)
        rule.onNodeWithText(MailError("googleAccount").description).assertIsDisplayed()
        activity.onActivity { assertEquals(null, org.robolectric.Shadows.shadowOf(it).nextStartedActivity) }
        button("Add Google account").performClick()
        activity.onActivity {
            val settings = org.robolectric.Shadows.shadowOf(it).nextStartedActivity
            assertEquals(android.provider.Settings.ACTION_ADD_ACCOUNT, settings.action)
            assertEquals(listOf("com.google"), settings.getStringArrayExtra(android.provider.Settings.EXTRA_ACCOUNT_TYPES)?.toList())
            assertEquals(1, settings.extras?.size())
        }
        field().assertTextContains("sam@gmail.com")
        nothingSent()
    }

    @Test fun signInFailuresDoNotPromiseCachedMailOrAutomaticRetries() {
        start { google.asking = { throw MailError("offline") } }
        enter("sam@gmail.com")
        for ((error, shown) in listOf("offline" to "signinOffline", "rateLimited" to "tooManyLogins",
                "signinUnavailable" to "signinUnavailable")) {
            host.google.asking = { throw MailError(error) }
            button("Sign in with Google").performClick()
            rule.onNodeWithText(MailError(shown).description).assertIsDisplayed()
            button("Add Google account").assertDoesNotExist()
        }
        nothingSent()
    }

    @Test fun editingTheAddressClearsThePreviousSignInError() {
        start { google.asking = { throw MailError("playServicesDisabled") } }
        enter("sam@gmail.com")
        button("Sign in with Google").performClick()
        val issue = rule.onNodeWithText(MailError("playServicesDisabled").description)
        issue.assertIsDisplayed()
        field().performTextReplacement("other@studio.example")
        issue.assertDoesNotExist()
        noChoices()
        nothingSent()
    }

    @Test fun cancelAndBackBothRestoreTheChoicesWithoutConnecting() {
        start { google.asking = { awaitCancellation() } }
        enter("sam@studio.example")
        assertEquals(null, host.google.asked)
        repeat(2) { attempt ->
            button("Sign in with Google").performTouchInput { click() }
            assertEquals("sam@studio.example", host.google.asked)
            rule.onNodeWithText("Waiting for Google…").assertIsDisplayed()
            rule.onNodeWithText("sam@studio.example").assertIsDisplayed()
            rule.onNodeWithText(access).assertIsDisplayed()
            for (choice in choices) button(choice).assertDoesNotExist()
            if (attempt == 0) button("Cancel").performClick()
            else activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }
            for (choice in choices) button(choice).assertIsDisplayed()
            field().assertTextContains("sam@studio.example")
            nothingSent()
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

    @Test fun microsoftOnlyBuildOffersTheSameServicesItLists() {
        start { google.available = false }
        rule.onNodeWithText("Outlook, iCloud, IMAP or POP3").assertIsDisplayed()
        enter("sam@studio.example")
        button("Sign in with Microsoft").assertIsDisplayed()
        button("Use IMAP or POP3").assertIsDisplayed()
        button("Sign in with Google").assertDoesNotExist()
        button("Edit address").assertDoesNotExist()
        nothingSent()
    }

    @Test fun manualSetupCannotBypassAnUnavailableMicrosoftSignIn() {
        start { microsoft.available = false }
        rule.onNodeWithText("Gmail, iCloud, IMAP or POP3").assertIsDisplayed()
        enter("sam@outlook.com")
        rule.onNodeWithText("This address requires Microsoft sign-in, which is unavailable.").assertIsDisplayed()
        noChoices()
        rule.onNode(hasText("App password") and hasSetTextAction()).assertDoesNotExist()
        for ((address, reason) in listOf("sam@pm.me" to "This provider requires a desktop bridge.",
            "sam@tuta.com" to "This provider only supports its own apps.")) {
            enter(address)
            rule.onNodeWithText(reason).assertIsDisplayed()
            noChoices()
        }
        enter("sam@studio.example")
        button("Sign in with Google").assertIsDisplayed()
        button("Sign in with Microsoft").assertDoesNotExist()
        button("Use IMAP or POP3").assertIsDisplayed()
        nothingSent()
    }

    private fun noSamples() {
        for (text in listOf("sample", "fictional", "Use a real account", "Nothing is sent", "Simulate send")) {
            rule.onAllNodes(hasText(text, substring = true, ignoreCase = true), useUnmergedTree = true).assertCountEquals(0)
        }
        assertTrue(host.fake.operations("sample").isEmpty())
    }

    @Config(qualifiers = "w1024dp-h768dp-land-320dpi")
    @Test fun tabletShowsThePreviewToTheRightOfTheAddress() {
        start()
        val headline = heading(title).assertIsDisplayed().getBoundsInRoot()
        val entry = listOf(field(), button("Continue")).map { it.assertIsDisplayed().getBoundsInRoot() }
        val preview = preview().assertIsDisplayed().getBoundsInRoot()
        assertTrue(headline.bottom < entry.first().top)
        for (place in entry) {
            assertTrue("${place.width} wide", place.width in 360.dp..400.dp)
            assertTrue(place.right <= preview.left)
            headline.left.assertIsEqualTo(place.left, "left edge", 1.dp)
        }
        assertTrue(preview.width >= 320.dp)
        // Beside the choices the picture is in nobody's way.
        enter("sam@studio.example")
        for (choice in choices) button(choice).assertIsDisplayed()
        rule.onNodeWithText(summary).assertIsDisplayed()
        preview().assertIsDisplayed()
    }

    @Config(qualifiers = "w800dp-h360dp-land-420dpi")
    @Test fun phoneOnItsSideShowsTheAddressBesideTheIntroduction() {
        start()
        preview().assertDoesNotExist()
        val headline = heading(title).assertIsDisplayed().getBoundsInRoot()
        rule.onNodeWithText(access).assertDoesNotExist()
        for (node in listOf(field(), button("Continue"))) {
            val place = node.assertIsDisplayed().getBoundsInRoot()
            assertTrue("Starts at ${place.left}", place.left >= headline.right)
        }
        noSamples()
    }

    @Config(qualifiers = "w320dp-h640dp-night-420dpi")
    @Test fun everyChoiceStaysReachableInTheDarkAtTheLargestTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        start()
        preview().assertDoesNotExist()
        heading(title).assertExists()
        field().assertIsDisplayed().assertIsFocused()
        button("Continue").assertIsDisplayed()
        rule.onNodeWithText(access).assertDoesNotExist()
        enter("sam@studio.example")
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
        val address = field()
        address.performTextInput("sam@studio")
        button("Continue").performClick()
        val refusal = "Enter a complete email address."
        address.assert(SemanticsMatcher.keyIsDefined(SemanticsProperties.Error))
        // It is said once, under the field, and not again above the button.
        rule.onAllNodesWithText(refusal, useUnmergedTree = true).assertCountEquals(1)
        address.performTextReplacement(FASTMAIL.email)
        button("Continue").performClick()
        rule.onNodeWithText("Spoke can read, organize and send mail. Drafts stay on this device.").assertIsDisplayed()
        rule.onNodeWithText(FASTMAIL.incomingHost).assertIsDisplayed()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
    }

    @Test fun settingsNameHowEachMailboxIsReachedAndKeepItsActionsInView() {
        start { fake.install(sample = false) }
        rule.onNode(hasContentDescription("More") and hasClickAction()).performClick()
        button("Settings").performClick()
        noSamples()
        button("Add account").assertExists()
        noChoices()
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
