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
internal data class Settings(
    val sample: Boolean = false, val compact: Boolean = false,
    val left: Swipe = Swipe.Archive, val right: Swipe = Swipe.Read,
)

/** What screens and background work need from the app. Tests supply their own. */
internal interface Host {
    /** Outlives windows, so a save, send or removal that has started still finishes. */
    val scope: CoroutineScope
    val auth: Authorization
    val resolver: ContentResolver
    suspend fun engine(sample: Boolean): Engine
    suspend fun settings(): Settings
    fun save(settings: Settings)
    fun schedule(sample: Boolean, due: Long? = null)
    fun unschedule(sample: Boolean)
    /** Seconds since 1970. */
    fun now(): Long
    /** Seconds on a clock that no one can change. */
    fun elapsed(): Long
}

class Spoke : Application(), Host {
    override val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    override val auth by lazy {
        Authorization(Vault(this, false), mapOf(Provider.gmail to Google(this), Provider.graph to Microsoft(this)), scope)
    }
    override val resolver: ContentResolver get() = contentResolver
    private val opening = Mutex()
    private val stores = mutableMapOf<Boolean, Engine>()

    // Share exactly one engine per store between windows and WorkManager in this process.
    override suspend fun engine(sample: Boolean) = withContext(Dispatchers.IO) {
        opening.withLock {
            stores[sample] ?: run {
                val vault = Vault(this@Spoke, sample)
                val key = try { vault.databaseKey() } catch (_: Exception) { throw MailError("storage") }
                Engine.open(vault.store, key).also { stores[sample] = it }
            }
        }
    }

    private val prefs by lazy { getSharedPreferences("settings", MODE_PRIVATE) }
    override suspend fun settings() = withContext(Dispatchers.IO) {
        fun swipe(key: String, default: Swipe) = Swipe.entries.find { it.name == prefs.getString(key, null) } ?: default
        val standard = Settings()
        Settings(prefs.getBoolean("sample", false), prefs.getBoolean("compact", false),
            swipe("left", standard.left), swipe("right", standard.right))
    }
    override fun save(settings: Settings) = prefs.edit {
        putBoolean("sample", settings.sample); putBoolean("compact", settings.compact)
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
    override fun unschedule(sample: Boolean) { WorkManager.getInstance(this).cancelUniqueWork(name(sample)) }

    override fun now() = System.currentTimeMillis() / 1000
    override fun elapsed() = SystemClock.elapsedRealtime() / 1000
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

/** One background pass over a store. Returns whether trying again soon could help. */
internal suspend fun Host.catchUp(sample: Boolean): Boolean {
    val engine = engine(sample)
    engine.tick()
    if (sample) return false
    var again = !auth.settle(engine)
    for (account in engine.accounts()) {
        try { auth.refresh(engine, account) }
        // Signing in again needs the person. Waiting does not fix it.
        catch (e: MailError) { if (e.code !in setOf("unauthorized", "denied", "unregistered", "wrongAccount")) again = true }
    }
    if (!again && engine.accounts().isEmpty()) unschedule(false)
    return again
}
