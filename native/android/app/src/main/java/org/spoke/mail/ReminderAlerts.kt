package org.spoke.mail

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable

private val opaque = Regex("[0-9a-f]{32}")

@Serializable
internal data class AlertMailbox(
    val accountId: String, val enabled: Boolean, val id: String?, val revision: String?, val notify: Boolean,
)

@Serializable
internal data class AlertList(val mailboxes: List<AlertMailbox>) {
    // Never infer that alerts disappeared from a partial or malformed result.
    fun validated(): List<AlertMailbox> {
        val accounts = mutableSetOf<String>()
        val ids = mutableSetOf<String>()
        for (row in mailboxes) {
            require(row.accountId.isNotBlank() && accounts.add(row.accountId))
            if (row.id == null) require(row.revision == null && !row.notify)
            else require(row.enabled && row.id.matches(opaque) && ids.add(row.id) && row.revision?.matches(opaque) == true)
        }
        return mailboxes
    }
}

internal enum class AlertAccess { Checking, Ready, Permission, Blocked, ChannelBlocked, Unavailable }

internal interface AlertCenter {
    fun access(): AlertAccess
    fun active(): Set<String>
    fun withdraw(tag: String)
    fun post(tag: String): Boolean
}

private const val SAMPLE_PREFIX = "spoke.follow-up.sample."
private const val LIVE_PREFIX = "spoke.follow-up.live."
private fun String.ownedBy(prefix: String) = startsWith(prefix) && removePrefix(prefix).matches(opaque)

/** Serialize closing sample mail with any post already in progress, including from a late worker. */
internal class SampleAlerts(private val center: AlertCenter, private val selected: () -> Boolean) : AlertCenter by center {
    @Synchronized override fun post(tag: String) = selected() && center.post(tag)

    @Synchronized fun clearIfClosed() {
        if (!selected()) {
            for (tag in center.active()) if (tag.ownedBy(SAMPLE_PREFIX)) center.withdraw(tag)
        }
    }
}

/** Observe normal syncs only. Starting an extra provider sync here could also send queued mail. */
internal class AlertSync(private val online: () -> Boolean, private val elapsed: () -> Long) {
    private class Attempt(val finished: Long?)
    private val attempts = mutableMapOf<String, Attempt>()
    private val running = mutableMapOf<String, Int>()

    @Synchronized fun begin(id: String) {
        running[id] = (running[id] ?: 0) + 1
    }

    /** Even a cancelled pass invalidates older reads, but it cannot erase another pass's result. */
    @Synchronized fun end(id: String, cancelled: Boolean): Boolean {
        val remaining = running.getValue(id) - 1
        if (remaining == 0) running.remove(id) else running[id] = remaining
        attempts[id] = Attempt(if (cancelled) attempts[id]?.finished else elapsed())
        return remaining == 0
    }

    class Eligibility(val stable: (String) -> Boolean, private val recentOrOffline: (String) -> Boolean) {
        operator fun invoke(id: String) = recentOrOffline(id) && stable(id)
    }

    /** Snapshot before listing. A pass that finishes during a read must use a new list. */
    fun eligibility(): Eligibility {
        val recent = synchronized(this) {
            val now = elapsed()
            attempts.entries.removeAll { (_, attempt) -> attempt.finished == null || now - attempt.finished > Sync.IDLE }
            attempts.toMap()
        }
        val connected by lazy { online() }
        return Eligibility(
            stable = { id -> synchronized(this) { id !in running && recent[id] === attempts[id] } },
            recentOrOffline = { id -> recent[id]?.finished != null || !connected },
        )
    }
}

internal suspend fun <T> ReminderAlerts?.syncPass(id: String, block: suspend () -> T): T {
    val observer = this?.sync ?: return block()
    observer.begin(id)
    var cancelled = false
    try { return block() }
    catch (e: CancellationException) { cancelled = true; throw e }
    finally {
        if (observer.end(id, cancelled)) refresh()
    }
}

internal fun Context.onlineForAlerts(): Boolean {
    val connectivity = getSystemService(ConnectivityManager::class.java) ?: return false
    val network = connectivity.activeNetwork ?: return false
    return connectivity.getNetworkCapabilities(network)?.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED) == true
}

internal data class AlertSettings(
    val enabled: Map<String, Boolean> = emptyMap(),
    val access: AlertAccess = AlertAccess.Checking,
    val failed: Boolean = false,
)

