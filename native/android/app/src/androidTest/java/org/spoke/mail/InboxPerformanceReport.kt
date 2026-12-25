package org.spoke.mail

import java.io.File
import java.util.Locale
import kotlin.math.abs
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

// All times are in nanoseconds. A null was not measured. Nothing here holds mail text.

/** An engine call. [at] counts from the input. [engineNs] is the part of [ns] inside Rust, with the wait for its lock. */
@Serializable internal data class PerformanceCall(
    val op: String, val at: Long, val ns: Long, val engineNs: Long?, val error: String?,
    val storeWaitNs: Long? = null, val storeReadNs: Long? = null,
)

/** The time to the first frame in consecutive parts. The first three are null if the screen did not wait for the engine. */
@Serializable internal data class PerformanceParts(
    /** Until the first engine call begins. A search waits here for typing to pause. */
    val beforeNs: Long?,
    val engineNs: Long?,
    /** JNI, and JSON on the Rust side. */
    val bridgeNs: Long?,
    /** Decoding, state, the wait for a frame, composition and layout. Includes the test's own look at the screen. */
    val prepareNs: Long,
    /** Drawing the frame and handing it over. */
    val renderNs: Long,
)

/** Android's own account of the first frame. [began] and [ended] count from the input. */
@Serializable internal data class PerformanceFrame(
    val began: Long, val ended: Long, val lateNs: Long, val inputNs: Long, val animationNs: Long, val layoutNs: Long,
    val drawNs: Long, val syncNs: Long, val commandsNs: Long, val swapNs: Long,
)

/** Window dispatch times relative to lift injection. Bounds are window pixels before and after the pause.
 * A non-null selection size includes the empty selection mode. Only synthetic thread IDs are recorded. */
@Serializable internal data class PerformanceTap(
    val previousBounds: List<Int>, val bounds: List<Int>?,
    val downNs: Long?, val upNs: Long?, val heldNs: Long?, val eventHeldNs: Long?, val handled: Boolean?,
    val selectionAtLift: Int?, val openedAtLift: String?, val selectionAfter: Int?, val openedAfter: String?,
)

/** Successful Undo copies, timed from the input. The visibility gate is 2 * missing <= contrast. */
@Serializable internal data class PerformanceCopy(
    val requestedNs: Long, val completedNs: Long, val missing: Long, val contrast: Long,
)

/** One input and what came of it. */
@Serializable internal data class PerformanceSample(
    val number: Int, val load: String, val action: String,
    /** The operation, named as in the core benchmark. */
    val name: String,
    val target: String?,
    /** Warm-ups are kept but not counted. */
    val warmup: Boolean,
    /** Null for a correct result. Any other attempt still counts, as slower than every time. */
    val problem: String?,
    /** From the input until the app's window got it. */
    val receivedNs: Long?,
    /** Until the first committed frame that has the right content in its place, even if that is still transparent. */
    val committedNs: Long?,
    /** Until the content had at least half of its final contrast. This is what the targets are about. */
    val visibleNs: Long?,
    /** Until the engine had stored the change. */
    val storedNs: Long?,
    val parts: PerformanceParts?, val frame: PerformanceFrame?, val calls: List<PerformanceCall>,
    /** The random wait before the input. */
    val pauseNs: Long,
    /** What the test itself spent looking at the screen before the first frame. */
    val checksNs: Long,
    /** Frames in which the app had its result but did not show it. */
    val misses: Int,
    /** Older messages added since the run began, and Android's thermal status. */
    val backfilled: Int, val thermal: Int,
    val tap: PerformanceTap? = null, val copies: List<PerformanceCopy> = emptyList(), val copyErrors: Int = 0,
    /** Absolute monotonic input time, on the same clock as the Android sync commits. */
    val inputAtNs: Long? = null,
)

/** Nearest ranks. Null if the rank falls on a failed attempt. */
@Serializable internal data class PerformanceTimes(val count: Int, val p50: Long?, val p95: Long?, val p99: Long?, val max: Long?)

