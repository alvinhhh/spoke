package org.spoke.mail

import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread
import kotlin.random.Random
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** The packaged library with a clock around every call. Keeps the name of an operation and never its content. */
internal class PerformanceBridge : Bridge by Native {
    class Record(
        val op: String, val began: Long, val ended: Long, val engine: Long?, val error: String?,
        val storeWaitNs: Long?, val storeReadNs: Long?,
    )

    private companion object {
        const val START = "{\"op\":\""
        // Text inside the reply cannot match, because its quotes are escaped.
        val ENGINE = Regex(""""engineNs":(\d+)""")
        val WAIT = Regex(""""storeWaitNs":(\d+)""")
        val READ = Regex(""""storeReadNs":(\d+)""")
        val ERROR = Regex(""""error":"(\w+)"""")
    }
    private val finished = ConcurrentLinkedQueue<Record>()
    /** Calls since the last [clear], in the order they ended. */
    val records get() = finished.toList()
    fun clear() = finished.clear()

    override fun call(handle: Long, requestId: Long, json: String): String {
        val op = if (json.startsWith(START)) json.substring(START.length, json.indexOf('"', START.length)) else "other"
        val began = System.nanoTime()
        val reply = Native.call(handle, requestId, json)
        val ended = System.nanoTime()
        // Rust adds its own time after the data. A failed call has neither.
        val tail = reply.takeLast(if (op == "list") 200 else 60)
        fun number(pattern: Regex) = pattern.find(tail)?.groupValues?.get(1)?.toLong()
        val engine = number(ENGINE)
        val failed = reply.length < 200 && "\"ok\":false" in reply
        val error = if (failed) ERROR.find(reply)?.groupValues?.get(1) ?: "unknown" else null
        val list = op == "list" && !failed
        finished += Record(op, began, ended, engine, error, if (list) number(WAIT) else null, if (list) number(READ) else null)
        return reply
    }

    // The app counts its requests from one.
    private val commands = AtomicLong(1L shl 40)
    /** Runs a command that only the benchmark library has. */
    fun command(handle: Long, fields: JsonObjectBuilder.() -> Unit): JsonObject {
        val reply = Json.parseToJsonElement(Native.call(handle, commands.incrementAndGet(), buildJsonObject(fields).toString())).jsonObject
        reply["error"]?.jsonPrimitive?.content?.let { code ->
            error("The library refused a benchmark command: $code. A library built without SPOKE_BENCHMARK=1 answers \"invalid\".")
        }
        return reply.getValue("data").jsonObject
    }
}

/** One page of older mail. [waitNs] and [holdNs] are the times Rust waited for the lock on its state and held it. */
@Serializable internal data class PerformancePage(val accountId: String, val messages: Int, val ns: Long, val waitNs: Long, val holdNs: Long, val commitStartNs: Long, val commitEndNs: Long, val debugAssertions: Boolean)

/**
 * Adds older mail the way a sync does: a page for one account, then what the app does after every page, a short pause,
 * and then the other account.
 */
internal class PerformanceSync(
    private val bridge: PerformanceBridge, private val handle: Long, private val random: Random, private val changed: () -> Unit,
) {
    private val pages = ConcurrentLinkedQueue<PerformancePage>()
    private var worker: Thread? = null
    private var turn = 0
    @Volatile private var on = false
    @Volatile private var failure: Exception? = null
    val done get() = pages.toList()
    val messages get() = pages.sumOf { it.messages }

    fun start() {
        if (worker != null) return
        on = true
        worker = thread(name = "performance-sync") {
            try {
                while (on) {
                    page(listOf("work", "personal")[turn++ % 2])
                    changed()
                    Thread.sleep(random.nextLong(50, 151))
                }
            } catch (e: Exception) { failure = e }
        }
    }
    private fun page(accountId: String) {
        val began = System.nanoTime()
        val page = bridge.command(handle) { put("op", "benchmarkBackfill"); put("accountId", accountId) }
        val ns = System.nanoTime() - began
        fun number(name: String) = page.getValue(name).jsonPrimitive.long
        check(page.getValue("accountId").jsonPrimitive.content == accountId && number("messages") == 12L) { "An unexpected page of older mail" }
        val debug = page.getValue("debugAssertions").jsonPrimitive.boolean
        check(!debug) { "The benchmark engine has debug assertions enabled." }
        pages += PerformancePage(accountId, 12, ns, number("waitNs"), number("holdNs"), number("commitStartNs"), number("commitEndNs"), debug)
    }
    /** Waits for the page under way. */
    fun stop() {
        on = false
        worker?.join(); worker = null
        failure?.let { throw IllegalStateException("The sync worker stopped: ${it.message}", it) }
    }
}
