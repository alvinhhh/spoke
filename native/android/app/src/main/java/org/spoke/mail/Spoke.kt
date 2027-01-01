package org.spoke.mail

import android.app.Application
import android.content.ContentResolver
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.SystemClock
import androidx.core.content.edit
import androidx.work.*
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

internal enum class Swipe(val title: String) {
    Archive("Done"), Trash("Trash"), Read("Mark read or unread"), Star("Star"), Off("Off")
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

internal enum class UndoSend(val seconds: Int) {
    Five(5), Ten(10), Twenty(20), Thirty(30);

    val title get() = "$seconds seconds"

    companion object {
        fun restored(seconds: Int?) = entries.find { it.seconds == seconds } ?: Ten
    }
}

internal data class Settings(
    val sample: Boolean = false, val preview: InboxPreview = InboxPreview.Two,
    val left: Swipe = Swipe.Archive, val right: Swipe = Swipe.Read,
    val undoSend: UndoSend = UndoSend.Ten,
    val markReadOnOpen: Boolean = true,
)

/** What screens and background work need from the app. Tests supply their own. */
internal interface Host {
    /** Outlives windows, so a save, send or removal that has started still finishes. */
    val scope: CoroutineScope
    val auth: Authorization
    val resolver: ContentResolver
    val networkAvailable: Flow<Boolean> get() = emptyFlow()
    suspend fun engine(sample: Boolean): Engine
    fun alerts(sample: Boolean, engine: Engine): ReminderAlerts? = null
    suspend fun settings(): Settings
    fun save(settings: Settings)
    fun schedule(sample: Boolean, due: Long? = null)
    suspend fun keepDeliveryWake(due: Long) = schedule(false, due)
    fun unschedule(sample: Boolean)
    /** Seconds since 1970. */
    fun now(): Long
    /** Seconds on a clock that no one can change. */
    fun elapsed(): Long
    fun nowMillis(): Long = now() * 1000
    fun elapsedMillis(): Long = elapsed() * 1000
}

internal fun Context.validatedNetwork(): Flow<Boolean> = callbackFlow {
    val manager = getSystemService(ConnectivityManager::class.java) ?: run { close(); return@callbackFlow }
    val callback = object : ConnectivityManager.NetworkCallback() {
        private var active: Network? = null
        override fun onAvailable(network: Network) { active = network }
        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
            if (active == network) trySend(capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED))
        }
        override fun onLost(network: Network) {
            if (active == network) { active = null; trySend(false) }
        }
    }
    try {
        trySend(manager.getNetworkCapabilities(manager.activeNetwork)
            ?.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED) == true)
        manager.registerDefaultNetworkCallback(callback)
    } catch (_: RuntimeException) {
        // A missing callback must not interrupt ordinary timed checks.
        close()
        return@callbackFlow
    }
    awaitClose {
        try { manager.unregisterNetworkCallback(callback) }
        catch (_: RuntimeException) { /* The connectivity service can release it first. */ }
    }
}.distinctUntilChanged()

