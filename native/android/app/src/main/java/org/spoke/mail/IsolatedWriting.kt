package org.spoke.mail

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import androidx.annotation.RequiresApi
import java.util.UUID
import kotlinx.coroutines.*

/** The local process receives neither a mailbox handle nor any credentials. */
internal fun interface DeviceInference {
    suspend fun write(model: WriterModel, instructions: String, prompt: String): String
}

internal val supportsDeviceWriting: Boolean
    get() = BuildConfig.WRITER_INCLUDED && Build.VERSION.SDK_INT >= 29

internal class IsolatedWriting(context: Context, private val files: WriterModels) : DeviceInference {
    private val app = context.applicationContext

    override suspend fun write(model: WriterModel, instructions: String, prompt: String): String =
        withContext(Dispatchers.IO) {
            if (!BuildConfig.WRITER_INCLUDED || Build.VERSION.SDK_INT < 29) throw MailError("unavailable")
            files.open(model).use { descriptor ->
                val call = InferenceCall(descriptor, model.usePrefill64, instructions, prompt)
                withTimeoutOrNull(125_000) { call.run(app) } ?: throw MailError("model")
            }
        }
}

/** One binding per explicit approval. A restarted service cannot replay the request. */
@RequiresApi(29)
private class InferenceCall(
    private val model: ParcelFileDescriptor, private val usePrefill64: Boolean,
    private val instructions: String, private val prompt: String,
) : ServiceConnection {
    private val result = CompletableDeferred<String?>()
    private var closed = false
    private var service: IWriterWorker? = null

    private val response = object : IWriterCallback.Stub() {
        override fun complete(text: String?) {
            result.complete(text?.takeIf(IsolatedWriterFormat::validAnswer))
        }
        override fun failed() { result.complete(null) }
    }

    suspend fun run(app: Context): String? {
        val intent = Intent(app, IsolatedWriterService::class.java)
        val instance = "draft_" + UUID.randomUUID().toString().replace("-", "")
        try {
            currentCoroutineContext().ensureActive()
            if (!app.bindIsolatedService(intent, Context.BIND_AUTO_CREATE, instance, Dispatchers.IO.asExecutor(), this)) {
                return null
            }
            return result.await()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            return null
        } finally {
            val active = synchronized(this) {
                closed = true
                service.also { service = null }
            }
            if (!result.isCompleted) {
                result.cancel()
                try { active?.cancel() } catch (_: Exception) { /* The worker has exited. */ }
            }
            try { app.unbindService(this) } catch (_: IllegalArgumentException) { /* Never bound. */ }
        }
    }

    @Synchronized override fun onServiceConnected(name: ComponentName, binder: IBinder) {
        if (closed || result.isCompleted || service != null) return
        try {
            val worker = IWriterWorker.Stub.asInterface(binder)
            service = worker
            binder.linkToDeath({ result.complete(null) }, 0)
            if (!result.isCompleted) worker.generate(model, usePrefill64, instructions, prompt, response)
        } catch (_: Exception) {
            result.complete(null)
        }
    }

    override fun onServiceDisconnected(name: ComponentName) { result.complete(null) }
    override fun onBindingDied(name: ComponentName) { result.complete(null) }
    override fun onNullBinding(name: ComponentName) { result.complete(null) }
}
