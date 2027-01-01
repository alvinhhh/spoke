package org.spoke.mail

import android.graphics.Bitmap
import android.graphics.Rect
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.text.format.DateFormat
import android.view.FrameMetrics
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PixelCopy
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.view.WindowManager
import androidx.annotation.RequiresApi
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.core.view.children
import androidx.lifecycle.ViewModelProvider
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.runner.lifecycle.ActivityLifecycleCallback
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import java.time.ZoneId
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

internal fun <T> onMain(action: () -> T): T {
    var result: Result<T>? = null
    InstrumentationRegistry.getInstrumentation().runOnMainSync { result = runCatching(action) }
    return checkNotNull(result).getOrThrow()
}

internal class CapturedStrip(val requested: Long, val at: Long, val bitmap: Bitmap)

/** Keep dispatch cheap. Build the report after the measurement and before any selection cleanup. */
internal class TapTrace(val previous: Rect, val bounds: Rect?, val mailbox: Mailbox) {
    var down = 0L
    var up = 0L
    var eventHeldNs: Long? = null
    var handled: Boolean? = null
    var selected: Int? = null
    var opened: String? = null

    fun report(from: Long?): PerformanceTap {
        fun Rect.edges() = listOf(left, top, right, bottom)
        fun relative(at: Long) = if (at > 0 && from != null) at - from else null
        return PerformanceTap(previous.edges(), bounds?.edges(), relative(down), relative(up),
            if (down > 0 && up >= down) up - down else null, eventHeldNs, handled, selected, opened,
            mailbox.selected?.size, mailbox.opened?.threadId)
    }
}

/**
 * The frames after one input. [ready] cheaply asks whether the app has its result. [find] then looks for it on the screen
 * and returns its place. Only the main thread changes a watch.
 */
internal class PerformanceWatch(val ready: () -> Boolean, val find: () -> Rect?) {
    val shown = CountDownLatch(1)
    var place: Rect? = null
    /** The first frame with the content: its number, the end of its layout and when it was committed. */
    var frame = 0L
    var laidOut = 0L
    var committed = 0L
    var checks = 0L
    var misses = 0
    val copies = mutableListOf<CapturedStrip>()
    var copyErrors = 0
    var tap: TapTrace? = null
    var copying = false
    var again = false
    var last: CountDownLatch? = null
}

/** The measured inbox uses standard previews. Require both passages when their sources differ. */
internal fun Row.matchesVisibleRow(texts: List<String>, terms: String, now: Long, clock: () -> Clock): Boolean {
    if (sender !in texts || subject.ifBlank { "No subject" } !in texts) return false
    val match = matchFor(terms)
    val latest = previewFor(match)
    if (!latest.isNullOrBlank() && latest !in texts) return false
    if (match == null) return true
    if (match.preview(Color.Black).text !in texts) return false
    if (labelsLatest(match)) {
        val time = clock().place(at, now).second
        if (time.isNotEmpty() && "Latest $time" !in texts) return false
    }
    if (match.earlier && match.folder != "drafts") {
        val earlier = clock().earlier(match.at, at, now)
        if ("Earlier match · $earlier" !in texts) return false
    }
    return true
}

/** The app's window as a person has it: what is on it, where to touch it and when a frame reached it. */
@RequiresApi(29)
internal class PerformanceScreen {
    private companion object {
        /** Longer than any fade needs to become readable. */
        const val COPIES = 400_000_000L
        /** Longer than the fade itself. */
        const val SETTLE = 500L
        const val REST = 250_000_000L
        const val PATIENCE = 10_000L
    }
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val main = Handler(Looper.getMainLooper())
    private val helper = Handler(HandlerThread("performance").apply { start() }.looper)
    lateinit var activity: MainActivity; private set
    private val decor get() = activity.window.decorView
    private val previewClock by lazy(LazyThreadSafetyMode.NONE) {
        val locale = activity.resources.configuration.locales[0]
        Clock(ZoneId.systemDefault(), locale, DateFormat.is24HourFormat(activity)) { DateFormat.getBestDateTimePattern(locale, it) }
    }
    val shell get() = ViewModelProvider(activity, Shell.Factory)[Shell::class.java]
    val mail get() = checkNotNull(shell.mailbox) { "The mailbox is not open." }

    // The monitor keeps only a weak reference.
    private val created = ActivityLifecycleCallback { activity, stage ->
        if (activity is MainActivity && stage == Stage.CREATED) attach(activity)
    }
    init { ActivityLifecycleMonitorRegistry.getInstance().addLifecycleCallback(created) }