internal class Spoke : Application(), Host {
    // Android also constructs Application inside an isolated service. Keep all
    // mailbox initialization lazy and refuse to open a store in that process.
    override val scope by lazy { CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate) }
    override val auth by lazy {
        Authorization(Vault(this, false), mapOf(Provider.gmail to Google(this), Provider.graph to Microsoft(this)), scope)
    }
    override val resolver: ContentResolver get() = contentResolver
    override val networkAvailable = validatedNetwork().flowOn(Dispatchers.IO)
    private val writer by lazy {
        if (supportsDeviceWriting && !android.os.Process.isIsolated()) {
            val files = WriterModels(this)
            AndroidDeviceRuntime(files, IsolatedWriting(this, files))
        } else null
    }
    private val opening = Mutex()
    private val stores = mutableMapOf<Boolean, Engine>()
    private var reminders: ReminderAlerts? = null

    @Synchronized override fun alerts(sample: Boolean, engine: Engine): ReminderAlerts? {
        if (sample || !supportsAlerts) return null
        return reminders ?: ReminderAlerts(engine, false, AndroidAlertCenter(this), scope,
            sync = AlertSync({ onlineForAlerts() }, ::elapsed)) { enabled ->
            val work = WorkManager.getInstance(this)
            if (enabled) work.enqueueUniquePeriodicWork(LOCAL_ALERTS, ExistingPeriodicWorkPolicy.KEEP,
                PeriodicWorkRequestBuilder<ReminderWorker>(30, TimeUnit.MINUTES).build())
            else work.cancelUniqueWork(LOCAL_ALERTS)
        }.also { reminders = it }
    }

    // Only the benchmark instrumentation can supply a pre-opened fixture. Never open one from disk here.
    private fun benchmarkInstalled() = BuildConfig.BUILD_TYPE == "benchmark" && true in stores

    override suspend fun engine(sample: Boolean) = withContext(Dispatchers.IO) {
        check(!android.os.Process.isIsolated())
        opening.withLock {
            if (sample) {
                if (!benchmarkInstalled()) throw MailError("wrongAccount")
                return@withLock stores.getValue(true)
            }
            if (BuildConfig.BUILD_TYPE == "benchmark") throw MailError("wrongAccount")
            stores[false] ?: run {
                val vault = Vault(this@Spoke, false)
                val key = try { vault.databaseKey() } catch (_: Exception) { throw MailError("storage") }
                Engine.open(vault.store, key, endpointKeys = vault.endpointKeys, deviceRuntime = writer).also { stores[false] = it }
            }
        }
    }

    private val prefs by lazy { getSharedPreferences("settings", MODE_PRIVATE) }
    override suspend fun settings() = withContext(Dispatchers.IO) {
        fun swipe(key: String, default: Swipe) = Swipe.entries.find { it.name == prefs.getString(key, null) } ?: default
        val standard = Settings()
        val preview = InboxPreview.restored(prefs.getString("inboxPreview", null),
            if (prefs.contains("compact")) prefs.getBoolean("compact", false) else null)
        Settings(opening.withLock { benchmarkInstalled() }, preview,
            swipe("left", standard.left), swipe("right", standard.right),
            UndoSend.restored(prefs.all["undoSeconds"] as? Int),
            prefs.getBoolean("markReadOnOpen", standard.markReadOnOpen))
    }
    override fun save(settings: Settings) = prefs.edit {
        remove("sample")
        putString("inboxPreview", settings.preview.name)
        putBoolean("compact", settings.preview == InboxPreview.None)
        putString("left", settings.left.name); putString("right", settings.right.name)
        putInt("undoSeconds", settings.undoSend.seconds)
        putBoolean("markReadOnOpen", settings.markReadOnOpen)
    }

    private fun name(sample: Boolean) = "mail-$sample"
    override fun schedule(sample: Boolean, due: Long?) {
        if (sample) return
        val work = WorkManager.getInstance(this)
        val network = Constraints(requiredNetworkType = NetworkType.CONNECTED)
        if (due == null) work.enqueueUniquePeriodicWork(name(sample), ExistingPeriodicWorkPolicy.UPDATE,
            PeriodicWorkRequestBuilder<MailWorker>(30, TimeUnit.MINUTES).setConstraints(network).build())
        else enqueueWake(due)
    }

    private fun enqueueWake(due: Long) = WorkManager.getInstance(this).enqueueUniqueWork(
        "${name(false)}-$due", ExistingWorkPolicy.KEEP,
        OneTimeWorkRequestBuilder<MailWorker>().setInputData(workDataOf(WAKE_AT to due))
            .setInitialDelay((due - now()).coerceAtLeast(0), TimeUnit.SECONDS)
            .setConstraints(Constraints(requiredNetworkType = NetworkType.CONNECTED)).build())

    override suspend fun keepDeliveryWake(due: Long) {
        // Enqueue can fail after returning an Operation. Wait for persistence off the UI thread.
        withContext(Dispatchers.IO) { enqueueWake(due).await() }
    }

    override fun unschedule(sample: Boolean) {
        WorkManager.getInstance(this).cancelUniqueWork(name(sample))
        if (sample && supportsAlerts) scope.launch(Dispatchers.IO) {
            try { AndroidAlertCenter(this@Spoke).withdrawLegacySamples() }
            catch (_: RuntimeException) { /* Retry when connected mail opens again. */ }
        }
    }

    override fun nowMillis() = System.currentTimeMillis()
    override fun elapsedMillis() = SystemClock.elapsedRealtime()
    override fun now() = nowMillis() / 1000
    override fun elapsed() = elapsedMillis() / 1000
}

private const val LOCAL_ALERTS = "follow-up-live"
private const val WAKE_AT = "wakeAt"
private val supportsAlerts get() = BuildConfig.BUILD_TYPE != "probe" && BuildConfig.BUILD_TYPE != "benchmark"

