package org.spoke.mail

import android.content.Intent
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Removing a mailbox here and withdrawing access at its provider are separate, and only a tap opens the browser. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class AccessReviewTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val app get() = RuntimeEnvironment.getApplication() as TestApp
    private lateinit var activity: ActivityScenario<MainActivity>
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun settings(prepare: TestHost.() -> Unit) {
        app.host.prepare()
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.onNode(hasContentDescription("More") and hasClickAction()).performClick()
        tap("Settings")
    }
    private fun connected() = settings { fake.install(sample = false); settings = Settings(sample = false) }
    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun tap(text: String) = button(text).performClick()
    private fun reach(text: String) = button(text).performScrollTo().performClick()
    private fun shown(text: String) = rule.onNodeWithText(text, substring = true).assertIsDisplayed()
    private fun noLinks() = rule.onAllNodes(hasText("Review ", substring = true) and hasText(" access", substring = true)).assertCountEquals(0)
    private fun opened(): Intent? { rule.waitForIdle(); return shadowOf(app).nextStartedActivity }
    private fun assertOpened(address: String) {
        val intent = checkNotNull(opened())
        assertEquals(Intent.ACTION_VIEW, intent.action)
        assertEquals(address, intent.dataString)
        assertNull(opened())
    }

    @Test fun onlyConnectedOAuthAccountsHaveFixedPages() {
        val google = listOf("https://myaccount.google.com/linkedapps")
        val microsoft = listOf("https://myapplications.microsoft.com/", "https://account.live.com/consent/Manage")
        assertEquals(google + microsoft, AccessPage.entries.map { it.address })
        val expected = mapOf(Provider.gmail to google, Provider.graph to microsoft, Provider.imap to emptyList<String>(), Provider.pop3 to emptyList<String>())
        assertEquals(Provider.entries.toSet(), expected.keys)
        for ((provider, addresses) in expected) {
            val account = Account("id", provider, "sam@studio.example", "Sam", emptyList(), "", sample = false)
            assertEquals(addresses, account.accessPages.map { it.address })
            assertTrue(account.copy(sample = true).accessPages.isEmpty())
        }
    }

    @Test fun googleOpensOnlyWhenTapped() {
        connected()
        assertNull(opened())
        reach("Review Google access")
        assertOpened("https://myaccount.google.com/linkedapps")
        assertTrue(app.host.fake.operations("remove").isEmpty())
    }

    @Test fun microsoftAsksWhichKindOfAccountFirst() {
        connected()
        reach("Review Microsoft access")
        assertNull(opened())
        tap("Close")
        assertNull(opened())
        reach("Review Microsoft access"); tap("Work or school account")
        assertOpened("https://myapplications.microsoft.com/")
        reach("Review Microsoft access"); tap("Personal Microsoft account")
        assertOpened("https://account.live.com/consent/Manage")
    }

    @Test fun missingBrowserLeavesTheAddressInView() {
        connected()
        shadowOf(app).checkActivities(true)
        reach("Review Google access")
        shown("No browser found. See myaccount.google.com/linkedapps.")
        assertNull(opened())
    }

    @Test fun sampleMailHasNoLinks() {
        settings {}
        noLinks()
    }

    @Test fun appPasswordsHaveNoLinkAndRemovalSaysTheyStayValid() {
        settings { atServers(); settings = Settings(sample = false) }
        noLinks()
        reach("Remove account")
        shown("or revoke the app password")
        assertNull(opened())
    }

    @Test fun removalSaysThatAccessStaysAndOpensNothing() {
        connected()
        for ((index, company) in listOf("Microsoft", "Google").withIndex()) {
            rule.onAllNodesWithText("Remove account")[index].performScrollTo().performClick()
            shown("or revoke Spoke’s access at $company.")
            tap("Cancel")
        }
        reach("Review Google access")
        assertOpened("https://myaccount.google.com/linkedapps")
        rule.onAllNodesWithText("Remove account")[1].performScrollTo().performClick()
        tap("Remove")
        assertEquals(listOf("work"), app.host.fake.accounts.map { it.id })
        assertNull(opened())
    }
}
