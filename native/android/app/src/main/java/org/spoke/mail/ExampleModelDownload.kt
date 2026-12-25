package org.spoke.mail

import android.content.Context
import android.net.http.HttpEngine
import androidx.annotation.RequiresApi
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import kotlinx.coroutines.CancellationException

/** The optional Qwen3 0.6B export. WriterModelStore opens the source on its IO dispatcher. */
internal object ExampleModelDownload {
    val model = WriterModel("2df6821ec12702dafd33915e7a1a1adc7c4b053f3672fd9555dfaf3a114c4139", 347_251_840L)
    private const val FILE = "https://huggingface.co/litert-community/Qwen3-0.6B-int4/resolve/" +
        "677c3daa175e7950962460ef052355a7f92e3049/qwen3_0.6b_nothink_q4_block32_ekv1280.litertlm"
    private const val CDN = "us.aws.cdn.hf.co"
    private const val REDIRECTS = 3

    /** A separate Android HTTP engine has no app cookie jar or Java authentication callbacks.
     * The platform returns HttpURLConnection for HTTPS too. Keep its default certificate checks. */
    @RequiresApi(34)
    fun open(context: Context): ModelSource = sanitized {
        val engine = HttpEngine.Builder(context.applicationContext)
            .setUserAgent("Spoke")
            .setEnableHttpCache(HttpEngine.Builder.HTTP_CACHE_DISABLED, 0)
            .build()
        open(engine::shutdown) { url -> engine.openConnection(url) as HttpURLConnection }
    }

    /** Tests supply connections. The starting URL and redirect policy are fixed for every caller. */
    internal fun open(shutdown: () -> Unit = {}, connect: (URL) -> HttpURLConnection): ModelSource {
        try {
            return sanitized { download(connect, shutdown) }
        } catch (e: Throwable) {
            stop(shutdown)
            throw e
        }
    }

    private fun download(connect: (URL) -> HttpURLConnection, shutdown: () -> Unit): ModelSource {
        var target = URL(FILE)
        for (hop in 0..REDIRECTS) {
            val connection = connect(target)
            var handedOff = false
            try {
                connection.apply {
                    instanceFollowRedirects = false
                    allowUserInteraction = false
                    useCaches = false
                    connectTimeout = 10_000
                    readTimeout = 15_000
                    requestMethod = "GET"
                    setRequestProperty("User-Agent", "Spoke")
                    setRequestProperty("Accept-Encoding", "identity")
                    setRequestProperty("Cache-Control", "no-store, no-cache")
                }
                when (connection.responseCode) {
                    301, 302, 303, 307, 308 -> {
                        if (hop == REDIRECTS) unreadable()
                        val next = URI(connection.getHeaderField("Location") ?: unreadable())
                        // Match the entire authority. Reject user info, ports and lookalike hosts.
                        if (next.scheme != "https" || next.rawAuthority != CDN || next.rawFragment != null ||
                            next.rawPath.isNullOrEmpty()) throw WriterModelError(WriterModelError.Reason.unexpectedHost)
                        target = next.toURL()
                    }
                    200 -> {
                        if (connection.getHeaderField("Content-Range") != null ||
                            connection.contentEncoding?.equals("identity", ignoreCase = true) == false) unreadable()
                        val size = connection.getHeaderField("Content-Length")
                        if (size != null && size.toLongOrNull() != model.bytes) incomplete()
                        val source = ModelSource(Download(connection, connection.inputStream, shutdown), listOf(model.bytes))
                        handedOff = true
                        return source
                    }
                    else -> unreadable()
                }
            } finally {
                if (!handedOff) disconnect(connection)
            }
        }
        unreadable()
    }

    private class Download(
        private val connection: HttpURLConnection, private val body: InputStream, private val shutdown: () -> Unit,
    ) : InputStream() {
        private var remaining = model.bytes
        private var closed = false

        private fun count(bytes: Int) {
            if (bytes < 0) {
                if (remaining != 0L) incomplete()
            } else {
                remaining -= bytes
                if (remaining < 0) incomplete()
            }
        }

        override fun read() = sanitized {
            if (closed) unreadable()
            body.read().also { count(if (it < 0) -1 else 1) }
        }

        override fun read(buffer: ByteArray, offset: Int, length: Int) = sanitized {
            if (closed) unreadable()
            body.read(buffer, offset, length).also { count(it) }
        }

        override fun close() {
            if (closed) return
            closed = true
            try { sanitized { body.close() } } finally {
                disconnect(connection)
                stop(shutdown)
            }
        }
    }

    private fun disconnect(connection: HttpURLConnection) {
        try { connection.disconnect() } catch (_: Exception) { /* Never expose a signed URL. */ }
    }

    private fun stop(shutdown: () -> Unit) {
        try { shutdown() } catch (_: Exception) { /* The response is already closed. */ }
    }

    private fun incomplete(): Nothing = throw WriterModelError(WriterModelError.Reason.incomplete)
    private fun unreadable(): Nothing = throw WriterModelError(WriterModelError.Reason.unreadable)

    // Network exceptions can contain the entire signed redirect, including its query.
    private inline fun <T> sanitized(block: () -> T): T = try { block() }
    catch (e: CancellationException) { throw e }
    catch (e: WriterModelError) { throw e }
    catch (_: Exception) { unreadable() }
}
