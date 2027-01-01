package org.spoke.mail

import android.app.KeyguardManager
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ApplicationInfo
import android.graphics.Rect
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.os.Debug
import android.os.PowerManager
import android.view.accessibility.AccessibilityManager
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.filters.SdkSuppress
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.TimeUnit
import kotlin.math.max
import kotlin.math.min
import kotlin.random.Random
import kotlin.system.measureNanoTime
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*
import org.junit.Assert.assertEquals
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.FixMethodOrder
import org.junit.Test
import org.junit.runner.RunWith
import org.junit.runners.MethodSorters

/**
 * Times the real app on a synthetic mailbox, from an input to the frame that shows its result. docs/android-benchmark.md
 * explains the numbers. Runs only when it is asked to, and only in an app of its own that has never seen a real mailbox.
 */
@RunWith(AndroidJUnit4::class)
@FixMethodOrder(MethodSorters.NAME_ASCENDING)
@SdkSuppress(minSdkVersion = 29)
class InboxPerformanceTest {
    private companion object {
        const val APP = "org.spoke.mail.benchmark"
        /** Messages in each of the two accounts. */
        const val STANDARD = 25_000
        const val TRIALS = 100
        const val WARMUPS = 5
        const val PAGE = 12
        /** An input without a result after this many milliseconds has failed. */
        const val LIMIT = 10_000L
        /** The newest conversations of each account by number, with their lengths. Only opened, never changed. */
        val FIXED = listOf("thread.typical" to 4, "thread.single" to 1, "thread.medium" to 12, "thread.long" to 40, "thread.longest" to 120)
        val SEARCHES = listOf("search.rare" to "zephyrline", "search.unique" to "obsidianlark", "search.common" to "update",
            "search.prefix" to "upd", "search.topic" to "budget", "search.two" to "quarterly forecast", "search.from" to "from:priya",
            "search.subject" to "subject:renewal", "search.attachment" to "has:attachment budget")
        val Row.number get() = threadId.takeLast(6).toInt()
    }

    private val arguments = InstrumentationRegistry.getArguments()
    private val mode = arguments.getString("spokeBenchmark")
    private val smoke = mode == "smoke"
    private val perAccount = if (smoke) 400 else STANDARD
    private val trials = arguments.getString("trials")?.toInt() ?: if (smoke) 2 else TRIALS
    private val oracle by lazy {
        Json.parseToJsonElement(instrumentation.context.assets.open("inbox-oracle-${2 * perAccount}.json").bufferedReader().use { it.readText() }).jsonObject
    }
    private fun checkedPreparation(): JsonObject {
        val receipt = Json.parseToJsonElement(prepared.readText()).jsonObject
        check(receipt.getValue("messages").jsonPrimitive.int == 2 * perAccount &&
            receipt.getValue("pageSize").jsonPrimitive.int == PAGE &&
            receipt.getValue("anchor") == oracle.getValue("anchor") &&
            !receipt.getValue("debugAssertions").jsonPrimitive.boolean) { "The prepared mailbox is from another fixture or a debug engine. Uninstall it first." }
        return receipt
    }
    private fun oracleRows(rows: List<Row>, expected: JsonArray): Boolean =
        rows.size == minOf(Mailbox.PAGE, expected.size) && samePrefix(rows, expected)

    private fun samePrefix(rows: List<Row>, expected: JsonArray): Boolean = rows.take(expected.size).withIndex().all { (index, row) ->
        val value = expected[index].jsonObject
        row.accountId == value.getValue("account").jsonPrimitive.content && row.threadId == value.getValue("thread").jsonPrimitive.content &&
            row.count == value.getValue("count").jsonPrimitive.int
    }
    private val warmups = if (smoke) 1 else WARMUPS
    private val loads = (arguments.getString("load") ?: "idle,sync").split(',')
    private val seed = arguments.getString("random")?.toLong() ?: System.nanoTime()
    private val random = Random(seed)

    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app get() = instrumentation.targetContext.applicationContext as Spoke
    private val power get() = app.getSystemService(PowerManager::class.java)
    /** Written after a complete import. Holds the release engine and fixture receipt. */
    private val prepared get() = File(app.noBackupFilesDir, "benchmark-prepared")
    /** Written before the first page of older mail, because the mailbox then outgrows the standard one. */
    private val outgrown get() = File(app.noBackupFilesDir, "benchmark-outgrown")

