package org.spoke.mail

import android.app.Application
import android.content.ContentResolver
import android.content.Context
import android.os.SystemClock
import androidx.core.content.edit
import androidx.work.*
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal enum class Swipe(val title: String) {
    Archive("Archive"), Trash("Trash"), Read("Mark read or unread"), Star("Star"), Off("Off")
}
internal enum class InboxPreview(val lines: Int, val title: String) {
    None(0, "None"), One(1, "1 line"), Two(2, "2 lines");

    companion object {
        fun restored(value: String?, compact: Boolean?): InboxPreview =
            entries.find { it.name == value } ?: when (compact) {
                true -> None
                false -> One
                null -> Two
            }
    }
}

internal data class Settings(
    val sample: Boolean = false, val preview: InboxPreview = InboxPreview.Two,
    val left: Swipe = Swipe.Archive, val right: Swipe = Swipe.Read,
)

/** What screens and background work need from the app. Tests supply their own. */
internal interface Host {
    /** Outlives windows, so a save, send or removal that has started still finishes. */
    val scope: CoroutineScope
    val auth: Authorization
    val resolver: ContentResolver
    suspend fun engine(sample: Boolean): Engine
    fun alerts(sample: Boolean, engine: Engine): ReminderAlerts? = null
    suspend fun settings(): Settings
    fun save(settings: Settings)
    fun schedule(sample: Boolean, due: Long? = null)
    fun unschedule(sample: Boolean)
    /** Seconds since 1970. */
    fun now(): Long
    /** Seconds on a clock that no one can change. */
    fun elapsed(): Long
}

internal class Spoke : Application(), Host {
    // Android also constructs Application inside an isolated service. Keep all
    // mailbox initialization lazy and refuse to open a store in that process.
    override val scope by lazy { CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate) }
    override val auth by lazy {
        Authorization(Vault(this, false), mapOf(Provider.gmail to Google(this), Provider.graph to Microsoft(this)), scope)
    }
    override val resolver: ContentResolver get() = contentResolver
    private val writer by lazy {
        if (supportsDeviceWriting && !android.os.Process.isIsolated()) {
            val files = WriterModels(this)
            AndroidDeviceRuntime(files, IsolatedWriting(this, files))
        } else null
    }
    private val opening = Mutex()
    private val stores = mutableMapOf<Boolean, Engine>()
    private val reminders = mutableMapOf<Boolean, ReminderAlerts>()
    private val sampleAlerts by lazy { SampleAlerts(AndroidAlertCenter(this)) { prefs.getBoolean("sample", false) } }

    @Synchronized override fun alerts(sample: Boolean, engine: Engine): ReminderAlerts? {
        if (!supportsAlerts) return null
        return reminders.getOrPut(sample) {
            val center = if (sample) sampleAlerts else AndroidAlertCenter(this)
            val sync = if (sample) null else AlertSync({ onlineForAlerts() }, ::elapsed)
            ReminderAlerts(engine, sample, center, scope, sync = sync) { enabled ->
                // Sample mail already has a local worker. Connected mail waits for a network.
                if (!sample) {
                    val work = WorkManager.getInstance(this)
                    if (enabled) work.enqueueUniquePeriodicWork(LOCAL_ALERTS, ExistingPeriodicWorkPolicy.KEEP,
                        PeriodicWorkRequestBuilder<ReminderWorker>(30, TimeUnit.MINUTES).build())
                    else work.cancelUniqueWork(LOCAL_ALERTS)
                }
            }
        }
    }

    // Share exactly one engine per store between windows and WorkManager in this process.
    override suspend fun engine(sample: Boolean) = withContext(Dispatchers.IO) {
        check(!android.os.Process.isIsolated())
        opening.withLock {
            stores[sample] ?: run {
                val vault = Vault(this@Spoke, sample)
                val key = try { vault.databaseKey() } catch (_: Exception) { throw MailError("storage") }
                Engine.open(vault.store, key, vault.endpointKeys.takeIf { sample }, writer).also { stores[sample] = it }
            }
        }
    }

    private val prefs by lazy { getSharedPreferences("settings", MODE_PRIVATE) }
    override suspend fun settings() = withContext(Dispatchers.IO) {
        fun swipe(key: String, default: Swipe) = Swipe.entries.find { it.name == prefs.getString(key, null) } ?: default
        val standard = Settings()
        val preview = InboxPreview.restored(prefs.getString("inboxPreview", null),
            if (prefs.contains("compact")) prefs.getBoolean("compact", false) else null)
        Settings(prefs.getBoolean("sample", false), preview,
            swipe("left", standard.left), swipe("right", standard.right))
    }
    override fun save(settings: Settings) = prefs.edit {
        putBoolean("sample", settings.sample)
        putString("inboxPreview", settings.preview.name)
        putBoolean("compact", settings.preview == InboxPreview.None)
        putString("left", settings.left.name); putString("right", settings.right.name)
    }

    private fun name(sample: Boolean) = "mail-$sample"
    override fun schedule(sample: Boolean, due: Long?) {
        val work = WorkManager.getInstance(this)
        val data = workDataOf("sample" to sample)
        // Connected mail waits for a network. Sample mail never needs one.
        val network = Constraints(requiredNetworkType = if (sample) NetworkType.NOT_REQUIRED else NetworkType.CONNECTED)
        if (due == null) work.enqueueUniquePeriodicWork(name(sample), ExistingPeriodicWorkPolicy.UPDATE,
            PeriodicWorkRequestBuilder<MailWorker>(30, TimeUnit.MINUTES).setInputData(data).setConstraints(network).build())
        else work.enqueueUniqueWork("${name(sample)}-$due", ExistingWorkPolicy.KEEP,
            OneTimeWorkRequestBuilder<MailWorker>().setInitialDelay((due - now()).coerceAtLeast(0), TimeUnit.SECONDS)
                .setInputData(data).setConstraints(network).build())
    }
    override fun unschedule(sample: Boolean) {
        WorkManager.getInstance(this).cancelUniqueWork(name(sample))
        if (sample && supportsAlerts) scope.launch(Dispatchers.IO) {
            try { sampleAlerts.clearIfClosed() }
            catch (_: RuntimeException) { /* Retry when connected mail opens again. */ }
        }
    }

    override fun now() = System.currentTimeMillis() / 1000
    override fun elapsed() = SystemClock.elapsedRealtime() / 1000
}

