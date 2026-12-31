package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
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
class AccountSwitcherTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val switcher get() = rule.onNodeWithContentDescription("Switch account")
    private val sheet = hasAnyAncestor(isDialog())
    private fun row(address: String) = rule.onNode(sheet and hasText(address) and hasClickAction())

    private fun connect(work: String, personal: String) {
        host.settings = Settings(sample = false)
        host.fake.install(sample = false)
        host.fake.accounts.replaceAll { it.copy(email = if (it.id == "work") work else personal) }
        host.ledger.microsoft.secrets["work"] = "test-work"
        host.microsoft.kept += "test-work"
    }

    @Test fun theActiveProviderFollowsTheMailboxAndClearsForAllAccounts() {
        val work = "alex@northwind.example"
        val personal = "alex@harbor.example"
        connect(work, personal)
        ActivityScenario.launch(MainActivity::class.java).use {
            switcher.assertContentDescriptionEquals("Switch account").assert(hasStateDescription("All accounts")).performClick()
            row(personal).assert(hasStateDescription("Gmail")).assertIsNotSelected()
            row(work).assert(hasStateDescription("Outlook")).performClick()
            switcher.assertContentDescriptionEquals("Switch account", "Outlook").assert(hasStateDescription("Northwind")).performClick()
            row(work).assertIsSelected()
            row(personal).performClick()
            switcher.assertContentDescriptionEquals("Switch account", "Gmail").assert(hasStateDescription("Harbor")).performClick()
            row(personal).assertIsSelected()
            row("All accounts").performClick()
            switcher.assertContentDescriptionEquals("Switch account").assert(hasStateDescription("All accounts"))
        }
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun sharedDomainRecoveryNamesOutlookAndKeepsGmailSelectedAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        val work = "alex.print.proofs@northwind.example"
        val personal = "alex.studio@northwind.example"
        connect(work, personal)
        host.fake.inboxCheckedAt["work"] = NOW - 3600
        host.microsoft.beforeSilent = { if (host.microsoft.asked == null) throw MailError("unauthorized") }
        host.microsoft.asking = { Grant("work", "test-work") }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            activity.onActivity { ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.narrow("personal") }
            switcher.assertContentDescriptionEquals("Switch account", "Gmail").assert(hasStateDescription(personal)).performClick()
            row(personal).assertIsSelected().assert(hasStateDescription("Gmail"))
            row(work).assertIsNotSelected().assert(hasStateDescription("Outlook")).assert(hasText("Sign-in expired"))
                .assert(hasText("Inbox checked ", substring = true))
            for (value in listOf(work, personal)) {
                val address = rule.onNode(sheet and hasText(value), useUnmergedTree = true).performScrollTo().assertIsDisplayed()
                assertEquals(address.getUnclippedBoundsInRoot(), address.getBoundsInRoot())
            }
            for (provider in listOf("Gmail", "Outlook")) {
                val label = rule.onNode(sheet and hasStateDescription(provider) and hasClickAction().not(), useUnmergedTree = true)
                    .performScrollTo().assertIsDisplayed()
                assertEquals(label.getUnclippedBoundsInRoot(), label.getBoundsInRoot())
            }
            rule.onNodeWithContentDescription("Sign in again to $work").performScrollTo().assertIsDisplayed()
                .assert(hasStateDescription("Outlook")).assertHeightIsAtLeast(48.dp).performTouchInput { click() }
            rule.waitForIdle()
            assertEquals(work, host.microsoft.asked)
            assertNull(host.google.asked)
            switcher.assertContentDescriptionEquals("Switch account", "Gmail").assert(hasStateDescription(personal)).performClick()
            row(personal).assertIsSelected()
            row(work).assertIsNotSelected().assert(hasStateDescription("Outlook")).assert(hasText("Sign-in expired").not())
            rule.onNodeWithText("Sign in again").assertDoesNotExist()
            row(personal).performClick()
            switcher.performTouchInput { longClick() }
            rule.onNodeWithText("Gmail · $personal").assertIsDisplayed()
        }
    }

    @Test fun familiarProviderNamesDoNotRepeatBesideTheAddressOrInTheSwitcher() {
        val work = "alex@outlook.com"
        val personal = "alex@gmail.com"
        connect(work, personal)
        ActivityScenario.launch(MainActivity::class.java).use {
            switcher.performClick()
            val noProvider = SemanticsMatcher.keyNotDefined(SemanticsProperties.StateDescription)
            row(personal).assertTextEquals("Gmail", personal).assert(noProvider)
            row(work).assertTextEquals("Outlook", work).assert(noProvider).performClick()
            switcher.assertContentDescriptionEquals("Switch account").assert(hasStateDescription("Outlook"))
        }
    }

    @Test fun twoGmailAccountsKeepTheFullAddressAsTheSpokenSelection() {
        val first = "alex.print@gmail.com"
        val second = "alex.studio@gmail.com"
        connect("alex@northwind.example", first)
        val gmail = host.fake.accounts.single { it.provider == Provider.gmail }
        host.fake.accounts += gmail.copy(id = "studio", email = second)
        ActivityScenario.launch(MainActivity::class.java).use {
            switcher.performClick()
            for (address in listOf(first, second)) {
                row(address).assertTextEquals(address).assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.StateDescription))
                    .performScrollTo().performClick()
                switcher.assertContentDescriptionEquals("Switch account").assert(hasStateDescription(address)).performClick()
                row(address).assertIsSelected()
            }
        }
    }
}
