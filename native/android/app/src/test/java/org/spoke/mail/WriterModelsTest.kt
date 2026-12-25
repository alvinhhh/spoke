package org.spoke.mail

import android.app.Application
import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.Closeable
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.io.InputStream
import kotlin.random.Random
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.spoke.mail.WriterModelError.Reason

/** Random bytes after the signature. No test needs a real model. */
private fun synthetic(size: Int, seed: Int = size) = "LITERTLM".toByteArray() + Random(seed).nextBytes(size - 8)

private suspend fun assertFails(reason: Reason, action: suspend () -> Unit) {
    val error = try {
        action()
        null
    } catch (e: WriterModelError) {
        e
    }
    assertEquals(reason, error?.reason)
    assertEquals(reason.name, error?.message)
    assertNull(error?.cause)
}

class WriterModelStoreTest {
    @get:Rule val folder = TemporaryFolder()
    private val directory get() = File(folder.root, "writer")
    private val names get() = directory.list().orEmpty().toSet()

    private fun store(maximum: Long = 1L shl 30, free: (File) -> Long = { Long.MAX_VALUE }) =
        WriterModelStore({ directory }, 16, maximum, free)
    private fun source(bytes: ByteArray, vararg lengths: Long) = ModelSource(bytes.inputStream(), lengths.toList())
    private fun files(model: WriterModel) = setOf("current", model.sha256 + ".litertlm")
    private suspend fun WriterModelStore.bytes(model: WriterModel) =
        open(model) { FileInputStream(it) }.use { it.readBytes() }

    @Test fun installsAndOpensTheExactBytes() = runBlocking<Unit> {
        val store = store()
        assertNull(store.current())
        // Around the size of the buffer, and with a size that is only known at the end.
        for (size in listOf(16, (1 shl 20) - 1, 1 shl 20, (5 shl 19) + 3)) {
            val bytes = synthetic(size)
            val model = store.install { if (size % 2 == 0) source(bytes) else source(bytes, size.toLong()) }
            assertEquals(size.toLong(), model.bytes)
            assertEquals(model, store.current())
            assertEquals(model, store().current())
            assertArrayEquals(bytes, store.bytes(model))
            assertArrayEquals(bytes, store.bytes(model))
            assertEquals(files(model), names)
        }
    }

    @Test fun downloadChecksContentBeforeReplacingTheInstalledModel() = runBlocking<Unit> {
        val store = store()
        val bytes = synthetic((2 shl 20) + 73)
        val expected = store.install { source(bytes) }
        val fallback = synthetic(1024)
        val current = store.install { source(fallback) }
        assertFails(Reason.checksum) {
            store.install(expected, {}) { source(synthetic(bytes.size, 11), expected.bytes) }
        }
        assertEquals(current, store.current())
        assertArrayEquals(fallback, store.bytes(current))
        assertEquals(files(current), names)
        val progress = mutableListOf<Long>()
        val result = store.install(expected, { progress += it }) { source(bytes, expected.bytes) }
        assertEquals(expected, result)
        assertTrue(progress.size > 1)
        assertTrue(progress.zipWithNext().all { (a, b) -> a > 0 && a < b })
        assertEquals(expected.bytes, progress.last())
        assertEquals(files(expected), names)
        assertArrayEquals(bytes, store.bytes(result))
    }

    @Test fun noNetworkRequestWithoutRoomForTheModel() = runBlocking<Unit> {
        val expected = ExampleModelDownload.model
        val store = store { expected.bytes + (256L shl 20) - 1 }
        assertFails(Reason.space) {
            store.install(expected, { fail() }) { error("No request expected") }
        }
        assertNull(store.current())
        assertTrue(names.isEmpty())
    }

    @Test fun acceptsReadsOfOneByte() = runBlocking<Unit> {
        val bytes = synthetic(1000)
        val slow = object : InputStream() {
            var next = 0
            override fun read() = if (next < bytes.size) bytes[next++].toInt() and 0xff else -1
            override fun read(b: ByteArray, off: Int, len: Int): Int {
                val value = read()
                if (value < 0) return -1
                b[off] = value.toByte()
                return 1
            }
        }
        var asked = 0
        val model = store().install { ModelSource(slow, listOf(1000)) { asked++ % 2 == 1 } }
        assertArrayEquals(bytes, store().bytes(model))
    }

    @Test fun onlyTheExpectedModelCanBeOpenedOrRemoved() = runBlocking<Unit> {
        val store = store()
        val old = store.install { source(synthetic(100)) }
        val open = store.open(old) { FileInputStream(it) }
        val new = store.install { source(synthetic(200)) }
        assertEquals(files(new), names)
        // Android keeps a deleted file for as long as it is open.
        open.use { assertArrayEquals(synthetic(100), it.readBytes()) }
        assertFails(Reason.changed) { store.bytes(old) }
        assertFails(Reason.changed) { store.bytes(new.copy(bytes = 199)) }
        assertFails(Reason.changed) { store.remove(old) }
        assertEquals(new, store.current())
        store.remove(new)
        store.remove(new)
        assertNull(store.current())
        assertEquals(emptySet<String>(), names)
        assertFails(Reason.changed) { store.bytes(new) }
    }