private const val LOCAL_ALERTS = "follow-up-live"
private val supportsAlerts get() = BuildConfig.BUILD_TYPE != "probe" && BuildConfig.BUILD_TYPE != "benchmark"

class ReminderWorker(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result {
        if (!supportsAlerts) return Result.success()
        val host = applicationContext as Host
        return try {
            val again = host.alerts(false, host.engine(false))?.checkDue(host) == true
            if (again && runAttemptCount < 3) Result.retry() else Result.success()
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { if (runAttemptCount < 3) Result.retry() else Result.failure() }
    }
}

class MailWorker(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result {
        val host = applicationContext as Host
        return try {
            val again = host.catchUp(inputData.getBoolean("sample", false))
            if (again && runAttemptCount < 3) Result.retry() else Result.success()
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { if (runAttemptCount < 3) Result.retry() else Result.failure() }
    }
}

/** Problems that waiting does not fix. */
private val NEEDS_PERSON = setOf("unauthorized", "denied", "unregistered", "wrongAccount", "otherAccount", "addressChanged", "appPassword", "serverDenied", "certificate")

/** One background pass over a store. Returns whether trying again soon could help. */
internal suspend fun Host.catchUp(sample: Boolean): Boolean {
    // One-time sample jobs can outlive the periodic job cancelled on closing sample mail.
    if (sample && !settings().sample) return false
    val engine = engine(sample)
    val alerts = alerts(sample, engine)
    return try { catchUpMail(sample, engine, alerts) } finally { alerts?.reconcile() }
}

private suspend fun Host.catchUpMail(sample: Boolean, engine: Engine, alerts: ReminderAlerts?): Boolean {
    engine.tick()
    if (sample) return false
    var again = !auth.settle(engine)
    for (account in engine.accounts()) {
        if (engine.windows.subscriptionCount.value > 0) { engine.windows.emit(Unit); return again }
        try {
            alerts.syncPass(account.id) {
                // Each call sends one message at most, and only a plain sync leaves enough time for large files.
                repeat(engine.outbox(account.id).count { it.state == "queued" && it.due <= now() }) { auth.refresh(engine, account) }
                auth.refresh(engine, account, background = true)
            }
        }
        catch (e: MailError) { if (e.code !in NEEDS_PERSON) again = true }
    }
    if (!again && engine.accounts().isEmpty()) unschedule(false)
    return again
}