    private lateinit var bridge: PerformanceBridge
    private lateinit var engine: Engine
    private lateinit var screen: PerformanceScreen
    private lateinit var sync: PerformanceSync
    private lateinit var report: PerformanceReport
    private var samples = 0

    /** Shown by `am instrument`. Never pass mail text. */
    private fun say(text: String) = instrumentation.sendStatus(2, Bundle().apply { putString("stream", "\n$text") })

    @Before fun onlyInItsOwnApp() {
        assumeTrue("Needs the argument spokeBenchmark", mode != null)
        check(mode in setOf("smoke", "full") && trials > 0 && loads.isNotEmpty() && loads.distinct() == loads && loads.all { it in setOf("idle", "sync") }) { "Unknown arguments." }
        check(app.packageName == APP) { "This test only runs in $APP." }
        // Read from the installed app, because constants are copied into the test when it is compiled.
        fun config(name: String) = BuildConfig::class.java.getField(name).get(null)
        check(config("GOOGLE_REGISTERED") == false && config("MS_CLIENT") == "") { "This app has a registered provider." }
        check(!File(app.noBackupFilesDir, "mail").exists()) { "This app has a store for real mail. Uninstall it first." }
    }

    /** Imports the mail. In a process of its own, it stays out of the memory figures. */
    @Test fun prepare() {
        if (prepared.exists()) { checkedPreparation(); return }
        val vault = Vault(app, true)
        check(!vault.store.exists()) { "$APP holds a mailbox that is not finished. Uninstall it first." }
        val key = vault.databaseKey()
        check(vault.store.mkdirs())
        val handle = Native.open(vault.store.absolutePath, key)
        check(handle != 0L) { "The new store did not open." }
        val done: JsonObject
        try {
            say("Importing ${2 * perAccount} messages")
            done = PerformanceBridge().command(handle) { put("op", "benchmarkSeed"); put("perAccount", perAccount) }
            check(done.getValue("messages").jsonPrimitive.int == 2 * perAccount && done.getValue("pageSize").jsonPrimitive.int == PAGE) { "An unexpected mailbox" }
        } finally { Native.close(handle) }
        check(!done.getValue("debugAssertions").jsonPrimitive.boolean) { "The benchmark engine has debug assertions enabled." }
        prepared.writeText(done.toString())
        checkedPreparation()
    }

    @Test fun run() {
        check(prepared.exists()) { "Run prepare first." }
        checkedPreparation()
        check(power.isInteractive && !app.getSystemService(KeyguardManager::class.java).isKeyguardLocked) { "Unlock the device first." }
        val folder = arguments.getString("additionalTestOutputDir")?.let(::File)
            ?: File(checkNotNull(app.externalMediaDirs.firstOrNull()) { "No shared storage" }, "inbox-performance")
        report = PerformanceReport(File(folder, SimpleDateFormat("yyyyMMdd-HHmmss", Locale.ROOT).format(Date()) + "-$mode"))
        val facts = mutableMapOf<String, JsonElement>("fixture" to checkedPreparation())
        val problems = mutableListOf<String>()
        val memory = mutableMapOf<String, JsonElement>()
        var failure: Throwable? = null
        try {
            if (outgrown.exists()) problems += "An earlier run has added older mail."
            facts["start"] = open()
            memory["opened"] = memory()
            screen = PerformanceScreen()
            launch("launch")
            repeat(if (smoke) 1 else 10) { screen.close(); launch("relaunch") }
            facts["device"] = device(problems)
            memory["launched"] = memory()
            for (load in loads) { exercise(load); memory[load] = memory() }
        } catch (e: Throwable) {
            failure = e
            // Only this test's own messages are safe to keep.
            problems += "The run stopped early: ${if (e is IllegalStateException) e.message else e.javaClass.simpleName}"
        }
        if (::sync.isInitialized) runCatching { sync.stop() }
        if (smoke) problems += "This was a smoke run on a small mailbox."
        if (trials < TRIALS) problems += "A benchmark has at least $TRIALS trials."
        if (report.failed > 0) problems += "${report.failed} attempts failed."
        if (report.hottest >= PowerManager.THERMAL_STATUS_MODERATE) problems += "The device was too warm."
        facts["workload"] = buildJsonObject {
            put("mode", mode); put("perAccount", perAccount); put("trials", trials); put("warmups", warmups); put("random", seed)
            putJsonArray("loads") { loads.forEach { add(it) } }
        }
        facts["memory"] = JsonObject(memory)
        if (::sync.isInitialized) facts["olderMail"] = Json.encodeToJsonElement(sync.done)
        report.finish(problems, facts)
        say("${report.table(problems)}Results: ${report.directory}")
        runCatching { close() }
        failure?.let { throw it }
        assertEquals("Failed attempts", 0, report.failed)
    }

