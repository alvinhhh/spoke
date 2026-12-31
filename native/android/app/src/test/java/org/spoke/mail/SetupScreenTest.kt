package org.spoke.mail

import android.app.Activity
import android.os.Bundle
import android.os.Parcel
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class SetupScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private fun tap(text: String) {
        val node = rule.onNode(hasText(text) and hasClickAction())
        if (text == separate || text == "Edit servers") node.performScrollTo()
        node.performClick()
    }
    private fun input(label: String) = rule.onNode(hasText(label) and hasSetTextAction())
    private fun next() = rule.onNode(hasText("Continue") and hasClickAction())
    private fun connect() = rule.onNode(hasText("Connect") and hasClickAction())
    private val separate = "Use a different password for sending"

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test fun cancelBelongsToOneGooglePromptAndEndsBeforeTheInboxOpens() = runTest {
        val test = testHost()
        val activity = Robolectric.buildActivity(Activity::class.java).get()
        val grant = CompletableDeferred<Grant>()
        test.google.asking = { grant.await() }
        lateinit var vm: Mailbox
        lateinit var queuedCancel: () -> Unit
        var triedDuringOpen = false
        val bridge = object : Bridge by test.fake {
            override fun call(handle: Long, requestId: Long, json: String): String {
                val result = test.fake.call(handle, requestId, json)
                if (vm.openingFirst && !triedDuringOpen) {
                    triedDuringOpen = true
                    queuedCancel()
                }
                return result
            }
        }
        val engine = Engine(bridge, 1, StandardTestDispatcher(testScheduler))
        vm = Mailbox(test, engine, backgroundScope, Settings(sample = false), emptyList()) { fail() }
        vm.signIn(activity, Provider.gmail)
        val firstCancel = vm.cancelSignIn
        firstCancel()
        runCurrent()
        assertNull(vm.signingIn)
        vm.signIn(activity, Provider.gmail)
        queuedCancel = vm.cancelSignIn
        firstCancel()
        runCurrent()
        assertEquals(Provider.gmail, vm.signingIn)
        grant.complete(Grant("work"))
        runCurrent()
        assertTrue(triedDuringOpen)
        assertNull(vm.signingIn)
        assertEquals("work", vm.accounts.single().id)
        assertEquals(1, test.fake.operations("connect").size)
    }

    private fun review() {
        input("Email address").performTextInput(FASTMAIL.email)
        tap("Continue")
    }

    private val refusal = "Enter a complete email address."
    private fun shownRefusal() = rule.onNodeWithText(refusal, useUnmergedTree = true).assertWhole()
    private fun SemanticsNodeInteraction.assertWhole() = assertIsDisplayed().also {
        assertEquals(getUnclippedBoundsInRoot().height.value, getBoundsInRoot().height.value, 1f)
    }

    /** A custom domain asks how to sign in before its servers. */
    private fun chooseServers() =
        rule.onNode(hasText("Use IMAP or POP3") and hasClickAction()).performScrollTo().performClick()

    private fun blankAddressIsRefusedInView() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            next().assertIsNotEnabled()
            input("Email address").assertIsFocused().performImeAction()
            shownRefusal()
            next().assertIsNotEnabled()
            input("Email address").assertIsFocused().assertIsDisplayed()
                .assert(SemanticsMatcher.keyIsDefined(SemanticsProperties.Error))
            input("Email address").performTextInput("s")
            next().assertIsEnabled()
            rule.onNodeWithText(refusal, useUnmergedTree = true).assertDoesNotExist()
            input("Email address").performTextReplacement("    ")
            next().assertIsNotEnabled()
            rule.onNodeWithText(refusal, useUnmergedTree = true).assertDoesNotExist()
            input("Email address").performTextInput("s")
            input("Email address").performImeAction()
            shownRefusal()
            next().assertIsNotEnabled()
            input("Email address").performTextReplacement(FASTMAIL.email)
            next().assertIsEnabled().performScrollTo().performClick()
            input("App password").assertExists()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    @Test fun blankAddressIsRefusedOnItsFocusedFieldUntilItChanges() = blankAddressIsRefusedInView()

    @Test fun editMailAddressKeepsTheFormOnlyForTheSameAccount() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            input("Email address").performTextInput("ada@stduio.example")
            input("Email address").performImeAction()
            chooseServers()
            rule.onNodeWithText("imap.example.com", useUnmergedTree = true).assertIsDisplayed()
            next().assertIsNotEnabled()
            input("Incoming server").performTextInput("imap.stduio.example")
            tap("Edit")
            input("Email address").assertIsFocused().performImeAction()
            chooseServers()
            rule.onNodeWithText("imap.stduio.example").assertExists()
            tap("ada@stduio.example")
            input("Email address").performTextReplacement("ada@studio.example")
            input("Email address").performImeAction()
            chooseServers()
            rule.onNodeWithText("ada@studio.example").assertIsDisplayed()
            rule.onNodeWithText("imap.stduio.example").assertDoesNotExist()
            input("Incoming server").assertIsFocused()
            input("Outgoing server").performClick()
            rule.onNodeWithText("smtp.example.com", useUnmergedTree = true).assertIsDisplayed()
            next().assertIsNotEnabled()
        }
    }

    @Config(qualifiers = "w320dp-h400dp-420dpi")
    @Test fun nextRevealsInvalidServerDetailsAndKeepsTypedValuesThroughRetry() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            input("Email address").performTextInput("ada@studio.example")
            input("Email address").performImeAction()
            chooseServers()
            input("Incoming server").performTextInput("imap.studio.example")
            input("Incoming server").performImeAction()
            input("Outgoing server").assertIsFocused().performTextInput("smtp.studio.example")
            fun toggleDetails() = rule.onNode(hasText("Ports and security") and hasClickAction())
                .performScrollTo().performClick()
            toggleDetails()
            input("Incoming port").performScrollTo().performTextReplacement("65536")
            input("Incoming user name").performScrollTo().performTextReplacement("ada")
            input("Outgoing port").performScrollTo().performTextReplacement("2525")
            input("Outgoing user name").performScrollTo().performTextClearance()
            toggleDetails()
            next().assertIsNotEnabled()
            input("Outgoing server").performScrollTo().performClick().performImeAction()
            input("Incoming port").assertIsFocused().assertIsDisplayed().assertTextContains("65536")
                .assert(SemanticsMatcher.keyIsDefined(SemanticsProperties.Error))
                .performTextReplacement("1993")
            input("Incoming port").performImeAction()
            input("Incoming user name").assertIsFocused().assertTextContains("ada").performImeAction()
            input("Outgoing server").assertIsFocused().assertTextContains("smtp.studio.example").performImeAction()
            input("Outgoing port").assertIsFocused().assertTextContains("2525").performImeAction()
            input("Outgoing user name").assertIsFocused()
            next().assertIsNotEnabled()
            toggleDetails()
            input("Outgoing server").performScrollTo().performClick().performImeAction()
            input("Outgoing user name").assertIsFocused().assertIsDisplayed().performTextInput("sender")
            input("Outgoing user name").performImeAction()
            rule.onNodeWithText("imap.studio.example").assertExists()
            rule.onNodeWithText("IMAP, port 1993, TLS").assertExists()
            rule.onNodeWithText("SMTP, port 2525, TLS").assertExists()
            rule.onNodeWithText("User name ada").assertExists()
            rule.onNodeWithText("User name sender").assertExists()
            input("App password").assertIsFocused()
            connect().assertIsNotEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    @Test fun keyboardMovesThroughTheServerFieldsAndStopsBeforeSignIn() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            input("Email address").performTextInput("ada@studio.example")
            input("Email address").performImeAction()
            chooseServers()
            rule.onNodeWithText("ada@studio.example").assertIsDisplayed()
            input("Incoming server").assertIsFocused().performImeAction()
            input("Outgoing server").assertIsFocused().performImeAction()
            input("Incoming server").assertIsFocused().performTextInput("imap.studio.example")
            input("Incoming server").performImeAction()
            input("Outgoing server").assertIsFocused().performImeAction()
            next().assertIsNotEnabled()
            input("Outgoing server").performTextInput("smtp.studio.example")
            input("Outgoing server").performImeAction()
            rule.onNodeWithText("imap.studio.example").assertIsDisplayed()
            rule.onNodeWithText("smtp.studio.example").assertIsDisplayed()
            input("App password").assertIsDisplayed().assertIsFocused()
            connect().assertIsNotEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    @Test fun invalidServerNamesAreExplainedOnTheirOwnFieldAndStopReview() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            input("Email address").performTextInput("ada@studio.example")
            input("Email address").performImeAction()
            chooseServers()
            fun issue(protocol: String) =
                rule.onNodeWithText("Enter a full server name, such as $protocol.example.com.", useUnmergedTree = true)
            fun refused(direction: String, protocol: String) {
                input("$direction server").assertIsFocused().assert(SemanticsMatcher.keyIsDefined(SemanticsProperties.Error))
                issue(protocol).assertIsDisplayed()
                next().assertIsNotEnabled()
                input("App password").assertDoesNotExist()
            }
            // A name that is still being typed is left alone until Enter or another field.
            input("Incoming server").performTextInput("imap")
            issue("imap").assertDoesNotExist()
            input("Incoming server").performImeAction()
            refused("Incoming", "imap")
            input("Incoming server").performTextReplacement("imap.studio")
            issue("imap").assertDoesNotExist()
            input("Incoming server").performTextReplacement("imap.")
            input("Outgoing server").performClick()
            issue("imap").assertIsDisplayed()
            input("Outgoing server").performTextInput("not a host")
            refused("Outgoing", "smtp")
            input("Outgoing server").performImeAction()
            refused("Outgoing", "smtp")
            // With both names wrong, a valid outgoing one leads back to the incoming one.
            input("Outgoing server").performTextReplacement("smtp.studio.example")
            issue("smtp").assertDoesNotExist()
            input("Outgoing server").performImeAction()
            refused("Incoming", "imap")
            input("Incoming server").performTextReplacement("imap.gmail.com")
            input("Incoming server").performImeAction()
            rule.onNodeWithText("This server requires Google or Microsoft sign-in.", useUnmergedTree = true).assertIsDisplayed()
            input("Incoming server").assertIsFocused().performTextReplacement("imap.studio.example")
            next().assertIsEnabled()
            input("Incoming server").performImeAction()
            input("Outgoing server").assertIsFocused().performImeAction()
            input("App password").assertIsFocused()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    @Test fun switchingTheProtocolFocusesItsServer() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            input("Email address").performTextInput("ada@studio.example")
            input("Email address").performImeAction()
            chooseServers()
            fun choose(protocol: String) {
                tap("Incoming protocol")
                rule.onNode(hasText(protocol) and isSelectable()).performClick()
                rule.waitForIdle()
            }
            input("Incoming server").performTextInput("imap.studio.example")
            input("Outgoing server").performClick().assertIsFocused()
            choose("POP3")
            input("Incoming server").assertIsFocused().performTextInput("pop.studio.example")
            choose("IMAP")
            input("Incoming server").assertIsFocused().assertTextContains("imap.studio.example")
            choose("POP3")
            input("Incoming server").assertIsFocused().assertTextContains("pop.studio.example")
        }
    }

    @Test fun lookedUpServersLeaveThePasswordFocusedWhenEverythingFits() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            input("Email address").performTextInput(FASTMAIL.email)
            input("Email address").performImeAction()
            rule.onNodeWithText(FASTMAIL.incomingHost).assertIsDisplayed()
            input("App password").assertIsDisplayed().assertIsFocused()
        }
    }

    @Config(qualifiers = "w320dp-h400dp-420dpi")
    @Test fun lookedUpServersStayInViewInASmallWindow() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            review()
            rule.onNodeWithText(FASTMAIL.incomingHost).assertIsDisplayed()
            input("App password").assertIsNotFocused()
        }
    }

    @Test fun serverHelpStaysInPlaceForManualSetupAndStaysOffPresets() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            val help = rule.onNodeWithText("Ask your email provider for the server names, ports, and encryption settings.")
            input("Email address").performTextInput("ada@studio.example")
            input("Email address").performImeAction()
            chooseServers()
            val incoming = input("Incoming server").assertIsFocused()
            val top = incoming.getUnclippedBoundsInRoot().top
            assertTrue(help.assertWhole().getBoundsInRoot().bottom <= top)
            incoming.performTextInput("imap.studio.example")
            help.assertWhole()
            incoming.performImeAction()
            input("Outgoing server").assertIsFocused().performTextInput("smtp.studio.example")
            help.assertWhole()
            assertEquals(top, incoming.getUnclippedBoundsInRoot().top)
            next().assertIsEnabled()
            assertEquals(1, host.fake.operations("mailSettings").size)

            tap("Edit")
            input("Email address").performTextReplacement(FASTMAIL.email)
            input("Email address").performImeAction()
            help.assertDoesNotExist()
            tap("Edit servers")
            incoming.assertTextContains(FASTMAIL.incomingHost).performTextClearance()
            input("Outgoing server").performScrollTo().performTextClearance()
            help.assertDoesNotExist()
            next().assertIsNotEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    @Test fun manualSetupKeepsServerDetailsAcrossDisclosureAndReview() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            input("Email address").performTextInput("ada@studio.example")
            input("Email address").performImeAction()
            chooseServers()
            rule.onNodeWithText("Mail servers").assertIsDisplayed()
            input("Incoming port").assertDoesNotExist()
            input("Outgoing user name").assertDoesNotExist()
            input("Incoming server").performTextInput("imap.studio.example")
            input("Incoming server").performImeAction()
            input("Outgoing server").assertIsFocused().performTextInput("smtp.studio.example")
            next().assertIsEnabled()
            fun details() = rule.onNode(hasText("Ports and security") and hasClickAction()).performScrollTo()
            details().assertHeightIsAtLeast(48.dp)
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "Collapsed"))
                .assertTextContains("IMAP 993 · TLS\nSMTP 465 · TLS").performClick()
            input("Incoming port").performScrollTo().performTextReplacement("0")
            details().assert(SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "Expanded")).performClick()
            details().assertTextContains("IMAP invalid port · TLS\nSMTP 465 · TLS")
            rule.onNodeWithText("Open Ports and security to check ports and user names.").performScrollTo().assertIsDisplayed()
            next().assertIsNotEnabled()
            details().performClick()
            input("Incoming port").performScrollTo().performTextReplacement("1993")
            input("Outgoing port").performScrollTo().performTextReplacement("587")
            input("Outgoing user name").performScrollTo().performTextReplacement("ada")
            details().performClick()
            details().assertTextContains("IMAP 1993 · TLS\nSMTP 587 · STARTTLS")
            next().assertIsEnabled().performClick()
            rule.onNodeWithText("Connect account").assertIsDisplayed()
            rule.onNodeWithText("IMAP, port 1993, TLS").assertExists()
            rule.onNodeWithText("SMTP, port 587, STARTTLS").assertExists()
            rule.onNodeWithText("User name ada").assertExists()
            tap("Edit servers")
            input("Incoming port").assertTextContains("1993")
            input("Outgoing user name").assertTextContains("ada")
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    // About what a phone on its side has left above its keyboard.
    @Config(qualifiers = "w800dp-h180dp-land-420dpi")
    @Test fun blankAddressStaysInViewInAShortWindow() = blankAddressIsRefusedInView()

    @Config(qualifiers = "w320dp-h400dp-420dpi")
    @Test fun blankAddressStaysInViewWithTheLargestText() {
        val original = RuntimeEnvironment.getFontScale()
        RuntimeEnvironment.setFontScale(2f)
        try { blankAddressIsRefusedInView() } finally { RuntimeEnvironment.setFontScale(original) }
    }

    @Config(qualifiers = "w800dp-h180dp-land-420dpi")
    @Test fun anotherSignInComesIntoViewInAShortWindow() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            input("Email address").performTextInput("sam@gmail.com")
            input("Email address").performImeAction()
            rule.onNode(hasText("Sign in with Google") and hasClickAction()).assertWhole()
            assertNull(host.google.asked)
        }
    }

    @Config(qualifiers = "w1280dp-h800dp-land-mdpi")
    @Test fun tabletKeepsFieldsNarrowAndTheirActionsClose() {
        host.settings = Settings(sample = false)
        host.atServers(FASTMAIL.copy(email = "ada@fastmail.com", username = "ada@fastmail.com", smtpUsername = "ada@fastmail.com"))
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            activity.onActivity { ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.connectServers() }
            input("Email address").assertIsFocused()
            fun column(label: String) = input(label).getUnclippedBoundsInRoot().also {
                assertTrue("$label is ${it.right - it.left} wide", it.right - it.left <= 412.dp)
            }
            val address = column("Email address")
            val next = next().assertIsNotEnabled().getUnclippedBoundsInRoot()
            assertTrue("Continue needs a full touch target", next.height >= 48.dp)
            assertTrue("Continue starts ${next.top - address.bottom} below", next.top - address.bottom in 0.dp..32.dp)
            assertEquals(address.left.value, next.left.value, 1f)
            assertEquals(address.right.value, next.right.value, 1f)
            input("Email address").performTextInput(FASTMAIL.email)
            tap("Continue")
            val password = column("App password")
            assertEquals(address.left.value, password.left.value, 1f)
            connect().assertIsDisplayed()
            tap("Edit servers")
            for (label in listOf("Incoming server", "Incoming port", "Outgoing user name")) column(label)
            input("Incoming user name").performScrollTo().performTextClearance()
            rule.onNodeWithText("Enter your user name.", useUnmergedTree = true).assertIsDisplayed()
            rule.onNode(hasText("Continue") and hasClickAction()).assertIsNotEnabled()
        }
    }

    @Test fun destinationsEncryptionAndPasswordUseComeBeforeThePasswordField() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            review()
            connect().assertIsNotEnabled()
            val edit = rule.onNode(hasText("Edit servers") and hasClickAction())
                .assertIsDisplayed().assertIsEnabled().getUnclippedBoundsInRoot()
            fun bottom(text: String) = rule.onNodeWithText(text, substring = true, useUnmergedTree = true).getUnclippedBoundsInRoot().bottom
            assertTrue(bottom("SMTP, port 465, TLS") <= edit.top)
            assertTrue(edit.bottom <= rule.onNode(hasText(separate) and isToggleable()).getUnclippedBoundsInRoot().top)
            fun before(label: String, text: String) = assertTrue("$text is not above $label",
                bottom(text) <= input(label).getUnclippedBoundsInRoot().top)
            for (text in listOf(FASTMAIL.incomingHost, "IMAP, port 993, TLS", FASTMAIL.smtpHost, "SMTP, port 465, TLS",
                "Both servers receive this app password.", "Do not use your normal password.")) before("App password", text)
            tap(separate)
            before("Incoming app password", "Each server receives only its own app password.")
        }
    }

    @Test fun reviewStartsWithOnePasswordAndSeparateModeRequiresBothWithNextAndDoneActions() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            review()
            rule.onNodeWithText(FASTMAIL.incomingHost).assertIsDisplayed()
            rule.onNodeWithText(FASTMAIL.smtpHost).assertIsDisplayed()
            rule.onNode(hasText(separate) and isToggleable()).assertIsOff()
            input("Outgoing app password").assertDoesNotExist()
            input("App password").performScrollTo().performTextInput("old-shared")
            connect().assertIsEnabled()
            tap(separate)
            connect().assertIsNotEnabled()
            input("App password").assertDoesNotExist()
            input("Incoming app password").performScrollTo().performTextInput(host.fake.accepted)
            connect().assertIsNotEnabled()
            input("Incoming app password").performImeAction()
            input("Outgoing app password").assertIsFocused().performScrollTo().performTextInput("smtp-only")
            connect().assertIsEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            input("Outgoing app password").performImeAction()
            rule.waitForIdle()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            tap("Connect")
            assertEquals(1, host.fake.operations("prepareStandard").size)
        }
    }

    @Test fun changingModeOrEditingServersClearsBothPasswordsAndResetsVisibility() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            review()
            tap(separate)
            input("Incoming app password").performScrollTo().performTextInput("incoming-only")
            input("Outgoing app password").performScrollTo().performTextInput("outgoing-only")
            rule.onNodeWithContentDescription("Show Outgoing app password", ignoreCase = true)
                .performScrollTo().performClick()
            tap(separate)
            connect().assertIsNotEnabled()
            input("Outgoing app password").assertDoesNotExist()
            tap(separate)
            rule.onNodeWithContentDescription("Show Outgoing app password", ignoreCase = true).assertExists()
            input("Incoming app password").performScrollTo().performTextInput("incoming-again")
            connect().assertIsNotEnabled()
            input("Outgoing app password").performScrollTo().performTextInput("outgoing-again")
            connect().assertIsEnabled()
            tap("Edit servers")
            tap("Continue")
            input("App password").assertDoesNotExist()
            rule.onNode(hasText(separate) and isToggleable()).assertIsOn()
            for (label in listOf("Incoming app password", "Outgoing app password")) {
                assertEquals("", input(label).fetchSemanticsNode().config[SemanticsProperties.EditableText].text)
                rule.onNodeWithContentDescription("Show $label", ignoreCase = true).assertExists()
            }
            connect().assertIsNotEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    @Test fun separatePasswordsStayInMemoryAcrossRotationAndNeverEnterSavedState() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            review()
            tap(separate)
            val secrets = listOf("incoming-secret", "outgoing-secret")
            input("Incoming app password").performScrollTo().performTextInput(secrets[0])
            input("Outgoing app password").performScrollTo().performTextInput(secrets[1])
            activity.onActivity { current ->
                val state = Bundle().also { InstrumentationRegistry.getInstrumentation().callActivityOnSaveInstanceState(current, it) }
                val bytes = Parcel.obtain().run { writeBundle(state); marshall().also { recycle() } }
                assertTrue(bytes.isNotEmpty())
                for (secret in secrets) {
                    for (charset in listOf(Charsets.UTF_8, Charsets.UTF_16LE)) assertFalse(secret in bytes.toString(charset))
                    assertFalse(secret in bytes.drop(1).toByteArray().toString(Charsets.UTF_16LE))
                }
            }
            activity.recreate()
            rule.waitForIdle()
            rule.onNode(hasText(separate) and isToggleable()).assertIsOn()
            connect().assertIsEnabled()
            tap(separate)
            connect().assertIsNotEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }
}
