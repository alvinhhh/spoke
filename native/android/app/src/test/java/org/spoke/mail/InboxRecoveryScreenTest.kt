package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class InboxRecoveryScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private val work = "alex@northwind.example"
    private val field get() = rule.onNode(hasSetTextAction())
    private val refresh get() = rule.onNodeWithContentDescription("Refresh $work")
    private val renew get() = rule.onNodeWithContentDescription("Sign in again to $work")

    private fun mailboxes() {
        host.settings = Settings(sample = false)
        fake.install(sample = false)
        fake.accounts.sortBy { it.id == "work" }
        host.ledger.microsoft.secrets["work"] = "test-work"
        host.microsoft.kept += "test-work"
        fake.inboxCheckedAt["personal"] = NOW
        fake.inboxCheckedAt["work"] = NOW - 3600
    }

    private fun search(words: String) {
        rule.onNodeWithContentDescription("Search").performClick()
        field.performTextInput(words)
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
        field.assertTextEquals(words).assert(hasStateDescription("All accounts"))
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun searchRetriesOnlyTheOfflineInboxAndKeepsTheMatchingGmailRow() {
        mailboxes()
        fake.sync = { if (it == "work") throw MailError("offline") else SyncResult(false, 0) }
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithContentDescription("Refresh Northwind").assertIsDisplayed()
            search("ceramics")
            val row = rule.onNode(hasText("Saturday at the ceramics studio", substring = true) and hasClickAction())
            row.assertIsDisplayed()
            rule.onAllNodesWithText("Refresh").assertCountEquals(1)
            rule.onNodeWithText("Offline.", substring = true).assertDoesNotExist()
            rule.onNodeWithText("$work: Couldn’t refresh Inbox.").assertIsDisplayed()
            rule.onNodeWithText("Inbox checked ", substring = true).assertIsDisplayed()
            val before = fake.operations("sync").size
            fake.sync = { SyncResult(false, 0) }
            refresh.assertIsDisplayed().performClick()
            refresh.assertDoesNotExist()
            val only = fake.operations("sync").drop(before).single()
            assertEquals(JsonPrimitive("work"), only["accountId"])
            assertEquals(JsonPrimitive(true), only["inboxFirst"])
            assertTrue(fake.operations("remoteSearch").isEmpty())
            field.assertTextEquals("ceramics").assert(hasStateDescription("All accounts"))
            row.assertIsDisplayed()
        }
    }

    @Test fun emptySearchResultsRejectAnotherMailboxAndKeepTheQueryThroughSignIn() {
        mailboxes()
        host.microsoft.beforeSilent = { throw MailError("unauthorized") }
        ActivityScenario.launch(MainActivity::class.java).use {
            search("unmatched proof")
            rule.onNodeWithText("$work: Sign-in expired.").assertIsDisplayed()
            rule.onAllNodesWithText("Sign in again").assertCountEquals(1)
            rule.onNodeWithText("Open settings").assertDoesNotExist()
            host.microsoft.asking = { Grant("someone-else", "test-other") }
            renew.assertIsDisplayed().performClick()
            rule.onNodeWithText(MailError("otherAccount").description).assertIsDisplayed()
            assertEquals(work, host.microsoft.asked)
            assertEquals(listOf("personal", "work"), fake.accounts.map { it.id })
            assertEquals(mapOf("work" to "test-work"), host.ledger.microsoft.secrets)
            field.assertTextEquals("unmatched proof").assert(hasStateDescription("All accounts"))
            host.microsoft.asking = {
                host.microsoft.beforeSilent = {}
                Grant("work", "test-work")
            }
            renew.performClick()
            renew.assertDoesNotExist()
            assertEquals(List(2) { JsonPrimitive("work") }, fake.operations("connect").map { it["expectedId"] })
            assertTrue(fake.operations("remoteSearch").isEmpty())
            assertNull(host.google.asked)
            field.assertTextEquals("unmatched proof").assert(hasStateDescription("All accounts"))
        }
    }

    @Test fun anOldRetryCannotBypassAProviderHold() {
        mailboxes()
        fake.sync = { if (it == "work") throw MailError("unavailable") else SyncResult(false, 0) }
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithContentDescription("Refresh Northwind").assertIsDisplayed()
            search("ceramics")
            val retry = refresh.fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
            fake.sync = { id ->
                assertEquals("work", id)
                fake.retryAfter = NOW + 60
                throw MailError("rateLimited")
            }
            refresh.performClick()
            rule.onNodeWithText(MailError("rateLimited").description, substring = true).assertIsDisplayed()
            rule.onNodeWithText("Refresh").assertDoesNotExist()
            val requests = fake.operations("sync").size
            rule.runOnIdle { retry() }
            rule.waitForIdle()
            assertEquals(requests, fake.operations("sync").size)
            field.assertTextEquals("ceramics").assert(hasStateDescription("All accounts"))
        }
    }

    @Test fun lateExpiryAppearsAboveResultsAndCannotSignInAfterMovingToGmail() {
        mailboxes()
        val row = fake.thread(ThreadKey("personal", "weekend")).last()
        repeat(12) { fake.messages += row.copy(id = "visit-$it", threadId = "visit-$it", subject = "Ceramics visit $it") }
        val pending = CompletableDeferred<Unit>()
        host.microsoft.beforeSilent = { pending.await(); throw MailError("unauthorized") }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            search("ceramics")
            renew.assertDoesNotExist()
            activity.onActivity { pending.complete(Unit) }
            val old = renew.assertIsDisplayed().fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
            activity.onActivity {
                ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.narrow("personal")
                old()
            }
            renew.assertDoesNotExist()
            field.assertTextEquals("ceramics").assert(hasStateDescription("alex@harbor.example"))
            assertNull(host.microsoft.asked)
            assertNull(host.google.asked)
        }
    }

    @Test fun unregisteredOutlookKeepsAnExplanationWithoutOfferingSignIn() {
        mailboxes()
        host.microsoft.available = false
        ActivityScenario.launch(MainActivity::class.java).use {
            search("ceramics")
            rule.onNodeWithText(MailError("unregistered").description, substring = true).assertIsDisplayed()
            rule.onNodeWithText("Sign in again").assertDoesNotExist()
            rule.onNodeWithText("Refresh").assertDoesNotExist()
        }
    }

    @Test fun sampleSearchOffersNoProviderRecovery() {
        host.settings = Settings(sample = true)
        fake.install()
        ActivityScenario.launch(MainActivity::class.java).use {
            search("ceramics")
            rule.onNodeWithText("Sign in again").assertDoesNotExist()
            rule.onNodeWithText("Refresh").assertDoesNotExist()
            assertTrue(fake.operations("sync").isEmpty())
        }
    }
}
