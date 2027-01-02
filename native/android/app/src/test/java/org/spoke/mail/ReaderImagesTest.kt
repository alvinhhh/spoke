package org.spoke.mail

import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class ReaderImagesTest {
    private val owner = Account("work", Provider.gmail, "me@example.org", "Me", emptyList(), "", false)
    private val message = Message(owner.id, "id", "thread", from = "lee@example.org", senderName = "Lee",
        to = listOf(owner.email), cc = emptyList(), subject = "Review", body = "🌻abc\n> quote", at = 123,
        unread = false, starred = false, folder = "inbox", labels = emptyList(), attachments = emptyList(), revision = "rev")
    private val local = ReaderPicture(2, "flower", false)
    private val remote = ReaderPicture(5, "sample", true)
    private val pictures = ReaderPictures("v1", message.from, listOf(local, remote))
    private val blocked = ImagePolicy(allowed = false, onceOnly = false)
    private val allowed = ImagePolicy(allowed = true, onceOnly = false)
    private val onceOnly = ImagePolicy(allowed = false, onceOnly = true)
    private val illustrated = message.copy(pictures = pictures, imagesScanned = true)

    @Test fun olderMessagesAreEligibleForTargetedRefreshOnlyWhenNeeded() {
        val legacy = Json.decodeFromString<Message>(Json.encodeToString(message))
        assertNull(legacy.pictures)
        assertFalse(legacy.imagesScanned)
        assertFalse(legacy.canLoad(owner))
        assertFalse(legacy.copy(remoteImages = 1, suspectedTrackers = 1).canLoad(owner))
        for (candidate in listOf(legacy.copy(remoteImages = 2, suspectedTrackers = 1),
            legacy.copy(attachments = listOf(Attachment("file", "IMAGE/PNG; name=photo.png"))))) {
            assertTrue(candidate.canLoad(owner))
            assertFalse(candidate.copy(imagesScanned = true).canLoad(owner))
            assertFalse(candidate.copy(pictures = pictures).canLoad(owner))
            assertFalse(candidate.copy(folder = "drafts").canLoad(owner))
            assertFalse(candidate.canLoad(owner.copy(id = "personal")))
            assertFalse(candidate.canLoad(owner.copy(sample = true)))
        }
        assertFalse(legacy.copy(attachments = listOf(Attachment("f.png", "image/svg+xml"))).canLoad(owner))
        assertEquals(illustrated, Json.decodeFromString<Message>(Json.encodeToString(illustrated)))
    }

    @Test fun offsetsRespectUtf16QuotesAndLinksAndKeepOriginalOrdinals() {
        val body = AnnotatedString.Builder(message.body).apply {
            addLink(LinkAnnotation.Clickable("review-0") {}, 2, 5)
        }.toAnnotatedString()
        val mail = message.copy(pictures = pictures.copy(items = listOf(9, 5, 1, 2, -1, 2, 3, 999).map { remote.copy(offset = it) }))
        assertEquals(listOf(3, 5, 1), mail.visiblePictures(body.subSequence(0, 5), true).map { it.index })
        assertEquals(listOf(3, 5, 1, 0), mail.visiblePictures(body, false).map { it.index })
        assertTrue(mail.copy(folder = "drafts").visiblePictures(body, false).isEmpty())
        assertTrue(mail.copy(labels = listOf("spoke:body-unavailable")).visiblePictures(body, false).isEmpty())
        val empty = illustrated.copy(body = "", pictures = pictures.copy(items = listOf(local.copy(offset = 0))))
        assertEquals(1, empty.visiblePictures(AnnotatedString(""), false).size)
    }

    @Test fun persistentAccessAndEmbeddedLoadsNeverUseTheOnceFlag() {
        for (policy in listOf(null, blocked, allowed, onceOnly)) for (once in listOf(true, false)) {
            assertEquals(ImageAccess.Normal, local.access(policy, once))
        }
        assertEquals(ImageAccess.Normal, remote.access(allowed, false))
        assertEquals(ImageAccess.Normal, remote.access(allowed, true))
    }

    @Test fun duplicateHintsOnlyAcceptDirectVisibleRemoteOrdinals() {
        val items = listOf(remote, remote.copy(sameAs = 0), local, local.copy(sameAs = 0),
            remote.copy(sameAs = 2), remote.copy(sameAs = 1), remote.copy(sameAs = -1),
            remote.copy(sameAs = 7), remote.copy(sameAs = 9), remote, remote.copy(sameAs = Int.MAX_VALUE))
        val manifest = pictures.copy(items = items)
        fun source(layout: PictureLayout, index: Int) =
            layout.source(manifest, index, ImageAccess.Normal, 0, 0, allowed)
        val visible = items.withIndex().toList()
        val layout = PictureLayout(visible, null)
        assertNotNull(source(layout, 0))
        assertEquals(source(layout, 0), source(layout, 1))
        for (index in listOf(-1, 2, 3, 4, 5, 6, 7, 8, 10, 11)) assertNull(source(layout, index))
        assertNull(source(PictureLayout(visible.drop(1), null), 1))
        assertNull(source(PictureLayout(visible.take(1), null), 1))
        val legacy = pictures.copy(items = listOf(remote, remote))
        assertNull(PictureLayout(legacy.items.withIndex().toList(), null)
            .source(legacy, 1, ImageAccess.Normal, 0, 0, allowed))
        val overflow = pictures.copy(items = List(64) { remote } + remote.copy(sameAs = 0))
        assertNull(PictureLayout(overflow.items.withIndex().toList(), null)
            .source(overflow, 64, ImageAccess.Once, 0, 0, blocked))
    }

    @Test fun malformedDuplicateHintsLeaveTheRowUsableAndCannotStartAChain() {
        val fields = """"offset":2,"alt":"badge","remote":true"""
        val first = Json.decodeFromString<ReaderPicture>("{$fields}")
        assertNull(first.sameAs)
        assertEquals(0, Json.decodeFromString<ReaderPicture>("{$fields,\"sameAs\":0}").sameAs)
        for (value in listOf("\"0\"", "false", "0.5", "2147483648", "{}", "[]")) {
            val malformed = Json.decodeFromString<ReaderPicture>("{$fields,\"sameAs\":$value}")
            assertEquals("badge", malformed.alt)
            val manifest = pictures.copy(items = listOf(first, malformed, remote.copy(sameAs = 1)))
            val layout = PictureLayout(manifest.items.withIndex().toList(), null)
            for (i in 1..2) assertNull(layout.source(manifest, i, ImageAccess.Once, 0, 0, blocked))
        }
    }

    @Test fun repeatedGraphicsKeepSeparateRowsAndOnlyReleaseTheLastAllocation() {
        val manifest = pictures.copy(items = listOf(remote.copy(alt = "First"),
            remote.copy(offset = 2, alt = "Second", sameAs = 0), remote.copy(alt = "Third", sameAs = 0)))
        val mail = illustrated.copy(pictures = Json.decodeFromString<ReaderPictures>(Json.encodeToString(manifest)))
        val visible = mail.visiblePictures(AnnotatedString(mail.body), false)
        assertEquals(listOf(1, 0, 2), visible.map { it.index })
        assertEquals(listOf("Second", "First", "Third"), visible.map { it.value.alt })
        val layout = PictureLayout(visible, null)
        fun source(index: Int) = layout.source(manifest, index, ImageAccess.Once, 0, 0, blocked)
        val rows = PictureRows(1, source(1))
        assertFalse(rows.join(0, source(0), 96, 96) { ImagePlan(192, 192) })
        assertTrue(rows.join(0, source(0), 96, 96) { ImagePlan(96, 96) })
        assertFalse(rows.join(0, source(0), 96, 96) { ImagePlan(96, 96) })
        assertEquals(setOf(2), layout.pending() - rows.indices)
        assertEquals(setOf(0, 1, 2), layout.indices)
        assertFalse(rows.release(1))
        assertTrue(rows.join(2, source(2), 96, 96) { ImagePlan(48, 48) })
        assertFalse(rows.release(0))
        assertTrue(rows.release(2))
        assertFalse(rows.join(0, source(0), 96, 96) { ImagePlan(96, 96) })
    }

    @Test fun repeatedGraphicsCannotCrossVisibilityOrPermissionChanges() {
        val manifest = pictures.copy(items = listOf(remote, remote.copy(sameAs = 0)))
        val visible = manifest.items.withIndex().toList()
        val layout = PictureLayout(visible, null)
        val rows = PictureRows(0, layout.source(manifest, 0, ImageAccess.Once, 3, 2, blocked))
        fun accepts(candidate: PictureSource?) = rows.join(1, candidate, 64, 64) { ImagePlan(64, 64) }
        assertFalse(accepts(layout.source(manifest, 1, ImageAccess.Blocked, 3, 2, blocked)))
        assertFalse(accepts(layout.source(manifest, 1, ImageAccess.Normal, 3, 2, allowed)))
        assertFalse(accepts(layout.source(manifest, 1, ImageAccess.Once, 4, 2, blocked)))
        assertFalse(accepts(layout.source(manifest, 1, ImageAccess.Once, 3, 3, blocked)))
        assertFalse(accepts(layout.source(manifest, 1, ImageAccess.Once, 3, 2, onceOnly)))
        assertFalse(accepts(PictureLayout(visible, null).source(manifest, 1, ImageAccess.Once, 3, 2, blocked)))
        layout.repeats.endVisibility()
        assertFalse(accepts(layout.source(manifest, 1, ImageAccess.Once, 3, 2, blocked)))
    }

    // Exercise the real bridge queue, retention and release paths without Android's bitmap decoder.
    private class TestPixels(override val sourceWidth: Int, override val sourceHeight: Int, plan: ImagePlan) : PicturePixels {
        override val bitmap: android.graphics.Bitmap get() = error("No drawing in a JVM test")
        override val ink: PictureInk? = null
        override val width = plan.width
        override val height = plan.height
        override val allocationByteCount = width * height * 4
        override fun recycle() = Unit
    }

    private fun withPixels(width: Int, height: Int, beforeDecode: () -> Unit = {},
                           data: String = "AQ==",
                           check: suspend (ImagePreferences, FakeEngine) -> Unit) = runBlocking {
        val fake = FakeEngine()
        policy(fake, allowed = true, onceOnly = false, data = data)
        val engine = Engine(fake, 1)
        val prefs = ImagePreferences(engine, owner, null, { encoded, plan ->
            beforeDecode()
            if (encoded == "Ag==") plan(96, 96)?.let { TestPixels(96, 96, it) }
            else if (encoded == "Aw==") plan(600, 3000)?.let { TestPixels(600, 3000, it) }
            else {
                assertEquals(data, encoded)
                plan(width, height)?.let { TestPixels(width, height, it) }
            }
        }) { true }
        try { check(prefs, fake) } finally { engine.close() }
    }

    @Test fun equalPolicyAndRebuiltDocumentKeepOneLoadForLargeCopies() = withPixels(1200, 1200) { prefs, fake ->
        val manifest = pictures.copy(items = listOf(remote, remote.copy(sameAs = 0), remote.copy(sameAs = 0)))
        val mail = illustrated.copy(pictures = manifest, unread = true)
        val visible = manifest.items.withIndex().toList()
        val repeats = PictureRepeats(visible)
        val html = """<img src="spoke-image://local/0" width="96">
            <img src="spoke-image://local/1" width="600"><img src="spoke-image://local/2">"""
        fun layout() = PictureLayout(visible, requireNotNull(parseReaderHtml(html, setOf(0, 1, 2))), repeats = repeats)
        assertTrue(prefs.check(mail) { true })
        val first = requireNotNull(prefs.load(mail, 0, ImageAccess.Normal, layout = layout()) { true })
        assertEquals(1024, first.pixels.width)
        assertTrue(first.pixels.allocationByteCount <= imageByteLimit(3, imageSpace(0, 0)))
        val read = mail.copy(unread = false, revision = "read")
        assertTrue(prefs.check(read) { true })
        val rebound = layout()
        val second = requireNotNull(prefs.load(read, 1, ImageAccess.Normal, layout = rebound) { true })
        assertSame(first.pixels, second.pixels)
        prefs.release(first)
        val last = requireNotNull(prefs.load(read, 2, ImageAccess.Normal, layout = rebound) { true })
        assertSame(second.pixels, last.pixels)
        assertEquals(listOf("policy", "load", "policy"), fake.actions())
        prefs.release(second)
        prefs.release(last)
    }

    @Test fun roundingUpOnePixelDoesNotForceADownload() {
        val manifest = pictures.copy(items = listOf(remote, remote.copy(sameAs = 0)))
        val layout = PictureLayout(manifest.items.withIndex().toList(), null)
        val rows = PictureRows(0, layout.source(manifest, 0, ImageAccess.Normal, 0, 0, allowed))
        val checkedAgain = Json.decodeFromString<ImagePolicy>("""{"allowed":true,"onceOnly":false}""")
        val next = layout.source(manifest, 1, ImageAccess.Normal, 0, 0, checkedAgain)
        assertTrue(rows.join(1, next, 934, 934) { ImagePlan(935, 935) })
    }

    @Test fun largeRepeatedPanelsSharePixelsAsTheRemainingBudgetChanges() {
        for ((width, height, count) in listOf(Triple(1200, 1200, 3), Triple(1200, 1200, 4),
            Triple(800, 1000, 4), Triple(600, 800, 12))) withPixels(width, height) { prefs, fake ->
            val manifest = pictures.copy(items = listOf(remote) + List(count - 1) { remote.copy(sameAs = 0) })
            val mail = illustrated.copy(pictures = manifest)
            val layout = PictureLayout(manifest.items.withIndex().toList(), null)
            val rows = manifest.items.indices.map { index ->
                requireNotNull(prefs.load(mail, index, ImageAccess.Once, layout = layout) { true })
            }
            assertEquals(listOf("load"), fake.actions())
            rows.forEachIndexed { index, row ->
                assertEquals(index, row.index)
                assertSame(rows.first().pixels, row.pixels)
                prefs.release(row)
            }
        }
    }

    @Test fun openingAQuoteSharesOnlyWhileVisibleAndPermitted() = withPixels(96, 96) { prefs, fake ->
        val manifest = pictures.copy(items = listOf(remote, remote.copy(offset = 9, sameAs = 0)))
        val mail = illustrated.copy(pictures = manifest)
        val eligible = manifest.items.withIndex().toList()
        val repeats = PictureRepeats(eligible)
        val folded = PictureLayout(eligible.take(1), null, folded = 1, repeats = repeats)
        val expanded = PictureLayout(eligible, null, repeats = repeats)
        assertNull(folded.source(manifest, 1, ImageAccess.Once, 0, 0, null))
        val logo = requireNotNull(prefs.load(mail, 0, ImageAccess.Once, layout = folded) { true })
        assertNull(prefs.load(mail, 1, ImageAccess.Blocked, layout = expanded) { true })
        val quote = requireNotNull(prefs.load(mail, 1, ImageAccess.Once, layout = expanded) { true })
        assertSame(logo.pixels, quote.pixels)
        prefs.release(quote)
        repeats.endVisibility()
        val reopened = requireNotNull(prefs.load(mail, 1, ImageAccess.Once, layout = expanded) { true })
        assertNotSame(logo.pixels, reopened.pixels)
        assertEquals(listOf("load", "load"), fake.actions())
        prefs.release(reopened)
        prefs.release(logo)
    }

    @Test fun smallIconInAnotherMessageDoesNotSoftenRepeatedArtwork() = withPixels(600, 800) { prefs, fake ->
        policy(fake, allowed = true, onceOnly = false, data = "Ag==")
        val other = illustrated.copy(id = "other", pictures = pictures.copy(items = listOf(local)))
        val icon = requireNotNull(prefs.load(other, 0, ImageAccess.Normal) { true })
        assertEquals(96, icon.pixels.width)
        policy(fake, allowed = true, onceOnly = false, data = "AQ==")
        val manifest = pictures.copy(items = listOf(remote) + List(11) { remote.copy(sameAs = 0) })
        val mail = illustrated.copy(pictures = manifest)
        val layout = PictureLayout(manifest.items.withIndex().toList(), null)
        val rows = manifest.items.indices.reversed().map { index ->
            requireNotNull(prefs.load(mail, index, ImageAccess.Once, layout = layout) { true })
        }
        assertEquals(600, rows.first().pixels.width)
        assertEquals(800, rows.first().pixels.height)
        rows.forEach { assertSame(rows.first().pixels, it.pixels) }
        val loads = fake.operations("readerImages").filter { it["messageId"] == JsonPrimitive(mail.id) }
        assertEquals(JsonPrimitive(11), loads.single()["index"])
        rows.forEach(prefs::release)
        prefs.release(icon)
    }

    @Test fun photoBeforeRepeatedPanelsGetsItsFullShare() = withPixels(1200, 800) { prefs, fake ->
        val manifest = pictures.copy(items = listOf(local, remote) + List(11) { remote.copy(sameAs = 1) })
        val mail = illustrated.copy(pictures = manifest)
        val layout = PictureLayout(manifest.items.withIndex().toList(), null)
        val rows = manifest.items.indices.map { index ->
            val access = if (index == 0) ImageAccess.Normal else ImageAccess.Once
            requireNotNull(prefs.load(mail, index, access, layout = layout) { true })
        }
        assertEquals(1200, rows.first().pixels.width)
        assertEquals(800, rows.first().pixels.height)
        assertNotSame(rows.first().pixels, rows[1].pixels)
        rows.drop(1).forEach { assertSame(rows[1].pixels, it.pixels) }
        assertEquals(listOf("load", "load"), fake.actions())
        rows.forEach(prefs::release)
    }

    @Test fun pendingSharpeningSuppliesBytesForIndependentCopies() = withPixels(1200, 1200,
        data = "AAAA".repeat(100_000)) { prefs, fake ->
        val other = illustrated.copy(id = "other", pictures = pictures.copy(items = List(3) { local }))
        val held = (0..2).map { requireNotNull(prefs.load(other, it, ImageAccess.Normal) { true }) }
        val manifest = pictures.copy(items = listOf(remote) + List(11) { remote.copy(sameAs = 0) })
        val mail = illustrated.copy(pictures = manifest)
        val layout = PictureLayout(manifest.items.withIndex().toList(), null)
        val rows = withTimeout(5000) {
            manifest.items.indices.map { index ->
                requireNotNull(prefs.load(mail, index, ImageAccess.Once, layout = layout) { true })
            }
        }
        assertTrue(rows.all(prefs::canSharpen))
        val first = rows.first()
        rows.forEach { assertSame(first.pixels, it.pixels) }
        assertTrue(first.pixels.width in 700 until 1024)
        assertTrue((held + first).sumOf { it.pixels.allocationByteCount } <= 12 * 1024 * 1024)
        val sharp = withTimeout(5000) {
            // Every composed row can already be waiting when one is disposed.
            val waiting = rows.map { row ->
                async(start = CoroutineStart.UNDISPATCHED) { prefs.sharpen(row) { true } }
            }
            prefs.release(first)
            assertFalse(prefs.canSharpen(first))
            held.forEach(prefs::release)
            assertNull(waiting.first().await())
            waiting.drop(1).mapNotNull { it.await() }.single()
        }
        assertEquals(1024, sharp.pixels.width)
        assertEquals((1..11).toList(), rows.drop(1).map { it.index })
        rows.drop(1).forEach {
            assertSame(sharp.pixels, it.pixels)
            assertFalse(prefs.canSharpen(it))
            prefs.release(it)
        }
        assertEquals(1, fake.operations("readerImages").count { it["messageId"] == JsonPrimitive(mail.id) })
    }

    @Test fun expandingAnotherSendersAccessDoesNotFailAnAuthorizedDecode() {
        decodeLargerCopy(changeVisit = false)
    }

    @Test fun disposingTheFirstPlacementDuringDecodeLetsItsSiblingFinishSharpening() {
        val decoding = CompletableDeferred<Unit>()
        val released = CompletableDeferred<Unit>()
        var onDecode: () -> Unit = {}
        withPixels(1200, 1200, { onDecode() }) { prefs, fake ->
            val other = illustrated.copy(id = "other", pictures = pictures.copy(items = List(3) { local }))
            val held = (0..2).map { requireNotNull(prefs.load(other, it, ImageAccess.Normal) { true }) }
            val manifest = pictures.copy(items = listOf(remote, remote.copy(sameAs = 0)))
            val mail = illustrated.copy(pictures = manifest)
            val layout = PictureLayout(manifest.items.withIndex().toList(), null)
            val first = requireNotNull(prefs.load(mail, 0, ImageAccess.Once, layout = layout) { true })
            val copy = requireNotNull(prefs.load(mail, 1, ImageAccess.Once, layout = layout) { true })
            assertTrue(prefs.canSharpen(first))
            val preview = first.pixels
            held.forEach(prefs::release)
            onDecode = {
                decoding.complete(Unit)
                runBlocking { withTimeout(5000) { released.await() } }
            }
            withTimeout(5000) {
                val opening = async { prefs.sharpen(first) { true } }
                decoding.await()
                val next = async(start = CoroutineStart.UNDISPATCHED) { prefs.sharpen(copy) { true } }
                prefs.release(first)
                released.complete(Unit)
                assertNull(opening.await())
                assertSame(copy, next.await())
            }
            assertTrue(copy.pixels.width > preview.width)
            assertEquals(1, fake.operations("readerImages").count { it["messageId"] == JsonPrimitive(mail.id) })
            prefs.release(copy)
        }
    }

    @Test fun endingVisibilityDuringAReusedDecodeInterruptsOnlyThatAttempt() {
        decodeLargerCopy(changeVisit = true)
    }

    private fun decodeLargerCopy(changeVisit: Boolean) {
        var onDecode: () -> Unit = {}
        withPixels(1200, 1200, { onDecode() }) { prefs, fake ->
            val other = illustrated.copy(id = "other", pictures = pictures.copy(items = List(3) { local }))
            val held = (0..2).map { requireNotNull(prefs.load(other, it, ImageAccess.Normal) { true }) }
            val sender = illustrated.copy(id = "pat", from = "pat@example.org", pictures = pictures.copy(sender = "pat@example.org"))
            assertTrue(prefs.check(sender) { true })
            // Once three other pictures fail, the second row needs more
            // pixels than even the first row's planned upgrade can provide.
            val manifest = pictures.copy(items = listOf(remote, remote.copy(sameAs = 0), local, local, local))
            val mail = illustrated.copy(pictures = manifest)
            val layout = PictureLayout(manifest.items.withIndex().toList(), null)
            val first = requireNotNull(prefs.load(mail, 0, ImageAccess.Once, layout = layout) { true })
            assertTrue(prefs.canSharpen(first))
            held.forEach(prefs::release)
            (2..4).forEach { layout.setUnavailable(it, true) }
            val changes = prefs.changes
            onDecode = {
                if (changeVisit) layout.repeats.endVisibility()
                else runBlocking { assertTrue(prefs.allow(sender)) }
            }
            var interrupted = false
            var second = prefs.load(mail, 1, ImageAccess.Once, layout = layout, onInterrupted = { interrupted = true }) { true }
            assertEquals(changeVisit, interrupted)
            if (changeVisit) {
                assertNull(second)
                onDecode = {}
                second = prefs.load(mail, 1, ImageAccess.Once, layout = layout) { true }
            }
            assertNotNull(second)
            assertEquals(if (changeVisit) changes else changes + 1, prefs.changes)
            assertEquals(if (changeVisit) 2 else 1, fake.operations("readerImages").count { it["messageId"] == JsonPrimitive(mail.id) })
            prefs.release(first)
            prefs.release(requireNotNull(second))
        }
    }

    @Test fun failedDuplicatesRetryWithTheirOwnOrdinalAndNoSourceFields() = runBlocking {
        val manifest = pictures.copy(items = listOf(remote, remote.copy(sameAs = 0)))
        val mail = illustrated.copy(pictures = manifest)
        val layout = PictureLayout(manifest.items.withIndex().toList(), null)
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        try {
            val prefs = ImagePreferences(engine, owner) { true }
            fake.failures["readerImages"] = "storage"
            assertNull(prefs.load(mail, 1, ImageAccess.Once, layout = layout) { true })
            fake.failures.clear()
            fake.answers["readerImages"] = Json.parseToJsonElement("""{"data":""}""")
            assertNull(prefs.load(mail, 1, ImageAccess.Once, layout = layout) { true })
            assertNull(prefs.load(mail, 0, ImageAccess.Blocked, layout = layout) { true })
            val request = Json.parseToJsonElement(
                """{"op":"readerImages","accountId":"work","action":"load","messageId":"id","version":"v1","index":1,"once":true}""")
            assertEquals(listOf(request, request), fake.operations("readerImages"))
        } finally {
            engine.close()
        }
    }

    @Test fun foldingDropsOnlyOneTimeGrantsInTheHiddenQuote() {
        val mail = illustrated.copy(pictures = pictures.copy(items = listOf(remote.copy(offset = 9), remote)))
        val content = AnnotatedString(mail.body)
        val expanded = mail.visiblePictures(content, false)
        val once = expanded.map { it.index }.toSet()
        val remaining = once.visibleImageGrants(mail.visiblePictures(content.subSequence(0, 5), true))
        assertEquals(setOf(1), remaining)
        val reopened = mail.visiblePictures(content, false)
        assertEquals(listOf(ImageAccess.Once, ImageAccess.Blocked),
            reopened.map { (index, image) -> image.access(blocked, index in remaining) })
    }

    @Test fun remoteImagesStayBlockedWithoutAnAnswerAndInSpamOrTrash() {
        for (policy in listOf(null, blocked, onceOnly, ImagePolicy(allowed = true, onceOnly = true))) {
            assertEquals(ImageAccess.Blocked, remote.access(policy, false))
            assertEquals(ImageAccess.Once, remote.access(policy, true))
        }
    }

    @Test fun largeImagesAreRejectedOrSubsampledBeforeAllocation() {
        assertNull(imagePlan(Int.MAX_VALUE, Int.MAX_VALUE))
        assertNull(imagePlan(0, 40))
        assertNull(imagePlan(8000, 8000))
        assertNull(imagePlan(1, 1, available = 3))
        assertEquals(ImagePlan(1024, 1024), imagePlan(1024, 1024))
        assertEquals(ImagePlan(1024, 1024), imagePlan(4096, 4096))
        assertEquals(ImagePlan(1024, 1024), imagePlan(1280, 1280, available = Int.MAX_VALUE))
        assertEquals(ImagePlan(1280, 1), imagePlan(16384, 1))
    }

    @Test fun headingPhotoKeepsFullResolutionBeforeOrAfterTinyIcons() {
        for (photo in listOf(0, 20, 39)) {
            var available = 12 * 1024 * 1024
            repeat(40) { i ->
                val (w, h) = if (i == photo) 1200 to 600 else if (i % 2 == 0) 32 to 32 else 1 to 1
                assertEquals(ImagePlan(w, h), imagePlan(w, h, 40 - i, available))
                available -= 4 * w * h
            }
            assertTrue(available > 0)
        }
    }

    @Test fun tallTicketsKeepDetailWithinThePixelAndHeightLimits() {
        assertEquals(ImagePlan(480, 2100), imagePlan(480, 2100))
        assertEquals(ImagePlan(256, 4096), imagePlan(256, 4096))
        assertEquals(ImagePlan(199, 4096), imagePlan(200, 4097))
        assertEquals(ImagePlan(511, 2048), imagePlan(512, 2049))
        assertTrue(requireNotNull(imagePlan(960, 4200)).width >= 480)
        assertTrue(requireNotNull(imagePlan(600, 1750)).width >= 590)
        assertEquals(ImagePlan(457, 2289), imagePlan(600, 3000))
        assertEquals(ImagePlan(457, 2289), imagePlan(1080, 5400))
    }

    @Test fun tallReceiptAfterABannerKeepsItsDetailAmongIcons() {
        var available = 12 * 1024 * 1024
        val images = listOf(1200 to 600, 800 to 3000) + List(11) { 64 to 64 }
        images.forEachIndexed { i, (width, height) ->
            val plan = requireNotNull(imagePlan(width, height, images.size - i, available))
            if (i == 1) assertTrue(plan.width >= 318)
            else assertEquals(ImagePlan(width, height), plan)
            available -= 4 * plan.width * plan.height
            assertTrue(available >= 0)
        }
        assertTrue(requireNotNull(imagePlan(600, 3000, 12, 6 * 1024 * 1024)).width >= 318)
        assertTrue(requireNotNull(imagePlan(750, 4000, 42)).width >= 318)
        val afterBanners = 12 * 1024 * 1024 - 2 * 1200 * 600 * 4
        for (height in listOf(1200, 1500, 1600, 2200, 3000)) {
            assertTrue(requireNotNull(imagePlan(800, height, 12, afterBanners)).width >= 225)
        }
    }

    @Test fun consecutiveTallPanelsDoNotSpendTheLastPanelsShare() {
        for ((count, height) in listOf(7 to 3000, 10 to 2000, 5 to 4000)) {
            var used = 0
            for (i in 0 until count) {
                val plan = requireNotNull(imagePlan(600, height, count - i, imageSpace(used, used), firstTicket = i == 0))
                assertTrue("Panel ${i + 1} of $count: $plan", plan.width >= 250)
                used += 4 * plan.width * plan.height
            }
            assertTrue(used <= 10 * 1024 * 1024)
        }
    }

    @Test fun firstPortraitReceiptStaysLegibleAmongUnsizedIcons() {
        for (count in listOf(21, 41, 64)) {
            for (height in listOf(1200, 1600, 2299, 2300, 2399, 2400)) {
                val plan = requireNotNull(imagePlan(800, height, count, imageSpace(0, 0)))
                // At the 64-picture limit, reserving 63 thumbnails leaves
                // 299,008 pixels, enough for a 315-pixel wide 3:1 receipt.
                val target = if (count == 64) 315 else 318
                assertTrue("$height among $count: $plan", plan.width >= target)
                assertTrue(plan.width * plan.height * 4 <= imageByteLimit(count, imageSpace(0, 0)))
            }
        }
        val layout = PictureLayout(List(41) { local }.withIndex().toList(), null)
        repeat(40) { layout.setUnavailable(it, true) }
        assertEquals(setOf(40), layout.pending())
        assertEquals(1, layout.pictureCount)
        assertEquals(PictureSize(318f, 3180f), pictureSize(318f, null, 600, 6000, layout.pictureCount))
        layout.measured(0, null, 32, 32)
        assertEquals(0, layout.thumbnailCount)
        layout.setUnavailable(0, false)
        assertEquals(setOf(0, 40), layout.pending())
        assertEquals(1, layout.thumbnailCount)
    }

    @Test fun loadOnceKeepsTheTicketReadableAfterEmbeddedPhotos() = lateTicket(retry = false)

    @Test fun retryKeepsTheTicketReadableAfterEmbeddedPhotos() = lateTicket(retry = true)

    @Test fun embeddedPhotosAndFooterThumbnailsLeaveRoomForLoadOnce() = lateTicket(retry = false, icons = 8)

    @Test fun oneShortSideDoesNotMakeAnUnloadedTicketAnIcon() =
        lateTicket(retry = false, ticketSize = " width=\"180\"")

    @Test fun blockedFooterIconsLetEveryPhotoSharpenWhenThePreviousMessageLeaves() = withPixels(1600, 1200) { prefs, fake ->
        val other = illustrated.copy(id = "other", pictures = pictures.copy(items = List(2) { local }))
        val held = (0..1).map { requireNotNull(prefs.load(other, it, ImageAccess.Normal) { true }) }
        val items = List(3) { local } + List(2) { remote }
        val mail = illustrated.copy(pictures = pictures.copy(items = items))
        val html = items.indices.joinToString("") { index ->
            val size = if (index >= 3) " width=\"16\" height=\"16\"" else ""
            """<img src="spoke-image://local/$index"$size>"""
        }
        val layout = PictureLayout(items.withIndex().toList(), requireNotNull(parseReaderHtml(html, items.indices.toSet())))
        layout.setUnavailable(3, true)
        layout.setUnavailable(4, true)
        val photos = (0..2).map { requireNotNull(prefs.load(mail, it, ImageAccess.Normal, layout = layout) { true }) }
        assertTrue(photos.all(prefs::canSharpen))
        held.forEach(prefs::release)
        withTimeout(2000) {
            photos.forEach { photo -> assertSame(photo, prefs.sharpen(photo) { true }) }
        }
        assertTrue(photos.all { it.pixels.width >= 1000 })
        assertTrue(photos.sumOf { it.pixels.allocationByteCount } + 2 * 192 * 192 * 4 <= 10 * 1024 * 1024)
        assertEquals(5, fake.operations("readerImages").count { it["action"] == JsonPrimitive("load") })
        photos.forEach(prefs::release)
    }

    @Test fun blockedSignaturesDoNotKeepTheThirdEmbeddedPhotoWaiting() = withPixels(1200, 1200) { prefs, fake ->
        val manifest = pictures.copy(items = listOf(local, remote))
        policy(fake, allowed = false, onceOnly = false, data = "AQ==")
        val photos = withTimeout(5000) {
            (1..3).map { number ->
                val mail = illustrated.copy(id = "reply-$number", pictures = manifest)
                val layout = PictureLayout(manifest.items.withIndex().toList(), null)
                layout.setUnavailable(1, true)
                requireNotNull(prefs.load(mail, 0, ImageAccess.Normal, layout = layout) { true })
            }
        }
        assertTrue(photos.all { it.pixels.width >= 480 })
        assertTrue(photos.sumOf { it.pixels.allocationByteCount } <= 12 * 1024 * 1024)
        assertEquals(listOf(0, 0, 0), fake.operations("readerImages")
            .filter { it["action"] == JsonPrimitive("load") }.map { it.getValue("index").jsonPrimitive.int })
        photos.forEach(prefs::release)
    }

    private fun lateTicket(retry: Boolean, icons: Int = 0, ticketSize: String = "") = withPixels(1200, 1200) { prefs, fake ->
        val items = List(3 + icons) { local } + remote
        val ticket = items.lastIndex
        val mail = illustrated.copy(pictures = pictures.copy(items = items))
        val html = items.indices.joinToString("") { index ->
            val size = when (index) {
                ticket -> ticketSize
                in 3 until ticket -> " width=\"96\" height=\"96\""
                else -> ""
            }
            """<img src="spoke-image://local/$index"$size>"""
        }
        val layout = PictureLayout(items.withIndex().toList(), requireNotNull(parseReaderHtml(html, items.indices.toSet())))
        policy(fake, allowed = retry, onceOnly = false, data = "AQ==")
        assertTrue(prefs.check(mail) { true })
        if (retry) fake.failures["readerImages"] = "storage"
        val initial = remote.access(prefs.policy(mail), once = false)
        assertNull(prefs.load(mail, ticket, initial, layout = layout) { true })
        fake.failures.clear()
        layout.setUnavailable(ticket, true)
        val embedded = (0 until ticket).map { index ->
            requireNotNull(prefs.load(mail, index, ImageAccess.Normal, layout = layout) { true })
        }
        assertTrue(embedded.take(3).all { it.pixels.width >= 760 })
        assertTrue(embedded.drop(3).all { it.pixels.width <= 192 })
        // A second expanded letter can use the rest of the viewport while
        // the first still waits for permission to display the ticket.
        val other = if (icons > 0) {
            val next = illustrated.copy(id = "next", pictures = pictures.copy(items = listOf(local)))
            requireNotNull(prefs.load(next, 0, ImageAccess.Normal) { true })
        } else null
        layout.setUnavailable(ticket, false)
        policy(fake, allowed = retry, onceOnly = false, data = "Aw==")
        val access = remote.access(prefs.policy(mail), once = !retry)
        val loaded = requireNotNull(prefs.load(mail, ticket, access, layout = layout) { true })
        assertTrue("Ticket width ${loaded.pixels.width}", loaded.pixels.width >= 320)
        val bytes = (embedded + loaded).sumOf { it.pixels.allocationByteCount }
        assertTrue(bytes <= 10 * 1024 * 1024)
        assertTrue(bytes + (other?.pixels?.allocationByteCount ?: 0) <= 12 * 1024 * 1024)
        val requests = fake.operations("readerImages").filter {
            it["action"] == JsonPrimitive("load") && it["messageId"] == JsonPrimitive(mail.id)
        }
        val failed = if (retry) listOf(ticket) else emptyList()
        assertEquals(failed + items.indices, requests.map { it.getValue("index").jsonPrimitive.int })
        assertEquals(JsonPrimitive(!retry), requests.last()["once"])
        (embedded + loaded).forEach(prefs::release)
        other?.let(prefs::release)
    }

    @Test fun foldedImagesAndSmallTableIconsLeaveRoomForTheReceipt() {
        val html = """<img src="spoke-image://local/0"><table><tr><td><img src="spoke-image://local/1" width="60" height="32"></td>
            <td><img src="spoke-image://local/2" width="42" height="42"></td></tr></table>"""
        val doc = requireNotNull(parseReaderHtml(html, setOf(0, 1, 2)))
        val entries = listOf(local, local.copy(offset = 3), remote.copy(offset = 10))
        val mail = illustrated.copy(pictures = pictures.copy(items = entries))
        val layout = PictureLayout(mail.visiblePictures(AnnotatedString(mail.body.take(5)), true), doc)
        assertEquals(setOf(0, 1), layout.indices)
        assertEquals(setOf(1), layout.thumbnails)
        assertEquals(ImagePlan(900, 700), imagePlan(900, 700, 13, 8 * 1024 * 1024, thumbnails = 12))
        val ticket = requireNotNull(pictureSize(318f, null, 600, 3000, pictures = 64, thumbnails = 63))
        assertEquals(318f, ticket.width, 0.01f)
        assertTrue(ticket.height + 63 * 192 <= 32768f)
    }

    @Test fun laterPicturesShareSpaceLeftByOtherMessages() {
        val available = 4 * 128 * 128 * 40
        assertEquals(4 * 128 * 128, imageByteLimit(40, available))
        assertEquals(ImagePlan(128, 128), imagePlan(1024, 1024, 40, available))
        assertEquals(ImagePlan(1024, 1024), imagePlan(1024, 1024, 40))
        assertNull(imagePlan(1, 1, available = 0))
        assertEquals(ImagePlan(1, 1), imagePlan(1, 1, count = 4, available = 10))
    }

    @Test fun pictureNewslettersKeepTheLastPanelReadableWithinTheSameBudget() {
        for ((count, width, height) in listOf(Triple(10, 600, 800), Triple(12, 620, 750),
            Triple(20, 700, 480), Triple(6, 800, 1100), Triple(4, 480, 2100), Triple(12, 800, 1100),
            Triple(15, 600, 1200), Triple(19, 640, 900), Triple(21, 600, 800), Triple(22, 620, 750), Triple(30, 600, 800))) {
            var held = 0
            for (remaining in count downTo 1) {
                val plan = requireNotNull(imagePlan(width, height, remaining, imageSpace(held, held), firstTicket = remaining == count))
                val minWidth = if (count == 30) 250 else 290
                assertTrue("Panel ${count - remaining + 1} of $count ${width}x$height $plan", plan.width >= minWidth)
                held += plan.width * plan.height * 4
            }
            val next = imageSpace(held, 0)
            assertTrue(next >= 2 * 1024 * 1024)
            val banner = requireNotNull(imagePlan(1200, 400, 2, next))
            val used = banner.width * banner.height * 4
            val receipt = requireNotNull(imagePlan(800, 3000, 1, imageSpace(held + used, used)))
            assertTrue("A second open message can still show a receipt $receipt", receipt.width >= 250)
            assertTrue(held + used + receipt.width * receipt.height * 4 <= 12 * 1024 * 1024)
        }
    }

    @Test fun widthOnlyIconsAndLargeThumbnailSourcesLeaveTheTicketReadable() {
        val html = """<img src="spoke-image://local/0" width="96"><img src="spoke-image://local/1" width="600">"""
        val doc = requireNotNull(parseReaderHtml(html, setOf(0, 1)))
        val layout = PictureLayout(illustrated.visiblePictures(AnnotatedString(illustrated.body), false), doc)
        assertEquals(setOf(0), layout.thumbnails)
        for ((count, source) in listOf(12 to 800, 16 to 600, 24 to 600, 42 to 900)) {
            var used = 0
            for (remaining in count downTo 1) {
                val plan = requireNotNull(imagePlan(source, source, remaining + 1, imageSpace(used, used),
                    thumbnails = remaining - 1, thumbnail = true))
                assertTrue(plan.width in 96..192)
                used += plan.width * plan.height * 4
            }
            val ticket = requireNotNull(imagePlan(600, 3000, 1, imageSpace(used, used)))
            assertTrue(ticket.width >= 300)
            val size = requireNotNull(pictureSize(318f, null, 600, 3000, count + 1, count))
            assertEquals(318f, size.width, 0.01f)
            assertTrue(size.height + count * 192 <= 32768f)
        }
    }

    @Test fun iconSizesLearnedAfterLoadingFreeTheColumnForTheReceipt() {
        val layout = PictureLayout(List(46) { local }.withIndex().toList(), null)
        for (i in 1..45) layout.measured(i, null, 48, 48)
        assertEquals(45, layout.thumbnails.size)
        val size = requireNotNull(pictureSize(318f, null, 600, 3000, layout.indices.size, layout.thumbnails.size))
        assertEquals(318f, size.width, 0.01f)
        val html = """<img src="spoke-image://local/1" width="160"><img src="spoke-image://local/2" height="72">"""
        val document = requireNotNull(parseReaderHtml(html, setOf(1, 2)))
        val declared = PictureLayout(List(3) { local }.withIndex().toList(), document)
        assertEquals(setOf(1, 2), declared.thumbnails)
        val portrait = document.blocks.first() as ReaderBlock.Picture
        declared.measured(1, portrait, 800, 1200)
        assertEquals(setOf(2), declared.thumbnails)
        assertEquals(PictureSize(160f, 240f), pictureSize(318f, portrait, 800, 1200))
    }

    @Test fun thumbnailsShareTheRetainedBudgetWithoutExceedingTheDecodeCeiling() {
        for (count in 1..64) {
            for ((width, height) in listOf(192 to 192, 600 to 200, 777 to 333, 1280 to 1280, 3001 to 2001,
                800 to 1500, 600 to 3000, 4096 to 8192)) {
                var available = 12 * 1024 * 1024
                for (remaining in count downTo 1) {
                    val limit = imageByteLimit(remaining, available)
                    val plan = requireNotNull(imagePlan(width, height, remaining, available))
                    if (width == 192 || width == 600 && height == 200 && count <= 24) {
                        assertEquals(ImagePlan(width, height), plan)
                    }
                    if (width == 600 && height == 3000 && count == 1) assertTrue(plan.width >= 450)
                    assertTrue(plan.width in 1..minOf(width, 1280) && plan.height in 1..minOf(height, 4096))
                    assertTrue(plan.width * plan.height <= 1024 * 1024)
                    assertTrue(4 * plan.width * plan.height <= limit)
                    available -= 4 * plan.width * plan.height
                    assertTrue(available >= (remaining - 1) * 192 * 192 * 4)
                }
            }
        }
    }

    @Test fun logoAndThumbnailWidthsAreLogicalAndLoadingReservesDeclaredAspect() {
        val html = """<img src="spoke-image://local/0" alt="Tea &amp; Co." width="600" height="200">"""
        val logo = requireNotNull(parseReaderHtml(html, setOf(0))).blocks.single() as ReaderBlock.Picture
        assertEquals("Tea & Co.", logo.alt)
        assertEquals(PictureSize(318f, 106f), pictureSize(318f, logo, null, null))
        assertEquals(PictureSize(318f, 106f), pictureSize(318f, logo, 150, 50))
        assertEquals(PictureSize(318f, 106f), pictureSize(318f, null, 600, 200))
        val thumbnail = logo.copy(width = 84, height = null)
        assertNull(pictureSize(318f, thumbnail, null, null))
        assertEquals(PictureSize(84f, 56f), pictureSize(318f, thumbnail, 75, 50))
        assertEquals(PictureSize(20f, 20f), pictureSize(318f, null, 20, 20))
        assertEquals(PictureSize(318f, 1272f), pictureSize(318f, logo, 200, 800))
    }

    @Test fun tallTicketsUseTheReadingColumnAndLongImageListsStayBounded() {
        val ticket = requireNotNull(pictureSize(318f, null, 600, 3000))
        assertEquals(318f, ticket.width, 0.01f)
        assertEquals(1590f, ticket.height, 0.01f)
        assertEquals(PictureSize(600f, 2400f), pictureSize(700f, null, 600, 2400))
        assertEquals(PictureSize(318f, 3180f), pictureSize(318f, null, 600, 6000))
        val scan = requireNotNull(pictureSize(318f, null, 600, 9000))
        assertTrue(scan.width > 270f && scan.height <= 4096f)
        assertEquals(PictureSize(128f, 512f), pictureSize(318f, null, 600, 2400, pictures = 64))
        assertNull(pictureSize(318f, null, 100, 0))
        assertNull(pictureSize(0f, null, 600, 3000))
    }

    @Test fun versionedRequestsNeverSendImageSourcesOrTrustAnArbitrarySender() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":false,"senders":["lee@example.org"]}""")
        assertEquals(listOf(message.from), engine.imageSettings(owner.id).senders)
        engine.setMailboxImages(owner.id, true)
        engine.allowImageSender(illustrated)
        engine.removeImageSender(owner.id, message.from)
        policy(fake, allowed = false, onceOnly = true)
        engine.imagePolicy(illustrated).let { assertFalse(it.allowed); assertTrue(it.onceOnly) }
        assertTrue(runCatching { engine.imagePolicy(message) }.isFailure)
        assertTrue(runCatching { engine.imagePolicy(illustrated.copy(pictures = pictures.copy(version = ""))) }.isFailure)
        fake.answers["readerImages"] = Json.parseToJsonElement("""{"data":"AQ=="}""")
        assertEquals("AQ==", engine.readerImage(illustrated, 0, false).data)
        engine.readerImage(illustrated, 1, true)
        engine.readerImage(illustrated, 1, false)
        assertTrue(runCatching { engine.readerImage(illustrated, 0, true) }.isFailure)
        assertTrue(runCatching { engine.readerImage(illustrated, 2, false) }.isFailure)
        assertTrue(runCatching { engine.allowImageSender(illustrated.copy(pictures = pictures.copy(sender = null))) }.isFailure)
        val expected = listOf(
            """"action":"status"""", """"action":"setMailbox","always":true""",
            """"action":"allowSender","messageId":"id","version":"v1"""",
            """"action":"removeSender","sender":"lee@example.org"""",
            """"action":"policy","messageId":"id","version":"v1"""",
            """"action":"load","messageId":"id","version":"v1","index":0,"once":false""",
            """"action":"load","messageId":"id","version":"v1","index":1,"once":true""",
            """"action":"load","messageId":"id","version":"v1","index":1,"once":false""",
        ).map { Json.parseToJsonElement("""{"op":"readerImages","accountId":"work",$it}""") }
        assertEquals(expected, fake.operations("readerImages"))
        engine.close()
    }

    @Test fun staleAndBlockedRequestsDoNotLoadOrPublishSettings() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        fake.answers["readerImages"] = Json.parseToJsonElement("""{"always":true,"senders":[]}""")
        var active = true
        val prefs = ImagePreferences(engine, owner) { active }
        prefs.allow(illustrated.copy(accountId = "other"))
        assertNull(prefs.load(illustrated, 0, ImageAccess.Normal) { false })
        assertNull(prefs.load(illustrated, 1, ImageAccess.Normal) { true })
        assertNull(prefs.load(illustrated, 1, ImageAccess.Blocked) { true })
        active = false
        prefs.setAlways(true)
        assertNull(prefs.load(illustrated, 1, ImageAccess.Once) { true })
        assertTrue(fake.operations("readerImages").isEmpty())
        var checks = 0
        val leaving = ImagePreferences(engine, owner) { ++checks == 1 }
        leaving.status()
        assertNull(leaving.settings)
        assertEquals(1, fake.operations("readerImages").size)
        engine.close()
    }

    /** One reply serves every action, because the fake answers by operation. */
    private fun policy(fake: FakeEngine, allowed: Boolean, onceOnly: Boolean, data: String = "") {
        fake.answers["readerImages"] = buildJsonObject {
            put("allowed", allowed); put("onceOnly", onceOnly)
            put("always", true); putJsonArray("senders") { add(message.from) }
            put("data", data)
        }
    }
    private fun FakeEngine.actions() = operations("readerImages").map { it.getValue("action").jsonPrimitive.content }

    @Test fun leavingWhileQueuedOnTheEnginePreventsDispatchEvenBeforeCancellation() = runTest {
        val fake = FakeEngine()
        val engine = Engine(fake, 1, StandardTestDispatcher(testScheduler))
        policy(fake, allowed = true, onceOnly = false)
        val current = mutableStateOf(true)
        val inView = mutableStateOf(true)
        val reader = ImagePreferences(engine, owner) { current.value }
        reader.check(illustrated) { true }
        val automatic = async(start = CoroutineStart.UNDISPATCHED) {
            reader.load(illustrated, 1, ImageAccess.Normal) { inView.value }
        }
        assertFalse(automatic.isCompleted)
        inView.value = false
        assertNull(automatic.await())

        inView.value = true
        policy(fake, allowed = false, onceOnly = false)
        reader.check(illustrated) { true }
        val once = async(start = CoroutineStart.UNDISPATCHED) {
            reader.load(illustrated, 1, ImageAccess.Once) { inView.value }
        }
        assertFalse(once.isCompleted)
        current.value = false
        assertNull(once.await())
        assertEquals(listOf("policy", "policy"), fake.actions())
        engine.close()
    }

    @Test fun aVisibleArrivalRequiresATapUntilTheThreadIsReopened() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        policy(fake, allowed = true, onceOnly = false)
        val key = ThreadKey(owner.id, illustrated.threadId)
        val later = illustrated.copy(id = "later")
        val thread = listOf(illustrated, later)
        val visit = ThreadVisit(key, false, null)
        visit.checkNewMessages(listOf(illustrated))
        visit.checkNewMessages(thread)
        visit.acknowledgeMessages(setOf(later.id))
        visit.checkNewMessages(thread)
        val reader = ImagePreferences(engine, owner, visit) { true }
        assertFalse(reader.arrivedLater(illustrated))
        val replacement = illustrated.copy(pictures = pictures.copy(version = "changed"))
        visit.checkNewMessages(listOf(replacement, later))
        assertTrue(reader.arrivedLater(replacement))
        assertTrue(reader.check(replacement) { true })
        assertNull(reader.policy(replacement))
        assertNull(reader.load(replacement, 1, ImageAccess.Normal) { true })
        assertTrue(reader.arrivedLater(later))
        assertTrue(reader.check(later) { true })
        assertNull(reader.policy(later))
        assertNull(reader.load(later, 1, ImageAccess.Normal) { true })
        assertTrue(fake.actions().isEmpty())
        reader.load(later, 1, ImageAccess.Once) { true }
        assertEquals(JsonPrimitive(true), fake.operations("readerImages").single()["once"])

        val next = ThreadVisit(key, false, null)
        next.checkNewMessages(thread)
        val reopened = ImagePreferences(engine, owner, next) { true }
        assertFalse(reopened.arrivedLater(later))
        assertTrue(reopened.check(later) { true })
        reopened.load(later, 1, ImageAccess.Normal) { true }
        assertEquals(listOf("load", "policy", "load"), fake.actions())
        assertEquals(JsonPrimitive(false), fake.operations("readerImages").last()["once"])
        engine.close()
    }

    @Test fun accountAndSenderListsNeverGrantAMessageAccess() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        val prefs = ImagePreferences(engine, owner) { true }
        policy(fake, allowed = false, onceOnly = false)
        prefs.status()
        assertTrue(prefs.settings!!.always)
        assertTrue(prefs.check(illustrated) { true })
        assertFalse(prefs.policy(illustrated)!!.automatic)
        prefs.load(illustrated, 1, ImageAccess.Normal) { true }
        assertEquals(listOf("status", "policy"), fake.actions())
        // An explicit request, an embedded picture and an allowed message each load, with the right flag.
        prefs.load(illustrated, 1, ImageAccess.Once) { true }
        prefs.load(illustrated, 0, ImageAccess.Normal) { true }
        policy(fake, allowed = true, onceOnly = false)
        prefs.check(illustrated) { true }
        prefs.load(illustrated, 1, ImageAccess.Normal) { true }
        val loads = fake.operations("readerImages").filter { it["action"] == JsonPrimitive("load") }
        assertEquals(listOf(true, false, false), loads.map { it.getValue("once").jsonPrimitive.boolean })
        engine.close()
    }

    @Test fun policyBelongsToOneVersionOfOneMessageInThisAccount() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        policy(fake, allowed = true, onceOnly = false)
        val prefs = ImagePreferences(engine, owner) { true }
        prefs.check(illustrated) { true }
        assertTrue(prefs.policy(illustrated)!!.automatic)
        for (other in listOf(message, illustrated.copy(id = "other"), illustrated.copy(accountId = "other"),
            illustrated.copy(folder = "spam"), illustrated.copy(folder = "trash"),
            illustrated.copy(pictures = pictures.copy(version = "v2")))) {
            assertNull(prefs.policy(other))
            assertNull(prefs.load(other, 1, ImageAccess.Normal) { true })
        }
        assertEquals(listOf("policy"), fake.actions())
        engine.close()
    }

    @Test fun onlyAnOpenMessageAsksAndLateAnswersAreDropped() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        policy(fake, allowed = true, onceOnly = false)
        val prefs = ImagePreferences(engine, owner) { true }
        assertTrue(prefs.check(illustrated) { false })
        assertTrue(prefs.check(illustrated.copy(accountId = "other")) { true })
        assertTrue(ImagePreferences(engine, owner) { false }.check(illustrated) { true })
        assertTrue(ImagePreferences(engine, owner.copy(sample = true)) { true }.check(illustrated) { true })
        assertTrue(fake.actions().isEmpty())
        var checks = 0
        assertTrue(prefs.check(illustrated) { ++checks == 1 })
        assertNull(prefs.policy(illustrated))
        assertEquals(listOf("policy"), fake.actions())
        engine.close()
    }

    @Test fun aFailedCheckBlocksImagesAgain() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        policy(fake, allowed = true, onceOnly = false)
        val prefs = ImagePreferences(engine, owner) { true }
        prefs.check(illustrated) { true }
        fake.failures["readerImages"] = "storage"
        assertFalse(prefs.check(illustrated) { true })
        assertNull(prefs.policy(illustrated))
        engine.close()
    }

    @Test fun revokingWhileLoadingInvalidatesQueuedOnceAndLatePolicyReplies() = runBlocking {
        val fake = FakeEngine()
        policy(fake, allowed = true, onceOnly = false)
        val loading = CompletableDeferred<Unit>()
        val checking = CompletableDeferred<Unit>()
        val resume = CompletableDeferred<Unit>()
        val engine = Engine(object : Bridge by fake {
            override fun call(handle: Long, requestId: Long, json: String): String {
                val answer = fake.call(handle, requestId, json)
                when (Json.parseToJsonElement(json).jsonObject["action"]?.jsonPrimitive?.content) {
                    "load" -> loading.complete(Unit)
                    "policy" -> checking.complete(Unit)
                    else -> return answer
                }
                runBlocking { withTimeout(5000) { resume.await() } }
                return answer
            }
        }, 1)
        val reader = ImagePreferences(engine, owner) { true }
        val settings = ImagePreferences(engine, owner) { true }
        val first = async { reader.load(illustrated, 1, ImageAccess.Once) { true } }
        val check = async { reader.check(illustrated) { true } }
        try {
            withTimeout(5000) { loading.await(); checking.await() }
            val queued = async(start = CoroutineStart.UNDISPATCHED) {
                reader.load(illustrated, 1, ImageAccess.Once) { true }
            }
            settings.remove(message.from)
            resume.complete(Unit)
            assertNull(first.await())
            assertNull(queued.await())
            check.await()
            assertNull(reader.policy(illustrated))
            assertEquals(1, fake.actions().count { it == "load" })
        } finally {
            resume.complete(Unit)
            engine.close()
        }
    }

    @Test fun failedLoadRetriesOnlyWhileStillOpenAndPermitted() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        policy(fake, allowed = true, onceOnly = false)
        val reader = ImagePreferences(engine, owner) { true }
        reader.check(illustrated) { true }
        fake.failures["readerImages"] = "storage"
        assertNull(reader.load(illustrated, 1, ImageAccess.Normal) { true })
        fake.failures.clear()
        reader.load(illustrated, 1, ImageAccess.Normal) { false }
        reader.load(illustrated, 1, ImageAccess.Normal) { true }
        assertEquals(listOf("policy", "load", "load"), fake.actions())
        ImagePreferences(engine, owner.copy(id = "other")) { true }.setAlways(false)
        assertTrue(reader.policy(illustrated)!!.automatic)
        fake.loseReply.add("readerImages")
        ImagePreferences(engine, owner) { true }.setAlways(false)
        assertNull(reader.policy(illustrated))
        reader.load(illustrated, 1, ImageAccess.Normal) { true }
        reader.load(illustrated, 0, ImageAccess.Normal) { true }
        assertEquals(listOf("setMailbox", "setMailbox", "load"), fake.actions().takeLast(3))
        assertEquals(JsonPrimitive(0), fake.operations("readerImages").last()["index"])
        engine.close()
    }

    @Test fun savedChoicesNeedAKnownPolicyAndTriggerANewCheck() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        val prefs = ImagePreferences(engine, owner) { true }
        policy(fake, allowed = false, onceOnly = true)
        prefs.allow(illustrated)
        prefs.check(illustrated) { true }
        prefs.allow(illustrated)
        prefs.status()
        assertEquals(listOf("policy", "status"), fake.actions())
        assertEquals(0, prefs.changes)
        policy(fake, allowed = false, onceOnly = false)
        prefs.check(illustrated) { true }
        prefs.allow(illustrated)
        assertEquals("allowSender", fake.actions().last())
        assertEquals(1, prefs.changes)
        // The reply can be lost after the choice was saved.
        fake.failures["readerImages"] = "storage"
        prefs.setAlways(true)
        assertTrue(prefs.failed)
        assertEquals(2, prefs.changes)
        engine.close()
    }
}