    @Volatile private var watch: PerformanceWatch? = null
    @Volatile private var drawn = 0L
    private var frames = 0L
    private val metrics = ConcurrentLinkedQueue<FrameMetrics>()
    /** When the window last got a finger that lifts or a key that goes down. */
    @Volatile var received = 0L; private set

    private fun attach(activity: MainActivity) {
        this.activity = activity
        val window = activity.window
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        val app = window.callback
        window.callback = object : Window.Callback by app {
            override fun dispatchTouchEvent(event: MotionEvent): Boolean {
                if (event.actionMasked == MotionEvent.ACTION_DOWN) watch?.tap?.down = System.nanoTime()
                if (event.actionMasked == MotionEvent.ACTION_UP) {
                    val up = System.nanoTime()
                    received = up
                    val handled = app.dispatchTouchEvent(event)
                    watch?.tap?.let {
                        it.up = up
                        it.eventHeldNs = (event.eventTime - event.downTime) * 1_000_000L
                        it.handled = handled
                        it.selected = it.mailbox.selected?.size
                        it.opened = it.mailbox.opened?.threadId
                    }
                    return handled
                }
                return app.dispatchTouchEvent(event)
            }
            override fun dispatchKeyEvent(event: KeyEvent): Boolean {
                if (event.action == KeyEvent.ACTION_DOWN) received = System.nanoTime()
                return app.dispatchKeyEvent(event)
            }
        }
        window.decorView.viewTreeObserver.addOnPreDrawListener { beforeDraw(); true }
        window.addOnFrameMetricsAvailableListener({ _, frame, _ -> if (watch != null) metrics += FrameMetrics(frame) }, helper)
    }

    // Frames

    /** Compose lays out while it draws, which comes after this. Asking for the layout now does the same work a little earlier. */
    private fun beforeDraw() {
        drawn = System.nanoTime()
        val watch = watch ?: return
        val number = ++frames
        if (watch.place == null && watch.ready()) {
            compose().measureAndLayoutForTest()
            val began = System.nanoTime()
            val place = watch.find()
            watch.laidOut = System.nanoTime()
            watch.checks += watch.laidOut - began
            if (place == null) watch.misses++
            else { watch.frame = number; watch.place = Rect(place).apply { bottom = min(bottom, top + dp(96)) } }
        }
        decor.viewTreeObserver.registerFrameCommitCallback { committed(watch, number) }
    }
    private fun committed(watch: PerformanceWatch, number: Long) {
        if (watch !== this.watch) return
        val now = System.nanoTime()
        if (watch.place == null || number < watch.frame) return
        if (watch.committed == 0L) { watch.committed = now; watch.shown.countDown() }
        if (now - watch.committed < COPIES) copy(watch)
    }

    /**
     * Reads the content back from the screen without blocking the main thread. Callback completion is a conservative
     * upper bound on when the copied content was visible.
     */
    private fun copy(watch: PerformanceWatch) {
        if (watch.copying) { watch.again = true; return }
        val place = checkNotNull(watch.place)
        watch.copying = true
        helper.post {
            val bitmap = Bitmap.createBitmap(max(1, place.width() / 2), max(1, place.height() / 2), Bitmap.Config.ARGB_8888)
            // PixelCopy can move the rectangle it is given.
            val requested = System.nanoTime()
            try { PixelCopy.request(activity.window, Rect(place), bitmap, { result -> copied(watch, bitmap, requested, result) }, main) }
            catch (_: IllegalArgumentException) { main.post { copied(watch, bitmap, requested, PixelCopy.ERROR_SOURCE_INVALID) } }
        }
    }
    private fun copied(watch: PerformanceWatch, bitmap: Bitmap, requested: Long, result: Int) {
        watch.copying = false
        if (result == PixelCopy.SUCCESS) watch.copies += CapturedStrip(requested, System.nanoTime(), bitmap) else {
            watch.copyErrors++
            bitmap.recycle()
            if (watch === this.watch) watch.again = true
        }
        if (watch.again) { watch.again = false; copy(watch) } else watch.last?.countDown()
    }