    @Test fun rejectedFilesLeaveThePreviousModel() = runBlocking<Unit> {
        val old = store().install { source(synthetic(100)) }
        suspend fun check(reason: Reason, models: WriterModelStore = store(), open: () -> ModelSource) {
            assertFails(reason) { models.install(open) }
            assertEquals(files(old), names)
            assertEquals(old, models.current())
            assertArrayEquals(synthetic(100), models.bytes(old))
        }
        check(Reason.notModel) { source(ByteArray(0)) }
        check(Reason.notModel) { source("LITERTL".toByteArray()) }
        check(Reason.notModel) { source(ByteArray(1000)) }
        check(Reason.incomplete) { source(synthetic(15)) }
        check(Reason.incomplete) { source(synthetic(1000), 1001) }
        check(Reason.incomplete) { source(synthetic(1000), 999) }
        check(Reason.incomplete) { source(synthetic(1000), 1000, 2000) }
        check(Reason.tooLarge, store(maximum = 999)) { source(synthetic(1000)) }
        check(Reason.tooLarge, store(maximum = 999)) { source(synthetic(500), 1000) }
        check(Reason.access) { throw WriterModelError(Reason.access) }
        check(Reason.unreadable) {
            val start = synthetic(1000).inputStream()
            ModelSource(object : InputStream() {
                override fun read() = start.read().also { if (it < 0) throw IOException("/private/name") }
                override fun read(b: ByteArray, off: Int, len: Int): Int {
                    val count = start.read(b, off, len)
                    return if (count < 0) throw IOException("/private/name") else count
                }
            })
        }
    }

    @Test fun anEndlessStreamStopsAtTheLimit() = runBlocking<Unit> {
        val start = synthetic(100).inputStream()
        val endless = object : InputStream() {
            override fun read() = start.read().coerceAtLeast(0)
            override fun read(b: ByteArray, off: Int, len: Int) = start.read(b, off, len).let { if (it < 0) len else it }
        }
        assertFails(Reason.tooLarge) { store(maximum = 3L shl 20).install { ModelSource(endless) } }
        assertEquals(emptySet<String>(), names)
    }

    @Test fun keepsSpaceFree() = runBlocking<Unit> {
        val reserve = 256L shl 20
        var read = false
        val declared = store { reserve + 999 }
        assertFails(Reason.space) {
            declared.install { ModelSource(synthetic(1000).inputStream(), listOf(1000)) { read = true; true } }
        }
        assertFalse(read)
        assertFails(Reason.space) { declared.install { source(synthetic(1000)) } }
        assertEquals(emptySet<String>(), names)
        // Another app fills the disk during the copy.
        var checks = 0
        val filling = store { if (checks++ < 2) Long.MAX_VALUE else reserve }
        assertFails(Reason.space) { filling.install { source(synthetic(3 shl 20)) } }
        assertEquals(emptySet<String>(), names)
        store { reserve + 1000 }.install { source(synthetic(1000), 1000) }
    }

    @Test fun cleansUpAfterInterruptedChanges() = runBlocking<Unit> {
        val store = store()
        val model = store.install { source(synthetic(100)) }
        for (name in listOf("staged", "next", "0".repeat(64) + ".litertlm")) File(directory, name).writeText("LITERTLM")
        assertEquals(model, store.current())
        assertEquals(files(model), names)
        // A model without a finished install.
        File(directory, "current").delete()
        assertNull(store.current())
        assertEquals(emptySet<String>(), names)
    }

    @Test fun ignoresDamagedRecordsAndTruncatedModels() = runBlocking<Unit> {
        val store = store()
        for (text in listOf("", "../model 100\n", "0".repeat(64) + " 100", "0".repeat(64) + " 100\n")) {
            store.install { source(synthetic(100)) }
            File(directory, "current").writeText(text)
            assertNull(text, store.current())
            assertEquals(emptySet<String>(), names)
        }
        val model = store.install { source(synthetic(100)) }
        File(directory, model.sha256 + ".litertlm").writeBytes(synthetic(100).copyOf(99))
        assertFails(Reason.changed) { store.bytes(model) }
        assertNull(store.current())
        assertEquals(emptySet<String>(), names)
    }

    @Test fun detectsChangedContentAndCanInstallTheSameModelAgain() = runBlocking<Unit> {
        val store = store()
        val bytes = synthetic(100)
        val model = store.install { source(bytes) }
        val file = File(directory, model.sha256 + ".litertlm")
        for (checked in listOf(false, true)) {
            if (checked) assertArrayEquals(bytes, store.bytes(model))
            val modified = file.lastModified()
            file.writeBytes(bytes.copyOf().also { it[50] = (it[50] + 1).toByte() })
            assertTrue(file.setLastModified(modified + 5000))
            var closed = false
            assertFails(Reason.damaged) { store.open(model) { Closeable { closed = true } } }
            assertTrue(closed)
            assertEquals(model, store.install { source(bytes) })
            assertArrayEquals(bytes, store.bytes(model))
        }
    }