@Serializable internal data class PerformanceCell(
    val action: String, val load: String, val attempts: Int, val problems: Map<String, Int>,
    /** The limit for the p95 of [visible]. */
    val targetNs: Long?, val met: Boolean?,
    val visible: PerformanceTimes, val committed: PerformanceTimes, val stored: PerformanceTimes?,
    /** Correct attempts only. */
    val parts: Map<String, PerformanceTimes>, val checks: PerformanceTimes,
    /** Engine calls that were given up for a newer one, over all attempts. */
    val canceledCalls: Int,
    /** Visible times by [PerformanceSample.name]. */
    val names: Map<String, PerformanceTimes>,
)

/** The value at rank ⌈percent × n / 100⌉, without interpolation. A null is an attempt without a time and ranks last. */
internal fun nearestRank(values: List<Long?>, percent: Int): Long? =
    if (values.isEmpty()) null else values.sortedWith(nullsLast(naturalOrder<Long>()))[(percent * values.size + 99) / 100 - 1]
internal fun performanceTimes(values: List<Long?>) =
    PerformanceTimes(values.size, nearestRank(values, 50), nearestRank(values, 95), nearestRank(values, 99), nearestRank(values, 100))

private fun PerformanceCall.validTiming(): Boolean {
    if (ns < 0 || (engineNs != null && engineNs !in 0L..ns)) return false
    if (storeWaitNs == null && storeReadNs == null) return true
    if (op != "list" || error != null || engineNs == null || storeWaitNs == null || storeReadNs == null) return false
    // Check the remainder so even two very large durations cannot wrap around.
    return storeWaitNs in 0L..engineNs && storeReadNs in 0L..(engineNs - storeWaitNs)
}

/**
 * Splits the time to the first frame. [needs] names the calls the screen had to wait for, in order. The last ones that
 * finished before the layout delivered the content. Null if one is missing.
 */
internal fun performanceParts(laidOut: Long, committed: Long, calls: List<PerformanceCall>, needs: List<String>): PerformanceParts? {
    if (laidOut < 0 || committed < laidOut) return null
    if (calls.any { !it.validTiming() }) return null
    if (needs.isEmpty()) return PerformanceParts(null, null, null, laidOut, committed - laidOut)
    var limit = laidOut
    val chain = needs.asReversed().map { op ->
        val call = calls.filter { it.op == op && it.error == null && it.at >= 0 && it.ns <= limit - it.at }
            .maxByOrNull { it.at + it.ns } ?: return null
        limit = call.at
        call
    }
    val inside = chain.sumOf { it.ns }
    val engine = chain.sumOf { it.engineNs ?: return null }
    return PerformanceParts(limit, engine, inside - engine, laidOut - limit - inside, committed - laidOut)
}

/** A copy of one strip of the window. [at] is when PixelCopy completed, an upper bound on visibility. */
internal class PerformanceLook(val at: Long, val pixels: IntArray, val requested: Long = at)

private fun distance(a: Int, b: Int) =
    abs((a shr 16 and 255) - (b shr 16 and 255)) + abs((a shr 8 and 255) - (b shr 8 and 255)) + abs((a and 255) - (b and 255))
/**
 * When the strip was at least halfway from its plain background to how it looks in the last copy. Null if it is blank even then.
 * Something that still slides over the content counts as not there yet.
 */
internal fun performanceVisible(looks: List<PerformanceLook>, committed: Long,
                               record: ((PerformanceLook, Long, Long) -> Unit)? = null): Long? {
    val final = looks.lastOrNull()?.pixels ?: return null
    // The screen starts one copy at a time after commit. Validate the full sequence
    // before reporting a qualifying frame, even when the caller doesn't collect diagnostics.
    if (committed < 0) return null
    var previous = committed
    for (look in looks) {
        if (look.requested < previous || look.at < look.requested || look.pixels.size != final.size) return null
        previous = look.at
    }
    val plain = final.asIterable().groupingBy { it }.eachCount().maxByOrNull { it.value }?.key ?: return null
    val contrast = final.sumOf { distance(it, plain).toLong() }
    // Text covers several percent of a line. Less than this is noise.
    if (contrast < final.size * 3L) return null
    var visible: Long? = null
    for (look in looks) {
        val missing = final.indices.sumOf { distance(look.pixels[it], final[it]).toLong() }
        record?.invoke(look, missing, contrast)
        if (visible == null && missing * 2 <= contrast) {
            visible = maxOf(committed, look.at)
            if (record == null) break
        }
    }
    return visible
}