    fun watch(ready: () -> Boolean, find: () -> Rect?) = onMain {
        metrics.clear(); received = 0
        PerformanceWatch(ready, find).also { watch = it }
    }
    /** Lets animations finish, copies the result once more and stops watching. */
    fun settle(watch: PerformanceWatch): List<PerformanceLook> {
        if (watch.place != null) {
            Thread.sleep(SETTLE)
            val last = CountDownLatch(1)
            onMain { watch.last = last; copy(watch) }
            val copied = last.await(PATIENCE, TimeUnit.MILLISECONDS)
            onMain { this.watch = null }
            check(copied) { "The screen could not be copied." }
        }
        onMain { this.watch = null }
        return watch.copies.map { copy ->
            val bitmap = copy.bitmap
            val pixels = IntArray(bitmap.width * bitmap.height)
            bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
            bitmap.recycle()
            PerformanceLook(copy.at, pixels, copy.requested)
        }
    }
    fun frame(at: Long, from: Long): PerformanceFrame? = metrics.firstOrNull { frame ->
        val began = frame.getMetric(FrameMetrics.INTENDED_VSYNC_TIMESTAMP)
        at in began..began + frame.getMetric(FrameMetrics.TOTAL_DURATION)
    }?.run {
        val began = getMetric(FrameMetrics.INTENDED_VSYNC_TIMESTAMP) - from
        PerformanceFrame(began, began + getMetric(FrameMetrics.TOTAL_DURATION), getMetric(FrameMetrics.UNKNOWN_DELAY_DURATION),
            getMetric(FrameMetrics.INPUT_HANDLING_DURATION), getMetric(FrameMetrics.ANIMATION_DURATION),
            getMetric(FrameMetrics.LAYOUT_MEASURE_DURATION), getMetric(FrameMetrics.DRAW_DURATION), getMetric(FrameMetrics.SYNC_DURATION),
            getMetric(FrameMetrics.COMMAND_ISSUE_DURATION), getMetric(FrameMetrics.SWAP_BUFFERS_DURATION))
    }

    // What is on the screen. Call these on the main thread.

    private fun dp(value: Int) = (value * activity.resources.displayMetrics.density).roundToInt()
    private fun compose(): ViewRootForTest {
        fun find(view: View): ViewRootForTest? =
            view as? ViewRootForTest ?: (view as? ViewGroup)?.children?.firstNotNullOfOrNull(::find)
        return checkNotNull(find(decor)) { "The window has no Compose content." }
    }
    /** Every control, row and text, each with everything that belongs to it. */
    private fun nodes(): Sequence<SemanticsNode> {
        fun all(node: SemanticsNode): Sequence<SemanticsNode> =
            sequenceOf(node) + node.children.asSequence().filter { it.layoutInfo.isPlaced }.flatMap(::all)
        return all(compose().semanticsOwner.rootSemanticsNode)
    }
    private fun SemanticsNode.texts() = config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    /** The part of a node that is inside the window and its list. */
    private fun SemanticsNode.place(): Rect? = boundsInWindow.run { Rect(left.roundToInt(), top.roundToInt(), right.roundToInt(), bottom.roundToInt()) }
        .takeUnless { it.isEmpty }

    /** Where each conversation is. Null unless the rows on screen are a part of [expected], in order and without a gap. */
    fun rows(expected: List<Row>): Map<ThreadKey, Rect>? {
        val shown = nodes().filter { SemanticsActions.CustomActions in it.config && SemanticsActions.ScrollToIndex !in it.config }
            .mapNotNull { node -> node.place()?.let { it to node.texts() } }.sortedBy { it.first.top }.toList()
        val mailbox = mail
        val terms = mailbox.terms
        val now = mailbox.minute
        fun matches(row: Row, texts: List<String>) = row.matchesVisibleRow(texts, terms, now) { previewClock }
        val start = (0..expected.size - shown.size).firstOrNull { start -> shown.indices.all { matches(expected[start + it], shown[it].second) } }
        if (start == null || shown.isEmpty()) return null
        return shown.withIndex().associate { (index, row) -> expected[start + index].key to row.first }
    }
    /** A collapsed preview cannot qualify. Require the latest delivered body under the correct subject. */
    fun conversation(messages: List<Message>): Rect? {
        val texts = nodes().filter { SemanticsProperties.Text in it.config }.toList()
        val latest = messages.lastOrNull { it.folder != "drafts" } ?: return null
        val subject = latest.subject.ifBlank { "No subject" }
        if (texts.none { SemanticsProperties.Heading in it.config && subject in it.texts() && it.place() != null }) return null
        val text = splitQuote(latest.body).first
        return texts.firstOrNull { SemanticsActions.OnClick !in it.config && text in it.texts() }?.place()
    }
    fun doneReader(key: ThreadKey): Rect? {
        if (mail.opened != key || mail.settings.left != Swipe.Archive) return null
        return nodes().singleOrNull { node ->
            SemanticsActions.ScrollToIndex in node.config &&
                node.config.getOrNull(SemanticsActions.CustomActions)?.any { it.label == "Done" } == true
        }?.place()
    }
    fun button(name: String): Rect? = nodes().firstOrNull { node ->
        val config = node.config
        SemanticsActions.OnClick in config && SemanticsProperties.Disabled !in config &&
            (name in config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() || name in node.texts())
    }?.place()
    fun typing() = nodes().any { SemanticsActions.SetText in it.config && it.config.getOrNull(SemanticsProperties.Focused) == true }

