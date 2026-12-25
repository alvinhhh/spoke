package org.spoke.mail

import java.io.IOException
import java.io.InputStream
import java.net.URL
import java.security.cert.Certificate
import javax.net.ssl.HttpsURLConnection
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import org.junit.Rule
import org.junit.rules.TemporaryFolder
import org.junit.Assert.*
import org.junit.Test

class ExampleModelDownloadTest {
    private val model = ExampleModelDownload.model
    private val location = "https://us.aws.cdn.hf.co/model?signature=synthetic"

    /** A virtual response of a known length. These tests never load weights or access a network. */
    private class Body(var left: Long) : InputStream() {
        var closed = false
        var failure = false
        var waitForBody: () -> Unit = {}
        override fun read(): Int {
            if (failure) throw IOException("private detail")
            if (left == 0L) return -1
            left--
            return 0
        }
        override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
            waitForBody()
            if (failure) throw IOException("private detail")
            if (left == 0L) return -1
            val count = minOf(left, length.toLong()).toInt()
            left -= count
            return count
        }
        override fun close() { closed = true }
    }

    private class Fake(url: URL, val status: Int, val headers: Map<String, String>, val body: Body) : HttpsURLConnection(url) {
        var disconnected = false
        var opened = false
        override fun connect() = Unit
        override fun disconnect() { disconnected = true }
        override fun usingProxy() = false
        override fun getCipherSuite() = "synthetic"
        override fun getLocalCertificates(): Array<Certificate>? = null
        override fun getServerCertificates(): Array<Certificate> = emptyArray()
        var waitForHeaders: () -> Unit = {}
        override fun getResponseCode(): Int {
            waitForHeaders()
            return status
        }
        override fun getHeaderField(name: String?) = headers.entries.find { it.key.equals(name, true) }?.value
        override fun getInputStream(): InputStream {
            opened = true
            if (status != 200) error("Unexpected response body")
            return body
        }
    }

    private val calls = mutableListOf<Fake>()
    private fun connection(url: URL, code: Int = 200, headers: Map<String, String> = emptyMap(), bytes: Long = model.bytes) =
        Fake(url, code, headers, Body(bytes)).also { calls += it }

    private fun rejected(reason: WriterModelError.Reason = WriterModelError.Reason.unreadable, action: () -> Unit) {
        try { action(); fail("Expected failure") }
        catch (e: WriterModelError) {
            assertEquals(reason, e.reason)
            assertEquals(reason.name, e.message)
            assertNull(e.cause)
        }
    }

    @get:Rule val folder = TemporaryFolder()

    private fun stall(headers: Boolean, expire: Boolean = false) = runBlocking<Unit> {
        val directory = folder.newFolder()
        val store = WriterModelStore({ directory }, minimum = 8, free = { Long.MAX_VALUE },
            headerTimeoutMs = if (expire) 300 else 30_000)
        fun fallback() = ModelSource("LITERTLM-synthetic".byteInputStream())
        val old = store.install(::fallback)
        val version = store.version.value
        val reached = CompletableDeferred<Unit>()
        var stopped = 0
        val waiter = {
            reached.complete(Unit)
            if (!CountDownLatch(1).await(8, TimeUnit.SECONDS)) fail("The waiting request was not interrupted")
        }
        var failure: WriterModelError? = null
        val job = launch {
            try {
                store.install(model, { fail("No bytes should be copied") }) {
                    ExampleModelDownload.open({ stopped++ }) { url ->
                        connection(url).also {
                            if (headers) it.waitForHeaders = waiter else it.body.waitForBody = waiter
                        }
                    }
                }
            } catch (e: WriterModelError) { failure = e }
        }
        withTimeout(3_000) { reached.await() }
        withTimeout(3_000) { if (expire) job.join() else job.cancelAndJoin() }
        if (expire) assertEquals(WriterModelError.Reason.download, failure?.reason)
        else { assertTrue(job.isCancelled); assertNull(failure) }
        assertEquals(1, stopped)
        assertTrue(calls.single().disconnected)
        assertEquals(!headers, calls.single().body.closed)
        assertEquals(old, store.current())
        assertEquals(version, store.version.value)
        assertEquals(old, withTimeout(3_000) { store.install(::fallback) })
        store.remove(old)
        assertNull(store.current())
        assertTrue(store.version.value > version)
    }

    @Test fun cancelDuringHeaders() = stall(headers = true)
    @Test fun cancelDuringBody() = stall(headers = false)
    @Test fun deadlineDuringHeaders() = stall(headers = true, expire = true)

    @Test fun pinnedReleaseFollowsOnlyTheVerifiedCdnAndClosesEverything() {
        assertTrue(model.usePrefill64)
        val source = ExampleModelDownload.open { url ->
            if (calls.isEmpty()) connection(url, 302, mapOf("Location" to location, "Set-Cookie" to "ignored"))
            else connection(url, headers = mapOf("Content-Length" to model.bytes.toString()))
        }
        source.use {
            assertEquals(listOf(model.bytes), it.lengths)
            assertEquals(2, calls.size)
            assertEquals("https://huggingface.co/litert-community/Qwen3-0.6B-int4/resolve/" +
                "677c3daa175e7950962460ef052355a7f92e3049/qwen3_0.6b_nothink_q4_block32_ekv1280.litertlm",
                calls.first().url.toExternalForm())
            assertEquals(location, calls.last().url.toExternalForm())
            assertTrue(calls.first().disconnected)
            assertFalse(calls.first().opened)
            assertFalse(calls.last().disconnected)
            for (call in calls) {
                assertFalse(call.instanceFollowRedirects)
                assertFalse(call.useCaches)
                assertFalse(call.allowUserInteraction)
                assertEquals("GET", call.requestMethod)
                assertTrue(call.connectTimeout in 1..30_000)
                assertTrue(call.readTimeout in 1..30_000)
                assertEquals("identity", call.getRequestProperty("Accept-Encoding"))
                assertEquals(setOf("Cache-Control", "User-Agent", "Accept-Encoding"), call.requestProperties.keys)
            }
            assertEquals(0, it.stream.read())
            val buffer = ByteArray(64 * 1024)
            var total = 1L
            while (true) {
                val read = it.stream.read(buffer)
                if (read == -1) break
                total += read
            }
            assertEquals(model.bytes, total)
        }
        assertTrue(calls.last().body.closed)
        assertTrue(calls.all { it.disconnected })
    }

    @Test fun invalidRedirectsCannotOpenAnotherConnection() {
        for (bad in listOf("http://us.aws.cdn.hf.co/model", "https://us.aws.cdn.hf.co.evil.example/model",
            "https://user@us.aws.cdn.hf.co/model", "https://us.aws.cdn.hf.co@evil.example/model",
            "https://us.aws.cdn.hf.co:444/model", "https://other.hf.co/model", "https://huggingface.co/other",
            "https://us.aws.cdn.hf.co/model#fragment", "//us.aws.cdn.hf.co/model", "/model", "bad location")) {
            calls.clear()
            val expected = if (bad == "bad location") WriterModelError.Reason.unreadable else WriterModelError.Reason.unexpectedHost
            rejected(expected) { ExampleModelDownload.open { connection(it, 307, mapOf("Location" to bad)) } }
            assertTrue(calls.single().disconnected)
            assertFalse(calls.single().opened)
        }
    }

    @Test fun redirectLoopsAndAuthenticationChallengesStopWithoutReadingABody() {
        rejected { ExampleModelDownload.open { connection(it, 308, mapOf("Location" to location)) } }
        assertEquals(4, calls.size)
        assertTrue(calls.all { it.disconnected && !it.opened })
        for (code in listOf(206, 302, 401, 403, 407, 500)) {
            calls.clear()
            rejected { ExampleModelDownload.open { connection(it, code) } }
            assertTrue(calls.single().disconnected)
            assertFalse(calls.single().opened)
        }
    }

    @Test fun inconsistentHeadersAndWrongStreamLengthsFailClosed() {
        for (size in listOf("bad", "-1", "0", (model.bytes + 1).toString())) {
            rejected(WriterModelError.Reason.incomplete) {
                ExampleModelDownload.open { connection(it, headers = mapOf("Content-Length" to size)) }
            }
        }
        for (headers in listOf(mapOf("Content-Range" to "bytes 0-1/50"), mapOf("Content-Encoding" to "gzip"))) {
            rejected { ExampleModelDownload.open { connection(it, headers = headers) } }
        }
        assertTrue(calls.all { it.disconnected && !it.opened })
        val buffer = ByteArray(64 * 1024)
        for (size in listOf(0L, model.bytes - 1, model.bytes + 1)) {
            rejected(WriterModelError.Reason.incomplete) {
                ExampleModelDownload.open { connection(it, bytes = size) }.use {
                    while (it.stream.read(buffer) != -1) { /* consume */ }
                }
            }
            assertTrue(calls.last().disconnected && calls.last().body.closed)
        }
    }

    @Test fun failuresRevealNoSignedUrlAndCancellationReleasesTheConnection() {
        rejected { ExampleModelDownload.open { throw IOException(location) } }
        rejected {
            ExampleModelDownload.open { connection(it).apply { body.failure = true } }.use { it.stream.read() }
        }
        assertTrue(calls.last().disconnected && calls.last().body.closed)
        val cancelled = CancellationException()
        try {
            ExampleModelDownload.open { connection(it) }.use { throw cancelled }
        } catch (e: CancellationException) { assertSame(cancelled, e) }
        assertTrue(calls.last().disconnected && calls.last().body.closed)
    }

    @Test fun privateTransportStopsExactlyOnceOnFailureOrClose() {
        var stopped = 0
        rejected {
            ExampleModelDownload.open({ stopped++ }) { url ->
                if (calls.isEmpty()) connection(url, 302, mapOf("Location" to location))
                else throw IOException(url.toExternalForm())
            }
        }
        assertEquals(1, stopped)
        assertTrue(calls.single().disconnected)
        val source = ExampleModelDownload.open({ stopped++ }) { connection(it) }
        assertEquals(1, stopped)
        source.close()
        source.close()
        assertEquals(2, stopped)
        assertTrue(calls.last().disconnected && calls.last().body.closed)
    }
}
