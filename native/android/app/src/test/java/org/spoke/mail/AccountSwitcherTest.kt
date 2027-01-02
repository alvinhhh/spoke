package org.spoke.mail

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import java.text.NumberFormat
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonPrimitive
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
class AccountSwitcherTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val switcher get() = rule.onNodeWithContentDescription("Switch account")
    private val scope get() = rule.onNodeWithContentDescription("Search accounts")
    private val query get() = rule.onNode(hasSetTextAction())
    private val sheet = hasAnyAncestor(isDialog())
    private fun row(address: String) = rule.onNode(sheet and hasText(address) and hasClickAction())
    private fun sidebar(title: String) = rule.onNode(hasText(title) and hasClickAction() and
        hasAnyAncestor(SemanticsMatcher.expectValue(SemanticsProperties.PaneTitle, "Mailboxes")))
    private fun inboxCount(count: Int) {
        host.fake.answers["inboxCounts"] = Json.encodeToJsonElement(InboxCounts(count, 0, 0, 0, 0, false))
    }
    private fun countAccounts() = host.fake.operations("inboxCounts").map { it["accountId"]?.jsonPrimitive?.content }

    private fun connect(work: String, personal: String) {
        host.settings = Settings(sample = false)
        host.fake.install(sample = false)
        host.fake.accounts.replaceAll { it.copy(email = if (it.id == "work") work else personal) }
        host.ledger.microsoft.secrets["work"] = "test-work"
        host.microsoft.kept += "test-work"
    }

    @Test fun folderListWaitEndsOnScreenEvenIfThereIsNoNewMessage() {
        val work = "alex@northwind.example"
        val personal = "alex@harbor.example"
        connect(work, personal)
        val fake = host.fake
        fake.messages.removeAll { it.threadId != "quote" }
        fake.incomplete = true
        fake.answers["status"] = Json.encodeToJsonElement(Status(0, false, historyPending = true, historyMessages = 5))
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity { vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
            fake.answers["status"] = Json.encodeToJsonElement(Status(0, false,
                historyStalled = true, historyRetryAfter = NOW + 6, folderListPaused = true))
            runBlocking { vm.sync.reread("work") }
            rule.onNodeWithText("$work · Folder list paused until", substring = true).performClick()
            row(work).assert(hasText("Folder list paused until", substring = true))
            rule.onNodeWithContentDescription("Refresh Northwind").assertDoesNotExist()
            rule.mainClock.advanceTimeBy(6500)
            row(work).assert(hasText("Folder list paused until", substring = true).not())
            row(work).assert(hasText("Older mail", substring = true).not())
            row("All accounts").assertIsSelected()
            rule.onNode(sheet and SemanticsMatcher.keyIsDefined(SemanticsActions.Dismiss))
                .performSemanticsAction(SemanticsActions.Dismiss)
            rule.onNodeWithText("$personal · Older mail").assertIsDisplayed()
            rule.onNodeWithText("Folder list paused until", substring = true).assertDoesNotExist()
            assertNull(vm.filter)
        }
    }

    @Test fun historyCaptionShowsLiveAccountStatusWithoutChangingTheInbox() {
        val work = "alex@northwind.example"
        val personal = "alex@harbor.example"
        connect(work, personal)
        val fake = host.fake
        fake.messages.removeAll { it.threadId != "quote" }
        fake.incomplete = true
        val listing = Status(0, false, historyPending = true, historyMessages = 5, historyTotal = 90)
        fake.answers["status"] = Json.encodeToJsonElement(listing)
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity { vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
            val caption = rule.onNodeWithText("Older mail in 2 accounts")
            activity.onActivity { vm.startSelecting() }
            caption.assertIsDisplayed().assertHasNoClickAction().assert(hasStateDescription("10 on device"))
            rule.onNodeWithContentDescription("Stop selecting").performClick()
            caption.assertHeightIsAtLeast(48.dp).assertHasClickAction()
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
            assertEquals("Show account status", caption.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
            caption.assert(hasStateDescription("10 on device"))
            fake.answers["status"] = Json.encodeToJsonElement(listing.copy(historyChecked = 3))
            runBlocking { vm.sync.reread("work") }
            rule.onNodeWithText("Mail history in 2 accounts")
                .assertIsDisplayed().assert(hasStateDescription("3 checked · 10 on device"))
            fake.answers["status"] = Json.encodeToJsonElement(Status(0, false))
            runBlocking { vm.sync.reread("work") }
            rule.onNodeWithText("$personal · Older mail").assert(hasStateDescription("5 on device · 90 in Gmail"))
            fake.answers["status"] = Json.encodeToJsonElement(listing)
            runBlocking { vm.sync.reread("work") }
            caption.performTouchInput { click() }
            row("All accounts").assertIsSelected()
            row(personal).assertIsDisplayed().assert(hasText("Older mail pending · 5 messages on device · 90 in Gmail"))
            row(work).assert(hasText("Older mail pending · 5 messages on device"))
            fake.answers["status"] = Json.encodeToJsonElement(listing.copy(historyResumeAt = NOW + 45))
            runBlocking { vm.sync.reread("personal") }
            row(personal).assert(hasText("Older mail resumes after", substring = true))
            fake.answers["status"] = Json.encodeToJsonElement(listing.copy(historyMessages = 7,
                historyStalled = true, historyRetryAfter = NOW + 600))
            runBlocking { vm.sync.reread("work") }
            row(work).assertIsDisplayed().assert(hasText("7 messages on device · Some folders paused until", substring = true))
            row(personal).assert(hasText("Older mail resumes after", substring = true))

            // Finishing the import removes the footer, but the same sheet must stay open.
            fake.answers["status"] = Json.encodeToJsonElement(Status(0, false))
            runBlocking { vm.sync.reread("work"); vm.sync.reread("personal") }
            row(work).assert(hasText("7 messages on device", substring = true).not())
            row("All accounts").assertIsSelected()
            rule.onNode(sheet and SemanticsMatcher.keyIsDefined(SemanticsActions.Dismiss))
                .performSemanticsAction(SemanticsActions.Dismiss)
            row("All accounts").assertDoesNotExist()
            caption.assertDoesNotExist()
            switcher.assert(hasStateDescription("All accounts"))
            assertNull(vm.filter)
            assertEquals(Place.Mail, vm.place)
            assertEquals(Folder.inbox, vm.folder)
        }
    }

    @Test fun folderWarningBringsOnlyTheFailedMailboxForwardAndRefreshesItInPlace() {
        val work = "alex@northwind.example"
        val personal = "alex@harbor.example"
        connect(work, personal)
        val fake = host.fake
        val gmail = fake.accounts.single { it.id == "personal" }
        val others = List(16) { gmail.copy(id = "other$it", email = "alex@office$it.example") }
        fake.accounts.addAll(0, others)
        fake.messages.removeAll { it.threadId != "quote" }
        fake.incomplete = true
        val pulls = mutableListOf<String>()
        fake.sync = { id -> pulls += id; SyncResult(false, 0) }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity { vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
            fun status(id: String, value: Status) {
                fake.answers["status"] = Json.encodeToJsonElement(value)
                runBlocking { vm.sync.reread(id) }
            }
            val failed = Status(0, false, historyStalled = true)
            status("personal", failed.copy(historyRetryAfter = NOW + 600))
            status("work", failed)
            val refresh = rule.onNodeWithContentDescription("Refresh Northwind")
            fun dismiss() {
                rule.onNode(sheet and SemanticsMatcher.keyIsDefined(SemanticsActions.Dismiss))
                    .performSemanticsAction(SemanticsActions.Dismiss)
                row("All accounts").assertDoesNotExist()
            }
            switcher.performClick()
            row(others.first().email).assertIsDisplayed()
            row(work).assertIsNotDisplayed()
            refresh.assertDoesNotExist()
            dismiss()

            rule.onNodeWithText("$work · Some folders couldn’t update").assertIsDisplayed().performClick()
            row("All accounts").assertIsSelected()
            row(work).assertIsDisplayed().assertIsNotSelected()
            row(personal).assertIsNotDisplayed()
            rule.onNodeWithContentDescription("Refresh Harbor").assertDoesNotExist()
            rule.onNodeWithContentDescription("Refresh Office0").assertDoesNotExist()
            val gate = CompletableDeferred<Unit>()
            host.microsoft.beforeSilent = { gate.await() }
            pulls.clear()
            fake.answers["status"] = Json.encodeToJsonElement(Status(0, false))
            refresh.assertIsDisplayed().assertIsEnabled().assertHasClickAction()
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
                .performTouchInput { click() }
            rule.onNodeWithContentDescription("Refreshing Northwind").assertIsNotEnabled()
            activity.onActivity { gate.complete(Unit) }
            refresh.assertDoesNotExist()
            row(work).assertIsDisplayed().assert(hasText("Some folders couldn’t update").not())
            row(personal).assertIsNotDisplayed()
            row("All accounts").assertIsSelected()
            assertNull(vm.filter)
            assertEquals(listOf("work"), pulls)
            dismiss()

            // A new opening follows the new notice. A provider hold has no manual retry.
            rule.onNodeWithText("$personal · Older mail paused until", substring = true).performClick()
            row(personal).assertIsDisplayed()
            row(work).assertIsNotDisplayed()
            rule.onNodeWithContentDescription("Refresh Harbor").assertDoesNotExist()
            row("All accounts").assertIsSelected()
            dismiss()

            status("personal", Status(0, false, historyPending = true))
            rule.onNodeWithText("$personal · Older mail").performClick()
            row(personal).assertIsDisplayed()
            rule.onNodeWithContentDescription("Refresh Harbor").assertDoesNotExist()
            row("All accounts").assertIsSelected()
        }
    }

    @Test fun scopedHistoryKeepsTheSelectedMailboxAndIgnoresOtherFolderFailures() {
        val work = "alex@northwind.example"
        connect(work, "alex@harbor.example")
        val fake = host.fake
        fake.incomplete = true
        fake.answers["status"] = Json.encodeToJsonElement(Status(0, false, historyStalled = true))
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.choose("work", Folder.sent)
            }
            rule.onNodeWithText("Some folders couldn’t update").performClick()
            row(work).assertIsSelected()
            row("All accounts").assertIsNotSelected()
            rule.onNodeWithContentDescription("Refresh Harbor").assertDoesNotExist()
            rule.onNodeWithContentDescription("Refresh Northwind").assertIsEnabled().performClick()
            row(work).assertIsSelected()
            assertEquals("work", vm.folderAccount)
            assertEquals(Folder.sent, vm.folder)
            fake.answers["status"] = Json.encodeToJsonElement(Status(0, false, historyStalled = true, retryAfter = NOW + 600))
            runBlocking { vm.sync.reread("work") }
            rule.onNodeWithContentDescription("Refresh Northwind").assertDoesNotExist()
            row(work).assertIsSelected()
        }
    }

    @Test fun folderRetrySurvivesConnectionFailuresUntilTheSelectedMailboxRecovers() {
        val work = "alex@northwind.example"
        connect(work, "alex@harbor.example")
        val fake = host.fake
        fake.incomplete = true
        fake.answers["status"] = Json.encodeToJsonElement(Status(0, false, historyStalled = true))
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.choose("work", Folder.sent)
            }
            rule.onNodeWithText("Some folders couldn’t update").performClick()
            val refresh = rule.onNode(sheet and hasContentDescription("Refresh Northwind"))
            val pulls = mutableListOf<String>()
            // The failed pull no longer has a saved folder warning to display.
            fake.answers.remove("status")
            fake.sync = { id ->
                pulls += id
                when (pulls.size) {
                    1 -> {
                        fake.offlineAccounts = setOf(id)
                        throw MailError("offline")
                    }
                    2 -> throw MailError("unavailable")
                    3 -> throw MailError("cancelled")
                    else -> {
                        fake.offlineAccounts = emptySet()
                        SyncResult(false, 0)
                    }
                }
            }
            for (warning in listOf("Offline", "Couldn’t refresh Inbox", "Couldn’t refresh Inbox")) {
                refresh.assertIsDisplayed().assertIsEnabled().performClick()
                ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
                row(work).assertIsSelected().assert(hasText(warning))
                assertTrue(vm.page!!.offline)
                rule.onNode(sheet and hasContentDescription("Refresh Harbor")).assertDoesNotExist()
            }
            refresh.assertIsEnabled().performClick()
            row(work).assertIsSelected().assert(hasText("Couldn’t refresh Inbox").not())
            refresh.assertDoesNotExist()
            assertEquals(List(4) { "work" }, pulls)
            assertEquals("work" to Folder.sent, vm.folderAccount to vm.folder)
        }
    }

    @Test fun twoPromotedMailboxesRetryIndependentlyWithoutLeavingAllAccounts() {
        val work = "alex@northwind.example"
        val personal = "alex@harbor.example"
        connect(work, personal)
        val fake = host.fake
        fake.incomplete = true
        fake.messages.removeAll { it.threadId != "quote" }
        val other = fake.accounts.single { it.id == "personal" }.copy(id = "other", email = "alex@office.example")
        fake.accounts.add(0, other)
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity { vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
            fake.answers["status"] = Json.encodeToJsonElement(Status(0, false, historyStalled = true))
            runBlocking { vm.sync.reread("work"); vm.sync.reread("personal") }
            rule.onNodeWithText("Folder sync issues in 2 accounts").performClick()
            val northwind = rule.onNode(sheet and hasContentDescription("Refresh Northwind"))
            val harbor = rule.onNode(sheet and hasContentDescription("Refresh Harbor"))
            val officeTop = row(other.email).getUnclippedBoundsInRoot().top
            for (address in listOf(work, personal)) {
                assertTrue(row(address).getUnclippedBoundsInRoot().top < officeTop)
            }
            rule.onNode(sheet and hasContentDescription("Refresh Office")).assertDoesNotExist()
            val pulls = mutableListOf<String>()
            fake.answers.remove("status")
            fake.sync = { id ->
                pulls += id
                if (pulls.size == 1) {
                    fake.offlineAccounts = setOf(id)
                    throw MailError("offline")
                }
                fake.offlineAccounts -= id
                SyncResult(false, 0)
            }
            northwind.assertIsEnabled().performClick()
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            row(work).assert(hasText("Offline"))
            assertEquals(setOf("work"), vm.page!!.offlineAccounts)
            northwind.assertIsEnabled()
            harbor.assertIsEnabled().performClick()
            harbor.assertDoesNotExist()
            row(personal).assertIsNotSelected().assert(hasText("Some folders couldn’t update").not())
            northwind.assertIsEnabled().performClick()
            northwind.assertDoesNotExist()
            row("All accounts").assertIsSelected()
            assertNull(vm.folderAccount)
            assertEquals(listOf("work", "personal", "work"), pulls)
        }
    }

    @Test fun folderRetriesRespectProviderPausesSignInAndIdentityErrors() {
        val work = "alex@northwind.example"
        val personal = "alex@harbor.example"
        connect(work, personal)
        val fake = host.fake
        fake.incomplete = true
        fake.messages.removeAll { it.threadId != "quote" }
        val failed = Status(0, false, historyStalled = true)
        fake.answers["status"] = Json.encodeToJsonElement(failed)
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.onNodeWithText("Folder sync issues in 2 accounts").performClick()
            lateinit var vm: Mailbox
            activity.onActivity { vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!! }
            val northwind = rule.onNode(sheet and hasContentDescription("Refresh Northwind"))
            val harbor = rule.onNode(sheet and hasContentDescription("Refresh Harbor"))
            host.microsoft.beforeSilent = { throw MailError("offline") }
            northwind.assertIsEnabled().performClick()
            row(work).assert(hasText("Offline"))
            fun status(value: Status) {
                fake.answers["status"] = Json.encodeToJsonElement(value)
                runBlocking { vm.sync.reread("work") }
            }
            status(failed.copy(historyRetryAfter = NOW + 600))
            northwind.assertDoesNotExist()
            status(failed.copy(retryAfter = NOW + 600))
            northwind.assertDoesNotExist()
            status(failed.copy(historyPending = true, historyResumeAt = NOW + 45))
            northwind.assertDoesNotExist()
            val change = AddressChange("work", work, "new@northwind.example", "review", NOW + 60)
            status(failed.copy(addressChange = change))
            northwind.assertDoesNotExist()
            row(work).assert(hasText("Review address in Settings"))
            status(failed.copy(addressChange = change.copy(accountId = "personal")))
            northwind.assertIsEnabled()
            status(failed)
            host.microsoft.beforeSilent = { throw MailError("unauthorized") }
            northwind.assertIsEnabled().performClick()
            row(work).assert(hasText("Sign-in expired"))
            northwind.assertDoesNotExist()
            rule.onNode(sheet and hasContentDescription("Sign in again to Northwind")).assertIsEnabled()
            fake.sync = { throw MailError("addressChanged") }
            harbor.assertIsEnabled().performClick()
            row(personal).assert(hasText("Couldn’t refresh Inbox"))
            harbor.assertDoesNotExist()
            row("All accounts").assertIsSelected()
            assertNull(host.microsoft.asked)
        }
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun gmailProgressWrapsAtLargeTextAndOpensAccountDetails() {
        RuntimeEnvironment.setFontScale(2f)
        val personal = "alex@harbor.example"
        connect("alex@northwind.example", personal)
        val fake = host.fake
        fake.accounts.replaceAll { it.copy(provider = Provider.gmail) }
        fake.messages.removeAll { it.threadId != "quote" }
        fake.incomplete = true
        fake.answers["status"] = Json.encodeToJsonElement(
            Status(0, false, historyPending = true, historyMessages = 1200, historyTotal = 9100))
        ActivityScenario.launch(MainActivity::class.java).use {
            val count = NumberFormat.getIntegerInstance()
            val title = "Older mail in 2 accounts"
            val progress = "${count.format(2400)} on device · ${count.format(18200)} in Gmail"
            rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText(title))
            rule.onNodeWithText(title).performScrollTo().assertIsDisplayed()
                .assert(hasStateDescription(progress)).assertHeightIsAtLeast(48.dp).performClick()
            val detail = "Older mail pending · ${count.format(1200)} messages on device · ${count.format(9100)} in Gmail"
            row(personal).assert(hasText(detail))
            val layout = mutableListOf<TextLayoutResult>()
            rule.onAllNodes(sheet and hasText(detail), useUnmergedTree = true).assertCountEquals(2)[0]
                .performScrollTo().assertIsDisplayed()
                .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layout) }
            assertTrue(layout.single().lineCount > 1)
            assertFalse(layout.single().hasVisualOverflow)
        }
    }

    @Test fun incompleteMailWithoutHistoryIsPlainText() {
        val fake = host.fake.install()
        fake.messages.removeAll { it.threadId != "quote" }
        fake.incomplete = true
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithText("Some mail has not been downloaded yet.").assertIsDisplayed().assertHasNoClickAction()
        }
    }

    @Test fun searchChecksOnlyOutlookAndOnlyChangesScopeWhenAnAccountIsChosen() {
        val work = "alex@northwind.example"
        val personal = "alex@harbor.example"
        connect(work, personal)
        host.fake.inboxCheckedAt["work"] = NOW - 3600
        val pulls = mutableListOf<String>()
        host.fake.sync = { id ->
            pulls += id
            SyncResult(false, 0)
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("quote is:unread")
            query.performTextInputSelection(TextRange(3))
            scope.assert(hasStateDescription("All accounts")).assertHasClickAction()
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
                .performTouchInput { click() }
            row("All accounts").assertIsSelected()
            fun checked() = row(work).fetchSemanticsNode().config[SemanticsProperties.Text]
                .single { it.text.startsWith("Inbox checked ") }.text
            val previous = checked()
            row(work).assertIsNotSelected()
            row(personal).assertIsNotSelected()
            pulls.clear()
            val gate = CompletableDeferred<Unit>()
            host.microsoft.beforeSilent = { gate.await() }
            host.fake.sync = { id ->
                pulls += id
                host.fake.inboxCheckedAt[id] = NOW
                SyncResult(false, 0)
            }
            val refresh = rule.onNodeWithContentDescription("Refresh Northwind")
            refresh.assertIsEnabled().performTouchInput { click() }
            rule.onNodeWithContentDescription("Refreshing Northwind").assertIsNotEnabled()
            row("All accounts").assertIsSelected()
            activity.onActivity { gate.complete(Unit) }
            refresh.assertIsEnabled()
            assertEquals(listOf("work"), pulls)
            assertNotEquals(previous, checked())
            row(work).assertIsNotSelected()
            row(personal).performTouchInput { click() }
            query.assertIsFocused().assertTextEquals("quote is:unread").assert(hasStateDescription(personal))
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.TextSelectionRange, TextRange(3)))
            scope.assert(hasStateDescription(personal)).performClick()
            row(personal).assertIsSelected()
            refresh.performClick()
            row(personal).assertIsSelected()
            rule.onNode(sheet and SemanticsMatcher.keyIsDefined(SemanticsActions.Dismiss))
                .performSemanticsAction(SemanticsActions.Dismiss)
            query.assertIsFocused().assertTextEquals("quote is:unread").assert(hasStateDescription(personal))
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.TextSelectionRange, TextRange(3)))
            scope.performClick()
            row("All accounts").performClick()
            query.assertIsFocused().assert(hasStateDescription("All accounts")).performTextInput("X")
            query.assertTextEquals("quoXte is:unread")
            assertEquals(listOf("work", "work"), pulls)
            assertNull(host.microsoft.asked)
        }
    }

    @Test fun searchInOneConnectedAccountCanCheckWithoutSwitchingOrClearingTheQuery() {
        val work = "alex@northwind.example"
        connect(work, "alex@harbor.example")
        host.fake.accounts.removeAll { it.id != "work" }
        host.fake.messages.removeAll { it.accountId != "work" }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                vm.choose("work", Folder.sent)
            }
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("quote")
            scope.assert(hasStateDescription(work)).performClick()
            row("All accounts").assertDoesNotExist()
            rule.onNodeWithContentDescription("Refresh Northwind").assertIsEnabled().performClick()
            row(work).assertIsSelected().performClick()
            query.assertIsFocused().assertTextEquals("quote")
            rule.onNodeWithContentDescription("Close search").performClick()
            rule.waitForIdle()
            assertFalse(vm.searching)
            assertEquals("work" to Folder.sent, vm.filter to vm.folder)
        }
    }

    @Test fun switchingSearchAccountsNeedsAnotherTapToSearchOnline() {
        val work = "alex@northwind.example"
        val personal = "alex@harbor.example"
        connect(work, personal)
        val fake = host.fake
        fake.incomplete = true
        fake.answers["remoteSearch"] = Json.parseToJsonElement("""{"more":true,"changed":0,"incomplete":true}""")
        fun online() = fake.operations("remoteSearch").map { it.getValue("accountId").jsonPrimitive.content }
        val searchOnline = rule.onNode(hasText("Search mail not on this device") and hasClickAction())
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            switcher.performClick()
            row(work).performClick()
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("invoice")
            query.performTextInputSelection(TextRange(2))
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            searchOnline.assertIsDisplayed().performClick()
            rule.onNode(hasText("Find more online") and hasClickAction()).assertIsDisplayed()
            assertEquals(listOf("work"), online())

            scope.performClick()
            row(personal).performClick()
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            query.assertTextEquals("invoice").assert(hasStateDescription(personal))
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.TextSelectionRange, TextRange(2)))
            assertEquals("personal", fake.operations("list").last().getValue("accountId").jsonPrimitive.content)
            assertEquals(listOf("work"), online())
            searchOnline.assertIsDisplayed().performClick()
            rule.waitForIdle()
            assertEquals(listOf("work", "personal"), online())
            activity.onActivity { ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!.saveSearch("Harbor invoices") }
            rule.onNodeWithContentDescription("Clear search").performClick()
            scope.performClick()
            row(work).performClick()
            rule.onNode(hasText("Harbor invoices") and hasClickAction()).performClick()
            query.assertTextEquals("invoice").assert(hasStateDescription(personal))
            searchOnline.assertIsDisplayed()
            assertEquals(listOf("work", "personal"), online())
            rule.onNodeWithContentDescription("Close search").performClick()
            switcher.assert(hasStateDescription(work))
            assertEquals(listOf("work", "personal"), online())
        }
    }

    private fun installSavedSearches(sharedDomain: Boolean = false) {
        val fake = host.fake.install()
        if (sharedDomain) fake.accounts.replaceAll { it.copy(email = "alex.${it.id}.receipts@northwind.example") }
        fake.accounts += Account("third", Provider.gmail, "alex@studio.example", "Studio", emptyList(), "", true)
        runBlocking {
            for (owner in fake.accounts) {
                if (owner.id != "third") host.engine.saveSearch(owner.id, "Quotes", "quote")
                host.engine.saveSearch(owner.id, "Invoices", "invoice")
            }
            host.engine.saveSearch("work", "Proofs", "Proofs")
        }
    }

    @Test fun savedSearchRowsAndDeleteActionsIdentifyTheSameMailbox() {
        installSavedSearches()
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithContentDescription("Search").performClick()
            fun saved(name: String, detail: String) = rule.onNode(hasText(name) and hasText(detail) and hasClickAction())
            saved("Invoices", "All accounts · invoice").assertIsDisplayed()
            rule.onNodeWithContentDescription("Delete Invoices from All accounts").assertIsDisplayed()
            saved("Proofs", "Work").assertIsDisplayed()
            rule.onNodeWithContentDescription("Delete Proofs from Work").assertIsDisplayed()
            val work = saved("Quotes", "Work · quote")
            val personal = saved("Quotes", "Personal · quote")
            work.assertIsDisplayed()
            personal.assertIsDisplayed()
            rule.onAllNodes(hasText("Quotes") and hasClickAction()).assertCountEquals(2)
            rule.onNodeWithContentDescription("Delete Quotes from Work").performClick()
            work.assertDoesNotExist()
            personal.assertIsDisplayed()
            rule.onNodeWithContentDescription("Delete Quotes from Personal").assertIsDisplayed()
            rule.onNode(hasText("Undo") and hasClickAction()).performClick()
            work.assertIsDisplayed()
            personal.performClick()
            query.assertTextEquals("quote").assert(hasStateDescription("alex@harbor.example"))
            rule.onNodeWithText("Save search").assertDoesNotExist()
            scope.performClick()
            row("alex@studio.example").performClick()
            query.assertTextEquals("quote").assert(hasStateDescription("alex@studio.example"))
            rule.onNode(hasText("Save search") and hasClickAction()).assertIsDisplayed()
            rule.onNodeWithContentDescription("Clear search").performClick()
            saved("Invoices", "All accounts · invoice").performClick()
            query.assertTextEquals("invoice").assert(hasStateDescription("All accounts"))
            rule.onNodeWithText("Save search").assertDoesNotExist()
            assertTrue(host.fake.operations("remoteSearch").isEmpty())
        }
    }

    @Test fun savedSearchNameConflictKeepsTheDialogOpenForAnotherName() {
        installSavedSearches()
        runBlocking { host.engine.saveSearch("personal", "Quotes", "estimate") }
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("ceramics")
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
            rule.onNode(hasText("Save search") and hasClickAction()).performClick()
            val name = rule.onNode(sheet and hasSetTextAction())
            val save = rule.onNode(sheet and hasText("Save") and hasClickAction())
            name.performTextReplacement(" Quotes ")
            rule.onNodeWithText("Name in use. Choose another name.").assertIsDisplayed()
            save.assertIsNotEnabled()
            name.performTextReplacement("Pottery")
            save.assertIsEnabled().performClick()
            query.assertTextEquals("ceramics")
            rule.onNodeWithContentDescription("Clear search").performClick()
            rule.onNode(hasText("Pottery") and hasText("All accounts · ceramics")).assertIsDisplayed()
            rule.onNode(hasText("Quotes") and hasText("Work · quote")).assertIsDisplayed()
            rule.onNode(hasText("Quotes") and hasText("Personal · estimate")).assertIsDisplayed()
        }
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun savedSearchCopiesUseFullAddressesForSharedDomainsAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        installSavedSearches(sharedDomain = true)
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithContentDescription("Search").performClick()
            for (id in listOf("personal", "work")) {
                val address = "alex.$id.receipts@northwind.example"
                rule.onNodeWithContentDescription("Delete Quotes from $address").performScrollTo().assertIsDisplayed()
                rule.onNode(hasText("Quotes") and hasText("$address · quote") and hasClickAction())
                    .performScrollTo().assertIsDisplayed().performClick()
                query.assertTextEquals("quote").assert(hasStateDescription(address))
                rule.onNodeWithContentDescription("Clear search").performClick()
            }
        }
    }

    private fun checkSearchTargets() {
        val controls = listOf(scope, query) + listOf("Close search", "Clear search", "Add a filter")
            .map { rule.onNodeWithContentDescription(it) }
        val bounds = controls.map { it.assertIsDisplayed().fetchSemanticsNode().touchBoundsInRoot }
        val minimum = with(rule.density) { 48.dp.toPx() } - 1
        bounds.forEachIndexed { index, area ->
            assertTrue("Small search target at $area", area.width >= minimum && area.height >= minimum)
            for (other in bounds.take(index)) assertFalse("Overlapping search targets $area and $other", area.overlaps(other))
        }
    }

    @Config(qualifiers = "w320dp-h640dp-420dpi")
    @Test fun searchAddressCanPanWithoutOpeningTheSheetOrMovingTheCaret() = checkAddress(1f)

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun searchAddressAndActionsStaySeparateAtLargeText() = checkAddress(2f)

    private fun checkAddress(scale: Float) {
        RuntimeEnvironment.setFontScale(scale)
        val work = "alex.print.proofs@northwind.example"
        connect(work, "alex.studio.orders@northwind.example")
        ActivityScenario.launch(MainActivity::class.java).use {
            switcher.performClick()
            row(work).performScrollTo().performClick()
            rule.onNodeWithContentDescription("Search").performClick()
            val start = query.fetchSemanticsNode().boundsInRoot.left
            query.performTextInput("proof is:unread")
            assertEquals(start, query.fetchSemanticsNode().boundsInRoot.left, 1f)
            query.performTextInputSelection(TextRange(3))
            checkSearchTargets()
            scope.assert(hasStateDescription(work))
            val label = rule.onNode(hasText(work) and
                SemanticsMatcher.keyIsDefined(SemanticsProperties.HorizontalScrollAxisRange), useUnmergedTree = true)
            val scroll = label.fetchSemanticsNode().config[SemanticsProperties.HorizontalScrollAxisRange]
            assertEquals(0f, scroll.value())
            label.performTouchInput { swipeLeft() }
            rule.waitForIdle()
            assertTrue(scroll.value() > 0)
            row(work).assertDoesNotExist()
            query.assertIsFocused().assert(SemanticsMatcher.expectValue(SemanticsProperties.TextSelectionRange, TextRange(3)))
            label.performTouchInput { click() }
            row(work).performScrollTo().assertIsSelected()
            val refresh = rule.onNodeWithContentDescription("Refresh $work").performScrollTo().assertIsDisplayed()
            val select = row(work).fetchSemanticsNode().touchBoundsInRoot
            val check = refresh.fetchSemanticsNode().touchBoundsInRoot
            assertTrue(select.right <= check.left)
            row("All accounts").performScrollTo().performClick()
            checkSearchTargets()
            val all = rule.onNodeWithText("All accounts", useUnmergedTree = true).fetchSemanticsNode()
            assertEquals(0f, all.config[SemanticsProperties.HorizontalScrollAxisRange].maxValue())
            query.assertIsFocused().performTextInput("X")
            query.assertTextEquals("proXof is:unread")
        }
    }

    @OptIn(ExperimentalTestApi::class)
    @Config(qualifiers = "w1280dp-h800dp-land-mdpi")
    @Test fun searchAccountsOpenByKeyboardBesideTheWideSidebar() {
        connect("alex@northwind.example", "alex@harbor.example")
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("quote")
            rule.onNodeWithContentDescription("Mailboxes").assertIsDisplayed()
            checkSearchTargets()
            activity.onActivity { it.window.decorView.requestFocusFromTouch() }
            scope.performSemanticsAction(SemanticsActions.RequestFocus) { assertTrue(it()) }
            scope.performKeyInput { pressKey(Key.Enter) }
            row("alex@northwind.example").performClick()
            query.assertTextEquals("quote").assert(hasStateDescription("alex@northwind.example"))
            rule.onNodeWithContentDescription("Mailboxes").assertIsDisplayed().performClick()
            row("alex@harbor.example").performClick()
            query.assertTextEquals("quote").assert(hasStateDescription("alex@harbor.example"))
            rule.onNodeWithContentDescription("Close search").performClick()
            switcher.assert(hasStateDescription("alex@harbor.example"))
        }
    }

    @Test fun searchKeepsSignInSeparateFromNarrowingAndRefreshing() {
        val work = "alex@northwind.example"
        connect(work, "alex@harbor.example")
        host.microsoft.beforeSilent = { if (host.microsoft.asked == null) throw MailError("unauthorized") }
        host.microsoft.asking = { Grant("work", "test-work") }
        ActivityScenario.launch(MainActivity::class.java).use {
            switcher.performClick()
            row("alex@harbor.example").performClick()
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("quote")
            query.performTextInputSelection(TextRange(2, 4))
            scope.performClick()
            row(work).assertIsNotSelected().assert(hasText("Sign-in expired"))
            rule.onNodeWithContentDescription("Refresh Northwind").assertDoesNotExist()
            assertNull(host.microsoft.asked)
            rule.onNodeWithContentDescription("Sign in again to Northwind").performClick()
            rule.waitForIdle()
            assertEquals(work, host.microsoft.asked)
            query.assertIsFocused().assertTextEquals("quote").assert(hasStateDescription("alex@harbor.example"))
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.TextSelectionRange, TextRange(2, 4)))
        }
    }

    @Test fun searchHonorsAReadPauseWithoutDisablingTheOtherMailbox() {
        connect("alex@northwind.example", "alex@harbor.example")
        host.fake.sync = { id -> SyncResult(false, 0, resumeAt = if (id == "work") NOW + 120 else null) }
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithContentDescription("Search").performClick()
            scope.performClick()
            rule.onNodeWithContentDescription("Refresh Northwind").assertIsNotEnabled()
            rule.onNodeWithContentDescription("Refresh Harbor").assertIsEnabled()
            row("alex@northwind.example").performClick()
            query.assertIsFocused().assert(hasStateDescription("alex@northwind.example"))
        }
    }

    @Test fun searchInSampleMailCanNarrowWithoutOfferingRefresh() {
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("quote")
            scope.performClick()
            rule.onAllNodes(sheet and hasContentDescription("Refresh", substring = true)).assertCountEquals(0)
            row("alex@northwind.example").performClick()
            query.assertTextEquals("quote").assert(hasStateDescription("alex@northwind.example"))
            assertTrue(host.fake.operations("sync").isEmpty())
        }
    }

    @Config(qualifiers = "w1400dp-h860dp-land-mdpi")
    @Test fun sidebarBadgeChangesOnlyWhenTheTemporarySearchAccountIsChosenPermanently() {
        inboxCount(9)
        ActivityScenario.launch(MainActivity::class.java).use {
            sidebar("Inbox").assert(hasStateDescription("9 unread conversations"))
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("quote")
            inboxCount(2)
            scope.performClick()
            row("alex@northwind.example").performClick()
            query.assert(hasStateDescription("alex@northwind.example"))
            sidebar("Inbox").assert(hasStateDescription("9 unread conversations"))
            rule.onNodeWithContentDescription("Mailboxes").performClick()
            row("Inbox").assert(hasStateDescription("9 unread conversations"))
            row("alex@northwind.example").performClick()
            query.assert(hasStateDescription("alex@northwind.example"))
            sidebar("Inbox").assert(hasStateDescription("2 unread conversations"))
            assertEquals(listOf(null, "work"), countAccounts())
            sidebar("Inbox").performClick()
            switcher.assert(hasStateDescription("alex@northwind.example"))
        }
    }

    @Config(qualifiers = "w1400dp-h860dp-land-mdpi")
    @Test fun sidebarInboxLeavesTemporarySearchScopeAndShowsBothAccounts() =
        checkFolderFromSearch(Folder.inbox)

    @Config(qualifiers = "w1400dp-h860dp-land-mdpi")
    @Test fun sidebarDoneLeavesTemporarySearchScopeAndKeepsTheChosenFolder() =
        checkFolderFromSearch(Folder.archive)

    @Config(qualifiers = "w1400dp-h860dp-land-mdpi")
    @Test fun mailboxesSheetSentLeavesTemporarySearchScopeAndKeepsTheChosenFolder() =
        checkFolderFromSearch(Folder.sent, fromSheet = true)

    private fun checkFolderFromSearch(folder: Folder, fromSheet: Boolean = false) {
        inboxCount(9)
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("quote")
            scope.performClick()
            row("alex@northwind.example").performClick()
            query.assertTextEquals("quote").assert(hasStateDescription("alex@northwind.example"))
            sidebar("Inbox").assert(hasStateDescription("9 unread conversations"))
            assertEquals(listOf(null), countAccounts())
            if (fromSheet) {
                rule.onNodeWithContentDescription("Mailboxes").performClick()
                row("All accounts").assertIsSelected()
                row("alex@northwind.example").assertIsNotSelected()
                row(folder.title).performScrollTo().performClick()
            } else sidebar(folder.title).performClick()
            rule.waitForIdle()
            activity.onActivity {
                val vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                assertFalse(vm.searching)
                assertEquals(folder, vm.folder)
                assertNull(vm.filter)
                if (folder == Folder.inbox) assertEquals(setOf("work", "personal"), vm.page!!.rows.map { it.accountId }.toSet())
            }
            switcher.assert(hasStateDescription("All accounts"))
        }
    }

    @Config(qualifiers = "w1400dp-h860dp-land-mdpi")
    @Test fun sidebarDraftsShowsBothAccountsDuringTemporaryWorkSearch() =
        checkBoxFromSearch(Place.Drafts)

    @Config(qualifiers = "w1400dp-h860dp-land-mdpi")
    @Test fun mailboxesSheetOutboxShowsBothAccountsDuringTemporaryWorkSearch() =
        checkBoxFromSearch(Place.Outbox)

    @Test fun queuedReplyFromASearchResultOpensOnlyItsOwnOutbox() =
        checkBoxFromSearch(Place.Outbox, fromThread = true)

    private fun checkBoxFromSearch(destination: Place, fromThread: Boolean = false) {
        val fake = host.fake.install()
        for (account in fake.accounts) {
            val id = account.id
            fake.drafts["draft-$id"] = Draft("draft-$id", id, subject = "Draft $id", revision = 1)
            fake.outbox[id] = Outbox(id, id, "Scheduled $id", NOW + 7200, "queued", "send-$id",
                if (id == "work") "quote" else null)
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("quote")
            scope.performClick()
            row("alex@northwind.example").performClick()
            query.assert(hasStateDescription("alex@northwind.example"))
            if (fromThread) {
                rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
                rule.onNode(hasText("Reply in Outbox") and hasClickAction()).performClick()
            } else {
                sidebar("Drafts").assert(hasText("2"))
                sidebar("Outbox").assert(hasText("2"))
                if (destination == Place.Drafts) sidebar("Drafts").performClick()
                else {
                    rule.onNodeWithContentDescription("Mailboxes").performClick()
                    row("Drafts").assert(hasText("2"))
                    row("Outbox").assert(hasText("2")).performClick()
                }
            }
            rule.waitForIdle()
            val expected = if (fromThread) "work" else null
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                assertEquals(destination, vm.place)
                assertFalse(vm.searching)
                assertEquals(expected, vm.filter)
                val accounts = if (destination == Place.Drafts) vm.shownDrafts.map { draft -> draft.accountId }
                    else vm.shownOutbox.map { item -> item.accountId }
                assertEquals(if (fromThread) setOf("work") else setOf("work", "personal"), accounts.toSet())
                it.onBackPressedDispatcher.onBackPressed()
            }
            rule.waitForIdle()
            assertEquals(Place.Mail, vm.place)
            assertEquals(expected to Folder.inbox, vm.filter to vm.folder)
            assertNull(vm.returnPosition)
        }
    }

    @Test fun closeSearchRestoresTheScrolledUnifiedInboxAfterClearingTheQuery() =
        checkSearchReturn(SearchCase.Clear, unified = true)

    @Test fun backFromSearchRestoresTheScrolledAccountAndFolder() =
        checkSearchReturn(SearchCase.Switch, unified = false)

    @Test fun closeSearchRestoresTheScrolledInboxWithoutChangingAccounts() =
        checkSearchReturn(SearchCase.Unchanged, unified = true)

    @Test fun closeSearchRestoresTheSameRowAfterMailArrivesAndTheActivityIsRecreated() =
        checkSearchReturn(SearchCase.Arrival, unified = true)

    @Test fun retryAfterClosingSearchRestoresTheScrolledAccountAndFolder() =
        checkSearchReturn(SearchCase.Retry, unified = false)

    @Test fun backFromAnOpenedSearchResultKeepsTheTemporaryScopeUntilTheNextBack() =
        checkSearchReturn(SearchCase.Reader, unified = false)

    @Test fun backFromASavedSearchRestoresTheScrolledAccountAndFolder() =
        checkSearchReturn(SearchCase.Saved, unified = false)

    private enum class SearchCase { Unchanged, Switch, Clear, Arrival, Retry, Reader, Saved }

    private fun checkSearchReturn(action: SearchCase, unified: Boolean) {
        val account = if (unified) null else "personal"
        val folder = if (unified) Folder.inbox else Folder.sent
        val fake = host.fake.install()
        val original = fake.messages.first { it.accountId == "personal" && it.folder == "inbox" }
        val work = fake.messages.first { it.accountId == "work" && it.folder == "inbox" && it.threadId == "quote" }
        fake.messages.clear()
        fake.messages += work
        fake.messages += (1..120).map { index ->
            original.copy(id = "m$index", threadId = "t$index", subject = "Order $index",
                at = NOW - index, folder = folder.name)
        }
        ActivityScenario.launch(MainActivity::class.java).use { activity ->
            rule.waitForIdle()
            lateinit var vm: Mailbox
            activity.onActivity {
                vm = ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox!!
                if (action == SearchCase.Saved) {
                    vm.choose("work")
                    vm.search("quote", 0)
                    vm.saveSearch("Work quotes")
                }
                vm.choose(account, folder)
            }
            rule.waitForIdle()
            activity.onActivity { vm.more() }
            rule.waitForIdle()
            val list = rule.onNode(hasScrollToIndexAction())
            list.performScrollToIndex(64)
            list.performSemanticsAction(SemanticsActions.ScrollBy) { it(0f, 31f) }
            rule.waitForIdle()
            val subject = vm.page!!.rows[63].subject
            val anchor = rule.onNode(hasText(subject) and hasClickAction())
            val top = anchor.assertIsDisplayed().getUnclippedBoundsInRoot().top
            assertTrue(top < list.getBoundsInRoot().top)

            rule.onNodeWithContentDescription("Search").performClick()
            query.performTextInput("quote")
            if (action != SearchCase.Unchanged) {
                scope.performClick()
                row("alex@northwind.example").performClick()
                query.assertTextEquals("quote").assert(hasStateDescription("alex@northwind.example"))
            }
            if (action == SearchCase.Clear) {
                rule.onNodeWithContentDescription("Clear search").performClick()
                query.assertIsFocused().assert(hasStateDescription("alex@northwind.example"))
                assertTrue(vm.searching)
                assertTrue(vm.query.isEmpty())
                assertEquals("work", vm.filter)
            }
            if (action == SearchCase.Saved) {
                rule.onNodeWithContentDescription("Clear search").performClick()
                scope.performClick()
                row("All accounts").performClick()
                rule.onNode(hasText("Work quotes") and hasClickAction()).performClick()
                query.assertTextEquals("quote").assert(hasStateDescription("alex@northwind.example"))
                assertEquals(setOf("work"), vm.searches.single().accounts)
            }
            if (action == SearchCase.Arrival) {
                fake.messages += original.copy(id = "new", threadId = "new", subject = "Arrival", at = NOW + 1)
                activity.recreate()
                query.assertTextEquals("quote").assert(hasStateDescription("alex@northwind.example"))
            }
            if (action == SearchCase.Reader) {
                query.performTextInputSelection(TextRange(3))
                ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
                rule.onNode(hasText(work.subject, substring = true) and hasClickAction()).performClick()
                rule.waitForIdle()
                assertEquals(ThreadKey("work", "quote"), vm.opened)
                activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }
                query.assertTextEquals("quote").assert(hasStateDescription("alex@northwind.example"))
                    .assert(SemanticsMatcher.expectValue(SemanticsProperties.TextSelectionRange, TextRange(3)))
                assertNull(vm.opened)
                assertTrue(vm.searching)
            }
            if (action == SearchCase.Retry) fake.failures["list"] = "storage"
            if (unified) rule.onNodeWithContentDescription("Close search").performClick()
            else activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }
            rule.waitForIdle()
            assertFalse(vm.searching)
            assertEquals(account to folder, vm.filter to vm.folder)
            assertNull(vm.selected)
            if (action == SearchCase.Retry) {
                assertEquals("storage", vm.listProblem)
                assertNull(vm.page)
                fake.failures.remove("list")
                rule.onNode(hasText("Try again") and hasClickAction()).performClick()
                rule.waitForIdle()
            }
            assertEquals(top, anchor.assertIsDisplayed().getUnclippedBoundsInRoot().top)
            assertNull(vm.returnPosition)
        }
    }

    private fun addressLine(label: String, within: SemanticsMatcher): TextLayoutResult {
        val result = mutableListOf<TextLayoutResult>()
        rule.onNode(hasText(label) and hasAnyAncestor(within), useUnmergedTree = true)
            .assertIsDisplayed().performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(result) }
        return result.single().also {
            assertEquals(1, it.lineCount)
            assertEquals(TextOverflow.MiddleEllipsis, it.layoutInput.overflow)
        }
    }

    @Test fun inboxAndSearchShowTheAddressAndKeepTheCombinedInboxDistinct() {
        val work = "alex@northwind.example"
        val personal = "sam@harbor.example"
        connect(work, personal)
        ActivityScenario.launch(MainActivity::class.java).use {
            val title = rule.onNode(hasText("Inbox") and isHeading())
            title.assertTextEquals("Inbox", "All accounts")
            val initial = title.getUnclippedBoundsInRoot()
            switcher.performClick()
            row(work).performClick()
            title.assertTextEquals("Inbox", work)
            assertFalse(addressLine(work, isHeading()).isLineEllipsized(0))
            assertEquals(initial, title.getUnclippedBoundsInRoot())
            rule.onNodeWithContentDescription("Search").performClick()
            val before = query.getUnclippedBoundsInRoot()
            query.performTextInput("quote")
            assertFalse(addressLine(work, hasContentDescription("Search accounts")).isLineEllipsized(0))
            scope.assert(hasText(work)).performClick()
            row(personal).performClick()
            scope.assert(hasText(personal))
            query.assertTextEquals("quote").assert(hasStateDescription(personal))
            assertEquals(before.left, query.getUnclippedBoundsInRoot().left)
            assertEquals(before.top, query.getUnclippedBoundsInRoot().top)
            rule.onNodeWithContentDescription("Close search").performClick()
            title.assertTextEquals("Inbox", work)
            switcher.performClick()
            row("All accounts").performClick()
            title.assertTextEquals("Inbox", "All accounts")
            assertEquals(initial, title.getUnclippedBoundsInRoot())
        }
    }

    @Config(qualifiers = "w320dp-h640dp-night-mdpi")
    @Test fun oneMailboxKeepsBothEndsOfALongAddressAtLargeText() {
        RuntimeEnvironment.setFontScale(2f)
        val work = "alex.print.proofs.and.receipts@northwind.example"
        connect(work, "sam@harbor.example")
        host.fake.accounts.removeAll { it.id != "work" }
        host.fake.messages.removeAll { it.accountId != "work" }
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.onNode(hasText("Inbox") and isHeading()).assertTextEquals("Inbox", work)
            rule.onNodeWithContentDescription("Accounts").assert(hasStateDescription(work))
            assertTrue(addressLine(work, isHeading()).isLineEllipsized(0))
            rule.onNodeWithContentDescription("Search").performClick()
            scope.assert(hasText(work)).assert(hasStateDescription(work))
            query.performTextInput("order")
            checkSearchTargets()
            assertTrue(addressLine(work, hasContentDescription("Search accounts")).isLineEllipsized(0))
            scope.performClick()
            row(work).performScrollTo().assertIsSelected()
            row("All accounts").assertDoesNotExist()
        }
    }

    @Test fun theActiveProviderFollowsTheMailboxAndClearsForAllAccounts() {
        val work = "alex@northwind.example"
        val personal = "alex@harbor.example"
        connect(work, personal)
        ActivityScenario.launch(MainActivity::class.java).use {
            switcher.assertContentDescriptionEquals("Switch account").assert(hasStateDescription("All accounts")).performClick()
            row(personal).assert(hasStateDescription("Gmail")).assertIsNotSelected()
            row(work).assert(hasStateDescription("Outlook")).performClick()
            switcher.assertContentDescriptionEquals("Switch account", "Outlook").assert(hasStateDescription(work)).performClick()
            row(work).assertIsSelected()
            row(personal).performClick()
            switcher.assertContentDescriptionEquals("Switch account", "Gmail").assert(hasStateDescription(personal)).performClick()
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
            switcher.assertContentDescriptionEquals("Switch account").assert(hasStateDescription(work))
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
