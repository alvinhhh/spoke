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
internal data class Health(val problem: String? = null, val status: Status? = null)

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
    private class Turn(var due: Long = 0, var failures: Int = 0, val mail: MutableSet<Long> = mutableSetOf())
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
        health = health + (id to Health(health[id]?.problem, latest))
    }

    fun refresh() {
        if (connected.isEmpty()) return
        refreshing = true; hurry()
    }
    private fun hurry() {
        turns.values.forEach { it.due = 0; it.failures = 0 }
        wake.trySend(Unit)
    }
    /** Brings a mailbox's next sync forward to when its queued mail goes out. */
    fun expect(id: String, at: Long) {
        val turn = turn(id)
        turn.mail += host.elapsed() + (at - host.now()).coerceAtLeast(0) + 1
        if (turn.failures == 0) turn.due = minOf(turn.due, turn.mail.min())
        wake.trySend(Unit)
    }

    suspend fun run() = coroutineScope {
        turns.values.forEach { if (it.failures == 0) it.due = 0 }
        // The network can be back long before a pause after failures ends.
        launch { engine.windows.collect { hurry() } }
        try {
            while (true) {
                for (account in connected) if (turn(account.id).due <= host.elapsed()) {
                    alerts.syncPass(account.id) { pass(account) }
                }
                refreshing = false
                val next = connected.minOfOrNull { turn(it.id).due - host.elapsed() } ?: IDLE
                withTimeoutOrNull(next.coerceIn(1, LONGEST) * 1000) { wake.receive() }
            }
        } finally { refreshing = false }
    }

    private suspend fun pass(account: Account) {
        val started = host.elapsed()
        var problem: String? = null
        var more = false
        try {
            for (page in 1..PAGES) {
                // Mail can go out or a draft can be refused before the rest of the sync fails.
                try { more = host.auth.refresh(engine, account).more } finally { changed() }
                if (!more) break
            }
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) { problem = e.code }
        if (connected.none { it.id == account.id }) return
        val status = try { engine.status(account.id) } catch (_: MailError) { null }
        val turn = turn(account.id)
        turn.failures = if (problem == null) 0 else turn.failures + 1
        val pause = when {
            problem != null -> (IDLE shl (turn.failures - 1).coerceAtMost(4)).coerceAtMost(LONGEST)
            more -> MORE
            else -> IDLE
        }
        turn.due = host.elapsed() + maxOf(pause, (status?.retryAfter ?: 0) - host.now())
        turn.mail.removeAll { it <= started }
        if (problem == null) turn.due = minOf(turn.due, turn.mail.minOrNull() ?: turn.due)
        health = health + (account.id to Health(problem ?: status?.outgoingError, status))
    }
}
