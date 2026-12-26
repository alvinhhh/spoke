package org.spoke.mail

import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
import kotlinx.coroutines.*
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

private val response = Json.parseToJsonElement(
    """{"inbox":12,"important":1,"needsReply":3,"waiting":0,"newsletters":8,"incomplete":true}"""
)

class InboxCountsTest {
    @Test fun unifiedAndFilteredRequestsUseTheExactWireFields() = runBlocking {
        val fake = FakeEngine()
        fake.answers["inboxCounts"] = response
        val engine = Engine(fake, 1L)
        try {
            val counts = engine.inboxCounts()
            assertEquals(InboxCounts(12, 1, 3, 0, 8, true), counts)
            assertEquals(counts, engine.inboxCounts("work"))
            assertEquals(listOf(
                Json.parseToJsonElement("""{"op":"inboxCounts"}"""),
                Json.parseToJsonElement("""{"op":"inboxCounts","accountId":"work"}"""),
            ), fake.operations("inboxCounts"))
            assertEquals(mapOf(Folder.inbox to 12, Folder.important to 1, Folder.needsReply to 3, Folder.newsletters to 8),
                Folder.entries.mapNotNull { folder -> counts.forFolder(folder)?.let { folder to it.unread } }.toMap())
            assertEquals("1 unread conversation, count incomplete", counts.forFolder(Folder.important)?.description)
            assertEquals("12*", counts.forFolder(Folder.inbox)?.label(rail = false))
        } finally { engine.close() }
    }

    private val key = InboxCountKey(null, listOf("work", "home"), 1L)
    private val counts = InboxCounts(5, 1, 2, 0, 2, false)

    @Test fun concurrentViewsShareReadsUntilTheAccountOrVersionChanges() = runTest {
        val calls = mutableListOf<String?>()
        val store = InboxCountStore { id -> calls += id; yield(); counts }
        store.version = key.version
        val sidebar = async { store.load(key) }
        val sheet = async { store.load(key) }
        assertEquals(counts, sidebar.await())
        assertEquals(counts, sheet.await())
        assertEquals(counts, store.load(key))
        val work = key.copy(accountId = "work")
        assertEquals(counts, store.load(work))
        store.version = 2L
        assertNull(store.load(work))
        assertEquals(counts, store.load(work.copy(version = 2L)))
        assertEquals(listOf(null, "work", "work"), calls)
    }

    @Test fun changedVersionAndCancelledReadsCannotPopulateTheCache() = runTest {
        var calls = 0
        val firstStarted = CompletableDeferred<Unit>()
        val firstRelease = CompletableDeferred<Unit>()
        val nextStarted = CompletableDeferred<Unit>()
        val nextRelease = CompletableDeferred<Unit>()
        val store = InboxCountStore {
            when (++calls) {
                1 -> { firstStarted.complete(Unit); firstRelease.await() }
                2 -> { nextStarted.complete(Unit); withContext(NonCancellable) { nextRelease.await() } }
            }
            counts
        }
        store.version = key.version
        val first = async { store.load(key) }
        firstStarted.await()
        store.version = 2L
        firstRelease.complete(Unit)
        assertNull(first.await())
        val latest = key.copy(version = 2L)
        val cancelled = launch { store.load(latest) }
        nextStarted.await()
        cancelled.cancel()
        nextRelease.complete(Unit)
        cancelled.join()
        assertTrue(cancelled.isCancelled)
        assertEquals(counts, store.load(latest))
        assertEquals(3, calls)
    }

    @Test fun failedAccountReadDoesNotReuseUnifiedCounts() = runTest {
        val store = InboxCountStore { account ->
            if (account != null) throw MailError("storage")
            counts
        }
        store.version = key.version
        assertEquals(counts, store.load(key))
        assertNull(store.load(key.copy(accountId = "work")))
    }
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class InboxCountsScreenTest {
    @get:Rule val rule = createEmptyComposeRule()

    @Test fun phoneReadsOnlyForTheSheetAndReusesCountsAfterChoosingAFolder() {
        val fake = (RuntimeEnvironment.getApplication() as TestApp).host.fake
        fake.answers["inboxCounts"] = response
        // The heading and account switch also show the current choice and are clickable.
        fun choice(title: String) = rule.onNode(hasText(title) and hasClickAction() and
            SemanticsMatcher.keyIsDefined(SemanticsProperties.Selected))
        fun openSheet() = rule.onNodeWithContentDescription("Mailboxes").performClick()
        fun chooseFolder(title: String, view: String, account: String?) {
            choice(title).performScrollTo().assertIsDisplayed().assertIsNotSelected().performClick()
            rule.onNode(hasText(title) and isHeading()).assertIsDisplayed()
            val request = fake.operations("list").last()
            assertEquals(JsonPrimitive(view), request["view"])
            assertEquals(account?.let { JsonPrimitive(it) }, request["accountId"])
            openSheet()
            choice(title).performScrollTo().assertIsDisplayed().assertIsSelected()
        }
        ActivityScenario.launch(MainActivity::class.java).use {
            rule.waitForIdle()
            assertTrue(fake.operations("inboxCounts").isEmpty())
            openSheet()
            choice("Needs reply")
                .assert(hasStateDescription("3 unread conversations, count incomplete"))
            choice("Waiting")
                .assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.StateDescription))
            rule.onNodeWithText("* Unread counts include downloaded mail only.").assertExists()
            chooseFolder("Important", "important", null)
            choice("Important").assert(hasStateDescription("1 unread conversation, count incomplete"))
            choice("All accounts").assertIsSelected()
            assertEquals(1, fake.operations("inboxCounts").size)

            fake.answers["inboxCounts"] = Json.parseToJsonElement(
                """{"inbox":2,"important":0,"needsReply":2,"waiting":0,"newsletters":0,"incomplete":false}"""
            )
            choice("Work").performScrollTo().performClick()
            rule.waitForIdle()
            openSheet()
            choice("Work").assertIsSelected()
            choice("Needs reply").assert(hasStateDescription("2 unread conversations"))
            chooseFolder("Needs reply", "needsReply", "work")
            choice("Work").assertIsSelected()
            choice("Needs reply").assert(hasStateDescription("2 unread conversations"))
            assertEquals(listOf(
                Json.parseToJsonElement("""{"op":"inboxCounts"}"""),
                Json.parseToJsonElement("""{"op":"inboxCounts","accountId":"work"}"""),
            ), fake.operations("inboxCounts"))
        }
    }
}
