package org.spoke.mail

import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ActivityScenario
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w320dp-h640dp-mdpi")
class SetupPasswordScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val separate = "Use a different password for sending"
    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun choice() = rule.onNode(hasText(separate) and isToggleable())

    // Select secure fields without requiring SetText or reading their contents.
    private fun password(label: String) = rule.onNode(
        hasText(label) and SemanticsMatcher.keyIsDefined(SemanticsProperties.Password)
    )

    private fun review() {
        rule.onNode(hasText("Email address") and hasSetTextAction()).performTextInput(FASTMAIL.email)
        button("Continue").performClick()
    }

    private fun type(label: String, value: String) {
        val field = password(label).performScrollTo().assertIsDisplayed().assertIsEnabled()
        field.performSemanticsAction(SemanticsActions.RequestFocus) { assertTrue(it()) }
        field.assertIsFocused().performSemanticsAction(SemanticsActions.InsertTextAtCursor) {
            assertTrue(it(AnnotatedString(value)))
        }
    }

    private fun visibility(action: String, label: String) =
        rule.onNodeWithContentDescription("$action ${label.lowercase()}")

    private fun emptyPassword(label: String) = password(label).assert(
        SemanticsMatcher.expectValue(SemanticsProperties.EditableText, AnnotatedString(""))
    )

    private fun savedAccount(separatePasswords: Boolean = true): Account {
        host.settings = Settings(sample = false)
        val account = host.atServers()
        if (separatePasswords) {
            host.fake.smtpPassword = "saved-smtp-only"
            host.ledger.passwords.write(account.id,
                ServerPasswords(host.fake.accepted, host.fake.smtpPassword!!).vaultRecord())
        }
        host.fake.refused += account.id
        return account
    }

    private fun reconnect() {
        button("Sign in again").performClick()
        button("Edit servers").assertDoesNotExist()
    }

    private fun assertSavedPairRequest(account: Account, attempt: Int = 0) {
        val request = host.fake.operations("prepareStandard")[attempt]
        assertEquals(account.id, request.getValue("expectedId").jsonPrimitive.content)
        val pair = request.getValue("appPassword").jsonObject
        assertEquals(host.fake.accepted, pair.getValue("incoming").jsonPrimitive.content)
        assertEquals(host.fake.smtpPassword, pair.getValue("outgoing").jsonPrimitive.content)
    }

    @Test fun reconnectingASeparatePasswordAccountStartsEmptyAndRetriesTheSavedPair() {
        val account = savedAccount()
        val record = host.ledger.passwords.read(account.id)
        ActivityScenario.launch(MainActivity::class.java).use {
            reconnect()
            choice().performScrollTo().assertIsOn()
            password("App password").assertDoesNotExist()
            for (label in listOf("Incoming app password", "Outgoing app password")) {
                emptyPassword(label)
                visibility("Show", label).assertExists()
                visibility("Hide", label).assertDoesNotExist()
            }
            rule.onNodeWithText("Leave both fields empty to retry the saved passwords.", substring = true)
                .performScrollTo().assertIsDisplayed()
            button("Connect").assertIsEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            button("Connect").performClick()
            button("Connect").assertDoesNotExist()
            assertEquals(1, host.fake.operations("prepareStandard").size)
            assertSavedPairRequest(account)
            assertEquals(record, host.ledger.passwords.read(account.id))
            assertEquals(listOf(account.id), host.fake.accounts.map { it.id })
        }
    }

    private fun partialPairCannotReconnect(label: String) {
        val account = savedAccount()
        val record = host.ledger.passwords.read(account.id)
        ActivityScenario.launch(MainActivity::class.java).use {
            reconnect()
            button("Connect").assertIsEnabled()
            host.fake.accepted = "replacement-incoming-only"
            host.fake.smtpPassword = "replacement-smtp-only"
            type(label, if (label == "Incoming app password") host.fake.accepted else host.fake.smtpPassword!!)
            button("Connect").assertIsNotEnabled().performClick()
            rule.waitForIdle()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            assertEquals(record, host.ledger.passwords.read(account.id))
            val other = if (label == "Incoming app password") "Outgoing app password" else "Incoming app password"
            emptyPassword(other)
            type(other, if (other == "Incoming app password") host.fake.accepted else host.fake.smtpPassword!!)
            button("Connect").assertIsEnabled().performClick()
            button("Connect").assertDoesNotExist()
            assertEquals(1, host.fake.operations("prepareStandard").size)
            assertSavedPairRequest(account)
            assertEquals(ServerPasswords(host.fake.accepted, host.fake.smtpPassword!!).vaultRecord(),
                host.ledger.passwords.read(account.id))
        }
    }

    @Test fun reconnectingWithOnlyAnIncomingReplacementCannotReuseTheSavedSmtpPassword() {
        partialPairCannotReconnect("Incoming app password")
    }

    @Test fun reconnectingWithOnlyAnSmtpReplacementCannotReuseTheSavedIncomingPassword() {
        partialPairCannotReconnect("Outgoing app password")
    }

    @Test fun failedSavedPairRetryKeepsBothFieldsEmptyAndAllowsAnotherExplicitRetry() {
        val account = savedAccount()
        val record = host.ledger.passwords.read(account.id)
        host.fake.failures["prepareStandard"] = "offline"
        ActivityScenario.launch(MainActivity::class.java).use {
            reconnect()
            button("Connect").performClick()
            choice().performScrollTo().assertIsOn()
            emptyPassword("Incoming app password")
            emptyPassword("Outgoing app password")
            button("Connect").assertIsEnabled()
            assertEquals(1, host.fake.operations("prepareStandard").size)
            assertSavedPairRequest(account)
            assertEquals(record, host.ledger.passwords.read(account.id))
            host.fake.failures.remove("prepareStandard")
            rule.waitForIdle()
            assertEquals(1, host.fake.operations("prepareStandard").size)
            button("Connect").performClick()
            button("Connect").assertDoesNotExist()
            assertEquals(2, host.fake.operations("prepareStandard").size)
            assertSavedPairRequest(account, attempt = 1)
            assertEquals(record, host.ledger.passwords.read(account.id))
        }
    }

    @Test fun changingASavedPairToSharedRequiresAReplacementAndReturningToPairRestoresEmptyRetry() {
        val account = savedAccount()
        ActivityScenario.launch(MainActivity::class.java).use {
            reconnect()
            type("Incoming app password", "discarded-incoming")
            visibility("Show", "Incoming app password").performScrollTo().performClick()
            choice().performScrollTo().performClick()
            choice().assertIsOff()
            emptyPassword("App password")
            visibility("Show", "App password").assertExists()
            password("Outgoing app password").assertDoesNotExist()
            rule.onNodeWithText("retry the saved password", substring = true).assertDoesNotExist()
            button("Connect").assertIsNotEnabled()
            type("App password", host.fake.accepted)
            button("Connect").assertIsEnabled()
            visibility("Show", "App password").performScrollTo().performClick()
            choice().performScrollTo().performClick()
            choice().assertIsOn()
            for (label in listOf("Incoming app password", "Outgoing app password")) {
                emptyPassword(label)
                visibility("Show", label).assertExists()
                visibility("Hide", label).assertDoesNotExist()
            }
            button("Connect").assertIsEnabled()
            choice().performClick()
            emptyPassword("App password")
            button("Connect").assertIsNotEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            host.fake.smtpPassword = null
            type("App password", host.fake.accepted)
            button("Connect").assertIsEnabled().performClick()
            button("Connect").assertDoesNotExist()
            val request = host.fake.operations("prepareStandard").single()
            assertEquals(account.id, request.getValue("expectedId").jsonPrimitive.content)
            assertEquals(host.fake.accepted, request.getValue("appPassword").jsonPrimitive.content)
            assertEquals(host.fake.accepted, host.ledger.passwords.read(account.id))
        }
    }

    @Test fun changingASavedSharedPasswordToSeparateRequiresBothReplacements() {
        val account = savedAccount(separatePasswords = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            reconnect()
            choice().performScrollTo().assertIsOff().performClick()
            choice().assertIsOn()
            emptyPassword("Incoming app password")
            emptyPassword("Outgoing app password")
            rule.onNodeWithText("retry the saved password", substring = true).assertDoesNotExist()
            button("Connect").assertIsNotEnabled()
            type("Incoming app password", host.fake.accepted)
            button("Connect").assertIsNotEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            host.fake.smtpPassword = "replacement-smtp-only"
            type("Outgoing app password", host.fake.smtpPassword!!)
            button("Connect").assertIsEnabled().performClick()
            button("Connect").assertDoesNotExist()
            assertEquals(1, host.fake.operations("prepareStandard").size)
            assertSavedPairRequest(account)
            assertEquals(ServerPasswords(host.fake.accepted, host.fake.smtpPassword!!).vaultRecord(),
                host.ledger.passwords.read(account.id))
        }
    }

    @Test fun compactPhoneKeepsThePasswordChoiceAndBothFieldsReachable() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            review()
            rule.onRoot().assertWidthIsEqualTo(320.dp)
            rule.onNodeWithText(FASTMAIL.incomingHost).performScrollTo().assertIsDisplayed()
            rule.onNodeWithText(FASTMAIL.smtpHost).performScrollTo().assertIsDisplayed()
            choice().performScrollTo().assertIsDisplayed().assertHeightIsAtLeast(48.dp)
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Checkbox))
                .assertIsOff().performClick()
            choice().assertIsOn()
            button("Connect").assertIsDisplayed().assertIsNotEnabled()
            type("Outgoing app password", "compact-outgoing-only")
            button("Connect").assertIsNotEnabled()
            type("Incoming app password", "compact-incoming-only")
            button("Connect").assertIsDisplayed().assertIsEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    @Test fun passwordAccessibilityTextStaysMaskedWhenTogglingVisibility() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            review()
            val label = "App password"
            type(label, "synthetic")
            val mask = AnnotatedString("•".repeat(9))
            for (action in listOf("Show", "Hide", "Show")) {
                password(label)
                    .assert(SemanticsMatcher.expectValue(SemanticsProperties.EditableText, mask))
                    .assert(SemanticsMatcher.expectValue(SemanticsProperties.IsSensitiveData, true))
                visibility(action, label).performScrollTo().performClick()
            }
            button("Connect").assertIsEnabled()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    @Test fun backAndEditKeepThePasswordChoiceAndClearBothFieldsOnACompactPhone() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            review()
            for (leave in listOf("Back", "Edit servers")) {
                choice().performScrollTo().performClick()
                type("Incoming app password", "previous-incoming-$leave")
                type("Outgoing app password", "previous-outgoing-$leave")
                for (label in listOf("Incoming app password", "Outgoing app password")) {
                    visibility("Show", label).performScrollTo().performClick()
                    visibility("Hide", label).assertExists()
                }
                button("Connect").assertIsEnabled()
                if (leave == "Back") rule.onNodeWithContentDescription("Back").performClick()
                else button("Edit servers").performScrollTo().performClick()
                button("Continue").performClick()
                choice().performScrollTo().assertIsOn()
                password("App password").assertDoesNotExist()
                button("Connect").assertIsNotEnabled()
                for (label in listOf("Incoming app password", "Outgoing app password")) {
                    emptyPassword(label)
                    visibility("Show", label).assertExists()
                    visibility("Hide", label).assertDoesNotExist()
                }
                // With only one fresh entry, neither old pair can make Connect usable.
                val first = if (leave == "Back") "Incoming app password" else "Outgoing app password"
                val second = if (leave == "Back") "Outgoing app password" else "Incoming app password"
                type(first, "fresh-first-$leave")
                button("Connect").assertIsNotEnabled()
                type(second, "fresh-second-$leave")
                button("Connect").assertIsEnabled()
                // Leave the review in its shared-password mode for the next route.
                choice().performScrollTo().performClick()
            }
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
        }
    }

    @Test fun doubleSizeTextKeepsTheChoiceAndPasswordControlsUsable() {
        val originalScale = RuntimeEnvironment.getFontScale()
        RuntimeEnvironment.setFontScale(2f)
        try {
            host.settings = Settings(sample = false)
            ActivityScenario.launch(MainActivity::class.java).use {
                review()
                rule.onRoot().assertWidthIsEqualTo(320.dp)
                choice().performScrollTo().assertIsDisplayed().assertHeightIsAtLeast(48.dp)
                    .assertIsOff().performClick()
                choice().assertIsOn()
                type("Incoming app password", "large-text-incoming")
                button("Connect").assertIsDisplayed().assertIsNotEnabled()
                type("Outgoing app password", "large-text-outgoing")
                visibility("Show", "Outgoing app password").performScrollTo().assertIsDisplayed().performClick()
                visibility("Hide", "Outgoing app password").assertIsDisplayed().performClick()
                button("Connect").assertIsDisplayed().assertIsEnabled()
                choice().performScrollTo().assertIsDisplayed().performClick()
                choice().assertIsOff()
                password("Outgoing app password").assertDoesNotExist()
                type("App password", "large-text-shared")
                button("Connect").assertIsDisplayed().assertIsEnabled()
                assertTrue(host.fake.operations("prepareStandard").isEmpty())
            }
        } finally {
            RuntimeEnvironment.setFontScale(originalScale)
        }
    }
}