    // The store and the app

    /** The app's one place for open engines. Holding its lock keeps background work from opening the same store. */
    private fun <T> engines(action: suspend (MutableMap<Boolean, Engine>) -> T): T {
        fun field(name: String) = Spoke::class.java.getDeclaredField(name).apply { isAccessible = true }.get(app)
        @Suppress("UNCHECKED_CAST") val stores = field("stores") as MutableMap<Boolean, Engine>
        return runBlocking { (field("opening") as Mutex).withLock { action(stores) } }
    }
    /** Opens the store a few times for the clock, then gives the app an engine that times its calls. */
    private fun open(): JsonObject {
        val library = measureNanoTime { bridge = PerformanceBridge() }
        val vault = Vault(app, true)
        val key: String
        val unlock = measureNanoTime { key = vault.databaseKey() }
        val opens = mutableListOf<Long>()
        engines { stores ->
            check(false !in stores) { "A real mailbox is open." }
            stores.remove(true)?.close()
            var handle = 0L
            repeat(if (smoke) 2 else 11) {
                if (handle != 0L) Native.close(handle)
                opens += measureNanoTime { handle = Native.open(vault.store.absolutePath, key) }
                check(handle != 0L) { "The store did not open." }
            }
            engine = Engine(bridge, handle)
            stores[true] = engine
            sync = PerformanceSync(bridge, handle, Random(seed + 1)) { onMain { screen.mail.afterSync() } }
        }
        return buildJsonObject {
            put("libraryNs", library); put("keyNs", unlock); putJsonArray("openNs") { opens.forEach { add(it) } }
        }
    }
    private fun close() {
        if (::screen.isInitialized) runCatching { screen.close() }
        if (::engine.isInitialized) engines { stores -> stores.remove(true); engine.close() }
    }

    // Measuring

    /**
     * One input. [lead] does what comes before it and returns the wait in nanoseconds. [ready] and [find] are those of a
     * [PerformanceWatch]. [right] compares the result with the engine afterwards. [needs] names the calls the screen waits
     * for and [stores] the call that makes a change last.
     */
    private class Shot(
        val action: String, val name: String, val target: String?, val lead: () -> Long, val input: () -> Long?,
        val ready: () -> Boolean, val find: () -> Rect?, val right: () -> Boolean, val needs: List<String>, val stores: String? = null,
    )