/** One instance per open store, shared by all windows and workers. Never opens a store. */
internal class ReminderAlerts(
    private val engine: Engine, sample: Boolean, private val center: AlertCenter,
    scope: CoroutineScope, private val io: CoroutineDispatcher = Dispatchers.IO,
    val sync: AlertSync? = null,
    private val periodic: (Boolean) -> Unit = {},
) {
    private val prefix = if (sample) SAMPLE_PREFIX else LIVE_PREFIX
    private val updates = Channel<Unit>(Channel.CONFLATED)
    private val lock = Mutex()
    private val current = MutableStateFlow(AlertSettings())
    val settings = current.asStateFlow()
    // Retry a failed acknowledgement without alerting again.
    private val accepted = mutableSetOf<String>()
    private var scheduled: Boolean? = null

    init { scope.launch(io) { for (update in updates) reconcile() } }

    fun refresh() { updates.trySend(Unit) }

    suspend fun reconcile() = withContext(io) { lock.withLock { refreshLocked() } }

    /** Recheck the account and OS permission after a permission dialog or window change. */
    suspend fun set(accountId: String, enabled: Boolean): Boolean = withContext(io) {
        lock.withLock {
            val saved = attempt {
                val row = engine.alertList().validated().single { it.accountId == accountId }
                if (enabled && center.access() != AlertAccess.Ready) return@attempt false
                if (row.enabled != enabled) engine.setAlerts(accountId, enabled)
                true
            }
            refreshLocked()
            saved == true
        }
    }

    private suspend fun refreshLocked() {
        // A reply, dismissal or account removal can race a post. Reread once if the list is stale.
        repeat(2) {
            val eligible = sync?.eligibility()
            val rows = attempt { engine.alertList().validated() }
            if (rows == null) {
                current.value = current.value.copy(failed = true)
                return
            }
            val enabled = rows.associate { it.accountId to it.enabled }
            val any = enabled.containsValue(true)
            val access = attempt { center.access() } ?: AlertAccess.Unavailable
            val live = rows.mapNotNullTo(mutableSetOf()) { it.id?.let { id -> prefix + id } }
            accepted.retainAll(live)
            val active = attempt { center.active() }
            var failed = active == null
            for (tag in active.orEmpty()) {
                if (tag.ownedBy(prefix) && tag !in live) {
                    if (attempt { center.withdraw(tag) } == null) failed = true
                }
            }
            var stale = false
            for (row in rows) {
                val id = row.id ?: continue
                val revision = row.revision ?: continue
                val tag = prefix + id
                if (!row.notify) { accepted.remove(tag); continue }
                // New work rotates the ID. A shrinking group keeps its ID even when its revision changes.
                if (active == null) continue
                val needsPost = tag !in active && tag !in accepted
                if (needsPost) {
                    if (access != AlertAccess.Ready) continue
                    if (eligible != null && attempt { eligible(row.accountId) } != true) continue
                    if (attempt { center.post(tag) } != true) { failed = true; continue }
                }
                // This also covers an active notification recovered on process restart.
                accepted += tag
                if (eligible != null && !eligible.stable(row.accountId)) {
                    if (needsPost) stale = true
                    continue
                }
                try { engine.acknowledgeAlert(row.accountId, id, revision) }
                catch (e: CancellationException) { throw e }
                catch (e: Exception) {
                    if (e is MailError && (e.code == "conflict" || e.code == "unavailable")) stale = true
                    failed = true
                }
            }
            // Cancelling the last periodic job can also cancel the worker doing this cleanup.
            if (any != scheduled) {
                if (attempt { periodic(any) } != null) scheduled = any else failed = true
            }
            current.value = AlertSettings(enabled, access, failed)
            if (!stale) return
        }
    }

    private inline fun <T> attempt(block: () -> T): T? = try { block() }
    catch (e: CancellationException) { throw e }
    catch (_: Exception) { null }
}

internal const val FOLLOW_UP_CHANNEL = "spoke.follow-up"
private const val FOLLOW_UP_ID = 1

internal class AndroidAlertCenter(private val app: Context) : AlertCenter {
    private val manager get() = requireNotNull(app.getSystemService(NotificationManager::class.java))

    override fun access(): AlertAccess = when {
        Build.VERSION.SDK_INT >= 33 && app.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED -> AlertAccess.Permission
        !manager.areNotificationsEnabled() -> AlertAccess.Blocked
        manager.getNotificationChannel(FOLLOW_UP_CHANNEL)?.importance == NotificationManager.IMPORTANCE_NONE ->
            AlertAccess.ChannelBlocked
        else -> AlertAccess.Ready
    }

    override fun active(): Set<String> = manager.activeNotifications.mapNotNullTo(mutableSetOf()) { item ->
        item.tag?.takeIf { item.id == FOLLOW_UP_ID && item.notification.channelId == FOLLOW_UP_CHANNEL }
    }

    override fun withdraw(tag: String) = manager.cancel(tag, FOLLOW_UP_ID)

    override fun post(tag: String): Boolean {
        if (access() != AlertAccess.Ready) return false
        manager.createNotificationChannel(NotificationChannel(FOLLOW_UP_CHANNEL, "Follow-up alerts",
            NotificationManager.IMPORTANCE_DEFAULT))
        if (access() != AlertAccess.Ready) return false
        val open = Intent.makeMainActivity(ComponentName(app, MainActivity::class.java))
        val notification = Notification.Builder(app, FOLLOW_UP_CHANNEL)
            .setSmallIcon(R.drawable.ic_follow_up)
            .setContentTitle("Follow-up due")
            .setContentText("Open Reminders to review.")
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setLocalOnly(true)
            .setAutoCancel(true)
            .setContentIntent(PendingIntent.getActivity(app, 0, open, PendingIntent.FLAG_IMMUTABLE))
            .build()
        // Permission can be revoked between checking the channel and calling Android.
        try { manager.notify(tag, FOLLOW_UP_ID, notification) }
        catch (_: SecurityException) { return false }
        return true
    }
}
