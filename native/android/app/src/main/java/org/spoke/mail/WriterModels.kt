package org.spoke.mail

import android.content.ContentResolver
import android.content.Context
import android.content.res.AssetFileDescriptor
import android.net.Uri
import android.os.Build
import android.os.CancellationSignal
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.system.Os
import android.system.OsConstants
import android.system.StructPollfd
import java.io.Closeable
import java.io.File
import java.io.FileDescriptor
import java.io.FileInputStream
import java.io.FileNotFoundException
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.NoSuchFileException
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.nio.file.attribute.BasicFileAttributes
import java.nio.file.attribute.FileTime
import java.security.MessageDigest
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runInterruptible
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** Identifies a model by its content. */
internal data class WriterModel(val sha256: String, val bytes: Long) {
    // This Qwen3 0.6B export supports 64-token prefill. Choosing its smallest
    // practical graph saves memory. Other exports have different signatures.
    val usePrefill64: Boolean get() = this == ExampleModelDownload.model
}

/** Has no cause and no details, because those can quote names and paths. */
internal class WriterModelError(val reason: Reason) : Exception(reason.name) {
    enum class Reason {
        /** The app with the file refused access, or withdrew it. */
        access,
        /** The file could not be opened or read to its end. */
        unreadable,
        /** Not a LITERTLM file. */
        notModel,
        /** Shorter than any model, or not as long as reported. */
        incomplete,
        tooLarge,
        /** Installing would leave less than 256 MiB free. */
        space,
        /** The private copy could not be written or read. */
        storage,
        /** The expected model was replaced or removed. */
        changed,
        /** The private copy no longer has the expected content. */
        damaged,
        download,
        unexpectedHost,
        checksum,
    }
}

/**
 * The one model file of this app, installed after an explicit download or file selection. All instances share their locks.
 * Every function can be called from any thread, and throws only [WriterModelError] or a cancellation.
 */
internal class WriterModels(context: Context) {
    private val app = context.applicationContext
    private val store = WriterModelStore({ File(app.noBackupFilesDir, "writer") })

    val version get() = store.version
    suspend fun current(): WriterModel? = store.current()

    /**
     * Keeps the previous model until the copy is complete. The read grant for [uri] is needed only until the
     * document is open. A cancellation at the very end can arrive after the new model is in use, so read
     * [current] after one.
     */
    suspend fun install(uri: Uri): WriterModel {
        if (uri.scheme != ContentResolver.SCHEME_CONTENT || uri.authority.isNullOrEmpty()) {
            throw WriterModelError(WriterModelError.Reason.unreadable)
        }
        return coroutineScope {
            val signal = CancellationSignal()
            // Opening a cloud document can block until it has been downloaded.
            val watcher = launch(Dispatchers.IO, CoroutineStart.UNDISPATCHED) {
                try { awaitCancellation() } finally { signal.cancel() }
            }
            try {
                store.install { app.contentResolver.model(uri, signal) }
            } finally {
                watcher.cancel()
            }
        }
    }

    /** No URI, account ID, prompt or text is passed to the model host. */
    suspend fun download(progress: (Long) -> Unit): WriterModel = try {
        if (Build.VERSION.SDK_INT < 34) throw WriterModelError(WriterModelError.Reason.download)
        store.install(ExampleModelDownload.model, progress) {
            try { ExampleModelDownload.open(app) }
            catch (_: LinkageError) { throw WriterModelError(WriterModelError.Reason.download) }
        }
    } catch (e: WriterModelError) {
        when (e.reason) {
            WriterModelError.Reason.space, WriterModelError.Reason.storage,
            WriterModelError.Reason.checksum, WriterModelError.Reason.unexpectedHost -> throw e
            else -> throw WriterModelError(WriterModelError.Reason.download)
        }
    }

    /** Does nothing if there is no model. Descriptors that are already open keep working. */
    suspend fun remove(expected: WriterModel) = store.remove(expected)