    /** Measures, records and checks one input. Returns whether the result was right. */
    private fun Shot.measure(load: String, warmup: Boolean): Boolean {
        val pause = lead()
        check(action.endsWith("launch") || !onMain(ready)) { "$name was already done before the input." }
        val watch = screen.watch(ready, find)
        bridge.clear()
        val from = input()
        if (from == null) {
            sync.stop()
            screen.settle(watch)
            report.add(PerformanceSample(++samples, load, action, name, target, warmup, "missingTarget",
                null, null, null, null, null, null, emptyList(), pause, watch.checks, watch.misses,
                sync.messages, power.currentThermalStatus, tap = onMain { watch.tap?.report(null) }))
            return false
        }
        val shown = watch.shown.await(LIMIT, TimeUnit.MILLISECONDS)
        fun stored() = bridge.records.firstOrNull { it.op == stores && it.began > from && it.error == null }
        val limit = System.nanoTime() + LIMIT * 1_000_000
        while (stores != null && stored() == null && System.nanoTime() < limit) Thread.sleep(5)
        sync.stop()
        val looks = screen.settle(watch)
        val copies = mutableListOf<PerformanceCopy>()
        val visible = when {
            !shown -> null
            action != "undo" -> performanceVisible(looks, watch.committed)
            else -> performanceVisible(looks, watch.committed) { look, missing, contrast ->
                copies += PerformanceCopy(look.requested - from, look.at - from, missing, contrast)
            }
        }
        val until = max(stored()?.ended ?: 0, visible ?: System.nanoTime())
        val calls = bridge.records.filter { it.ended > from && it.began < until }
            .map { PerformanceCall(it.op, it.began - from, it.ended - it.began, it.engine, it.error, it.storeWaitNs, it.storeReadNs) }
        val parts = if (shown) performanceParts(watch.laidOut - from, watch.committed - from, calls, needs) else null
        val problem = when {
            screen.received < from && !action.endsWith("launch") -> "missingInput"
            stores != null && stored() == null -> "missingStorage"
            shown && parts == null -> "missingTiming"
            !shown -> if (watch.misses > 0) "wrong" else "timeout"
            visible == null -> "blank"
            // It has to stay right, too.
            !onMain { ready() && find() != null } || !right() -> "wrong"
            else -> null
        }
        report.add(PerformanceSample(++samples, load, action, name, target, warmup, problem,
            screen.received.takeIf { it > 0 }?.minus(from), if (shown) watch.committed - from else null, visible?.minus(from), stored()?.ended?.minus(from),
            parts,
            if (shown) screen.frame(watch.laidOut, from) else null, calls,
            pause, watch.checks, watch.misses, sync.messages, power.currentThermalStatus,
            tap = watch.tap?.let { onMain { it.report(from) } }, copies = copies, copyErrors = watch.copyErrors, inputAtNs = from))
        return problem == null
    }
    /** An attempt that an earlier failure made impossible. It counts as failed. */
    private fun cancel(load: String, warmup: Boolean, action: String, target: String) = report.add(PerformanceSample(++samples, load, action, action,
        target, warmup, "canceled", null, null, null, null, null, null, emptyList(), 0, 0, 0, sync.messages, power.currentThermalStatus))

