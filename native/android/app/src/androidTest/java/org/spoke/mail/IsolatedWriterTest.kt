package org.spoke.mail

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Binder
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.Process
import android.os.RemoteException
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.filters.SdkSuppress
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit.MILLISECONDS
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The declared service over real binder calls, one process per request. No engine, mailbox or key is opened.
 *
 * Two tests need `-e spokeTestModel 1` and a model in the app's noBackupFilesDir/spoke-test.litertlm.
 * Failures never quote what the model wrote.
 */
@RunWith(AndroidJUnit4::class)
@SdkSuppress(minSdkVersion = 29)
class IsolatedWriterTest {
    private val app: Context = InstrumentationRegistry.getInstrumentation().targetContext
    private val directory = File(app.cacheDir, "writer-" + UUID.randomUUID())
    private val workers = mutableListOf<Worker>()

    /** Null [text] is [IWriterCallback.failed]. */
    private class Reply(val text: String?, val uid: Int)

    private class Replies : IWriterCallback.Stub() {
        private val queue = LinkedBlockingQueue<Reply>()
        override fun complete(text: String?) { queue.add(Reply(text.orEmpty(), Binder.getCallingUid())) }
        override fun failed() { queue.add(Reply(null, Binder.getCallingUid())) }
        fun next(millis: Long): Reply? = queue.poll(millis, MILLISECONDS)
    }

    /** One bound process. Android may start another after it ends, which this ignores. */
    private inner class Worker : ServiceConnection {
        private val connected = LinkedBlockingQueue<IBinder>()
        private val dead = CountDownLatch(1)
        private val recipient = IBinder.DeathRecipient { dead.countDown() }
        private val binder: IBinder
        val service: IWriterWorker

        init {
            workers += this
            // Instance names can't have hyphens.
            val name = "test" + UUID.randomUUID().toString().replace("-", "")
            val intent = Intent(app, IsolatedWriterService::class.java)
            assertTrue("bind", app.bindIsolatedService(intent, Context.BIND_AUTO_CREATE, name, app.mainExecutor, this))
            binder = checkNotNull(connected.poll(CONNECT, MILLISECONDS)) { "The service did not connect." }
            assertNull("The service runs in the app's process.", binder.queryLocalInterface(IWriterWorker.DESCRIPTOR))
            try { binder.linkToDeath(recipient, 0) } catch (_: RemoteException) { dead.countDown() }
            service = IWriterWorker.Stub.asInterface(binder)
        }

        override fun onServiceConnected(name: ComponentName, service: IBinder) { connected.add(service) }
        override fun onServiceDisconnected(name: ComponentName) = Unit

        fun alive() = binder.isBinderAlive && dead.count == 1L
        fun ended(millis: Long = EXIT) = dead.await(millis, MILLISECONDS)

        fun ask(model: File, prompt: String): Replies {
            val replies = Replies()
            // The call duplicates the descriptor, as in the app.
            ParcelFileDescriptor.open(model, ParcelFileDescriptor.MODE_READ_ONLY).use {
                service.generate(it, model.length() == MODEL_BYTES, INSTRUCTIONS, prompt, replies)
            }
            return replies
        }
    }

    @Before fun prepare() {
        assumeTrue("This build has no on-device writer.", BuildConfig.WRITER_INCLUDED)
        assertTrue(directory.mkdirs())
    }

    @After fun release() {
        workers.forEach { app.unbindService(it) }
        directory.deleteRecursively()
    }

    private fun file(name: String, bytes: ByteArray) = File(directory, name).apply { writeBytes(bytes) }

    private fun assertFailed(reply: Reply?) {
        assertNotNull("no reply", reply)
        assertTrue("answered without a model", reply!!.text == null)
    }

    private fun assertIsolated(uid: Int) {
        // android.os.Process keeps this range hidden.
        assertTrue("uid $uid is not isolated", uid != Process.myUid() && uid % 100_000 in 99_000..99_999)
    }

    /** Skips without the argument. With it, a missing or partial model is a failure. */
    private fun model(): File {
        assumeTrue("Needs -e spokeTestModel 1.", InstrumentationRegistry.getArguments().getString("spokeTestModel") == "1")
        val file = File(app.noBackupFilesDir, "spoke-test.litertlm")
        assertEquals("size of the test model", MODEL_BYTES, file.length())
        return file
    }

