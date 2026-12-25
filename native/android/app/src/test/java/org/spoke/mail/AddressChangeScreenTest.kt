package org.spoke.mail

import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.encodeToJsonElement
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
class AddressChangeScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private fun tap(text: String) = rule.onNode(hasText(text) and hasClickAction()).performClick()

    @Test fun signInShowsAnOfferAndOnlyExplicitConfirmationUpdatesTheMailbox() {
        val account = Account("home", Provider.gmail, "sam@old.example", "Sam", emptyList(), "", false)
        val change = AddressChange(account.id, account.email, "sam@new.example", "opaque", NOW + 900)
        val fake = host.fake
        host.settings = Settings(sample = false)
        fake.accounts += account
        fake.failures["connect"] = "addressChanged"
        host.google.asking = {
            fake.answers["status"] = Json.encodeToJsonElement(Status(0, false, addressChange = change))
            Grant("home")
        }
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNode(hasContentDescription("More") and hasClickAction()).performClick()
            tap("Settings")
            rule.onNodeWithText("Review address change").assertDoesNotExist()
            tap("Sign in again")
            rule.onNodeWithText(MailError("addressChanged").description).assertIsDisplayed()
            tap("Review address change")
            rule.onNode(hasText(change.previousAddress, substring = true) and
                hasText(change.newAddress, substring = true) and
                hasText("Queued messages will stay in Outbox for review.", substring = true)).assertIsDisplayed()
            rule.onNodeWithText(change.challenge, substring = true).assertDoesNotExist()
            tap("Cancel")
            assertTrue(fake.operations("confirmAddress").isEmpty())
            assertEquals(account, fake.accounts.single())
            tap("Review address change")
            // The fake commits only after it receives the approved change.
            assertEquals(account, fake.accounts.single())
            tap("Change address")
            rule.onNodeWithText(change.newAddress).assertIsDisplayed()
            rule.onNodeWithText("Review address change").assertDoesNotExist()
            rule.onNodeWithText("Sign in again").assertIsDisplayed()
            assertEquals(change.newAddress, fake.accounts.single().email)
            assertEquals(1, fake.operations("confirmAddress").size)
            assertEquals(1, fake.operations("connect").size)
            assertTrue(fake.operations("remove").isEmpty())
        }
    }
}
