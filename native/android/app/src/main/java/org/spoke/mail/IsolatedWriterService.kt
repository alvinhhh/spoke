package org.spoke.mail

import android.app.Service
import android.content.Intent
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.Process
import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
import java.nio.ByteBuffer
import java.nio.CharBuffer
import java.nio.charset.CodingErrorAction
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Runs one request with a model file on the CPU, in a process without permissions, files or network.
 * The process ends itself after the answer, on [IWriterWorker.cancel], after two minutes, and when the app
 * unbinds or dies. Nothing here logs, because errors can quote mail.
 */
class IsolatedWriterService : Service() {
    private val main = Handler(Looper.getMainLooper())
    private val reported = AtomicBoolean()

    private val binder = object : IWriterWorker.Stub() {
        override fun generate(
            model: ParcelFileDescriptor?, usePrefill64: Boolean, instructions: String?, prompt: String?, callback: IWriterCallback?,
        ) = start(model, usePrefill64, instructions, prompt, callback)

        override fun cancel() = exit()
    }

    override fun onBind(intent: Intent?): IBinder? = if (Process.isIsolated()) binder else null

    override fun onUnbind(intent: Intent?): Boolean {
        exit()
        return false
    }

    override fun onDestroy() {
        exit()
        super.onDestroy()
    }

    private fun start(model: ParcelFileDescriptor?, usePrefill64: Boolean, instructions: String?, prompt: String?, callback: IWriterCallback?) {
        if (!used.compareAndSet(false, true)) {
            // The first request keeps running.
            quietly { model?.close() }
            quietly { callback?.failed() }
            return
        }
        if (callback == null) {
            quietly { model?.close() }
            return exit()
        }
        try {
            callback.asBinder().linkToDeath({ exit() }, 0)
            main.postDelayed({ report(callback, null) }, TIME_LIMIT)
            // The template and JSON parsers of the library can recurse deeply.
            Thread(null, { report(callback, answer(model, usePrefill64, instructions, prompt)) }, "writer", STACK)
                .apply { isDaemon = true }
                .start()
        } catch (_: Throwable) {
            quietly { model?.close() }
            report(callback, null)
        }
    }

    private fun answer(model: ParcelFileDescriptor?, usePrefill64: Boolean, instructions: String?, prompt: String?): String? = try {
        model?.use {
            val messages = IsolatedWriterFormat.messages(instructions)
            val message = IsolatedWriterFormat.message(prompt)
            if (messages == null || message == null) return@use null
            // Load the library before giving the descriptor away. After that, native code closes it.
            val native = IsolatedWriterNative
            native.generate(it.detachFd(), usePrefill64, messages, message)?.let(IsolatedWriterFormat::answer)
        }
    } catch (_: Throwable) {
        null
    }

    private fun report(callback: IWriterCallback, text: String?) {
        if (!reported.compareAndSet(false, true)) return
        try {
            if (text == null) callback.failed() else callback.complete(text)
        } catch (_: Throwable) {
            if (text != null) quietly { callback.failed() }
        }
        // The calls are one-way. Leave the app time to receive this one before it sees the process die.
        main.postDelayed({ exit() }, GRACE)
    }

    private inline fun quietly(action: () -> Unit) {
        try { action() } catch (_: Throwable) {}
    }

    private fun exit() {
        if (Process.isIsolated()) Process.killProcess(Process.myPid())
    }

    private companion object {
        const val TIME_LIMIT = 120_000L
        const val GRACE = 1_000L
        const val STACK = 8L * 1024 * 1024

        /** For the process, not the service object. */
        val used = AtomicBoolean()
    }
}

/** Only the isolated process may touch this object, because that loads the library. */
internal object IsolatedWriterNative {
    init {
        check(Process.isIsolated())
        System.loadLibrary("isolated_writer")
    }

    /** Always closes [fd]. Text is JSON in UTF-8. */
    external fun generate(fd: Int, usePrefill64: Boolean, messages: ByteArray, message: ByteArray): ByteArray?
}

/** Messages to and from LiteRT-LM. Every function returns null for text it can't take. */
internal object IsolatedWriterFormat {
    /** Also bound direct calls to the isolated service. */
    const val INPUT_LIMIT = 32_000
    const val OUTPUT_LIMIT = 64_000

    // Some model files recognize these tokens even inside text parts.
    // Rust escapes them in received mail before showing the preview.
    private val controls = listOf(
        "\u0000", "<|", "<think>", "</think>", "<start_of_turn>", "<end_of_turn>",
        "<bos>", "<eos>", "<s>", "</s>", "<<SYS>>", "<</SYS>>", "[INST]", "[/INST]",
    )

    private fun validText(text: String, limit: Int): Boolean =
        text.length in 1..limit && text.isNotBlank() && controls.none { it in text } && utf8(text) != null

    fun validAnswer(text: String): Boolean =
        validText(text, OUTPUT_LIMIT) && !text.contains("<think", ignoreCase = true) &&
            !text.contains("</think", ignoreCase = true)

    fun messages(instructions: String?): ByteArray? =
        turn("system", instructions)?.let { utf8(JSONArray().put(it).toString()) }

    fun message(prompt: String?): ByteArray? = turn("user", prompt)?.let { utf8(it.toString()) }

    // The default templates of the library read a list of parts and skip a plain string.
    private fun turn(role: String, text: String?): JSONObject? {
        if (text == null || !validText(text, INPUT_LIMIT)) return null
        val part = JSONObject().put("type", "text").put("text", text)
        return JSONObject().put("role", role).put("content", JSONArray().put(part))
    }

    /** The whole answer, or null if it is incomplete, empty or anything but text. */
    fun answer(response: ByteArray): String? {
        val json = try {
            val tokens = JSONTokener(text(response) ?: return null)
            (tokens.nextValue() as? JSONObject)?.takeIf { tokens.nextClean() == '\u0000' }
        } catch (_: Exception) {
            null
        } ?: return null
        // "max_tokens" is an answer that was cut off. Take nothing unknown for complete.
        if (json.opt("finish_reason") != "stop" || !json.isNull("error")) return null
        if (json.has("role") && json.opt("role") != "assistant") return null
        if (!json.isNull("tool_calls") && json.optJSONArray("tool_calls")?.length() != 0) return null
        val content = when (val value = json.opt("content")) {
            is String -> value
            is JSONArray -> buildString {
                for (index in 0 until value.length()) {
                    val part = value.opt(index) as? JSONObject ?: return null
                    if (part.opt("type") != "text") return null
                    append(part.opt("text") as? String ?: return null)
                }
            }
            else -> return null
        }
        return content.takeIf(::validAnswer)
    }

    /** Fails on half a surrogate pair instead of replacing it. */
    private fun utf8(text: String): ByteArray? = try {
        val buffer = Charsets.UTF_8.newEncoder().onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT).encode(CharBuffer.wrap(text))
        ByteArray(buffer.remaining()).also(buffer::get)
    } catch (_: java.nio.charset.CharacterCodingException) {
        null
    }

    private fun text(bytes: ByteArray): String? = try {
        Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
    } catch (_: java.nio.charset.CharacterCodingException) {
        null
    }
}