    @Test fun cancellingAStalledInstallKeepsThePreviousModel() = runBlocking<Unit> {
        val store = store()
        val old = store.install { source(synthetic(100)) }
        val stalled = CompletableDeferred<Unit>()
        var closed = false
        val stream = object : InputStream() {
            override fun read(): Int = throw AssertionError()
            override fun close() { closed = true }
        }
        val job = launch(Dispatchers.Default) {
            store.install {
                ModelSource(stream) {
                    stalled.complete(Unit)
                    Thread.sleep(5)
                    false
                }
            }
        }
        stalled.await()
        // An install doesn't block the other functions, and they leave its file alone.
        assertEquals(old, store.current())
        assertTrue("staged" in names)
        assertArrayEquals(synthetic(100), store.bytes(old))
        job.cancelAndJoin()
        assertTrue(job.isCancelled)
        assertTrue(closed)
        assertEquals(files(old), names)
        assertEquals(old, store.current())
    }

    @Test fun installsFromSeveralWindowsLeaveOneModel() = runBlocking<Unit> {
        val models = (0 until 8).map { index ->
            async(Dispatchers.Default) { store().install { source(synthetic(1000 + index)) } }
        }.awaitAll()
        val model = checkNotNull(store().current())
        assertTrue(model in models)
        assertEquals(files(model), names)
        assertArrayEquals(synthetic(model.bytes.toInt()), store().bytes(model))
    }
}

/** Has one document, and can lie about it. */
internal class SyntheticWeightsProvider : ContentProvider() {
    var document: File? = null
    var size: Long? = null
    var revoked = false

    override fun onCreate() = true
    override fun query(
        uri: Uri, projection: Array<String>?, selection: String?, arguments: Array<String>?, order: String?,
    ): Cursor {
        if (revoked) throw SecurityException("/private/name")
        return MatrixCursor(arrayOf(OpenableColumns.SIZE)).apply { addRow(arrayOf<Any?>(size)) }
    }
    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor? {
        if (revoked) throw SecurityException("/private/name")
        assertEquals("r", mode)
        return document?.let { ParcelFileDescriptor.open(it, ParcelFileDescriptor.MODE_READ_ONLY) }
    }
    override fun getType(uri: Uri): String? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, arguments: Array<String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, arguments: Array<String>?) = 0
}

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class)
class WriterModelsTest {
    @get:Rule val folder = TemporaryFolder()
    private val uri = Uri.parse("content://org.spoke.synthetic/model")

    @Test fun copiesAPickedDocumentWithoutKeepingAccess() = runBlocking<Unit> {
        val app = RuntimeEnvironment.getApplication()
        val provider = Robolectric.setupContentProvider(SyntheticWeightsProvider::class.java, "org.spoke.synthetic")
        val bytes = synthetic((1 shl 20) + 5)
        val document = folder.newFile().apply { writeBytes(bytes) }
        provider.document = document
        val models = WriterModels(app)
        assertNull(models.current())
        val model = models.install(uri)
        assertEquals(bytes.size.toLong(), model.bytes)
        assertTrue(app.contentResolver.persistedUriPermissions.isEmpty())
        assertTrue(File(app.noBackupFilesDir, "writer/${model.sha256}.litertlm").isFile)

        // The copy doesn't depend on the document.
        provider.revoked = true
        assertTrue(document.delete())
        assertEquals(model, WriterModels(app).current())
        ParcelFileDescriptor.AutoCloseInputStream(models.open(model)).use { assertArrayEquals(bytes, it.readBytes()) }
        assertFails(Reason.access) { models.install(uri) }
        assertEquals(model, models.current())
        models.remove(model)
        assertNull(models.current())
    }

    @Test fun rejectsWrongSizesMissingDocumentsAndOtherLocations() = runBlocking<Unit> {
        val provider = Robolectric.setupContentProvider(SyntheticWeightsProvider::class.java, "org.spoke.synthetic")
        val document = folder.newFile().apply { writeBytes(synthetic(1 shl 20)) }
        val models = WriterModels(RuntimeEnvironment.getApplication())
        assertFails(Reason.unreadable) { models.install(uri) }
        assertFails(Reason.unreadable) { models.install(Uri.fromFile(document)) }
        provider.document = document
        provider.size = (1L shl 20) + 1
        assertFails(Reason.incomplete) { models.install(uri) }
        provider.size = (4L shl 30) + 1
        assertFails(Reason.tooLarge) { models.install(uri) }
        assertNull(models.current())
        provider.size = 1L shl 20
        assertEquals(1L shl 20, models.install(uri).bytes)
    }
}