/** Collects one run. Every sample is on disk before the next input. The receipt comes last, so a folder without one is an unfinished run. */
internal class PerformanceReport(val directory: File) {
    private companion object {
        /** From docs/verification.md. */
        val TARGETS = mapOf("open" to 100_000_000L, "archive" to 100_000_000L, "undo" to 100_000_000L, "search" to 250_000_000L)
        val ORDER = listOf("launch", "relaunch", "open", "archive", "undo", "search")
    }
    private val format = Json { encodeDefaults = true }
    private val pretty = Json(format) { prettyPrint = true }
    private val samples = mutableListOf<PerformanceSample>()
    private val counted get() = samples.filterNot { it.warmup }
    init { check(directory.mkdirs()) { "The results need a new folder." } }

    fun add(sample: PerformanceSample) {
        samples += sample
        File(directory, "samples.jsonl").appendText(format.encodeToString(sample) + "\n")
    }
    /** Warm-ups included. */
    val failed get() = samples.count { it.problem != null }
    val hottest get() = samples.maxOfOrNull { it.thermal } ?: 0

    fun cells() = counted.groupBy { it.load to it.action }.map { (cell, all) ->
        val (load, action) = cell
        fun times(some: List<PerformanceSample> = all, of: (PerformanceSample) -> Long?) = performanceTimes(some.map { if (it.problem == null) of(it) else null })
        fun part(of: (PerformanceParts) -> Long?) = performanceTimes(all.filter { it.problem == null }.mapNotNull { it.parts?.let(of) })
        val visible = times { it.visibleNs }
        val target = TARGETS[action]
        PerformanceCell(action, load, all.size, all.mapNotNull { it.problem }.groupingBy { it }.eachCount(),
            target, target?.let { limit -> visible.p95.let { it != null && it < limit } },
            visible, times { it.committedNs }, if (all.any { it.storedNs != null }) times { it.storedNs } else null,
            mapOf("before" to part { it.beforeNs }, "engine" to part { it.engineNs }, "bridge" to part { it.bridgeNs },
                "prepare" to part { it.prepareNs }, "render" to part { it.renderNs }).filterValues { it.count > 0 },
            performanceTimes(all.map { it.checksNs }), all.sumOf { sample -> sample.calls.count { it.error == "cancelled" } },
            all.groupBy { it.name }.toSortedMap().mapValues { (_, some) -> times(some) { it.visibleNs } })
    }.sortedWith(compareBy({ it.load }, { ORDER.indexOf(it.action) }))

    /** A run without [problems] is a benchmark. */
    fun finish(problems: List<String>, facts: Map<String, JsonElement>) {
        val receipt = buildJsonObject {
            put("benchmark", problems.isEmpty()); put("problems", format.encodeToJsonElement(problems))
            facts.forEach { (name, value) -> put(name, value) }
            put("cells", format.encodeToJsonElement(cells()))
        }
        File(directory, "receipt.json").writeText(pretty.encodeToString<JsonElement>(receipt) + "\n")
    }

    /** The receipt in short, in milliseconds. */
    fun table(problems: List<String>) = buildString {
        fun Long?.ms() = if (this == null) "failed" else "%.1f".format(Locale.ROOT, this / 1e6)
        if (problems.isNotEmpty()) appendLine("Not a benchmark. ${problems.joinToString(" ")}")
        for (cell in cells()) {
            append("${cell.load} ${cell.action}: visible p50 ${cell.visible.p50.ms()}, p95 ${cell.visible.p95.ms()}, p99 ${cell.visible.p99.ms()} ms")
            append("; first frame p95 ${cell.committed.p95.ms()}")
            cell.parts["engine"]?.let { append("; engine p95 ${it.p95.ms()}") }
            append("; ${cell.attempts} attempts")
            if (cell.problems.isNotEmpty()) append(", failed: ${cell.problems.entries.joinToString { "${it.value} ${it.key}" }}")
            appendLine(cell.targetNs?.let { "; target ${it.ms()} ${if (cell.met == true) "met" else "missed"}" }.orEmpty())
        }
    }
}