    /** Read-only, at the start of the file. The caller closes it. The first call in a process reads the whole file. */
    suspend fun open(expected: WriterModel): ParcelFileDescriptor =
        store.open(expected) { ParcelFileDescriptor.open(it, ParcelFileDescriptor.MODE_READ_ONLY) }
}

private fun ContentResolver.model(uri: Uri, signal: CancellationSignal): ModelSource {
    var document: AssetFileDescriptor? = null
    try {
        val size = size(uri, signal)
        document = openAssetFileDescriptor(uri, "r", signal) ?: throw FileNotFoundException()
        val file = document.parcelFileDescriptor
        val lengths = listOfNotNull(size, document.length).filter { it > 0 }
        // Only files have a size here. Pipes and sockets can stall for as long as the other app likes.
        return ModelSource(document.createInputStream(), lengths) {
            file.statSize >= 0 || readable(file.fileDescriptor)
        }
    } catch (e: Exception) {
        try { document?.close() } catch (_: Exception) {}
        val refused = e is SecurityException
        throw WriterModelError(if (refused) WriterModelError.Reason.access else WriterModelError.Reason.unreadable)
    }
}

/** Optional, so a provider that can't answer may still have a readable file. */
private fun ContentResolver.size(uri: Uri, signal: CancellationSignal): Long? = try {
    query(uri, arrayOf(OpenableColumns.SIZE), null, null, null, signal)?.use { row ->
        val column = row.getColumnIndex(OpenableColumns.SIZE)
        if (column < 0 || !row.moveToFirst() || row.isNull(column)) null else row.getLong(column)
    }
} catch (e: SecurityException) {
    throw e
} catch (_: Exception) {
    null
}

/** Waits a moment for data, the end of the stream or an error. */
private fun readable(descriptor: FileDescriptor): Boolean {
    val poll = StructPollfd().apply { fd = descriptor; events = OsConstants.POLLIN.toShort() }
    return Os.poll(arrayOf(poll), 250) > 0
}

/** [ready] returns false after a short wait without data. Every length in [lengths] has to be right. */
internal class ModelSource(
    val stream: InputStream, val lengths: List<Long> = emptyList(), val ready: () -> Boolean = { true },
) : Closeable by stream

/**
 * The directory has a file named after its SHA-256 and a small file, [CURRENT], with that digest and the size.
 * Renaming [CURRENT] is what installs a model. Any other file is left over from an interrupted change.
 */
