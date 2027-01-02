package org.spoke.mail

import android.graphics.Bitmap
import android.graphics.Color
import androidx.activity.compose.setContent
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.graphics.painter.BitmapPainter
import androidx.compose.ui.platform.InspectableValue
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.text.AnnotatedString
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ActivityScenario
import java.io.ByteArrayOutputStream
import java.util.Base64
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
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
        fake.answers["readerImages"] = Json.parseToJsonElement(
            """{"allowed":false,"onceOnly":false,"always":false,"senders":[],"formatted":true}""")
        val latest = fake.thread(ThreadKey("work", "quote")).last().copy(body = "Saved text",
            attachments = emptyList(), imagesScanned = true, revision = "v1").change()
        fake.deliver(latest)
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

    @Test fun earlierSearchKeepsDisplayChoicesOnTheLatestAndBothJumpDestinations() {
        host.settings = Settings(sample = false, markReadOnOpen = false)
        fake.install(sample = false)
        fake.accounts.replaceAll { if (it.id == "work") it.copy(provider = Provider.gmail) else it }
        val key = ThreadKey("work", "quote")
        val thread = fake.thread(key)
        val match = thread.first().copy(body = "Estimate 800", unread = false, senderName = "Estimate",
            from = "estimate@example.org", formatSender = "estimate@example.org", imagesScanned = true)
        val latest = thread.last().copy(body = "Revised price", unread = false, senderName = "Store",
            from = "store@example.org", formatSender = "store@example.org", imagesScanned = true,
            attachments = emptyList(), pictures = ReaderPictures("price", "store@example.org",
                listOf(ReaderPicture(0, "Price chart", remote = true))))
        fake.deliver(match)
        fake.deliver(latest)
        val hit = SearchMatch(match.id, match.at, match.folder, true, "body", match.body,
            listOf(SearchHighlight(9, 3)), SearchHighlight(9, 3))
        val row = Row(key.accountId, key.threadId, latest.sender, latest.subject, latest.body, latest.at,
            false, false, thread.size, false, "other", "", latest.folder, searchMatch = hit)
        fake.answers["list"] = Json.encodeToJsonElement(Page(listOf(row), false, false, false, 1))
        fake.answers["readerImages"] = Json.parseToJsonElement(
            """{"allowed":false,"onceOnly":false,"always":false,"senders":[],"formatted":false}""")
        activity = ActivityScenario.launch(MainActivity::class.java)
        rule.waitForIdle()
        rule.onNodeWithContentDescription("Search").performClick()
        rule.onNode(hasSetTextAction()).performTextInput("800")
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
        rule.onNode(hasText(match.body, substring = true) and hasClickAction()).performClick()
        fun header(sender: String) = rule.onNode(hasText(sender) and hasStateDescription("Expanded") and hasClickAction())
        fun format(sender: String) = rule.onNodeWithText("Always format mail from $sender")
        fun jump(label: String) = rule.onNodeWithContentDescription(label).performClick()

        // Scrolling alone must expose usable choices on the initially expanded latest row.
        format(latest.from).performScrollTo().assertIsEnabled().performClick()
        rule.waitForIdle()
        assertEquals(JsonPrimitive(latest.from), fake.operations("readerImages").single {
            it["action"] == JsonPrimitive("setFormattedSender")
        }["sender"])
        val always = "Always load…"
        awaitText(always)
        rule.onNodeWithText(always).assertIsEnabled()
        header(match.sender).performScrollTo().performClick()
        header(latest.sender).performScrollTo().performClick()
        jump("Go to latest message")
        header(latest.sender).assertIsDisplayed()
        awaitText(always)
        rule.onNodeWithText(always).performScrollTo().performClick()
        rule.onNodeWithText("Always load from ${latest.from}", substring = true).performClick()
        rule.waitForIdle()
        val allow = fake.operations("readerImages").single { it["action"] == JsonPrimitive("allowSender") }
        assertEquals(JsonPrimitive(latest.id), allow["messageId"])
        assertEquals(JsonPrimitive("price"), allow["version"])
        jump("Back to earlier match")
        header(match.sender).assertIsDisplayed()
        format(match.from).performScrollTo().performClick()
        rule.waitForIdle()
        assertEquals(listOf(latest.from, match.from).map { JsonPrimitive(it) },
            fake.operations("readerImages").filter { it["action"] == JsonPrimitive("setFormattedSender") }.map { it["sender"] })
        assertTrue(fake.operations("loadMessage").isEmpty())
        assertFalse(fake.operations("readerImages").any { it["action"] == JsonPrimitive("load") })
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

    private fun openPhotoTable(second: String) {
        open {
            copy(readerHtml = """<table><tr>
                <td><a data-spoke-link="0"><img src="spoke-image://local/0" alt="Sage" width="160"></a></td>
                <td><a data-spoke-link="1"><img src="spoke-image://local/1" alt="Brass" width="160"></a></td>
                </tr><tr><td>Sage notebook CA$32.00</td><td>$second</td></tr></table>""",
                formattedLinks = listOf(FormattedLink(0, "example.org", "https://example.org/sage"),
                    FormattedLink(1, "example.org", "https://example.org/brass")),
                pictures = ReaderPictures("catalog", items = listOf(
                    ReaderPicture(0, "Sage", remote = true), ReaderPicture(0, "Brass", remote = true))))
        }
        awaitText("Load images once")
        awaitText(second)
    }

    @Test @Config(qualifiers = "w360dp-h1800dp-mdpi")
    fun largeTypeStacksEachBlockedPhotoWithItsCaptionAndReviewAction() {
        RuntimeEnvironment.setFontScale(1.5f)
        openPhotoTable("Brass pen CA$18.00")
        fun bounds(text: String) = rule.onNodeWithText(text).assertIsDisplayed().fetchSemanticsNode().boundsInRoot
        val sage = bounds("Sage")
        val notebook = bounds("Sage notebook CA$32.00")
        val brass = bounds("Brass")
        val pen = bounds("Brass pen CA$18.00")
        assertTrue(sage.bottom <= notebook.top && notebook.bottom <= brass.top && brass.bottom <= pen.top)
        assertEquals(notebook.left, pen.left, 1f)
        assertTrue(pictureLoads().isEmpty())
        for (name in listOf("Sage", "Brass")) {
            rule.onNodeWithText(name).assertHasClickAction().performClick()
            awaitText("https://example.org/${name.lowercase()}")
            rule.onNodeWithText("Cancel").performClick()
        }
        assertTrue(pictureLoads().isEmpty())
    }

    @Test @Config(qualifiers = "w411dp-h1600dp-mdpi")
    fun longCaptionWrapsInItsOwnPhotoColumnAfterLoading() {
        val second = "Brass pen with a refillable fine point and matching case CA$18.00"
        openPhotoTable(second)
        providePicture(160, 120)
        rule.onNodeWithText("Load images once").performClick()
        awaitPictures("Sage", 1)
        awaitPictures("Brass", 1)
        val sage = rule.onNodeWithContentDescription("Sage").fetchSemanticsNode().boundsInRoot
        val brass = rule.onNodeWithContentDescription("Brass").fetchSemanticsNode().boundsInRoot
        val notebook = rule.onNodeWithText("Sage notebook CA$32.00").fetchSemanticsNode().boundsInRoot
        val pen = rule.onNodeWithText(second).fetchSemanticsNode().boundsInRoot
        assertTrue(sage.bottom <= notebook.top && brass.bottom <= pen.top)
        assertTrue(notebook.right < pen.left && sage.right < brass.left)
        assertEquals(sage.left, notebook.left, 1f)
        assertEquals(brass.left, pen.left, 1f)
        assertEquals(notebook.width, pen.width, 1f)
        assertTrue(pen.height > notebook.height)
    }

    @Test @Config(qualifiers = "w360dp-h1800dp-mdpi")
    fun threeBlockedPhotosStackWithTheirOwnNamesAndSeparatePrices() {
        RuntimeEnvironment.setFontScale(1.3f)
        open {
            copy(readerHtml = """<table>
                <tr><td><img src="spoke-image://local/0"></td><td></td>
                    <td><img src="spoke-image://local/1"></td><td><img src="spoke-image://local/2"></td></tr>
                <tr><td>Journal</td><td>&nbsp;</td><td>Pen</td><td>Case</td></tr>
                <tr><td>CAD 32</td><td></td><td>18 kr</td><td>US$12</td></tr></table>""",
                pictures = ReaderPictures("catalog", items = listOf("Sage", "Brass", "Canvas").map {
                    ReaderPicture(0, it, remote = true)
                }))
        }
        awaitText("Load images once")
        awaitText("US$12")
        val labels = listOf("Sage", "Journal", "CAD 32", "Brass", "Pen", "18 kr", "Canvas", "Case", "US$12")
        val bounds = labels.map { rule.onNodeWithText(it).assertIsDisplayed().fetchSemanticsNode().boundsInRoot }
        bounds.zipWithNext().forEach { (above, below) -> assertTrue(above.bottom <= below.top) }
        assertTrue(pictureLoads().isEmpty())
    }

    private fun providePicture(width: Int, height: Int, paint: Bitmap.() -> Unit = { eraseColor(Color.BLUE) }) {
        val bytes = ByteArrayOutputStream()
        Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).apply {
            paint()
            assertTrue(compress(Bitmap.CompressFormat.PNG, 100, bytes))
            recycle()
        }
        val png = Base64.getEncoder().encodeToString(bytes.toByteArray())
        fake.answers["readerImages"] = Json.parseToJsonElement(
            """{"allowed":false,"onceOnly":false,"always":false,"senders":[],"formatted":true,"data":"$png"}""")
    }

    @Test fun transparentTicketsKeepTheirPixelsWhenTheReaderThemeChanges() = runBlocking {
        fake.install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val prefs = ImagePreferences(Engine(fake, 1), owner) { true }
        val message = fake.thread(ThreadKey(owner.id, "quote")).last().copy(body = "Tickets", imagesScanned = true,
            pictures = ReaderPictures("tickets", items = listOf(
                ReaderPicture(0, "Morning", remote = false), ReaderPicture(0, "Evening", remote = false))))
        val light = LightPalette.colors.surface
        val dark = DarkPalette.colors.surface
        for ((index, color) in listOf(Color.BLACK, Color.WHITE).withIndex()) {
            providePicture(128, 80) {
                eraseColor(color)
                for (y in 0 until height) for (x in 0 until 32) setPixel(x, y, Color.TRANSPARENT)
            }
            val ticket = requireNotNull(prefs.load(message, index, ImageAccess.Normal) { true })
            val matching = if (color == Color.BLACK) dark else light
            val contrasting = if (color == Color.BLACK) light else dark
            assertEquals(contrasting, ticket.backdrop(matching))
            assertNull(ticket.backdrop(contrasting))
            assertEquals(contrasting, ticket.backdrop(matching))
            assertEquals(Color.TRANSPARENT, ticket.bitmap.getPixel(0, 0))
            assertEquals(color, ticket.bitmap.getPixel(64, 40))
            prefs.release(ticket)
        }
        assertEquals(2, pictureLoads().size)
    }

    @Test fun transparentInkNeedsClearSpaceAndDominantAlphaWeightedColor() {
        fun ink(vararg pixels: Int): PictureInk? {
            val bitmap = Bitmap.createBitmap(pixels, pixels.size, 1, Bitmap.Config.ARGB_8888)
            return try { ReaderBitmap(bitmap, pixels.size, 1).ink } finally { bitmap.recycle() }
        }
        val clear = Color.TRANSPARENT
        val black = Color.BLACK
        val white = Color.WHITE
        assertNull(ink(black, black))
        assertNull(ink(clear, clear))
        assertNull(ink(clear, black, black, black, black, black, black, black, black))
        assertNull(ink(clear, black, white))
        val accent = Color.rgb(232, 119, 34)
        assertEquals(PictureInk.Light, ink(clear, white, white, accent))
        assertEquals(PictureInk.Dark, ink(clear, black, black, accent))
        assertNull(ink(clear, black, accent, accent))
        for (color in listOf(black, white)) {
            val portrait = IntArray(64 * 64) { index ->
                val x = 2 * (index % 64) - 63
                val y = 2 * (index / 64) - 63
                if (x * x + y * y <= 64 * 64) color else clear
            }
            val bitmap = Bitmap.createBitmap(portrait, 64, 64, Bitmap.Config.ARGB_8888)
            try { assertNull(ReaderBitmap(bitmap, 64, 64).ink) } finally { bitmap.recycle() }
        }
        assertNull(ink(Color.argb(16, 0, 0, 0), black))
        assertEquals(PictureInk.Dark, ink(Color.argb(15, 0, 0, 0), Color.rgb(96, 96, 96)))
        assertEquals(PictureInk.Light, ink(clear, Color.rgb(160, 160, 160)))
        // Straight white remains light even when stored with low alpha.
        assertEquals(PictureInk.Light, ink(clear, Color.argb(48, 255, 255, 255), Color.argb(16, 0, 0, 0)))
        assertNull(ink(clear, Color.argb(47, 255, 255, 255), Color.argb(16, 0, 0, 0)))
        assertEquals(PictureInk.Dark, ink(clear, clear, black, black, black, white))
    }

    @Test fun stoppingDuringPolicyAndQueuedPicturesResumesOnlyUnfinishedRequests() {
        val message = open { copy(pictures = null) }.copy(pictures = ReaderPictures("menu", items = listOf(
            ReaderPicture(0, "Tea", remote = true), ReaderPicture(0, "Coffee", remote = true))))
        providePicture(8, 8)
        // Hold the first policy and first load inside the bridge. The second picture
        // waits for the first, so stopping must also cancel work that hasn't dispatched.
        class Pending {
            val id = AtomicLong()
            val entered = CountDownLatch(1)
            val cancelled = CountDownLatch(1)
        }
        val pending = mapOf("policy" to Pending(), "load" to Pending())
        val bridge = fake
        val engine = Engine(object : Bridge by bridge {
            override fun call(handle: Long, requestId: Long, json: String): String {
                val answer = bridge.call(handle, requestId, json)
                val action = Json.parseToJsonElement(json).jsonObject.getValue("action").jsonPrimitive.content
                val held = pending.getValue(action)
                if (held.id.compareAndSet(0L, requestId)) {
                    held.entered.countDown()
                    held.cancelled.await(5, TimeUnit.SECONDS)
                }
                return answer
            }
            override fun cancel(handle: Long, requestId: Long) {
                pending.values.firstOrNull { it.id.get() == requestId }?.cancelled?.countDown()
            }
        }, 1)
        fun calls(action: String) = fake.operations("readerImages").filter { it["action"] == JsonPrimitive(action) }
        fun stopAndResume(action: String) {
            val held = pending.getValue(action)
            rule.waitForIdle()
            rule.waitUntil(5_000) { held.entered.count == 0L }
            activity.moveToState(Lifecycle.State.CREATED)
            ShadowLooper.idleMainLooper()
            activity.onActivity { assertFalse(requireNotNull(ViewModelProvider(it)[Shell::class.java].mailbox).visible) }
            assertTrue(held.cancelled.await(5, TimeUnit.SECONDS))
            assertEquals(1, calls(action).size)
            activity.moveToState(Lifecycle.State.RESUMED)
        }
        try {
            activity.onActivity {
                val vm = requireNotNull(ViewModelProvider(it)[Shell::class.java].mailbox)
                val prefs = ImagePreferences(engine, requireNotNull(vm.account("work"))) { vm.visible }
                it.setContent {
                    SpokeTheme { IllustratedBody(vm, prefs, message, AnnotatedString(message.body), false, null) { true } }
                }
            }
            stopAndResume("policy")
            awaitText("Load images once")
            assertEquals(2, calls("policy").size)
            assertTrue(calls("load").isEmpty())
            rule.onNodeWithText("Load images once").performClick()
            stopAndResume("load")
            for (label in listOf("Tea", "Coffee")) {
                rule.waitUntil(5_000) { rule.onAllNodesWithContentDescription(label).fetchSemanticsNodes().isNotEmpty() }
            }
            rule.onNodeWithText("Retry image").assertDoesNotExist()
            val loads = calls("load")
            assertEquals(3, loads.size)
            assertEquals(setOf(JsonPrimitive(0), JsonPrimitive(1)), loads.drop(1).map { it["index"] }.toSet())
            assertTrue(loads.all { it["once"] == JsonPrimitive(true) && it["version"] == JsonPrimitive("menu") })
        } finally {
            pending.values.forEach { it.cancelled.countDown() }
            runBlocking { engine.close() }
        }
    }

    @Test fun realPictureFailureWaitsForManualRetryAcrossStop() {
        open { copy(pictures = ReaderPictures("menu", items = listOf(ReaderPicture(0, "Tea", remote = true)))) }
        awaitText("Load images once")
        fake.failures["readerImages"] = "storage"
        rule.onNodeWithText("Load images once").performClick()
        awaitText("Retry image")
        activity.moveToState(Lifecycle.State.CREATED)
        fake.failures.remove("readerImages")
        providePicture(8, 8)
        activity.moveToState(Lifecycle.State.RESUMED)
        rule.onNodeWithText("Retry image").assertIsEnabled().performClick()
        rule.waitUntil(5_000) { rule.onAllNodesWithContentDescription("Tea").fetchSemanticsNodes().isNotEmpty() }
        assertEquals(2, fake.operations("readerImages").count { it["action"] == JsonPrimitive("load") })
    }

    @Test fun aSingleShortDimensionDoesNotTurnTicketsAndBannersIntoIcons() = runBlocking {
        fake.install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val prefs = ImagePreferences(Engine(fake, 1), owner) { true }
        val html = """<img src="spoke-image://local/0" width="190"><img src="spoke-image://local/1" height="150">"""
        val manifest = ReaderPictures("hints", items = listOf(
            ReaderPicture(0, "Ticket", remote = false), ReaderPicture(0, "Banner", remote = false)))
        val message = fake.thread(ThreadKey(owner.id, "quote")).last().copy(
            body = "Receipt", readerHtml = html, pictures = manifest, imagesScanned = true)
        val layout = PictureLayout(manifest.items.withIndex().toList(), requireNotNull(parseReaderHtml(html, setOf(0, 1))))
        providePicture(600, 3000)
        val ticket = requireNotNull(prefs.load(message, 0, ImageAccess.Normal, layout = layout) { true })
        providePicture(2400, 600)
        val banner = requireNotNull(prefs.load(message, 1, ImageAccess.Normal, layout = layout) { true })
        assertTrue("Ticket ${ticket.bitmap.width}px", ticket.bitmap.width >= 380)
        assertTrue("Banner ${banner.bitmap.width}px", banner.bitmap.width >= 636)
        assertEquals(2, pictureLoads().size)
        prefs.release(ticket)
        prefs.release(banner)
    }

    @Test fun scaledProductIconAndFullColumnTicketKeepTheirPixelsAndOriginalDimensions() = runBlocking {
        fake.install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val prefs = ImagePreferences(Engine(fake, 1), owner) { true }
        val html = """<img src="spoke-image://local/0" width="96"><img src="spoke-image://local/1">"""
        val manifest = ReaderPictures("layout", items = listOf(
            ReaderPicture(0, "Product", remote = false), ReaderPicture(0, "Ticket", remote = false)))
        val message = fake.thread(ThreadKey(owner.id, "quote")).last().copy(
            body = "Receipt", readerHtml = html, pictures = manifest, attachments = emptyList(), imagesScanned = true)
        val document = requireNotNull(parseReaderHtml(html, setOf(0, 1)))
        val layout = PictureLayout(manifest.items.withIndex().toList(), document)
        providePicture(800, 800)
        val icon = requireNotNull(prefs.load(message, 0, ImageAccess.Normal, layout = layout) { true })
        assertEquals(192 to 192, icon.bitmap.width to icon.bitmap.height)
        assertEquals(800 to 800, icon.sourceWidth to icon.sourceHeight)
        providePicture(600, 3000)
        val ticket = requireNotNull(prefs.load(message, 1, ImageAccess.Normal, layout = layout) { true })
        assertEquals(457 to 2289, ticket.bitmap.width to ticket.bitmap.height)
        assertEquals(600 to 3000, ticket.sourceWidth to ticket.sourceHeight)
        assertEquals(PictureSize(318f, 1590f), pictureSize(318f, null, ticket.sourceWidth, ticket.sourceHeight))
        for (picture in listOf(icon, ticket)) {
            assertFalse(picture.bitmap.isRecycled)
            assertEquals(android.graphics.Color.BLUE, picture.bitmap.getPixel(1, 1))
            prefs.release(picture)
        }
    }

    @Test fun thirdExpandedMessageWaitsForSpaceAndRechecksVisibilityBeforeLoading() = runBlocking {
        fake.install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val prefs = ImagePreferences(Engine(fake, 1), owner) { true }
        val base = fake.thread(ThreadKey(owner.id, "quote")).last()
        fun receipt(id: String, count: Int) = base.copy(id = id, body = "Order", imagesScanned = true,
            pictures = ReaderPictures("v1", items = List(count) { ReaderPicture(0, "Product", remote = false) }))
        providePicture(1024, 1024)
        val first = receipt("first", 3)
        val held = List(3) { requireNotNull(prefs.load(first, it, ImageAccess.Normal) { true }) }
        val second = requireNotNull(prefs.load(receipt("second", 1), 0, ImageAccess.Normal) { true })
        var visible = true
        val closed = async(start = CoroutineStart.UNDISPATCHED) {
            prefs.load(receipt("closed", 1), 0, ImageAccess.Normal) { visible }
        }
        val next = async(start = CoroutineStart.UNDISPATCHED) {
            prefs.load(receipt("third", 1), 0, ImageAccess.Normal) { true }
        }
        assertFalse(next.isCompleted)
        assertFalse(closed.isCompleted)
        assertEquals(4, fake.operations("readerImages").size)
        visible = false
        prefs.release(held.first())
        withTimeout(5_000) {
            assertNull(closed.await())
            val third = requireNotNull(next.await())
            assertTrue(third.bitmap.width >= 900)
            assertEquals(5, fake.operations("readerImages").size)
            prefs.release(third)
        }
        held.drop(1).forEach(prefs::release)
        prefs.release(second)
    }

    @Test fun lateApprovalKeepsSpaceForBlockedPhotosAndRetryDoesNotRefetchInlinePictures() = runBlocking {
        fake.install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val prefs = ImagePreferences(Engine(fake, 1), owner) { true }
        val pictures = List(5) { ReaderPicture(0, "Photo $it", remote = it >= 3) }
        val layout = PictureLayout(pictures.withIndex().toList(), null)
        val message = fake.thread(ThreadKey(owner.id, "quote")).last().copy(
            pictures = ReaderPictures("v1", items = pictures), imagesScanned = true)
        layout.setUnavailable(3, true)
        layout.setUnavailable(4, true)
        providePicture(1600, 1000)
        val inline = List(3) { requireNotNull(prefs.load(message, it, ImageAccess.Normal, layout = layout) { true }) }
        assertEquals(3, fake.operations("readerImages").size)
        // The first remote picture can finish while the second is still blocked or failed.
        layout.setUnavailable(3, false)
        providePicture(1200, 600)
        val banner = requireNotNull(prefs.load(message, 3, ImageAccess.Once, layout = layout) { true })
        layout.setUnavailable(4, false)
        providePicture(420, 200)
        val logo = requireNotNull(prefs.load(message, 4, ImageAccess.Once, layout = layout) { true })
        assertTrue("Banner ${banner.bitmap.width}px", banner.bitmap.width >= 320)
        assertTrue("Logo ${logo.bitmap.width}px", logo.bitmap.width >= 192)
        val all = inline + banner + logo
        assertTrue(all.sumOf { it.bitmap.allocationByteCount } <= 10 * 1024 * 1024)
        assertEquals(5, fake.operations("readerImages").size)
        all.forEach(prefs::release)
    }

    @Test fun scrollingPastAnExpandedMatchSharpensTheReplyWithoutLoadingItsImagesAgain() = runBlocking {
        fake.install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val prefs = ImagePreferences(Engine(fake, 1), owner) { true }
        val base = fake.thread(ThreadKey(owner.id, "quote")).last()
        fun receipt(id: String, count: Int) = base.copy(id = id, body = "Order", imagesScanned = true,
            pictures = ReaderPictures("v1", items = List(count) { ReaderPicture(0, "Order", remote = true) }))
        val match = receipt("match", 3)
        providePicture(1600, 1000)
        val held = List(3) { requireNotNull(prefs.load(match, it, ImageAccess.Once) { true }) }
        val reply = receipt("reply", 5)
        val layout = PictureLayout(requireNotNull(reply.pictures).items.withIndex().toList(), null)
        suspend fun load(index: Int) = requireNotNull(prefs.load(reply, index, ImageAccess.Once, layout = layout) { true })
        providePicture(1200, 600)
        val photos = List(4) { load(it) }
        providePicture(600, 3000)
        val ticket = load(4)
        assertTrue(ticket.bitmap.width < 240)
        val redraw = async(start = CoroutineStart.UNDISPATCHED) { prefs.sharpen(ticket) { true } }
        assertFalse(redraw.isCompleted)
        var visible = true
        val covered = async(start = CoroutineStart.UNDISPATCHED) { prefs.sharpen(photos.first()) { visible } }
        assertFalse(covered.isCompleted)
        visible = false
        held.forEach(prefs::release)
        val sharp = withTimeout(5_000) { requireNotNull(redraw.await()) }
        assertTrue("Ticket ${sharp.bitmap.width}px", sharp.bitmap.width >= 318)
        assertNull(withTimeout(5_000) { covered.await() })
        assertFalse(ticket.bitmap.isRecycled)
        assertFalse(prefs.canSharpen(sharp))
        assertNull(prefs.sharpen(ticket) { true })
        val loaded = withTimeout(5_000) { photos.map { requireNotNull(prefs.sharpen(it) { true }) } } + sharp
        assertTrue(loaded.sumOf { it.bitmap.allocationByteCount } <= 10 * 1024 * 1024)
        assertEquals(8, fake.operations("readerImages").size)
        loaded.forEach(prefs::release)
    }

    @Test fun aSecondExpandedMessageCannotTakeThePixelsForALateImageGrant() = runBlocking {
        fake.install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val prefs = ImagePreferences(Engine(fake, 1), owner) { true }
        val base = fake.thread(ThreadKey(owner.id, "quote")).last()
        val items = List(5) { ReaderPicture(0, "Product $it", remote = it >= 3) }
        val layout = PictureLayout(items.withIndex().toList(), null)
        val first = base.copy(id = "match", body = "Receipt", imagesScanned = true,
            pictures = ReaderPictures("v1", items = items))
        val second = first.copy(id = "reply", pictures = ReaderPictures("v2", items = items.take(1)))
        layout.setUnavailable(3, true)
        layout.setUnavailable(4, true)
        providePicture(1600, 1000)
        val held = List(3) { requireNotNull(prefs.load(first, it, ImageAccess.Normal, layout = layout) { true }) } +
            requireNotNull(prefs.load(second, 0, ImageAccess.Normal) { true })
        assertEquals(4, fake.operations("readerImages").size)
        layout.setUnavailable(3, false)
        layout.setUnavailable(4, false)
        providePicture(1200, 600)
        val allowed = withTimeout(5_000) {
            (3..4).map { requireNotNull(prefs.load(first, it, ImageAccess.Once, layout = layout) { true }) }
        }
        assertTrue(layout.waiting.isEmpty())
        assertTrue(allowed.all { it.bitmap.width >= 320 })
        assertEquals(6, fake.operations("readerImages").size)
        assertTrue((held + allowed).sumOf { it.bitmap.allocationByteCount } <= 12 * 1024 * 1024)
        (held + allowed).forEach(prefs::release)
    }

    private fun awaitPictures(label: String, count: Int) {
        rule.waitUntil(5_000) {
            rule.onAllNodesWithContentDescription(label, substring = true).fetchSemanticsNodes().size == count
        }
    }

    private fun pictureLoads() = fake.operations("readerImages").filter { it["action"] == JsonPrimitive("load") }

    // The displayed width is in layout pixels and can conceal an upscaled thumbnail.
    private fun pictureWidth(label: String): Float {
        val image = rule.onNodeWithContentDescription(label, useUnmergedTree = true).fetchSemanticsNode()
        return rule.runOnIdle {
            image.layoutInfo.getModifierInfo().mapNotNull { it.modifier as? InspectableValue }
                .flatMap { it.inspectableElements.toList() }.mapNotNull { it.value as? BitmapPainter }
                .single().intrinsicSize.width
        }
    }

    @Test fun repeatedPhotosSharpenTogetherButOnlyShareDuringOneVisibleVisit() {
        val html = """<a data-spoke-link="0"><img src="spoke-image://local/0" width="220"></a>
            <a data-spoke-link="1"><img src="spoke-image://local/1" width="220"></a>"""
        val body = "Menu\n\n> Tea"
        val message = open { copy(pictures = null) }.copy(body = body, readerHtml = html,
            formattedLinks = listOf(FormattedLink(0, "example.org", "https://example.org/tea"),
                FormattedLink(1, "example.org", "https://example.org/menu")),
            pictures = ReaderPictures("menu", items = listOf(
                ReaderPicture(body.indexOf("Tea"), "Tea", remote = true),
                ReaderPicture(0, "Menu", remote = true, sameAs = 0))))
        val folded = mutableStateOf(false)
        val reading = mutableStateOf(true)
        val reviewed = mutableListOf<String>()
        fun loads() = pictureLoads().filter { it["messageId"] == JsonPrimitive(message.id) }
        val engine = Engine(fake, 1)
        try {
            val prefs = ImagePreferences(engine, fake.accounts.first { it.id == "work" }) { true }
            // Keep a second receipt's pixels until both placements have drawn at reduced resolution.
            val other = message.copy(id = "other", readerHtml = null, pictures = ReaderPictures("other",
                items = List(3) { ReaderPicture(0, "Photo", remote = false) }))
            providePicture(1200, 1200)
            val held = runBlocking { List(3) { requireNotNull(prefs.load(other, it, ImageAccess.Normal) { true }) } }
            activity.onActivity {
                val vm = requireNotNull(ViewModelProvider(it)[Shell::class.java].mailbox)
                val review = MessageLinkReview(requireNotNull(vm.visit), message,
                    document = requireNotNull(parseReaderHtml(html, setOf(0, 1))))
                val document = requireNotNull(review.receipt(LightPalette.colors.primary) { index ->
                    reviewed.add(review.links[index].url)
                })
                it.setContent {
                    SpokeTheme {
                        val text = AnnotatedString(if (folded.value) "Menu" else message.body)
                        IllustratedBody(vm, prefs, message, text, folded.value, document) { reading.value }
                    }
                }
            }
            awaitText("Load images once")
            assertTrue(loads().isEmpty())
            rule.onNodeWithText("Load images once").performClick()
            awaitPictures("Tea", 1)
            awaitPictures("Menu", 1)
            val initial = pictureWidth("Tea")
            assertEquals(initial, pictureWidth("Menu"), 0f)
            assertEquals(JsonPrimitive(true), loads().single()["once"])
            rule.runOnIdle { held.forEach(prefs::release) }
            rule.waitUntil(5_000) { pictureWidth("Tea") > initial && pictureWidth("Menu") > initial }
            rule.onNodeWithContentDescription("Tea").assertIsDisplayed().performClick()
            rule.runOnIdle { folded.value = true }
            rule.onNodeWithContentDescription("Tea").assertDoesNotExist()
            rule.onNodeWithContentDescription("Menu").assertIsDisplayed().performClick()
            assertEquals(message.formattedLinks.map { it.url }, reviewed)
            assertEquals(1, loads().size)

            // Cover the reader between folding the original and showing it again.
            rule.runOnIdle { reading.value = false }
            rule.runOnIdle {
                reading.value = true
                folded.value = false
            }
            awaitText("Load images once")
            rule.onNodeWithContentDescription("Tea").assertDoesNotExist()
            assertEquals(1, loads().size)
            providePicture(80, 80)
            rule.onNodeWithText("Load images once").performClick()
            awaitPictures("Tea", 1)
            assertEquals(80f, pictureWidth("Tea"), 0f)
            assertTrue(pictureWidth("Menu") > initial)
            assertEquals(2, loads().size)
            assertEquals(JsonPrimitive(true), loads().last()["once"])
        } finally {
            runBlocking { engine.close() }
        }
    }

    // Keep both expanded rows in view so scrolling cannot release either receipt's pixels.
    @Test @Config(qualifiers = "w360dp-h3200dp-mdpi")
    fun lateCouponLoadsOnceWhileBothReceiptsHaveBlockedImages() {
        val receipt = open {
            providePicture(1600, 1000)
            val earlier = fake.thread(ThreadKey("work", "quote")).first()
            fake.deliver(earlier.copy(senderName = "Other store", body = "Earlier receipt", readerHtml = null,
                imagesScanned = true, attachments = emptyList(), pictures = ReaderPictures("earlier", items =
                    List(3) { ReaderPicture(0, "Earlier photo $it", remote = false) } +
                    List(4) { ReaderPicture(0, "Blocked offer $it", remote = true) })))
            copy(body = "Latest receipt", readerHtml = null, pictures = ReaderPictures("latest", items =
                List(7) { ReaderPicture(0, "Latest photo $it", remote = false) } +
                ReaderPicture(0, "Coupon", remote = true)))
        }
        awaitPictures("Latest photo", 7)
        awaitText("Load images once")
        rule.onNode(hasText("Other store") and hasClickAction() and hasStateDescription("Collapsed")).performClick()
        awaitPictures("Earlier photo", 3)
        val grants = rule.onAllNodesWithText("Load images once")
        rule.waitUntil(5_000) { grants.fetchSemanticsNodes().size == 2 }
        assertEquals(10, pictureLoads().size)
        providePicture(1200, 600)
        grants.onLast().assertIsDisplayed().assertIsEnabled().performClick()
        awaitPictures("Coupon", 1)
        val width = pictureWidth("Coupon")
        assertTrue("Coupon decoded at ${width}px", width >= 400f)
        rule.onAllNodesWithText("Blocked offer", substring = true).assertCountEquals(4)
        rule.onNodeWithText("Load images once").assertIsEnabled()
        val remote = pictureLoads().single {
            val index = it.getValue("index").jsonPrimitive.content.toInt()
            if (it["messageId"] == JsonPrimitive(receipt.id)) index >= 7 else index >= 3
        }
        assertEquals(JsonPrimitive(receipt.id), remote["messageId"])
        assertEquals(JsonPrimitive(7), remote["index"])
        assertEquals(JsonPrimitive(true), remote["once"])
    }

    @Test fun expandingAPlainTextQuoteLoadsBothEmbeddedPhotos() {
        open {
            providePicture(1600, 1000)
            val text = "Receipt\n\n> First item\n> Second item"
            copy(body = text, readerHtml = null, pictures = ReaderPictures("quoted", items =
                List(4) { ReaderPicture(0, "Receipt photo $it", remote = false) } +
                ReaderPicture(text.indexOf("First"), "First quoted photo", remote = false) +
                ReaderPicture(text.indexOf("Second"), "Second quoted photo", remote = false)))
        }
        awaitPictures("Receipt photo", 4)
        assertEquals(4, pictureLoads().size)
        rule.onAllNodesWithContentDescription("quoted photo", substring = true).assertCountEquals(0)
        rule.onNodeWithText("Show quoted text").performScrollTo().performClick()
        awaitPictures("quoted photo", 2)
        rule.onNodeWithContentDescription("First quoted photo").performScrollTo().assertIsDisplayed()
        rule.onNodeWithContentDescription("Second quoted photo").performScrollTo().assertIsDisplayed()
        rule.onNodeWithText("Collapse another message to load images.").assertDoesNotExist()
        rule.onNodeWithText("Retry image").assertDoesNotExist()
    }

    @Test fun allEightPhotosCanSharpenAfterAnotherLetterScrollsAway() = runBlocking {
        fake.install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val prefs = ImagePreferences(Engine(fake, 1), owner) { true }
        val base = fake.thread(ThreadKey(owner.id, "quote")).last()
        fun letter(id: String, count: Int) = base.copy(id = id, body = "Order", imagesScanned = true,
            pictures = ReaderPictures("v1", items = List(count) { ReaderPicture(0, "Photo", remote = false) }))
        val a = letter("earlier", 3)
        val b = letter("latest", 8)
        providePicture(1600, 1000)
        val held = List(3) { requireNotNull(prefs.load(a, it, ImageAccess.Normal) { true }) }
        val small = List(8) { requireNotNull(prefs.load(b, it, ImageAccess.Normal) { true }) }
        held.forEach(prefs::release)
        val sharp = withTimeout(5_000) { small.map { requireNotNull(prefs.sharpen(it) { true }) } }
        assertTrue(sharp.all { it.bitmap.width >= 640 })
        assertTrue(sharp.sumOf { it.bitmap.allocationByteCount } <= 10 * 1024 * 1024)
        assertEquals(11, fake.operations("readerImages").size)
        sharp.forEach(prefs::release)
    }

    @Test fun aPartlyFullReaderWaitsInsteadOfPermanentlyBlurringTheNextReceipt() = runBlocking {
        fake.install(sample = false)
        val owner = fake.accounts.first { it.id == "work" }
        val prefs = ImagePreferences(Engine(fake, 1), owner) { true }
        val base = fake.thread(ThreadKey(owner.id, "quote")).last()
        fun receipt(id: String, count: Int) = base.copy(id = id, body = "Order", imagesScanned = true,
            pictures = ReaderPictures("v1", items = List(count) { ReaderPicture(0, "Order", remote = false) }))
        providePicture(1600, 1000)
        val first = receipt("first", 3)
        val held = List(3) { requireNotNull(prefs.load(first, it, ImageAccess.Normal) { true }) }
        providePicture(900, 500)
        val second = requireNotNull(prefs.load(receipt("second", 1), 0, ImageAccess.Normal) { true })
        val remaining = 12 * 1024 * 1024 - (held + second).sumOf { it.bitmap.allocationByteCount }
        assertTrue("Remaining bytes: $remaining", remaining in 96 * 96 * 4 until 2 * 1024 * 1024)
        providePicture(600, 3000)
        val third = receipt("third", 1)
        val layout = PictureLayout(requireNotNull(third.pictures).items.withIndex().toList(), null)
        fun start() = async(start = CoroutineStart.UNDISPATCHED) {
            prefs.load(third, 0, ImageAccess.Normal, layout = layout) { true }
        }
        val cancelled = start()
        assertEquals(setOf(0), layout.waiting)
        cancelled.cancel()
        cancelled.join()
        assertTrue(layout.waiting.isEmpty())
        val pending = start()
        assertEquals(setOf(0), layout.waiting)
        assertEquals(4, fake.operations("readerImages").size)
        prefs.release(held.first())
        val scan = withTimeout(5_000) { requireNotNull(pending.await()) }
        assertTrue(layout.waiting.isEmpty())
        assertTrue(scan.bitmap.width >= 318)
        assertEquals(5, fake.operations("readerImages").size)
        (held.drop(1) + second + scan).forEach(prefs::release)
    }

    @Test fun flagChangesKeepDecodedPicturesButAReplacementDropsTheOneTimeChoice() {
        val manifest = ReaderPictures("layout", items = listOf(ReaderPicture(0, "Tea photo", remote = true)))
        val saved = open { copy(readerHtml = """<p>Tea</p><img src="spoke-image://local/0">""", pictures = manifest) }
        awaitText("Load images once")
        providePicture(8, 8)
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
        open { copy(readerHtml = "<p>Formatted text</p>", remoteImages = 1, suspectedTrackers = 1, canRequestHtml = true) }
        awaitText("Formatted text")
        rule.onNodeWithText("Show plain text").assertDoesNotExist()
        rule.onNodeWithText("Possible tracking image blocked").assertDoesNotExist()
        rule.onNodeWithText("Remote images blocked").assertDoesNotExist()
        rule.onNodeWithContentDescription("Show message details").performClick()
        rule.onNodeWithText("Refresh formatting").assertDoesNotExist()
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

    @Test fun manualRefreshStaysInDetailsAndKeepsTheLayoutThroughFailureAndRetry() {
        val saved = open { copy(readerHtml = "<p>Tea receipt</p>", htmlVersion = 1, canRequestHtml = true) }
        awaitText("Tea receipt")
        rule.onNodeWithText("Refresh formatting").assertDoesNotExist()
        rule.onNodeWithContentDescription("Show message details").performClick()
        rule.onNodeWithText("Show plain text").assertExists()
        rule.onNodeWithText("Load formatted email").assertDoesNotExist()
        assertTrue(fake.operations("loadMessage").isEmpty())

        val gate = CompletableDeferred<Unit>()
        host.google.beforeSilent = { gate.await() }
        fake.failures["loadMessage"] = "rateLimited"
        try {
            rule.onNodeWithText("Refresh formatting").performClick()
            awaitText("Loading message…")
            rule.onNodeWithText("Loading message…").assertIsNotEnabled()
            rule.onNodeWithText("Tea receipt").assertExists()
        } finally {
            gate.complete(Unit)
        }
        awaitText("Retry formatting")
        rule.onNodeWithText("Provider limit reached. Try again later.").assertExists()
        rule.onNodeWithContentDescription("Hide message details").performClick()
        rule.onNodeWithText("Retry formatting").assertDoesNotExist()
        rule.onNodeWithText("Provider limit reached. Try again later.").assertDoesNotExist()
        rule.onNodeWithContentDescription("Show message details").performClick()
        rule.onNodeWithText("Tea receipt").assertExists()
        assertEquals(JsonPrimitive(saved.revision), fake.operations("loadMessage").single()["messageRevision"])

        fake.failures.remove("loadMessage")
        host.google.beforeSilent = {
            fake.deliver(saved.copy(revision = "v2", htmlVersion = 2, canRequestHtml = false,
                readerHtml = "<p>Updated tea receipt</p>"))
        }
        rule.onNodeWithText("Retry formatting").performClick()
        awaitText("Updated tea receipt")
        rule.onNodeWithText("Retry formatting").assertDoesNotExist()
        rule.onNodeWithText("Refresh formatting").assertDoesNotExist()
        assertEquals(2, fake.operations("loadMessage").size)
    }

    @Test fun imageRefreshDoesNotExposeManualFormattingOutsideDetails() {
        open { copy(readerHtml = "<p>Tea receipt</p>", htmlVersion = 1, canRequestHtml = true,
            imagesScanned = false, remoteImages = 1, pictures = null) }
        awaitText("Tea receipt")
        rule.onNodeWithText("Refresh message for images").assertExists()
        rule.onNodeWithText("Refresh formatting").assertDoesNotExist()
        rule.onNodeWithContentDescription("Show message details").performClick()
        rule.onNodeWithText("Refresh formatting").assertIsEnabled()
        rule.onNodeWithText("Refresh message for images").assertDoesNotExist()
        assertTrue(fake.operations("loadMessage").isEmpty())
    }

    @Test fun savedFormattingIssueKeepsTheLayoutAndOffersOnlyRetry() {
        open { copy(readerHtml = "<p>Tea receipt</p>", htmlVersion = 1, canRequestHtml = true,
            htmlRefreshIssue = "tooLarge") }
        awaitText("Tea receipt")
        rule.onNodeWithText("This message is too large to refresh.").assertDoesNotExist()
        rule.onNodeWithText("Retry formatting").assertDoesNotExist()
        rule.onNodeWithContentDescription("Show message details").performClick()
        rule.onNodeWithText("This message is too large to refresh.").assertExists()
        rule.onNodeWithText("Refresh formatting").assertDoesNotExist()
        rule.onNodeWithText("Retry formatting").assertIsEnabled()
        assertTrue(fake.operations("loadMessage").isEmpty())
    }

    @Test fun savedLayoutInJunkOffersRefreshWithoutRequestingTheOriginal() {
        open { copy(readerHtml = "<p>Tea receipt</p>", htmlVersion = 1, canRequestHtml = true,
            needsHtmlRefresh = true, folder = "junk") }
        awaitText("Tea receipt")
        rule.onNodeWithText("Refresh formatting").assertIsEnabled()
        rule.onNodeWithText("Load formatted email").assertDoesNotExist()
        assertTrue(fake.operations("loadMessage").isEmpty())
    }

    @Test fun offlineFormattingRetriesOnceInTheOpenReaderAcrossRepeatedMailChecks() {
        val checks = AtomicLong()
        open {
            fake.failures["loadMessage"] = "offline"
            fake.sync = { id ->
                if (id == "work") checks.incrementAndGet()
                SyncResult(false, 0, incomplete = true)
            }
            copy(needsHtmlRefresh = true)
        }
        awaitText("Retry formatting")
        assertEquals(1, fake.operations("loadMessage").size)
        repeat(2) {
            val previous = checks.get()
            activity.onActivity { screen ->
                val vm = requireNotNull(ViewModelProvider(screen)[Shell::class.java].mailbox)
                vm.sync.refreshAccount(requireNotNull(vm.account("work")))
            }
            // The check publishes state. Let Compose restart the open row before counting loads.
            rule.waitForIdle()
            rule.waitUntil(5_000) { checks.get() > previous && fake.operations("loadMessage").size >= 2 }
            rule.waitForIdle()
            awaitText("Retry formatting")
            assertEquals(2, fake.operations("loadMessage").size)
            rule.onNodeWithText("Saved text").assertExists()
        }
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
