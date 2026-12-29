package org.spoke.mail

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** What the last sync of a mailbox left to show. [problem] is an error code. */
internal data class Health(val problem: String? = null, val status: Status? = null, val incomplete: Boolean = false)

/**
 * Keeps connected mailboxes current while a window is visible. WorkManager covers the rest of the time.
 * [changed] runs after every part of a sync, because a sync also sends mail and uploads drafts.
 */
internal class Sync(
    private val host: Host, private val engine: Engine,
    private val accounts: () -> List<Account>, private val alerts: ReminderAlerts? = null, private val changed: () -> Unit,
) {
    companion object {
        const val IDLE = 60L
        const val MORE = 5L
        const val LONGEST = 300L
        const val PAGES = 3
    }
    /** [mail] holds the times at which queued mail goes out. */
    private class Turn {
        var due = 0L
        var blockedUntil = 0L
        var requested = false
        var failures = 0
        val mail = mutableSetOf<Long>()
        // A manual refresh or a delivery deadline can shorten local backoff only.
        val next get() = maxOf(due, blockedUntil)
    }
    private val turns = mutableMapOf<String, Turn>()
    private val wake = Channel<Unit>(Channel.CONFLATED)
    private fun turn(id: String) = turns.getOrPut(id) { Turn() }
    private val connected get() = accounts().filterNot { it.sample }

    /** Only true for a refresh that a person asked for. Routine syncs stay quiet. */
    var refreshing by mutableStateOf(false); private set
    var health by mutableStateOf(emptyMap<String, Health>()); private set

    suspend fun reread(id: String) {
        val latest = engine.status(id)
        if (connected.none { it.id == id }) return
        health = health + (id to (health[id] ?: Health()).copy(status = latest))
    }

    fun refresh() {
        if (connected.isEmpty()) return
        refreshing = true; hurry()
    }
    private fun hurry() {
        turns.values.forEach { it.requested = true; it.due = 0; it.failures = 0 }
        wake.trySend(Unit)
    }
    /** Brings a mailbox's next sync forward to when its queued mail goes out. */
    fun expect(id: String, at: Long) {
        val turn = turn(id)
        turn.mail += host.elapsed() + (at - host.now()).coerceAtLeast(0) + 1
        if (turn.failures == 0) turn.due = minOf(turn.due, turn.mail.min())
        wake.trySend(Unit)
    }

    private class Sweep(val saved: Map<String, Long>) {
        val reserved = mutableSetOf<String>()
    }

    // On startup we can reach the second page of one mailbox before we've
    // checked the others. Read their saved deadlines in one call.
    private suspend fun savedDeadlines(): Map<String, Long> {
        val active = connected
        if (active.size < 2 || active.all { it.id in health }) return emptyMap()
        return try { engine.deliverySchedule() } catch (_: MailError) { emptyMap() }
    }

    suspend fun run() = coroutineScope {
        turns.values.forEach { if (it.failures == 0) it.due = 0 }
        // The network can be back long before a pause after failures ends.
        launch { engine.windows.collect { hurry() } }
        try {
            while (true) {
                // Reserve active passes and give each mailbox at most one priority turn per sweep.
                val sweep = Sweep(savedDeadlines())
                for (account in connected) {
                    if (account.id in sweep.reserved || turn(account.id).next > host.elapsed()) continue
                    deliverDue(sweep)
                    if (account.id in sweep.reserved || connected.none { it.id == account.id }) continue
                    sweep.reserved += account.id
                    alerts.syncPass(account.id) { pass(account, sweep) }
                    sweep.reserved -= account.id
                }
                refreshing = false
                val next = connected.minOfOrNull { turn(it.id).next - host.elapsed() } ?: IDLE
                withTimeoutOrNull(next.coerceIn(1, LONGEST) * 1000) { wake.receive() }
            }
        } finally { refreshing = false }
    }

    private suspend fun deliverDue(sweep: Sweep) {
        while (true) {
            val now = host.elapsed()
            val wall = host.now()
            val account = connected.firstOrNull {
                val turn = turn(it.id)
                val nextSend = if (it.id in health) health[it.id]?.status?.nextSendAt else sweep.saved[it.id]
                it.id !in sweep.reserved && turn.next <= now &&
                    (turn.mail.any { deadline -> deadline <= now } || (nextSend != null && nextSend <= wall))
            } ?: return
            sweep.reserved += account.id
            alerts.syncPass(account.id) { pass(account, sweep) }
        }
    }

    private suspend fun pass(account: Account, sweep: Sweep) {
        val turn = turn(account.id)
        turn.requested = false
        val started = host.elapsed()
        var problem: String? = null
        var result: SyncResult? = null
        for (page in 1..PAGES) {
            if (page > 1) {
                deliverDue(sweep)
                if (connected.none { it.id == account.id }) return
            }
            try {
                // Mail can go out or a draft can be refused before the rest of the sync fails.
                val part = try { host.auth.refresh(engine, account) } finally { changed() }
                result = part
                if (!part.more) break
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { problem = e.code; break }
        }
        if (connected.none { it.id == account.id }) return
        val status = try { engine.status(account.id) } catch (_: MailError) { null }
        if (connected.none { it.id == account.id }) return
        turn.failures = if (problem == null || turn.requested) 0 else turn.failures + 1
        val now = host.elapsed()
        val wall = host.now()
        val retry = ((status?.retryAfter ?: 0) - wall).coerceAtLeast(0)
        val resumeAt = result?.resumeAt
        val pause = when {
            // A reconnect may have arrived while the previous pull was in flight.
            turn.requested -> 0L
            // Combine a send just after expiry with the retry, but don't wait for a distant send.
            problem == "rateLimited" && retry > 0 -> {
                val send = (status?.nextSendAt ?: wall) - wall
                if (send - retry in 1L..MORE) send else retry
            }
            problem != null -> (IDLE shl (turn.failures - 1).coerceAtMost(4)).coerceAtMost(LONGEST)
            // The local read budget only changes the next routine pull. Sends can still wake it.
            resumeAt != null -> (resumeAt - wall).coerceAtLeast(1)
            result?.more == true -> MORE
            else -> IDLE
        }
        turn.blockedUntil = now + retry
        turn.due = now + pause
        turn.mail.removeAll { it <= started }
        // The store accounts for provider pauses even on the first pass after
        // restart. Only successful pulls may accelerate a message already due.
        status?.nextSendAt?.let { due ->
            if (problem == null || (problem == "rateLimited" && due > wall)) {
                val wait = if (due <= wall) MORE else due - wall
                turn.due = minOf(turn.due, now + wait)
            }
        }
        if (problem == null) turn.due = minOf(turn.due, turn.mail.minOrNull() ?: turn.due)
        val incomplete = result?.incomplete ?: (health[account.id]?.incomplete == true)
        health = health + (account.id to Health(problem ?: status?.outgoingError, status, incomplete))
    }
}