    @Test fun invalidModelsFailAndEndTheirProcess() {
        val files = listOf(
            file("empty", ByteArray(0)),
            file("text", "This is not a model.".toByteArray()),
            file("signature", "LITERTLM".toByteArray()),
            file("damaged", "LITERTLM".toByteArray() + ByteArray(64 * 1024) { (it * 31).toByte() }),
        )
        for (file in files) {
            val worker = Worker()
            val replies = worker.ask(file, SHORT)
            val reply = replies.next(REPLY)
            assertNotNull("no reply for ${file.name}", reply)
            assertFailed(reply)
            assertIsolated(reply!!.uid)
            assertTrue("still running after ${file.name}", worker.ended())
            assertNull("replied twice for ${file.name}", replies.next(0))
        }
    }

    @Test fun missingDescriptorFails() {
        val worker = Worker()
        val replies = Replies()
        worker.service.generate(null, false, INSTRUCTIONS, SHORT, replies)
        assertFailed(replies.next(REPLY))
        assertTrue(worker.ended())
    }

    @Test fun requestsRunInSeparateProcesses() {
        val file = file("text", "This is not a model.".toByteArray())
        val first = Worker()
        val second = Worker()
        val reply = first.ask(file, SHORT).next(REPLY)
        assertFailed(reply)
        assertTrue(first.ended())
        // The other process neither ended nor lost its only request.
        assertTrue("ended with the first", second.alive())
        val other = second.ask(file, SHORT).next(REPLY)
        assertFailed(other)
        listOf(reply!!, other!!).forEach { assertIsolated(it.uid) }
        assertNotEquals(reply.uid, other.uid)
    }

    @Test fun cancelEndsAnIdleProcess() {
        val worker = Worker()
        assertTrue(worker.alive())
        worker.service.cancel()
        assertTrue("still running", worker.ended())
    }

    @Test fun writesAShortEmail() {
        val model = model()
        val worker = Worker()
        val replies = worker.ask(model, SHORT)
        // Refused, and the first request keeps running.
        assertFailed(worker.ask(model, SHORT).next(REPLY))
        val reply = replies.next(ANSWER)
        assertNotNull("no reply", reply)
        val text = reply!!.text
        assertTrue("generation failed", text != null)
        assertIsolated(reply.uid)

        val words = text!!.split(Regex("\\s+")).filter { word -> word.any { it.isLetter() } }
        assertTrue("${words.size} words", words.size in 5..300)
        assertTrue("not about the request", listOf("Maya", "Thursday").any { text.contains(it, ignoreCase = true) })
        for (raw in CONTROL) assertFalse("contains $raw", text.contains(raw, ignoreCase = true))
        assertFalse("contains JSON", text.trimStart().let { it.startsWith("{") || it.startsWith("[{") })
        assertTrue("still running", worker.ended())
        assertNull("replied twice", replies.next(0))
    }

    @Test fun cancelEndsARunningGeneration() {
        val model = model()
        val worker = Worker()
        val replies = worker.ask(model, LONG)
        // A rejected model would have failed by now, and the prompt asks for far more than this allows.
        assertNull("finished before the cancellation", replies.next(RUNNING))
        assertTrue("ended before the cancellation", worker.alive())
        worker.service.cancel()
        // Well before the answer or the time limit of the service could end it.
        assertTrue("still running", worker.ended())
        assertNull("replied after the cancellation", replies.next(SETTLE))
    }

    private companion object {
        const val MODEL_BYTES = 347_251_840L
        const val CONNECT = 20_000L
        const val REPLY = 20_000L
        /** Longer than the service gives itself. */
        const val ANSWER = 130_000L
        const val EXIT = 5_000L
        const val RUNNING = 2_000L
        const val SETTLE = 1_000L

        const val INSTRUCTIONS = "You write emails. Reply with the text of the email only."
        const val SHORT = "Write a very short email to Maya. Confirm our meeting on Thursday at 10:00. Use two sentences."
        const val LONG = "Write an email of at least 2,000 words to a fictional team about moving to a new office. " +
            "Describe twenty rooms, with one long paragraph for each."

        /** Pieces of chat templates and of the response JSON. */
        val CONTROL = listOf(
            "<think", "</think", "<|", "|>", "<start_of_turn", "<end_of_turn", "<tool_call", "</tool_call",
            "\"role\"", "\"content\"", "finish_reason", "\u0000",
        )
    }
}