internal class WriterModelStore(
    private val root: () -> File,
    private val minimum: Long = 1L shl 20,
    private val maximum: Long = 4L shl 30,
    private val free: (File) -> Long = { it.usableSpace },
    private val headerTimeoutMs: Long = 30_000L,
) {
    private val revision = MutableStateFlow(0L)
    val version: StateFlow<Long> get() = revision

    suspend fun current(): WriterModel? = files {
        val directory = root()
        // An install in progress cleans up after itself.
        if (installs.tryLock()) {
            try { state.withLock { sweep(directory) } } finally { installs.unlock() }
        }
        state.withLock { read(directory) }
    }

    suspend fun install(open: () -> ModelSource): WriterModel = install(null, {}, open)

    suspend fun install(expected: WriterModel?, progress: (Long) -> Unit, open: () -> ModelSource): WriterModel = files {
        installs.withLock {
            val directory = root()
            if (!directory.isDirectory) {
                Files.createDirectories(directory.toPath())
                directory.parentFile?.let(::sync)
            }
            state.withLock { sweep(directory) }
            try {
                val staged = File(directory, STAGED)
                if (expected != null) reserve(staged, expected.bytes)
                val source = if (expected == null) open() else connect(open)
                val model = source.use { copy(it, staged, progress, network = expected != null) }
                if (expected != null && model != expected) throw WriterModelError(WriterModelError.Reason.checksum)
                state.withLock {
                    ensureActive()
                    commit(directory, staged, model)
                }
                model
            } finally {
                withContext(NonCancellable) { state.withLock { sweep(directory) } }
            }
        }
    }

    suspend fun remove(expected: WriterModel) {
        files {
            state.withLock {
                val directory = root()
                val model = read(directory) ?: return@withLock
                if (model != expected) throw WriterModelError(WriterModelError.Reason.changed)
                Files.deleteIfExists(File(directory, CURRENT).toPath())
                revision.value++
                sync(directory)
                Files.deleteIfExists(file(directory, model).toPath())
                verified = null
            }
        }
    }

    suspend fun <T : Closeable> open(expected: WriterModel, descriptor: (File) -> T): T {
        var opened: T? = null
        try {
            files {
                val directory = root()
                var unverified: Pair<InputStream, Stamp>? = null
                state.withLock {
                    if (read(directory) != expected) throw WriterModelError(WriterModelError.Reason.changed)
                    val file = file(directory, expected)
                    opened = descriptor(file)
                    val stamp = stamp(file, expected)
                    // Both streams have the same file, even if the name is replaced while reading.
                    if (stamp != verified) unverified = FileInputStream(file) to stamp
                }
                unverified?.let { (stream, stamp) ->
                    if (stream.use { digest(it) } != expected.sha256) {
                        throw WriterModelError(WriterModelError.Reason.damaged)
                    }
                    state.withLock {
                        if (read(directory) != expected) throw WriterModelError(WriterModelError.Reason.changed)
                        if (stamp(file(directory, expected), expected) == stamp) verified = stamp
                    }
                }
            }
            return checkNotNull(opened)
        } catch (e: Throwable) {
            // Also when a cancellation discards a finished result.
            try { opened?.close() } catch (_: Exception) {}
            throw e
        }
    }

    private suspend fun <T> files(action: suspend CoroutineScope.() -> T): T = withContext(Dispatchers.IO) {
        try {
            action()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            ensureActive()
            throw e as? WriterModelError ?: WriterModelError(WriterModelError.Reason.storage)
        }
    }

    // HttpEngine doesn't guarantee a timeout while waiting for the first response.
    // Keep ownership until delivery succeeds, including a timeout racing with open().
    private suspend fun connect(open: () -> ModelSource): ModelSource {
        var pending: ModelSource? = null
        try {
            val result = withTimeoutOrNull(headerTimeoutMs) {
                try { runInterruptible { open().also { pending = it } } }
                catch (e: Exception) { ensureActive(); throw e }
            } ?: throw WriterModelError(WriterModelError.Reason.download)
            pending = null
            return result
        } finally {
            pending?.close()
        }
    }

    private suspend fun CoroutineScope.copy(
        source: ModelSource, target: File, progress: (Long) -> Unit, network: Boolean,
    ): WriterModel {
        if (source.lengths.any { it > maximum }) throw WriterModelError(WriterModelError.Reason.tooLarge)
        reserve(target, source.lengths.maxOrNull() ?: 0)
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(BUFFER)
        var total = 0L
        FileOutputStream(target).use { output ->
            do {
                // Interrupt only the network wait. Keep file writes and the atomic switch outside it.
                val count = if (network) runInterruptible { fill(source, buffer) } else fill(source, buffer)
                ensureActive()
                if (total == 0L && (count < MAGIC.size || MAGIC.indices.any { buffer[it] != MAGIC[it] })) {
                    throw WriterModelError(WriterModelError.Reason.notModel)
                }
                total += count
                if (total > maximum) throw WriterModelError(WriterModelError.Reason.tooLarge)
                if (source.lengths.any { total > it }) throw WriterModelError(WriterModelError.Reason.incomplete)
                reserve(target, count.toLong())
                output.write(buffer, 0, count)
                digest.update(buffer, 0, count)
                if (count > 0) progress(total)
            } while (count == buffer.size)
            if (total < minimum || source.lengths.any { it != total }) {
                throw WriterModelError(WriterModelError.Reason.incomplete)
            }
            ensureActive()
            output.fd.sync()
        }
        return WriterModel(hex(digest), total)
    }

    /** Reads until [buffer] is full. Returns less only at the end of the stream. */
    private fun CoroutineScope.fill(source: ModelSource, buffer: ByteArray): Int {
        var count = 0
        while (count < buffer.size) {
            ensureActive()
            val read = try {
                if (source.ready()) source.stream.read(buffer, count, buffer.size - count) else 0
            } catch (_: Exception) {
                throw WriterModelError(WriterModelError.Reason.unreadable)
            }
            if (read < 0) break
            count += read
        }
        return count
    }

    private fun reserve(target: File, bytes: Long) {
        if (free(checkNotNull(target.parentFile)) - bytes < RESERVE) {
            throw WriterModelError(WriterModelError.Reason.space)
        }
    }

    private fun commit(directory: File, staged: File, model: WriterModel) {
        move(staged, file(directory, model))
        sync(directory)
        val next = File(directory, NEXT)
        FileOutputStream(next).use {
            it.write("${model.sha256} ${model.bytes}\n".toByteArray())
            it.fd.sync()
        }
        move(next, File(directory, CURRENT))
        // Notify at the rename, even if cancellation races with returning to the UI.
        revision.value++
        sync(directory)
    }

    /** Needs both locks, because it deletes the file of an install in progress. Never fails. */
    private fun sweep(directory: File) {
        File(directory, STAGED).delete()
        File(directory, NEXT).delete()
        try {
            val keep = read(directory)?.let { setOf(CURRENT, file(directory, it).name) }.orEmpty()
            val stale = directory.listFiles().orEmpty().filter { it.name !in keep }
            if (stale.isEmpty()) return
            // Otherwise a power loss could bring back a CURRENT whose model is gone.
            sync(directory)
            stale.forEach { it.delete() }
        } catch (_: IOException) {
            // Delete nothing while it is unknown which model is in use.
        }
    }

    /** Null without a usable model. Throws if that can't be determined. */
    private fun read(directory: File): WriterModel? = try {
        val text = String(Files.readAllBytes(File(directory, CURRENT).toPath()), Charsets.ISO_8859_1)
        RECORD.matchEntire(text)?.destructured?.let { (sha256, bytes) -> WriterModel(sha256, bytes.toLong()) }
            ?.takeIf { Files.size(file(directory, it).toPath()) == it.bytes }
    } catch (_: NoSuchFileException) {
        null
    }

    private fun file(directory: File, model: WriterModel) = File(directory, "${model.sha256}.litertlm")

    private fun CoroutineScope.digest(stream: InputStream): String {
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(BUFFER)
        while (true) {
            ensureActive()
            val count = stream.read(buffer)
            if (count < 0) return hex(digest)
            digest.update(buffer, 0, count)
        }
    }

    private fun hex(digest: MessageDigest) = digest.digest().joinToString("") { "%02x".format(it) }

    private fun move(from: File, to: File) {
        Files.move(from.toPath(), to.toPath(), StandardCopyOption.ATOMIC_MOVE)
    }

    /** Makes renamed and deleted names in [directory] permanent. */
    private fun sync(directory: File) =
        FileChannel.open(directory.toPath(), StandardOpenOption.READ).use { it.force(true) }

    private fun stamp(file: File, model: WriterModel): Stamp {
        val attributes = Files.readAttributes(file.toPath(), BasicFileAttributes::class.java)
        return Stamp(model, attributes.fileKey(), attributes.size(), attributes.lastModifiedTime())
    }

    /** The model and the state of its file when the digest was last checked. */
    private data class Stamp(val model: WriterModel, val key: Any?, val size: Long, val modified: FileTime)

    private companion object {
        const val CURRENT = "current"
        const val NEXT = "next"
        const val STAGED = "staged"
        const val BUFFER = 1 shl 20
        const val RESERVE = 256L shl 20
        val MAGIC = "LITERTLM".toByteArray()
        val RECORD = Regex("([0-9a-f]{64}) ([1-9][0-9]{0,11})\n")

        /** Held for a whole install. Take it before [state]. */
        val installs = Mutex()
        /** Held only while looking at or changing names, so an install doesn't block the other functions. */
        val state = Mutex()
        /** Guarded by [state]. */
        var verified: Stamp? = null
    }
}
