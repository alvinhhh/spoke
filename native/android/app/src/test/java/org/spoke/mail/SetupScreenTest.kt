package org.spoke.mail

import android.os.Bundle
import android.os.Parcel
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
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
class SetupScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private fun tap(text: String) {
        val node = rule.onNode(hasText(text) and hasClickAction())
        if (text == separate) node.performScrollTo()
        node.performClick()
    }
    private fun input(label: String) = rule.onNode(hasText(label) and hasSetTextAction())
    private fun connect() = rule.onNode(hasText("Connect") and hasClickAction())
    private val separate = "Use a different password for SMTP"

    private fun review() {
        tap("Other email account")
        input("Email address").performTextInput(FASTMAIL.email)
        tap("Continue")
    }

    @Test fun reviewStartsWithOnePasswordAndSeparateModeRequiresBothWithNextAndDoneActions() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            review()
            rule.onNodeWithText(FASTMAIL.incomingHost).assertIsDisplayed()
            rule.onNodeWithText(FASTMAIL.smtpHost).assertIsDisplayed()
            rule.onNode(hasText(separate) and isToggleable()).assertIsOff()
            input("SMTP app password").assertDoesNotExist()
            input("App password").performScrollTo().performTextInput("old-shared")
            connect().assertIsEnabled()
            tap(separate)
            connect().assertIsNotEnabled()
            input("App password").assertDoesNotExist()
            input("Incoming app password").performScrollTo().performTextInput(host.fake.accepted)
            connect().assertIsNotEnabled()
            input("Incoming app password").performImeAction()
            input("SMTP app password").assertIsFocused().performScrollTo().performTextInput("smtp-only")
            connect().assertIsEnabled()
            assertTrue(host.fake.operations("connectStandard").isEmpty())
            input("SMTP app password").performImeAction()
            rule.waitForIdle()
            assertTrue(host.fake.operations("connectStandard").isEmpty())
            tap("Connect")
            assertEquals(1, host.fake.operations("connectStandard").size)
        }
    }

    @Test fun changingModeOrEditingServersClearsBothPasswordsAndResetsVisibility() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use {
            review()
            tap(separate)
            input("Incoming app password").performScrollTo().performTextInput("incoming-only")
            input("SMTP app password").performScrollTo().performTextInput("outgoing-only")
            rule.onNodeWithContentDescription("Show SMTP app password", ignoreCase = true)
                .performScrollTo().performClick()
            tap(separate)
            connect().assertIsNotEnabled()
            input("SMTP app password").assertDoesNotExist()
            tap(separate)
            rule.onNodeWithContentDescription("Show SMTP app password", ignoreCase = true).assertExists()
            input("Incoming app password").performScrollTo().performTextInput("incoming-again")
            connect().assertIsNotEnabled()
            input("SMTP app password").performScrollTo().performTextInput("outgoing-again")
            connect().assertIsEnabled()
            tap("Edit servers")
            tap("Continue")
            input("App password").assertExists()
            input("SMTP app password").assertDoesNotExist()
            rule.onNode(hasText(separate) and isToggleable()).assertIsOff()
            connect().assertIsNotEnabled()
            assertTrue(host.fake.operations("connectStandard").isEmpty())
        }
    }

    @Test fun separatePasswordsStayInMemoryAcrossRotationAndNeverEnterSavedState() {
        host.settings = Settings(sample = false)
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            review()
            tap(separate)
            val secrets = listOf("incoming-secret", "outgoing-secret")
            input("Incoming app password").performScrollTo().performTextInput(secrets[0])
            input("SMTP app password").performScrollTo().performTextInput(secrets[1])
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
            assertTrue(host.fake.operations("connectStandard").isEmpty())
        }
    }
}
