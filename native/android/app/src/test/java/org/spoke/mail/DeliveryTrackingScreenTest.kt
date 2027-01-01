package org.spoke.mail

import androidx.activity.compose.setContent
import androidx.compose.material3.SnackbarHostState
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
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
import org.robolectric.shadows.ShadowLooper

/** Setting up an image service, writing with it and looking at the history, through the real activity. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class DeliveryTrackingScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private val tracking get() = fake.tracking
    private lateinit var activity: ActivityScenario<MainActivity>
    private fun start(sample: Boolean = true) {
        fake.install(sample); host.settings = Settings(sample = sample)
        activity = ActivityScenario.launch(MainActivity::class.java); rule.waitForIdle()
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun back() { activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }; rule.waitForIdle() }
    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun tap(text: String) = button(text).performClick()
    private fun touch(description: String) = rule.onNode(hasContentDescription(description) and hasClickAction()).performClick()
    /** The button of the dialog that is on top. */
    private fun confirm(text: String) = rule.onAllNodes(hasText(text) and hasClickAction()).onLast().performClick()
    private fun switch(text: String) = rule.onNode(hasText(text) and isToggleable())
    private fun input(description: String) = rule.onNode(hasContentDescription(description) and hasSetTextAction())
    private val address get() = rule.onNode(hasText("Service address") and hasSetTextAction())
    /** Whether the service whose address is shown tracks image loads. */
    private val choice get() = switch("Track image loads in new messages")
    private fun shown(text: String) = rule.onNodeWithText(text, substring = true).assertIsDisplayed()
    private fun gone(text: String) = rule.onNodeWithText(text, substring = true).assertDoesNotExist()
    private fun line(detail: String, account: String = if (host.settings.sample) "Work" else "Northwind") = rule.onNode(hasText(account) and hasText(detail) and hasClickAction()).performScrollTo()
    private fun settings() { touch("More"); tap("Settings") }
    private fun open(detail: String = "Image loads") { settings(); line(detail).performClick() }
    private fun reach(text: String) = rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText(text))
    private fun asked(action: String) = fake.operations("tracking").filter { it["action"] == JsonPrimitive(action) }
    private fun write() {
        touch("Compose"); tap("alex@northwind.example")
        input("To").performTextInput("maya@paper.example")
        input("Subject").performTextInput("Proofs")
        input("Message").performTextInput("Are these final?")
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun footerCanBeDisabledForAMailboxAndEnabledForOneDraftWithoutTracking() {
        RuntimeEnvironment.setFontScale(2f)
        tracking.hostedOrigins["work"] = HOSTED_SERVICE
        start(sample = false); open("Nothing tracked")
        rule.onNode(hasText("Delivery options") and isHeading()).assertIsDisplayed()
        val footer = "“Sent with Spoke” footer"
        switch(footer).performScrollTo().assertIsDisplayed().assertHeightIsAtLeast(48.dp).assertIsOn().performClick().assertIsOff()
        assertEquals(Json.parseToJsonElement("""{"op":"tracking","accountId":"work","action":"configure",
            "origin":null,"pixel":false,"receipt":false,"spokeFooter":false,"confirmed":true}"""), asked("configure").single())
        gone("Service address"); gone("Cloudflare")
        back(); back()
        touch("Compose"); tap("alex@northwind.example")
        input("Message").performScrollTo().performTextReplacement("Only this text")
        val draftFooter = switch(footer).performScrollTo().assertIsDisplayed().assertHeightIsAtLeast(48.dp).assertIsOff()
        val bounds = draftFooter.getUnclippedBoundsInRoot()
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
        rule.onNodeWithText("Draft saved").assertExists()
        assertEquals(bounds, draftFooter.getBoundsInRoot())
        draftFooter.performTouchInput { click() }.assertIsOn()
        assertEquals(bounds, draftFooter.getBoundsInRoot())
        input("Message").assertTextEquals("Only this text")
        val choice = asked("choose").last()
        assertEquals(JsonPrimitive(true), choice["spokeFooter"])
        assertEquals(JsonNull, choice["origin"])
        assertEquals(JsonPrimitive(false), choice["pixel"])
        assertEquals(JsonPrimitive(false), choice["receipt"])
        assertEquals(FakeTracking.Saved(spokeFooter = false), tracking.defaults["work"])
        assertTrue(asked("refresh").isEmpty() && asked("revoke").isEmpty())
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun samplesUseOneToggleWithoutAServiceFormAndKeepReceiptsIndependent() {
        tracking.hostedOrigins["work"] = HOSTED_SERVICE
        start(); open("Nothing tracked")
        gone("Use Spoke")
        switch("Show sample opens").assertIsOff().assertHeightIsAtLeast(48.dp)
        gone("Image service"); gone("Service address"); gone("Connect"); gone("Tracked messages")
        switch("Request read receipts").performClick().assertIsOn()
        switch("Show sample opens").performClick().assertIsOn()
        assertEquals(Json.parseToJsonElement("""{"op":"tracking","accountId":"work","action":"configure",
            "origin":"https://images.example.org","pixel":true,"receipt":true,"spokeFooter":true,"confirmed":true}"""), asked("configure").last())
        button("Recent opens").assertExists()
        switch("Show sample opens").performClick().assertIsOff()
        assertEquals(JsonPrimitive(false), asked("configure").last()["pixel"])
        assertEquals(JsonPrimitive(true), asked("configure").last()["receipt"])
        switch("Request read receipts").assertIsOn()
        button("Recent opens").assertDoesNotExist()
        gone("Image service"); gone("Service address"); gone("Disconnect")
        assertTrue(asked("refresh").isEmpty() && asked("revoke").isEmpty())
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    private fun TestScope.delayedSettings(pixel: Boolean, close: () -> Unit): TestHost {
        val local = testHost()
        local.fake.install(sample = false)
        local.fake.tracking.connect("work", pixel = pixel)
        val vm = Mailbox(local, local.engine, backgroundScope, Settings(sample = false), local.fake.accounts.toList()) {}
        val owner = vm.account("work")!!
        val messages = SnackbarHostState()
        start(sample = false)
        activity.onActivity { it.setContent { SpokeTheme { TrackingPage(vm, owner, messages, close = close) } } }
        rule.waitForIdle(); runCurrent()
        return local
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test fun pendingSwitchesAcceptTapsButAServiceChangeLocksTheChoicesUntilItFinishes() = runTest {
        val local = delayedSettings(pixel = false) {}
        val oldService = button("Image service").fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        val images = switch("Track image loads")
        images.assertIsOff().performClick().assertIsOn().assertIsEnabled()
        button("Image service").assertDoesNotExist()
        activity.onActivity { oldService() }
        address.assertDoesNotExist()
        images.performClick().assertIsOff()
        switch("Request read receipts").assertIsEnabled().performClick().assertIsOn()
        switch("“Sent with Spoke” footer").assertIsEnabled().performClick().assertIsOff()
        runCurrent()
        assertEquals(FakeTracking.Saved("https://images.example.org", receipt = true, spokeFooter = false), local.fake.tracking.defaults["work"])
        val saved = local.fake.operations("tracking").single { it["action"] == JsonPrimitive("configure") }
        assertEquals(JsonPrimitive(false), saved["pixel"])
        button("Image service").performClick()
        address.performTextReplacement("https://other.example.org")
        button("Save").performScrollTo().performClick()
        choice.assertIsNotEnabled()
        button("Cancel").performScrollTo().performClick()
        images.assertIsNotEnabled()
        switch("Request read receipts").assertIsNotEnabled()
        switch("“Sent with Spoke” footer").assertIsNotEnabled()
        runCurrent()
        images.assertIsEnabled().assertIsOff()
        button("Image service").assert(hasText("other.example.org"))
        assertEquals(FakeTracking.Saved("https://other.example.org", receipt = true, spokeFooter = false), local.fake.tracking.defaults["work"])
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test fun leavingDuringAFooterOptOutWaitsAndShowsFailureBeforeClosing() = runTest {
        var exits = 0
        val local = delayedSettings(pixel = false) { exits++ }
        val footer = switch("“Sent with Spoke” footer")
        local.fake.tracking.failures["configure"] = "storage"
        footer.assertIsOn().performClick().assertIsOff()
        touch("Back")
        assertEquals(0, exits)
        shown("Saving…")
        runCurrent()
        shown("Not saved.")
        footer.assertIsOn()
        assertEquals(0, exits)
        local.fake.tracking.failures.clear()
        footer.performClick().assertIsOff()
        back()
        assertEquals(0, exits)
        runCurrent(); rule.waitForIdle()
        assertEquals(1, exits)
        assertEquals(false, local.fake.tracking.defaults["work"]?.spokeFooter)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test fun dismissingTheSheetCannotHideAFailedImageOptOut() = runTest {
        var exits = 0
        val local = delayedSettings(pixel = true) { exits++ }
        local.fake.tracking.failures["configure"] = "storage"
        tap("Image service")
        choice.assertIsOn().performClick()
        button("Save").performScrollTo().performClick()
        button("Cancel").performScrollTo().performClick()
        back()
        assertEquals(0, exits)
        runCurrent()
        shown("Not saved.")
        switch("Track image loads").assertIsOn()
        assertEquals(0, exits)
        tap("Image service")
        choice.performClick()
        button("Save").performScrollTo().performClick()
        runCurrent()
        button("Cancel").performScrollTo().performClick()
        shown("Not saved.")
        switch("Track image loads").assertIsOn()
        assertEquals(true, local.fake.tracking.defaults["work"]?.pixel)
    }

    @Test fun newServiceTracksNothingUntilThatIsChosen() {
        start(sample = false); open("Nothing tracked")
        shown("New messages from alex@northwind.example")
        gone("Track image loads")
        button("Image service").assert(hasText("Not set up")).performClick()
        gone("Use Spoke")
        gone("Cloudflare")
        // Who learns what is said before anything is stored.
        shown("The service can see when an image is requested")
        // There is no address to choose it for yet.
        choice.assertIsOff().assertIsNotEnabled()
        button("Connect").assertIsNotEnabled()
        address.performTextInput("images.example.org")
        // An address alone selects nothing.
        choice.assertIsOff().assertIsEnabled()
        assertTrue(asked("configure").isEmpty())
        button("Connect").performScrollTo().performClick()
        assertEquals(Json.parseToJsonElement("""{"op":"tracking","accountId":"work","action":"configure",
            "origin":"https://images.example.org","pixel":false,"receipt":false,"spokeFooter":true,"confirmed":true}"""), asked("configure").single())
        button("Image service").assert(hasText("images.example.org"))
        switch("Request read receipts").assertIsOff()
        back()
        line("Nothing tracked").assertIsDisplayed()
        // It can still be turned on for the service that is shown.
        line("Nothing tracked").performClick()
        switch("Track image loads").assertIsOff().performClick().assertIsOn()
        assertEquals(JsonPrimitive("https://images.example.org"), asked("configure").last()["origin"])
        switch("Request read receipts").assertIsOff().performClick().assertIsOn()
        reach("Results change only when you check them.")
        back()
        line("Image loads and read receipts").assertIsDisplayed()
    }

    @Config(qualifiers = "w320dp-h640dp-mdpi")
    @Test fun spokeFillsOnlyTheAddressAndNeedsBothAnImageChoiceAndConfirmation() {
        RuntimeEnvironment.setFontScale(2f)
        tracking.hostedOrigins["work"] = HOSTED_SERVICE
        start(sample = false); open("Nothing tracked")
        button("Image service").performScrollTo().performClick()
        address.assertTextContains("https://")
        choice.assertIsOff().assertIsNotEnabled()
        button("Connect").assertIsNotEnabled()
        button("Use Spoke").performScrollTo().assertIsDisplayed().assertHeightIsAtLeast(48.dp).performClick()
        address.assertTextContains(HOSTED_SERVICE)
        choice.performScrollTo().assertIsDisplayed().assertIsOff().performClick().assertIsOn()
        rule.onNodeWithText("random ID", substring = true).performScrollTo().assertIsDisplayed()
            .assert(hasText("load times", substring = true) and hasText("client type such as phone or proxy", substring = true)
                and hasText("network address", substring = true) and hasText("365 days", substring = true)
                and hasText("Cloudflare may keep recovery copies for up to 7 extra days", substring = true))
        button("Cancel").performScrollTo().performClick()
        assertTrue(asked("configure").isEmpty())
        button("Image service").assert(hasText("Not set up")).performClick()
        button("Use Spoke").performScrollTo().performClick()
        choice.performScrollTo().assertIsOff().performClick()
        assertTrue(asked("configure").isEmpty())
        button("Connect").performScrollTo().assertIsDisplayed().performClick()
        assertEquals(Json.parseToJsonElement("""{"op":"tracking","accountId":"work","action":"configure",
            "origin":"$HOSTED_SERVICE","pixel":true,"receipt":false,"spokeFooter":true,"confirmed":true}"""), asked("configure").single())
        switch("Track image loads").assertIsOn()
        switch("Request read receipts").assertIsOff()
        assertTrue(asked("refresh").isEmpty() && asked("revoke").isEmpty())
        assertTrue(fake.operations("openActivity").none { it["refresh"] == JsonPrimitive(true) })
    }

    @Test fun switchingToSpokeKeepsReceiptsAndRevokesOldImagesAtTheirOriginalService() {
        tracking.hostedOrigins["work"] = HOSTED_SERVICE
        tracking.connect("work", receipt = true)
        val old = tracking.image("a", "Proofs")
        tracking.images["work"] = listOf(old)
        start(sample = false); open("Image loads and read receipts"); tap("Image service")
        choice.assertIsOn()
        button("Use Spoke").performClick()
        choice.assertIsOff()
        address.assertTextContains(HOSTED_SERVICE)
        assertTrue(asked("configure").isEmpty())
        button("Save").performScrollTo().performClick()
        assertEquals(FakeTracking.Saved(HOSTED_SERVICE, receipt = true), tracking.defaults["work"])
        switch("Track image loads").assertIsOff()
        switch("Request read receipts").assertIsOn()
        reach("Stop tracking"); tap("Stop tracking"); confirm("Stop tracking")
        assertEquals(JsonPrimitive(old.origin), asked("revoke").single()["origin"])
        assertTrue(asked("refresh").isEmpty())
    }

    @Test fun trackingChosenForAnAddressDoesNotCarryOverToAnother() {
        start(sample = false); open("Nothing tracked"); tap("Image service")
        address.performTextInput("images.example.org")
        choice.performScrollTo().performClick().assertIsOn()
        address.performTextReplacement("https://other.example.com")
        choice.assertIsOff()
        address.performTextReplacement("https://images.example.org")
        choice.assertIsOn()
        assertTrue(asked("configure").isEmpty())
        button("Connect").performScrollTo().performClick()
        assertEquals(Json.parseToJsonElement("""{"op":"tracking","accountId":"work","action":"configure",
            "origin":"https://images.example.org","pixel":true,"receipt":false,"spokeFooter":true,"confirmed":true}"""), asked("configure").single())
        switch("Track image loads").assertIsOn()
        switch("Request read receipts").assertIsOff()
        back()
        line("Image loads").assertIsDisplayed()
    }

    @Test fun savedServiceKeepsItsChoiceWhileItsAddressStays() {
        tracking.connect("work", receipt = true)
        start(sample = false); open("Image loads and read receipts"); tap("Image service")
        choice.assertIsOn()
        rule.onNodeWithText("A changed address starts with tracking off", substring = true).assertExists()
        address.performTextReplacement("https://other.example.com")
        choice.assertIsOff()
        // Nothing was lost by trying another address.
        address.performTextReplacement("https://images.example.org")
        choice.assertIsOn()
        button("Save").performScrollTo().performClick()
        assertEquals(Json.parseToJsonElement("""{"op":"tracking","accountId":"work","action":"configure",
            "origin":"https://images.example.org","pixel":true,"receipt":true,"spokeFooter":true,"confirmed":true}"""), asked("configure").single())
        switch("Track image loads").assertIsOn()
    }

    @Test fun changedAddressStartsWithTrackingOffAndKeepsReceipts() {
        tracking.connect("work", receipt = true)
        start(sample = false); open("Image loads and read receipts"); tap("Image service")
        address.performTextReplacement("https://other.example.com")
        button("Save").performScrollTo().performClick()
        assertEquals(Json.parseToJsonElement("""{"op":"tracking","accountId":"work","action":"configure",
            "origin":"https://other.example.com","pixel":false,"receipt":true,"spokeFooter":true,"confirmed":true}"""), asked("configure").single())
        button("Image service").assert(hasText("other.example.com"))
        switch("Request read receipts").assertIsOn()
        switch("Track image loads").assertIsOff().performClick().assertIsOn()
        assertEquals(FakeTracking.Saved("https://other.example.com", pixel = true, receipt = true), tracking.defaults["work"])
    }

    @Test fun cancelledChangeKeepsTheSettingsFromBefore() {
        tracking.connect("work", pixel = false, receipt = true)
        start(sample = false); open("Read receipts"); tap("Image service")
        // A saved service that tracks nothing stays that way.
        choice.assertIsOff()
        address.performTextReplacement("https://other.example.com")
        choice.performScrollTo().performClick().assertIsOn()
        button("Cancel").performScrollTo().performClick()
        assertTrue(asked("configure").isEmpty())
        assertEquals(FakeTracking.Saved("https://images.example.org", receipt = true), tracking.defaults["work"])
        button("Image service").assert(hasText("images.example.org"))
        switch("Track image loads").assertIsOff()
        switch("Request read receipts").assertIsOn()
    }

    @Test fun refusedAddressIsExplainedWhereItIsTyped() {
        start(sample = false); open("Nothing tracked"); tap("Image service")
        address.performTextReplacement("http://images.example.org")
        button("Connect").performScrollTo().performClick()
        shown("Enter an HTTPS address without a path")
        address.assertTextContains("http://images.example.org")
        button("Cancel").performScrollTo().performClick()
        gone("Enter an HTTPS address")
        button("Image service").assert(hasText("Not set up"))
    }

    @Test fun disconnectingAsksFirstAndKeepsReceipts() {
        tracking.connect("work", receipt = true)
        start(sample = false); open("Image loads and read receipts"); tap("Image service")
        button("Disconnect").performScrollTo().performClick()
        shown("Disconnect images.example.org?")
        shown("Images in mail you already sent stay active until they expire.")
        assertTrue(asked("configure").isEmpty())
        confirm("Disconnect")
        assertEquals(JsonNull, asked("configure").single()["origin"])
        button("Image service").assert(hasText("Not set up"))
        switch("Request read receipts").assertIsOn()
    }

    @Test fun messageAsksForWhatTheComposerShows() {
        tracking.connect("work")
        start(); write()
        shown("From alex@northwind.example")
        shown("Simulates image loads")
        gone("Requests a read receipt")
        touch("More"); gone("Simulate image loads"); tap("Request read receipt")
        shown("Requests a read receipt")
        touch("Do not simulate image loads")
        gone("Simulates image loads")
        tap("Send")
        assertEquals(FakeTracking.Saved("https://images.example.org", receipt = true), tracking.queued.values.single())
        shown("Queued")
        tap("Undo send")
        shown("Requests a read receipt"); gone("Simulates image loads")
        input("Message").assertTextContains("Are these final?", substring = true)
        touch("More"); tap("Simulate image loads")
        shown("Simulates image loads")
    }

    @Test fun messageCanAskForAnImageThatItsMailboxLeavesOut() {
        tracking.connect("work", pixel = false)
        start(); write()
        gone("Simulates image loads")
        touch("More"); tap("Simulate image loads")
        shown("Simulates image loads")
        tap("Send")
        assertEquals(FakeTracking.Saved("https://images.example.org", pixel = true), tracking.queued.values.single())
        // Only this message asked for it.
        assertEquals(FakeTracking.Saved("https://images.example.org"), tracking.defaults["work"])
    }

    @Test fun choiceThatIsNotStoredKeepsTheMessageOpen() {
        tracking.connect("work")
        start(); write()
        tracking.failures["choose"] = "storage"
        tap("Send")
        shown("Not sent. Delivery options not saved.")
        assertTrue(fake.outbox.isEmpty())
        input("Message").assertTextContains("Are these final?", substring = true)
        touch("Do not simulate image loads")
        touch("Save and close")
        rule.onNodeWithText("Delivery options not saved").assertIsDisplayed()
        tap("Keep editing")
        tracking.failures.clear()
        tap("Try again")
        rule.onNodeWithText("Try again").assertDoesNotExist()
        touch("Save and close")
        rule.onNode(hasText("Inbox") and isHeading()).assertIsDisplayed()
        assertEquals(FakeTracking.Choice(), tracking.choices.values.single())
    }

    @Test fun historyChangesOnRequestOnlyAndKeepsAResultThatCouldNotBeChecked() {
        tracking.connect("work"); tracking.images["work"] = listOf(tracking.image("a", "Proofs"))
        tracking.service = { throw MailError("offline") }
        start(sample = false); open()
        shown("A load does not prove that someone read the message.")
        reach("Check now")
        shown("Proofs"); shown("No image load recorded")
        assertTrue(asked("refresh").isEmpty())
        tap("Check now")
        reach("Retry check")
        shown("This result may be out of date. The image service did not answer.")
        shown("No image load recorded")
        tracking.service = { it.copy(firstLoadAt = NOW - 60) }
        tap("Retry check")
        shown("Images loaded. First request"); gone("out of date"); gone("No image load recorded")
        assertEquals(2, asked("refresh").size)

        tap("Stop tracking")
        shown("The service is asked to delete the image.")
        assertTrue(asked("revoke").isEmpty())
        confirm("Stop tracking")
        shown("Tracking stopped"); gone("Images loaded"); gone("Check now")
    }

    @Test fun anUnopenedGroupShowsItsAudienceAndWarnsThatStoppingAffectsEveryone() {
        tracking.connect("work")
        val decoder = Json { ignoreUnknownKeys = true }
        val shared = decoder.decodeFromString<TrackedImage>(
            """{"eventId":"a","subject":"Proofs","origin":"https://images.example.org","createdAt":${NOW - 60},
                "expiresAt":${NOW + 3600},"state":"active","recipientCount":3,"recipient":"private@paper.example"}""")
        tracking.images["work"] = listOf(shared)
        tracking.service = { it.copy(firstLoadAt = NOW - 5) }
        start(sample = false); open()
        gone("Spoke loads no remote images")
        val group = "Shared by 3 recipients"
        reach(group)
        shown("No image load recorded")
        gone("private@paper.example")
        button("Check now").assert(hasStateDescription(group)).performClick()
        shown("Images loaded. First request")
        gone("private@paper.example")
        assertEquals(setOf("op", "accountId", "action", "eventId", "origin"), asked("refresh").single().keys)
        button("Stop tracking").assert(hasStateDescription(group)).performClick()
        val dialog = hasAnyAncestor(isDialog())
        rule.onNode(dialog and hasText("Stop tracking for everyone?")).assertIsDisplayed()
        rule.onNode(dialog and hasText(group)).assertIsDisplayed()
        gone("private@paper.example")
        assertTrue(asked("revoke").isEmpty())
        rule.onNode(dialog and hasText("Stop tracking") and hasClickAction()).assert(hasStateDescription(group)).performClick()
        shown("Tracking stopped")
        shown(group)
        gone("private@paper.example")
        val request = asked("revoke").single()
        assertEquals(setOf("op", "accountId", "action", "eventId", "origin"), request.keys)
        assertEquals(JsonPrimitive("a"), request["eventId"])
    }

    @Test fun identicalSubjectsShowWhichCopyWillBeCheckedOrStopped() {
        tracking.connect("work")
        tracking.images["work"] = listOf(
            tracking.image("a", "Proofs").copy(recipient = "jo@paper.example", recipientCount = 1),
            tracking.image("b", "Proofs").copy(recipient = "maya@paper.example"),
            tracking.image("c", "Group message"),
        )
        tracking.service = { it.copy(firstLoadAt = NOW - 60) }
        start(sample = false); open()
        val first = "Copy for jo@paper.example"
        val second = "Copy for maya@paper.example"
        fun action(name: String, copy: String) = rule.onNode(hasText(name) and hasStateDescription(copy) and hasClickAction())
        reach(first); shown(first)
        reach(second); shown(second)
        action("Check now", second).performScrollTo().performClick()
        assertEquals(JsonPrimitive("b"), asked("refresh").single()["eventId"])
        rule.onNode(hasText(second) and hasText("Images loaded", substring = true)).assertIsDisplayed()
        reach(first)
        action("Stop tracking", first).performScrollTo().performClick()
        rule.onNode(hasAnyAncestor(isDialog()) and hasText(first)).assertIsDisplayed()
        rule.onNode(hasAnyAncestor(isDialog()) and hasText("The service is asked", substring = true)).assertIsDisplayed()
        assertTrue(asked("revoke").isEmpty())
        confirm("Stop tracking")
        assertEquals(JsonPrimitive("a"), asked("revoke").single()["eventId"])
        rule.onNode(hasText(first) and hasText("Tracking stopped")).assertIsDisplayed()
        reach("Group message")
        rule.onNode(hasText("Group message") and !hasText("Copy for", substring = true) and
            !hasText("Shared by", substring = true)).assertIsDisplayed()
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun stopConfirmationIdentifiesTheChosenCopyOnTheFinalActionAtDoubleTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        tracking.connect("work")
        val may = "may@paper.example"
        val lee = "lee@paper.example"
        tracking.images["work"] = listOf(
            tracking.image("a", "Proofs").copy(recipient = may),
            tracking.image("b", "Proofs").copy(recipient = lee),
        )
        start(sample = false); open()
        val dialog = hasAnyAncestor(isDialog())
        for (address in listOf(may, lee)) {
            val copy = "Copy for $address"
            reach(copy)
            rule.onNode(hasStateDescription(copy) and hasText("Stop tracking")).performScrollTo().performClick()
            val stop = rule.onNode(dialog and hasClickAction() and hasText("Stop tracking"))
            stop.assertIsDisplayed().assertIsEnabled().assert(hasStateDescription(copy))
            rule.onAllNodes(dialog and hasStateDescription(copy)).assertCountEquals(1)
            rule.onNode(dialog and hasText(copy)).assertIsDisplayed()
                .assert(SemanticsMatcher.keyIsDefined(SemanticsProperties.HideFromAccessibility))
            rule.onNode(dialog and hasText("This cannot be undone.", substring = true)).performScrollTo().assertIsDisplayed()
            assertTrue(asked("revoke").isEmpty())
            if (address == may) tap("Cancel") else stop.performClick()
        }
        val request = asked("revoke").single()
        assertEquals(JsonPrimitive("b"), request["eventId"])
        assertFalse(request.toString().contains("@"))
    }

    private fun reloadHistory(images: List<TrackedImage>) {
        activity.onActivity {
            val vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
            tracking.images["work"] = images
            vm.tracking.of(vm.account("work")!!).load()
        }
        rule.waitForIdle()
    }

    @Test fun confirmedStopFollowsTheLastCopyOntoTheNextPageAfterANewSend() {
        tracking.connect("work")
        val image = tracking.image("target", "Proofs", sent = NOW - 100).copy(recipient = "may@paper.example")
        val history = List(99) { tracking.image("i$it", sent = NOW - it - 1) } + image
        tracking.images["work"] = history
        start(sample = false); open()
        val copy = "Copy for may@paper.example"
        reach(copy)
        val action = hasStateDescription(copy) and hasText("Stop tracking")
        rule.onNode(action).performScrollTo().performClick()
        val dialog = rule.onNode(hasAnyAncestor(isDialog()) and action)
        dialog.assertIsDisplayed()
        val new = tracking.image("new", "Proofs", sent = NOW).copy(recipient = "lee@paper.example")
        reloadHistory(listOf(new) + history)
        assertTrue(asked("revoke").isEmpty())
        dialog.assertIsDisplayed().performClick()
        assertEquals(JsonPrimitive("target"), asked("revoke").single()["eventId"])
        assertEquals(new, tracking.images.getValue("work").first())
        rule.onNode(hasText("Tracking stopped") and hasText(copy)).assertIsDisplayed()
    }

    @Test fun confirmedStopStaysWithTheSameCopyWhenItBecomesActiveAndRecordsALoad() {
        tracking.connect("work")
        val image = tracking.image("a", "Proofs", ImageState.reserved).copy(recipient = "may@paper.example")
        val other = tracking.image("b", "Proofs").copy(recipient = "lee@paper.example")
        tracking.images["work"] = listOf(image, other)
        start(sample = false); open()
        val copy = hasStateDescription("Copy for may@paper.example")
        reach("Image registered")
        rule.onNode(copy and hasText("Stop tracking")).performScrollTo().performClick()
        shown("If the message has not been sent yet")
        reloadHistory(listOf(image.copy(state = ImageState.active, firstLoadAt = NOW - 5), other))
        shown("A load recorded here is deleted too.")
        assertTrue(asked("revoke").isEmpty())
        rule.onNode(hasAnyAncestor(isDialog()) and copy and hasText("Stop tracking")).performClick()
        assertEquals(JsonPrimitive("a"), asked("revoke").single()["eventId"])
        rule.onNode(hasText("Tracking stopped") and hasText("Copy for may@paper.example")).assertIsDisplayed()
        assertEquals(other, tracking.images.getValue("work").last())
    }

    @Test fun aCapturedCheckCannotFollowANewLoadOnTheSameCopy() {
        tracking.connect("work")
        val image = tracking.image("a", "Proofs")
        tracking.images["work"] = listOf(image)
        start(sample = false); open()
        reach("Check now")
        val stale = button("Check now").fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        reloadHistory(listOf(image.copy(firstLoadAt = NOW - 1)))
        shown("Images loaded")
        activity.onActivity { stale() }
        rule.waitForIdle()
        assertTrue(asked("refresh").isEmpty())
        tap("Check now")
        assertEquals(JsonPrimitive("a"), asked("refresh").single()["eventId"])
    }

    @Test fun replacingTheTargetClosesTheOpenConfirmationWithoutRevoking() {
        tracking.connect("work")
        val image = tracking.image("a", "Proofs").copy(recipient = "may@paper.example")
        tracking.images["work"] = listOf(image)
        start(sample = false); open()
        reach("Stop tracking")
        tap("Stop tracking")
        val confirm = rule.onNode(hasAnyAncestor(isDialog()) and hasStateDescription("Copy for may@paper.example"))
            .assertIsDisplayed().fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        reloadHistory(listOf(image.copy(recipient = "lee@paper.example")))
        rule.onNode(isDialog()).assertDoesNotExist()
        button("Stop tracking").assert(hasStateDescription("Copy for lee@paper.example"))
        gone("Couldn’t stop tracking")
        activity.onActivity { confirm() }
        rule.waitForIdle()
        assertTrue(asked("revoke").isEmpty())
        shown("Couldn’t stop tracking for this message.")
        tap("Dismiss")
        gone("Couldn’t stop tracking")
        button("Stop tracking").assertIsEnabled()
    }

    @Test fun confirmedStopShowsADismissibleNoticeWhenTheServiceNoLongerHasTheRow() {
        tracking.connect("work")
        val history = List(99) { tracking.image("i$it", sent = NOW - it) }
        val first = tracking.image("target", "Proofs", sent = NOW - 100).copy(recipient = "may@paper.example")
        tracking.images["work"] = history + first
        start(sample = false); open()
        val copy = "Copy for may@paper.example"
        reach(copy)
        val action = hasStateDescription(copy) and hasText("Stop tracking")
        rule.onNode(action).performScrollTo().performClick()
        tracking.images["work"] = history
        rule.onNode(hasAnyAncestor(isDialog()) and action).performClick()
        shown("Couldn’t stop tracking for this message.")
        tap("Dismiss")
        gone("Couldn’t stop tracking")
        assertEquals(JsonPrimitive("target"), asked("revoke").single()["eventId"])
    }

    @Test fun confirmedStopNamesEachFailedCopyAndDismissesOneAtATime() {
        tracking.connect("work")
        val first = tracking.image("a", "Proofs").copy(recipient = "may@paper.example")
        val group = tracking.image("b", "Proofs").copy(recipient = "private@paper.example", recipientCount = 3)
        tracking.images["work"] = listOf(first, group)
        tracking.failures["revoke"] = "unavailable"
        start(sample = false); open()
        fun stop(label: String) {
            reach(label)
            val action = hasStateDescription(label) and hasText("Stop tracking")
            rule.onNode(action).performScrollTo().performClick()
            rule.onNode(hasAnyAncestor(isDialog()) and action).performClick()
        }
        val copy = "Copy for may@paper.example"
        val shared = "Shared by 3 recipients"
        stop(copy)
        stop(shared)
        val notice = hasText("Couldn’t stop tracking", substring = true)
        rule.onNode(notice and hasText(copy, substring = true) and hasText("1 more", substring = true)).assertIsDisplayed()
        val oldDismiss = button("Dismiss").fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        tap("Dismiss")
        activity.onActivity { oldDismiss() }
        rule.onNode(notice and hasText(shared, substring = true)).assertIsDisplayed()
        gone("1 more"); gone("private@paper.example")
        tap("Dismiss")
        gone("Couldn’t stop tracking")
        assertEquals(2, asked("revoke").size)

        val hidden = tracking.image("c", "Next edition").copy(recipient = "hidden@paper.example", recipientCount = -1)
        reloadHistory(listOf(hidden))
        reach("Stop tracking"); tap("Stop tracking"); confirm("Stop tracking")
        rule.onNode(notice and hasText("Next edition")).assertIsDisplayed()
        gone("hidden@paper.example")
        tap("Dismiss")
        gone("Couldn’t stop tracking")
    }

    @Test fun confirmedStopIsQuietAfterCancellationOrWhenAnotherWindowAlreadyStoppedIt() {
        tracking.connect("work")
        val image = tracking.image("a", "Proofs")
        tracking.images["work"] = listOf(image)
        start(sample = false); open()
        reach("Stop tracking")
        tap("Stop tracking"); tap("Cancel")
        assertTrue(asked("revoke").isEmpty())
        gone("Couldn’t stop tracking")
        tap("Stop tracking")
        tracking.images["work"] = listOf(image.copy(state = ImageState.revoked))
        confirm("Stop tracking")
        shown("Tracking stopped")
        gone("Couldn’t stop tracking")
    }

    @Test fun stopTrackingNeverInfersACopyFromTheSubjectOrAnUnsafeRecipient() {
        tracking.connect("work")
        start(sample = false); settings()
        val dialog = hasAnyAncestor(isDialog())
        val noRecipient = SemanticsMatcher.keyNotDefined(SemanticsProperties.StateDescription)
        val addresses = listOf(null, "", "may@paper.example, lee@paper.example", "May <may@paper.example>",
            "may@paper.example\nBcc: lee@paper.example", "may@paper.example\u202E", "may@" + "a".repeat(400))
        for ((index, address) in addresses.withIndex()) {
            tracking.images["work"] = listOf(tracking.image("group-$index", "Proofs for lee@paper.example").copy(recipient = address))
            line("Image loads").performClick()
            reach("Stop tracking")
            gone("Copy for")
            button("Stop tracking").assert(noRecipient).performClick()
            rule.onNode(dialog and hasText("Stop tracking") and hasClickAction()).assert(noRecipient)
            rule.onNode(dialog and hasText("@", substring = true)).assertDoesNotExist()
            tap("Cancel")
            back()
        }
        assertTrue(asked("revoke").isEmpty())
    }

    @Test fun retriesSayWhichActionAndCopyTheyAffectEvenAfterReordering() {
        tracking.connect("work")
        val may = tracking.image("a", "Proofs").copy(recipient = "may@paper.example")
        val lee = tracking.image("b", "Proofs").copy(recipient = "lee@paper.example")
        tracking.images["work"] = listOf(may, lee)
        tracking.service = { throw MailError("offline") }
        start(sample = false); open()
        fun action(name: String, image: TrackedImage) {
            val copy = "Copy for ${image.recipient}"
            reach(copy)
            rule.onNode(hasText(name) and hasStateDescription(copy) and hasClickAction()).performScrollTo().assertIsEnabled().performClick()
        }
        action("Check now", may)
        action("Stop tracking", lee)
        tracking.images["work"] = listOf(lee, may)
        confirm("Stop tracking")
        reach("Deletion not confirmed")
        tracking.service = { it.copy(firstLoadAt = NOW - 60) }
        action("Retry check", may)
        assertEquals(listOf("a", "a"), asked("refresh").map { it.getValue("eventId").jsonPrimitive.content })
        assertEquals(1, asked("revoke").size)
        action("Retry deletion", lee)
        assertEquals(listOf("b", "b"), asked("revoke").map { it.getValue("eventId").jsonPrimitive.content })
        assertEquals(2, asked("refresh").size)
        reach("Tracking stopped")
        rule.onNode(hasText("Tracking stopped") and hasText("Copy for lee@paper.example")).assertIsDisplayed()
        reach("Copy for may@paper.example")
        rule.onNode(hasText("Images loaded", substring = true) and hasText("Copy for may@paper.example")).assertIsDisplayed()
    }

    @Test fun aCapturedDeleteRetryCannotFollowAReplacedCopy() {
        tracking.connect("work")
        val image = tracking.image("a", "Proofs", ImageState.removing).copy(recipient = "may@paper.example")
        tracking.images["work"] = listOf(image)
        start(sample = false); open()
        reach("Retry deletion")
        var current = button("Retry deletion").assert(hasStateDescription("Copy for may@paper.example"))
        for ((replacement, label) in listOf(
            image.copy(recipient = "lee@paper.example") to "Copy for lee@paper.example",
            image.copy(recipient = null, recipientCount = 2) to "Shared by 2 recipients",
            image.copy(recipient = null, recipientCount = 3) to "Shared by 3 recipients",
        )) {
            val stale = current.fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
            reloadHistory(listOf(replacement))
            current = button("Retry deletion").assert(hasStateDescription(label))
            activity.onActivity { stale() }
            rule.waitForIdle()
            assertTrue(asked("revoke").isEmpty())
        }
        current.performClick()
        shown("Tracking stopped")
        assertEquals(1, asked("revoke").size)
    }

    @Test fun unconfirmedStopSaysSoAndIsRepeatedWithoutAskingAgain() {
        tracking.connect("work"); tracking.images["work"] = listOf(tracking.image("a", "Proofs"))
        tracking.service = { throw MailError("offline") }
        start(sample = false); open()
        reach("Stop tracking"); tap("Stop tracking"); confirm("Stop tracking")
        reach("Retry deletion")
        shown("Deletion not confirmed"); shown("The image service did not answer."); gone("Check now")
        tracking.service = { it }
        tap("Retry deletion")
        shown("Tracking stopped")
        assertEquals(2, asked("revoke").size)
    }

    @Test fun imageOfAMessageThatMayNotBeSentCanOnlyBeStopped() {
        tracking.connect("work"); tracking.images["work"] = listOf(tracking.image("a", "Proofs", ImageState.reserved))
        start(sample = false); open()
        reach("Stop tracking")
        shown("Image registered"); gone("Check now")
        tap("Stop tracking")
        shown("If the message has not been sent yet, it goes out without an image.")
        tap("Cancel")
        assertTrue(asked("revoke").isEmpty())
    }

    @Test fun everyStateIsNamed() {
        tracking.connect("work")
        tracking.images["work"] = ImageState.entries.map { tracking.image(it.name, it.name, it, load = if (it == ImageState.missing) NOW - 60 else null) }
        start(sample = false); open()
        val list = rule.onNode(hasScrollToIndexAction())
        for ((state, label) in mapOf("active" to "No image load recorded", "reserved" to "Image registered", "unavailable" to "Image omitted",
            "missing" to "Image not found", "removing" to "Deletion not confirmed", "revoked" to "Tracking stopped")) {
            list.performScrollToNode(hasText(state) and hasText(label))
            // A load from before stays in view after the service lost the image.
            rule.onNode(hasText(state) and hasText(label)).assert(hasText("Images loaded.", substring = true).let { if (state == "missing") it else it.not() })
        }
    }

    @Test fun longHistoryOffersMore() {
        tracking.connect("work")
        tracking.images["work"] = List(101) { tracking.image("i$it", "Message $it", sent = NOW - it) }
        start(sample = false); open()
        reach("Load more"); tap("Load more")
        reach("Message 100")
        gone("Load more")
    }

    @Test fun removingAnAccountMentionsItsActiveImages() {
        tracking.connect("work"); tracking.images["work"] = listOf(tracking.image("a", "Proofs"))
        start(sample = false); settings()
        rule.onAllNodesWithText("Remove account")[0].performScrollTo().performClick()
        shown("Remove alex@northwind.example?")
        shown("Sent messages still have active tracked images.")
        tap("Cancel")
        rule.onAllNodesWithText("Remove account")[1].performScrollTo().performClick()
        shown("Remove alex@harbor.example?")
        gone("active tracked images")
    }

    @Test fun trackingStaysUsableAtTheLargestTextSize() {
        RuntimeEnvironment.setFontScale(2f)
        tracking.connect("work", receipt = true); tracking.images["work"] = listOf(tracking.image("a", "Proofs for the second print run"))
        start(sample = false); open("Image loads and read receipts"); check("page")
        shown("New messages from alex@northwind.example")
        reach("Check now"); check("history")
        reach("Image service"); tap("Image service"); check("service")
        button("Save").performScrollTo().assertIsDisplayed()
        button("Cancel").performScrollTo().performClick()
        back(); back()
        touch("Compose"); tap("alex@northwind.example"); check("composer")
        shown("Tracks image loads through images.example.org")
        shown("Requests a read receipt")
    }

    /** Every control is at least 48dp in both directions, unless something cuts it off. */
    private fun check(screen: String) {
        val least = with(rule.density) { 48.dp.toPx() } - 1
        val nodes = rule.onAllNodes(hasClickAction() or hasSetTextAction()).fetchSemanticsNodes()
        assertTrue(nodes.isNotEmpty())
        for (node in nodes) {
            val area = node.touchBoundsInRoot
            val window = generateSequence(node) { it.parent }.last().boundsInRoot
            val cut = area.left <= window.left || area.right >= window.right || area.top <= window.top || area.bottom >= window.bottom ||
                area.height < node.size.height - 1 || area.width < node.size.width - 1
            if (!cut) assertTrue("$screen: ${node.name()} is ${area.width} x ${area.height}", area.width >= least && area.height >= least)
        }
    }
    private fun SemanticsNode.name() = config.getOrNull(SemanticsProperties.Text)?.joinToString() ?: config.getOrNull(SemanticsProperties.ContentDescription)
}
