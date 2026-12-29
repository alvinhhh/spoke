package org.spoke.mail

import android.app.Application
import android.app.Service
import android.content.ContextWrapper
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.HandlerThread
import android.os.Message
import android.os.Messenger
import android.os.Process
import java.io.File
import java.util.Base64
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json

/**
 * Saves synthetic mail for RecoveryProcessTest, then kills only its own process with the store still open.
 * It does nothing until asked, so a copy that Android restarts opens no store.
 */
internal class RecoveryProcessService : Service() {
    private lateinit var engine: Engine // Never closed. The process dies first.
    private val worker = HandlerThread("recovery-writer")

    override fun onCreate() {
        super.onCreate()
        worker.start()
    }

    override fun onDestroy() {
        worker.quitSafely()
        super.onDestroy()
    }

    private val messenger by lazy {
        Messenger(Handler(worker.looper) { message ->
            when (message.what) {
                1 -> message.replyTo.send(Message.obtain().apply { data = prepare(message.data) })
                2 -> if (Application.getProcessName() == "$packageName:recovery") Process.killProcess(Process.myPid())
            }
            true
        })
    }

    override fun onBind(intent: Intent?): IBinder? = messenger.binder

    private fun prepare(request: Bundle): Bundle = try {
        val root = File(requireNotNull(request.getString("directory")))
        check(root.parentFile == cacheDir && root.name.startsWith("recovery-process-") && !root.exists())
        runBlocking { save(root) }
    } catch (e: Throwable) {
        Bundle().apply { putString("error", if (e is MailError) "MailError(${e.code})" else e.toString()) }
    }

    private suspend fun save(root: File): Bundle {
        check(!::engine.isInitialized)
        val vault = Vault(object : ContextWrapper(this) {
            override fun getNoBackupFilesDir() = root
        }, sample = true)
        val key = vault.databaseKey()
        check(vault.store.mkdirs())
        val handle = Native.open(vault.store.absolutePath, key)
        check(handle != 0L)
        engine = Engine(Native, handle)
        engine.sample()

        val personal = engine.compose("personal", Mode.reply, "weekend")
        val draft = engine.save(personal.copy(body = "Coffee sounds good." + personal.body, revision = personal.revision + 1))
        val work = engine.compose("work", Mode.reply, "quote")
        val scheduled = engine.save(work.copy(
            body = "Please hold the estimate until Friday." + work.body,
            cc = "review@paper.example", bcc = "archive@northwind.example",
            attachments = listOf(Attachment("estimate.txt", "text/plain",
                Base64.getEncoder().encodeToString("Synthetic estimate: USD 650".toByteArray()))),
            sendAt = System.currentTimeMillis() / 1000 + 86400,
            revision = work.revision + 1,
        ))
        val sender = engine.identity(scheduled)
        val queued = engine.queue(scheduled, sender)
        return Bundle().apply {
            putInt("pid", Process.myPid())
            putString("draft", Json.encodeToString(draft))
            putString("scheduled", Json.encodeToString(scheduled))
            putString("sender", sender)
            putString("queued", Json.encodeToString(queued))
        }
    }
}
