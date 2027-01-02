package org.spoke.mail

import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.serialization.json.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w320dp-h568dp-port-mdpi")
class AppUpdatesScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var updates: AppUpdates
    private val requests = CopyOnWriteArrayList<String>()

    private fun start(longNotes: Boolean = false) {
        val notes = buildJsonArray {
            add("Show new mail sooner.")
            if (longNotes) repeat(12) { add("Change $it to the inbox, search and reading pane.") }
        }
        activity = ActivityScenario.launch(MainActivity::class.java)
        activity.onActivity { host ->
            updates = AppUpdates(host.application, supported = true) { request ->
                val action = Json.parseToJsonElement(request).jsonObject.getValue("action").jsonPrimitive.content
                requests.add(action)
                when (action) {
                    "history" -> """{"status":"history","releases":[{"version":"${BuildConfig.VERSION_NAME}",
                        "date":"2026-12-30","changes":["Keep drafts offline."]}]}"""
                    "check" -> """{"status":"available","version":"99.0.1","changes":$notes,
                        "package":{"name":"Spoke-99.0.1-android-arm64.apk","size":4096,"sha256":"${"a".repeat(64)}"}}"""
                    "download" -> """{"status":"error","error":"storage"}"""
                    else -> error("Unexpected update request")
                }
            }
            host.setContent {
                SpokeTheme {
                    CompositionLocalProvider(LocalUpdates provides updates) {
                        UpdateNotice()
                        if (updates.showing) UpdateDialog(updates)
                    }
                }
            }
        }
    }

    private fun waitForResult(complete: () -> Boolean) {
        rule.waitUntil(10_000) {
            rule.waitForIdle()
            assertNull(updates.issue)
            assertFalse(updates.historyUnavailable)
            complete()
        }
    }

    @After fun close() {
        if (::activity.isInitialized) activity.close()
    }

    @Test fun laterHidesTheNoticeAndKeepsTheOfferInSettings() {
        start()
        rule.runOnIdle {
            updates.changeDownloads(false)
            updates.check()
        }
        waitForResult { updates.badge }
        rule.onNodeWithText("Update to 99.0.1").assertIsDisplayed().performClick()
        waitForResult { updates.history.isNotEmpty() }
        rule.onNodeWithText("•  Show new mail sooner.").performScrollTo().assertIsDisplayed()
        rule.onNode(hasText("Later") and hasAnyAncestor(isDialog())).assertIsDisplayed().performClick()
        rule.onNodeWithText("Update to 99.0.1").assertDoesNotExist()
        rule.onNodeWithText("Spoke updates").assertDoesNotExist()
        rule.runOnIdle { updates.show() }
        rule.onNodeWithText("Spoke 99.0.1").assertIsDisplayed()
        rule.onNodeWithText("Download ", substring = true).assertIsDisplayed().assertIsEnabled()
        assertEquals(listOf("check", "history"), requests.toList())
    }

    @Test fun failedDownloadIsVisibleAboveLongReleaseNotes() {
        start(longNotes = true)
        rule.runOnIdle {
            updates.changeDownloads(false)
            updates.check()
        }
        waitForResult { updates.badge }
        rule.onNodeWithText("Update to 99.0.1").performClick()
        waitForResult { updates.history.isNotEmpty() }
        rule.onNodeWithText("•  Change 5", substring = true).performScrollTo().assertIsDisplayed()
        rule.onNodeWithText("Download ", substring = true).performClick()
        rule.waitUntil(10_000) {
            rule.waitForIdle()
            !updates.busy && updates.issue != null
        }
        rule.onNodeWithText("Check free space and try again.").assertIsDisplayed()
        rule.onNodeWithText("Download ", substring = true).assertIsEnabled()
        assertEquals(listOf("check", "history", "download"), requests.toList())
    }

    @Test fun historyWorksWithAutomaticChecksOffAndDoesNotContactGitHub() {
        start()
        rule.runOnIdle { updates.show() }
        waitForResult { !updates.newNotes }
        rule.onNodeWithText("Check for updates automatically").performScrollTo().assertIsOn().performClick()
        rule.onNodeWithText("Start downloads on unmetered connections").assertDoesNotExist()
        rule.onNodeWithText("•  Keep drafts offline.").performScrollTo().assertIsDisplayed()
        rule.onNodeWithText("Close").assertIsDisplayed().performClick()
        rule.runOnIdle { updates.show() }
        rule.onNodeWithText("Check for updates automatically").performScrollTo().assertIsOff()
        rule.onNodeWithText("Check for updates").assertIsDisplayed().assertIsEnabled()
        assertEquals(listOf("history"), requests.toList())
    }
}