    private fun launch(action: String) {
        val intent = Intent(app, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        fun rows() = screen.shell.mailbox?.page?.rows.orEmpty()
        val shown = Shot(action, action, null, { 0 }, { System.nanoTime().also { app.startActivity(intent) } },
            { rows().isNotEmpty() }, { screen.rows(rows())?.get(rows().first().key) },
            { onMain(::rows).let { it == list(it.size) } }, listOf("accounts", "list")).measure("idle", false)
        check(shown) { "The app did not show its inbox." }
        screen.rest()
    }

    /** All warm-ups and trials with or without a sync, each kind equally often and in one random order. */
    private fun exercise(load: String) {
        val rows = onMain { screen.mail.page!!.rows }
        // A scroll in the preceding workload can prefetch another page. Verify the
        // entire window against storage and every overlapping row against the oracle.
        val inbox = oracle.getValue("inbox").jsonArray
        val first = list()
        say("$load starts with ${rows.size} loaded rows and ${first.size} in the first page")
        check(rows == list(rows.size) && rows.take(Mailbox.PAGE) == first) {
            "The inbox on screen is not the one in the store."
        }
        check(oracleRows(first, inbox) && samePrefix(rows, inbox)) {
            "The inbox does not match the independent fixture oracle (${rows.size} loaded rows)."
        }
        val fixed = rows.filter { it.number < FIXED.size }
        check(fixed.size == 2 * FIXED.size && fixed.all { it.count == FIXED[it.number].second }) { "The fixed conversations are missing." }
        // Neither the first row, which sets where the list begins, nor one close enough to the end to load more.
        val free = rows.filterIndexed { index, row -> index in 1..min(34, rows.size - 16) && row.number >= FIXED.size }
        check(free.isNotEmpty()) { "The inbox is too short." }
        val searches = SEARCHES.filter { (name, text) ->
            val found = list(text = text)
            val expected = oracle.getValue("searches").jsonArray.map { it.jsonObject }.single { it.getValue("name").jsonPrimitive.content == name }
            check(expected.getValue("text").jsonPrimitive.content == text && oracleRows(found, expected.getValue("page").jsonArray)) { "$name finds the wrong mail." }
            check(found.isNotEmpty() || smoke) { "$name finds nothing." }
            found.isNotEmpty()
        }
        fun <T> some(all: List<T>, count: Int) = generateSequence { all.shuffled(random) }.flatten().take(count).toList()
        fun steps(count: Int, warmup: Boolean): List<() -> Unit> = (
            some(free, count).map { { change(it, load, warmup) } } +
            some(fixed, count).map { { read(it, screen.reveal(it.key, rows), FIXED[it.number].first, load, warmup); leave() } } +
            some(searches, count).map { (name, text) -> { search(name, text, load, warmup) } }).shuffled(random)
        if (load == "sync") outgrown.createNewFile()
        steps(warmups, true).forEach { it() }
        val all = steps(trials, false)
        all.forEachIndexed { index, step ->
            step()
            if (index % 10 == 9 || index == all.lastIndex) say("$load ${index + 1} of ${all.size}")
        }
        check(rows == list(rows.size)) { "The inbox has changed." }
    }
    private fun list(size: Int = Mailbox.PAGE, text: String = "") = runBlocking { engine.list(query = text, limit = size).rows }

    /** Waits for a random time, so that inputs meet a frame and a sync at any point. */
    private fun pause(load: String): Long {
        if (load == "sync") sync.start()
        return random.nextLong(300, 701).also(Thread::sleep) * 1_000_000
    }
    private fun leave() {
        onMain { screen.mail.run { stopSelecting(); closeThread(); closeSearch() } }
        screen.wait("the inbox") {
            screen.mail.run {
                check(!searching) { "Search reopened after dismissal." }
                check(selected == null) { "Selection remained active after dismissal." }
                check(query.isEmpty()) { "A dismissed search received more input." }
                check(listProblem == null) { "Reloading the inbox failed." }
                if (page != null) Unit else null
            }
        }
        screen.rest()
    }

    private fun read(row: Row, place: Rect, name: String, load: String, warmup: Boolean): Boolean {
        val mail = onMain { screen.mail }
        return Shot("open", name, row.threadId, { pause(load) }, { screen.tapRow(place, row.key) },
            { mail.opened == row.key && mail.messages.isNotEmpty() }, { screen.conversation(mail.messages) },
            { onMain { mail.messages }.let { it.size == row.count && it == runBlocking { engine.thread(row.key) } } }, listOf("thread")).measure(load, warmup)
    }

    /** Opens a conversation, archives it from there and takes that back. */
    private fun change(row: Row, load: String, warmup: Boolean) {
        val mail = onMain { screen.mail }
        val before = onMain { mail.page!!.rows }
        val index = before.indexOf(row)
        val after = before - row
        val place = screen.reveal(row.key, before)
        if (!read(row, place, "thread.recent", load, warmup)) {
            for (action in listOf("archive", "undo")) cancel(load, warmup, action, row.threadId)
            return leave()
        }
        fun button(name: String) = screen.wait("the button $name") { screen.button(name) }.let { screen.rest(); screen.wait("the button $name") { screen.button(name) } }

        screen.rest()
        val reader = screen.wait("the reader Done action") { screen.doneReader(row.key) }
        val archived = Shot("archive", "archive", row.threadId, { pause(load) }, { screen.swipeDone(reader, row.key) },
            { mail.opened == null && mail.page?.rows?.none { it.key == row.key } == true },
            // Its neighbors have closed the gap. The place to look at is where it was.
            { screen.rows(after)?.let { if (after[index - 1].key in it && after[index].key in it) place else null } },
            { list(before.size).take(after.size) == after }, emptyList(), "mutate").measure(load, warmup)
        check(archived) { "A conversation could not be archived." }

        val undo = button("Undo")
        val undone = Shot("undo", "undo", row.threadId, { pause(load) }, { screen.tap(undo) { screen.button("Undo") } },
            { mail.page?.rows?.any { it.key == row.key } == true }, { screen.rows(before)?.get(row.key) },
            { onMain { mail.page?.rows } == before && list(before.size) == before }, listOf("undo", "list"), "undo").measure(load, warmup)
        check(undone) { "A conversation did not come back." }
        screen.rest()
    }

    /** Types like a person, sometimes slowly enough for a search to begin that the next letter makes useless. */
    private fun search(name: String, text: String, load: String, warmup: Boolean) {
        val mail = onMain { screen.mail }
        onMain { mail.openSearch() }
        screen.wait("the search field") { if (screen.typing()) Unit else null }
        screen.rest()
        var found = emptyList<Row>()
        Shot("search", name, null, {
            var gap = 0L
            text.dropLast(1).forEachIndexed { index, letter ->
                if (load == "sync" && index == max(0, text.length - 4)) sync.start()
                screen.type(letter)
                gap = random.nextLong(60, 261).also(Thread::sleep) * 1_000_000
            }
            check(onMain { mail.query } == text.dropLast(1)) { "The keyboard changed what was typed." }
            gap
        }, { screen.type(text.last()) },
            { mail.terms == text && mail.page?.rows?.isNotEmpty() == true },
            { found = mail.page!!.rows; screen.rows(found)?.get(found.first().key) },
            // Older mail that arrives in the meantime can only follow.
            { found.map { it.key } == list(Mailbox.PAGE, text).map { it.key }.take(found.size) }, listOf("list")).measure(load, warmup)
        // Letters switch Android to keyboard use, which would mark a control in the list.
        instrumentation.setInTouchMode(true)
        leave()
    }

    // Facts about the run

    private fun memory(): JsonObject {
        val info = Debug.MemoryInfo().also(Debug::getMemoryInfo)
        val status = runCatching { File("/proc/self/status").readLines() }.getOrDefault(emptyList())
            .associate { it.substringBefore(':') to it.substringAfter(':').trim().substringBefore(' ') }
        return buildJsonObject {
            put("pssKb", info.totalPss); put("javaKb", info.getMemoryStat("summary.java-heap")?.toLong())
            put("nativeKb", info.getMemoryStat("summary.native-heap")?.toLong())
            put("residentKb", status["VmRSS"]?.toLong()); put("peakResidentKb", status["VmHWM"]?.toLong())
        }
    }

    /** How far Android has compiled the app ahead of time. Null if its compiled code cannot be read. */
    private fun compiled(): String? = runCatching {
        val code = File(File(app.applicationInfo.sourceDir).parentFile, "oat/arm64/base.odex")
        val head = ByteArray(65_536).also { bytes -> code.inputStream().use { it.read(bytes) } }.toString(Charsets.ISO_8859_1)
        head.substringAfter("compiler-filter\u0000", "").substringBefore('\u0000').ifEmpty { null }
    }.getOrNull()

    private fun device(problems: MutableList<String>) = buildJsonObject {
        val activity = screen.activity
        val metrics = activity.resources.displayMetrics
        val emulator = Build.HARDWARE in setOf("ranchu", "goldfish", "cutf_cvm")
        val debuggable = app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
        val animation = android.provider.Settings.Global.getFloat(app.contentResolver, android.provider.Settings.Global.ANIMATOR_DURATION_SCALE, 1f)
        val accessibility = app.getSystemService(AccessibilityManager::class.java).isEnabled
        val plugged = app.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0)?.let { it != 0 } == true
        val compiled = compiled()
        put("model", "${Build.MANUFACTURER} ${Build.MODEL}"); put("chip", if (Build.VERSION.SDK_INT >= 31) Build.SOC_MODEL else Build.HARDWARE)
        put("android", Build.VERSION.RELEASE); put("api", Build.VERSION.SDK_INT); put("system", Build.FINGERPRINT); put("emulator", emulator)
        put("refreshHz", activity.window.decorView.display.refreshRate)
        put("widthDp", metrics.widthPixels / metrics.density); put("heightDp", metrics.heightPixels / metrics.density)
        put("density", metrics.density); put("fontScale", activity.resources.configuration.fontScale); put("animationScale", animation)
        put("debuggable", debuggable); put("compiled", compiled); put("accessibility", accessibility)
        put("plugged", plugged); put("powerSave", power.isPowerSaveMode)
        if (emulator) problems += "The device is an emulator."
        if (debuggable) problems += "The app is a debug build."
        if (compiled == null) problems += "Android compilation status could not be verified."
        else if (compiled !in setOf("speed-profile", "speed", "everything")) problems += "Android has not compiled the app."
        if (animation != 1f) problems += "The animation scale is not 1."
        if (accessibility) problems += "An accessibility service is on."
        if (!plugged || power.isPowerSaveMode) problems += "The device is saving power."
    }
}
