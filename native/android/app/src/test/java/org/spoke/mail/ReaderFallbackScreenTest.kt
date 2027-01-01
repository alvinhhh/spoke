package org.spoke.mail

import android.graphics.Bitmap
import androidx.activity.compose.setContent
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import java.io.ByteArrayOutputStream
import java.util.Base64
import java.util.concurrent.TimeUnit
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonPrimitive
import org.junit.After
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
class ReaderFallbackScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private val fake get() = host.fake
    private lateinit var activity: ActivityScenario<MainActivity>

    @After fun stop() { if (::activity.isInitialized) activity.close() }

    private fun open(change: Message.() -> Message): Message {
        host.settings = Settings(sample = false, markReadOnOpen = false)
        fake.install(sample = false)
        fake.accounts.replaceAll { if (it.id == "work") it.copy(provider = Provider.gmail) else it }
        val latest = fake.thread(ThreadKey("work", "quote")).last().copy(body = "Saved text",
            attachments = emptyList(), imagesScanned = true, revision = "v1").change()
        fake.deliver(latest)
        fake.answers["readerImages"] = Json.parseToJsonElement(
            """{"allowed":false,"onceOnly":false,"always":false,"senders":[],"formatted":true}""")
        fake.answers["loadMessage"] = Json.parseToJsonElement("""{"more":false,"changed":0}""")
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        rule.onNode(hasText("Revised quote", substring = true) and hasClickAction()).performClick()
        rule.waitForIdle()
        return latest
    }

    private fun awaitText(text: String) {
        rule.waitUntil(5_000) { rule.onAllNodesWithText(text).fetchSemanticsNodes().isNotEmpty() }
    }

    @Test @Config(qualifiers = "w360dp-h640dp-mdpi")
    fun bothDisplaySwitchesStayAboveLongExceptionListsAndOnlyChangeTheirOwnSetting() {
        host.settings = Settings(sample = false)
        fake.install(sample = false)
        val senders = (1..18).joinToString(",") { "\"store$it@example.org\"" }
        fun settings(always: Boolean, formatted: Boolean) {
            fake.answers["readerImages"] = Json.parseToJsonElement(
                """{"always":$always,"formatted":$formatted,"formattedSenders":[$senders],"senders":["news@example.org"]}""")
        }
        settings(always = true, formatted = true)
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        activity.onActivity {
            val vm = requireNotNull(ViewModelProvider(it, Shell.Factory)[Shell::class.java].mailbox)
            vm.show(Place.Settings)
            val owner = requireNotNull(vm.account("work"))
            it.setContent { SpokeTheme { ImageSettingsButton(vm, owner, ready = true) } }
        }
        rule.onNodeWithText("Email display").performClick()
        val images = "Always load remote images"
        val formatting = "Show formatted email"
        val tip = "To add an exception, open a message from that sender."
        awaitText(images)
        rule.onNodeWithText(images).assertIsDisplayed().assertIsOn()
        rule.onNodeWithText(formatting).assertIsDisplayed().assertIsOn()
        rule.onNodeWithText(tip).assertDoesNotExist()
        settings(always = false, formatted = true)
        rule.onNodeWithText(images).performClick()
        awaitText(tip)
        rule.onNodeWithText(images).assertIsOff()
        rule.onNodeWithText(formatting).assertIsOn()
        settings(always = false, formatted = false)
        rule.onNodeWithText(formatting).performClick()
        rule.waitForIdle()
        rule.onNodeWithText(formatting).assertIsOff()
        rule.onNodeWithText(images).assertIsOff()
        val writes = fake.operations("readerImages").filter { it["action"] != JsonPrimitive("status") }
        assertTrue(writes.all { it["accountId"] == JsonPrimitive("work") })
        assertEquals(listOf("setMailbox", "setFormatted"), writes.map { it.getValue("action").jsonPrimitive.content })
    }

    @Test fun invalidFragmentKeepsTheNativePictureAndPermissionControl() {
        open {
            copy(readerHtml = "<p>Unclosed", pictures = ReaderPictures("v1", items = listOf(
                ReaderPicture(0, "Receipt picture", remote = true))))
        }
        awaitText("Load images once")
        rule.onNodeWithText("Saved text").assertExists()
        rule.onNodeWithText("Receipt picture").assertExists()
        rule.onNodeWithText("Load images once").assertIsEnabled()
        assertFalse(fake.operations("readerImages").any { it["action"] == JsonPrimitive("load") })
    }

    @Test fun flagChangesKeepDecodedPicturesButAReplacementDropsTheOneTimeChoice() {
        val manifest = ReaderPictures("layout", items = listOf(ReaderPicture(0, "Tea photo", remote = true)))
        val saved = open { copy(readerHtml = """<p>Tea</p><img src="spoke-image://local/0">""", pictures = manifest) }
        awaitText("Load images once")
        val bytes = ByteArrayOutputStream()
        Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888).apply {
            eraseColor(android.graphics.Color.BLUE)
            assertTrue(compress(Bitmap.CompressFormat.PNG, 100, bytes))
            recycle()
        }
        val png = Base64.getEncoder().encodeToString(bytes.toByteArray())
        fake.answers["readerImages"] = Json.parseToJsonElement("""{"allowed":false,"onceOnly":false,"data":"$png"}""")
        rule.onNodeWithText("Load images once").performClick()
        rule.waitUntil(5_000) { rule.onAllNodesWithContentDescription("Tea photo").fetchSemanticsNodes().isNotEmpty() }
        fun refresh(next: Message) {
            fake.deliver(next)
            ShadowLooper.idleMainLooper(6_000, TimeUnit.MILLISECONDS)
            rule.waitForIdle()
            activity.onActivity {
                val vm = requireNotNull(ViewModelProvider(it)[Shell::class.java].mailbox)
                assertEquals(next.revision, vm.messages.last().revision)
            }
        }
        refresh(saved.copy(starred = true, unread = !saved.unread, revision = "v2"))
        rule.onNodeWithContentDescription("Tea photo").assertExists()
        rule.onNodeWithText("Load images once").assertDoesNotExist()
        refresh(saved.copy(pictures = manifest.copy(version = "replacement"), revision = "v3"))
        awaitText("Load images once")
        rule.onNodeWithContentDescription("Tea photo").assertDoesNotExist()
        val request = fake.operations("readerImages").single { it["action"] == JsonPrimitive("load") }
        assertEquals(JsonPrimitive(true), request["once"])
    }

    @Test fun ordinaryToggleAndTrackerNoticeAreInSenderDetails() {
        open { copy(readerHtml = "<p>Formatted text</p>", remoteImages = 1, suspectedTrackers = 1) }
        awaitText("Formatted text")
        rule.onNodeWithText("Show plain text").assertDoesNotExist()
        rule.onNodeWithText("Possible tracking image blocked").assertDoesNotExist()
        rule.onNodeWithText("Remote images blocked").assertDoesNotExist()
        rule.onNodeWithContentDescription("Show message details").performClick()
        rule.onNodeWithText("Possible tracking image blocked").assertExists()
        rule.onNodeWithText("Show plain text").performClick()
        rule.onNodeWithText("Saved text").assertExists()
        rule.onNodeWithText("Show formatted email").performClick()
        rule.onNodeWithText("Formatted text").assertExists()
    }

    @Test fun shortCopyWaitsForTheDetailsAction() {
        val saved = open { copy(canRequestHtml = true) }
        rule.onNodeWithText("Load formatted email").assertDoesNotExist()
        rule.onNodeWithContentDescription("Show message details").performClick()
        assertTrue(fake.operations("loadMessage").isEmpty())
        rule.onNodeWithText("Load formatted email").performClick()
        rule.waitForIdle()
        assertEquals(JsonPrimitive(saved.id), fake.operations("loadMessage").single()["messageId"])
    }

    @Test fun unchangedAutomaticLoadLeavesOneManualRetry() {
        open { copy(needsHtmlRefresh = true) }
        awaitText("Retry formatting")
        assertEquals(1, fake.operations("loadMessage").size)
        rule.onNodeWithText("Retry formatting").performClick()
        rule.waitForIdle()
        assertEquals(2, fake.operations("loadMessage").size)
        rule.onNodeWithText("Saved text").assertExists()
    }
}