class ReminderWorker(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result {
        if (!supportsAlerts) return Result.success()
        val host = applicationContext as Host
        return try {
            val engine = host.engine(false)
            engine.accountsForStore(false)
            val again = host.alerts(false, engine)?.checkDue(host) == true
            if (again && runAttemptCount < 3) Result.retry() else Result.success()
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { if (runAttemptCount < 3) Result.retry() else Result.failure() }
    }
}

class MailWorker(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result {
        val host = applicationContext as Host
        return try {
            val wakeAt = inputData.getLong(WAKE_AT, 0)
            val again = host.catchUp(inputData.getBoolean("sample", false), wakeAt)
            if (again && (runAttemptCount < 3 || wakeAt > host.now())) Result.retry() else Result.success()
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { if (runAttemptCount < 3) Result.retry() else Result.failure() }
    }
}

/** Problems that waiting does not fix. */
private val NEEDS_PERSON = setOf("unauthorized", "denied", "unregistered", "wrongAccount", "otherAccount", "addressChanged", "appPassword", "serverDenied", "certificate")

/** One background pass over a store. Returns whether trying again soon could help. */
internal suspend fun Host.catchUp(sample: Boolean, wakeAt: Long = 0): Boolean {
    // Old one-time jobs can outlive cancellation of the periodic job. Never redirect them to live mail.
    if (sample) return false
    val engine = engine(false)
    val accounts = engine.accountsForStore(false)
    val alerts = alerts(false, engine)
    return try {
        // Do not queue store maintenance behind a slow visible sync before waking the other mailboxes.
        if (accounts.isNotEmpty() && engine.windows.subscriptionCount.value > 0) wakeWindow(engine, wakeAt)
        else catchUpMail(engine, alerts, wakeAt)
    } finally { alerts?.reconcile() }
}

// A provider pause can outlast every retry of the original job. The engine
// also excludes sends that need confirmation or a new SMTP password.
private suspend fun Host.keepDeliveryWakes(engine: Engine, wakeAt: Long): Boolean {
    val times = engine.deliverySchedule().values
    val now = now()
    // If the wall clock moved back, KEEP cannot replace the worker that is still running.
    // Retry that worker for its own deadline and persist any other future wakes before returning.
    times.filter { it > now && it != wakeAt }.distinct().forEach { keepDeliveryWake(it) }
    return times.any { it <= now || it == wakeAt }
}

private suspend fun Host.wakeWindow(engine: Engine, wakeAt: Long): Boolean {
    engine.windows.emit(Unit)
    // Leaving the window can cancel a send before it reaches the server.
    // Keep the worker's bounded retry until the foreground attempt settles.
    return keepDeliveryWakes(engine, wakeAt) || engine.outbox().any { it.state == "sending" }
}

/** Return the mailboxes to check in parallel, followed by ordinary Inbox checks. */
private suspend fun Host.backgroundOrder(engine: Engine, accounts: List<Account>): Pair<List<Account>, List<Account>> {
    repeat(2) {
        if (accounts.size < 2 || engine.windows.subscriptionCount.value > 0) return emptyList<Account>() to accounts
        // Retry only the local read. A window can take over between attempts.
        val schedule = try { engine.deliverySchedule() }
        catch (_: MailError) {
            currentCoroutineContext().ensureActive()
            return@repeat
        }
        val cutoff = now()
        val (due, ordinary) = accounts.partition { account -> schedule[account.id]?.let { it <= cutoff } == true }
        return due.sortedBy { schedule.getValue(it.id) } to ordinary
    }
    // With no schedule, any mailbox could have a due send. Check each Outbox using the same bounded slots.
    return accounts to emptyList()
}

private suspend fun Host.catchUpMail(engine: Engine, alerts: ReminderAlerts?, wakeAt: Long): Boolean {
    // A previous worker may still be using the other mailbox's sign-in or download slot.
    engine.tickIfIdle()
    var again = !auth.settle(engine, onlyIfIdle = true)
    val accounts = engine.accountsForStore(false)
    suspend fun refresh(account: Account): Boolean {
        try {
            alerts.syncPass(account.id) {
                // Each call sends one message at most, and only a plain sync leaves enough time for large files.
                repeat(engine.outbox(account.id).count { it.state == "queued" && !it.needsSignIn && it.due <= now() }) {
                    auth.refresh(engine, account)
                }
                auth.refresh(engine, account, background = true)
            }
            return false
        }
        catch (e: CancellationException) {
            currentCoroutineContext().ensureActive()
            return true
        }
        catch (e: MailError) { return e.code !in NEEDS_PERSON }
    }

    val (priority, ordinary) = backgroundOrder(engine, accounts)
    val pending = ConcurrentLinkedQueue(priority)
    if (priority.size > 1) {
        // Each free slot takes the next mailbox without waiting for a slow peer.
        val retries = coroutineScope {
            List(RefreshGate.LIMIT) {
                async(start = CoroutineStart.UNDISPATCHED) {
                    var retry = false
                    while (engine.windows.subscriptionCount.value == 0) {
                        val account = pending.poll() ?: break
                        if (refresh(account)) retry = true
                    }
                    retry
                }
            }.awaitAll()
        }
        if (retries.any { it }) again = true
    }
    for (account in pending + ordinary) {
        if (engine.windows.subscriptionCount.value > 0) return wakeWindow(engine, wakeAt) || again
        if (refresh(account)) again = true
    }
    if (!again && engine.accounts().isEmpty()) unschedule(false)
    // A deadline can pass while checking a later mailbox, after its owner's turn has ended.
    else if (keepDeliveryWakes(engine, wakeAt)) again = true
    return again
}