    // Between measurements. Call these on the test's own thread.

    fun <T : Any> wait(what: String, find: () -> T?): T {
        val limit = SystemClock.uptimeMillis() + PATIENCE
        while (true) {
            onMain(find)?.let { return it }
            check(SystemClock.uptimeMillis() < limit) { "Waited too long for $what." }
            Thread.sleep(20)
        }
    }
    /** Waits until nothing loads, nothing moves and no other window is in front. */
    fun rest() {
        val from = System.nanoTime()
        wait("the screen to come to rest") {
            if (!mail.reading && decor.hasWindowFocus() && System.nanoTime() - max(drawn, from) > REST) Unit else null
        }
    }
    /** Scrolls a conversation to about the third place, clear of bars and notices, and returns where it is. */
    fun reveal(key: ThreadKey, rows: List<Row>): Rect {
        onMain {
            val (list, index) = nodes().map { it.config }.filter { SemanticsActions.ScrollToIndex in it }.firstNotNullOf { list ->
                list.getOrNull(SemanticsProperties.IndexForKey)?.invoke(listOf(key.accountId, key.threadId))?.takeIf { it >= 0 }?.let { list to it }
            }
            checkNotNull(list[SemanticsActions.ScrollToIndex].action)(max(0, index - 2))
        }
        rest()
        val place = checkNotNull(onMain { rows(rows)?.get(key) }) { "The row to touch is not on the screen." }
        check(place.height() >= dp(48) && place.bottom < decor.height * 3 / 4) { "The row to touch is not clear of the edge." }
        return place
    }
    fun close() {
        val old = activity
        onMain { old.finish() }
        wait("the window to close") { if (old.isDestroyed) Unit else null }
    }

    // Input. Each returns the moment just before Android is asked to deliver it.

    fun tapRow(place: Rect, key: ThreadKey) = tap(place) {
        mail.page?.rows?.let { rows(it)?.get(key) }?.takeIf {
            it.height() >= dp(48) && it.bottom < decor.height * 3 / 4
        }
    }

    fun tap(place: Rect, resolve: () -> Rect?) = touch(place, swipe = false, resolve = resolve)
    fun swipeDone(place: Rect, key: ThreadKey) = touch(place, swipe = true) { doneReader(key) }

    /** Recheck once after the random pause, before DOWN. Never use a stale coordinate or retry an input. */
    private fun touch(place: Rect, swipe: Boolean, resolve: () -> Rect?): Long? {
        val window = onMain {
            val current = if (mail.selected == null) resolve() else null
            checkNotNull(watch).tap = TapTrace(Rect(place), current, mail)
            if (current == null) return@onMain null
            // Archive checks this same strip after the conversation closes.
            place.set(current)
            IntArray(2).also(decor::getLocationOnScreen) to (decor.layoutDirection == View.LAYOUT_DIRECTION_RTL)
        } ?: return null
        val began = SystemClock.uptimeMillis()
        val originX = window.first[0] + place.exactCenterX()
        val originY = window.first[1] + place.exactCenterY()
        val distance = if (window.second) place.width() * 0.4f else -place.width() * 0.4f
        fun finger(action: Int, progress: Float = 0f): MotionEvent {
            if (!swipe) return MotionEvent.obtain(began, SystemClock.uptimeMillis(), action, originX, originY, 0)
            val pointer = MotionEvent.PointerProperties().apply { id = 0; toolType = MotionEvent.TOOL_TYPE_FINGER }
            val point = MotionEvent.PointerCoords().apply { x = originX + progress * distance; y = originY; pressure = 1f; size = 1f }
            return MotionEvent.obtain(began, SystemClock.uptimeMillis(), action, 1, arrayOf(pointer), arrayOf(point),
                0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
        }
        instrumentation.sendPointerSync(finger(MotionEvent.ACTION_DOWN))
        if (swipe) for (step in 1..10) {
            Thread.sleep(16)
            instrumentation.sendPointerSync(finger(MotionEvent.ACTION_MOVE, step / 10f))
        } else Thread.sleep(60)
        // Keep the latency origin at release for both the reader swipe and taps.
        val lift = finger(MotionEvent.ACTION_UP, 1f)
        val from = System.nanoTime()
        instrumentation.sendPointerSync(lift)
        return from
    }
    fun type(letter: Char): Long {
        val from = System.nanoTime()
        instrumentation.sendStringSync(letter.toString())
        return from
    }
}
