package org.spoke.mail

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.text.NumberFormat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withTimeoutOrNull

/** Refresh different mailboxes together. Changes to sign-ins or the whole store need both slots. */
internal class RefreshGate(private val barrier: Mutex = Mutex()) {
    companion object { const val LIMIT = 2 }
    private val slots = Semaphore(LIMIT)
    private class MailboxLock(val mutex: Mutex = Mutex(), var users: Int = 0)
    private val accounts = mutableMapOf<String, MailboxLock>()

    /** Optional maintenance must not reserve a slot while waiting for an active mailbox. */
    suspend fun <T> ifIdle(action: suspend () -> T): T? {
        if (!barrier.tryLock()) return null
        return try {
            if (slots.availablePermits == LIMIT) action() else null
        } finally { barrier.unlock() }
    }

    suspend fun <T> withLock(id: String? = null, action: suspend () -> T): T {
        if (id == null) return barrier.withLock {
            slots.withPermit { slots.withPermit { action() } }
        }
        // A second window or worker waiting on this mailbox must not occupy the other slot.
        val mailbox = synchronized(accounts) { accounts.getOrPut(id) { MailboxLock() }.also { it.users++ } }
        try {
            return mailbox.mutex.withLock {
                barrier.withLock { slots.acquire() }
                try { action() } finally { slots.release() }
            }
        } finally {
            synchronized(accounts) { if (--mailbox.users == 0) accounts.remove(id) }
        }
    }
}

/** A send can fail even when the Inbox is current. */
internal data class Health(val refreshProblem: String? = null, val status: Status? = null, val incomplete: Boolean = false) {
    val problem get() = refreshProblem ?: status?.outgoingError
}

// Only the older listing is waiting. Mailbox scheduling still uses retryAfter.
private fun Status.historyDeadline(now: Long) = historyRetryAfter?.takeIf {
    historyStalled && it in 1L..253_402_300_799L && it - 86_400 <= now
}

internal fun Status.nextFolderCheck(now: Long) = historyDeadline(now)?.takeIf { it > now }

// A timed hold, even one that has just elapsed, is not a failed folder.
internal fun Status.hasFolderFailure(now: Long) = historyStalled && historyDeadline(now) == null

private fun Status.folderNote(now: Long, clock: Clock): String? {
    if (!historyStalled) return null
    val until = historyDeadline(now) ?: return "Some folders couldn’t update"
    if (until <= now || (retryAfter ?: 0) > now) return null
    val title = when {
        folderListPaused -> "Folder list paused until"
        historyPending -> "Some folders paused until"
        else -> "Older mail paused until"
    }
    return "$title ${clock.sent(until, now)}"
}

internal fun Status.historyResumeDeadline(now: Long) = historyResumeAt?.takeIf {
    historyPending && (retryAfter ?: 0) <= now && it in 1L..253_402_300_799L && it > now && it - 60 <= now
}

/** Missing individual messages do not mean a mailbox is importing history. */
internal fun Status.historyNote(now: Long, clock: Clock): String? {
    val stalled = folderNote(now, clock)
    if (!historyPending && (!historyStalled || folderListPaused || stalled != null)) return stalled
    val title = if (rechecking) "Mail recheck" else "Older mail"
    val resume = historyResumeDeadline(now)
    val pending = when {
        (retryAfter ?: 0) > now -> "$title paused"
        resume != null -> "$title resumes after ${clock.timeWithSeconds(resume)}"
        else -> "$title pending"
    }
    return listOfNotNull(pending, historyCount(), stalled).joinToString(" · ")
}

private val Status.rechecking get() = (historyChecked ?: -1) >= 0

// Both account settings and the switcher read the saved status without a provider.
private fun Status.forAccount(account: Account) =
    if (historyTotal != null && account.provider != Provider.gmail) copy(historyTotal = null) else this

private fun Status.gmailTotal(): Long? {
    val count = historyChecked ?: historyMessages ?: return null
    return historyTotal?.takeIf { historyPending && it > 0 && count >= 0 && count <= it }
}

private fun Status.historyCount(compact: Boolean = false): String? {
    if (!historyPending) return null
    val count = (if (rechecking) historyChecked else historyMessages)?.takeIf { it >= 0 } ?: return null
    val numbers = NumberFormat.getIntegerInstance()
    val detail = if (rechecking) "checked" else "on device"
    val total = gmailTotal()?.takeIf { it > count }
    val unit = if (count == 1L) "message" else "messages"
    val formatted = numbers.format(count)
    val label = if (compact && total != null) "$formatted $detail" else "$formatted $unit $detail"
    return if (total == null) label else "$label · ${numbers.format(total)} in Gmail"
}

// A provider failure can affect just one mailbox. Avoid repeating the
// recovery card, or describing a sign-in problem as a network outage.
internal fun offlineNotice(accounts: List<Account>, scope: String?, health: Map<String, Health>, page: Page?,
                           recovery: Account?): String? {
    val visible = accounts.filter { scope == null || scope == it.id }
    val offline = visible.filter { account ->
        account != recovery && when (health[account.id]?.problem) {
            "offline" -> true
            null -> page != null && (page.offline || account.id in page.offlineAccounts)
            else -> false
        }
    }
    return when {
        offline.isEmpty() -> null
        offline.size == visible.size -> "Offline. Showing mail saved on this device."
        offline.size == 1 -> "${offline.first().email} · Showing cached mail"
        else -> "Showing cached mail for ${offline.size} accounts"
    }
}

// A missing or invalid count makes only its own total unknown.
private inline fun historySum(group: List<Pair<Account, Status>>, value: (Status) -> Long?): Long? {
    if (group.isEmpty()) return null
    var total = 0L
    for ((_, status) in group) {
        val count = value(status) ?: return null
        if (count < 0 || count > Long.MAX_VALUE - total) return null
        total += count
    }
    return total
}

private fun historyProgress(mailboxes: List<Pair<Account, Status>>, targets: List<Pair<Account, Status>>): String? {
    val active = mailboxes.filter { it.second.historyPending }
    if (active.isEmpty()) return null
    val checks = active.filter { it.second.historyChecked != null }
    val checked = historySum(checks) { it.historyChecked }
    // Rechecking mail does not remove it from the device. In mixed mode
    // count all saved messages separately from the number verified so far.
    val saved = if (checks.size == active.size) null else historySum(active) { it.historyMessages }
    if (checked == null && saved == null) return null
    val counted = if (saved == null) checks else active
    val detail = if (active.size == 1) {
        active.single().second.historyCount(compact = true) ?: return null
    } else {
        val numbers = NumberFormat.getIntegerInstance()
        // A partial sum or a mix of checks and downloads has no comparable total.
        val total = if (checks.isEmpty() || checks.size == active.size) historySum(active) { it.gmailTotal() } else null
        listOfNotNull(
            checked?.let { "${numbers.format(it)} checked" },
            saved?.let { "${numbers.format(it)} on device" },
            total?.takeIf { it != (checked ?: saved) }?.let { "${numbers.format(it)} in Gmail" },
        ).joinToString(" · ")
    }
    // A folder warning can name a different account, or only part of the import.
    return when {
        counted == targets -> detail
        counted.size == 1 -> "${counted.single().first.email} · $detail"
        counted.none { it in targets } -> "${NumberFormat.getIntegerInstance().format(counted.size)} other accounts · $detail"
        else -> "${NumberFormat.getIntegerInstance().format(counted.size)} accounts · $detail"
    }
}

internal fun Health.historyStatus(now: Long): Status? = status?.takeIf {
    val walkEnded = it.folderListPaused && it.historyDeadline(now)?.let { at -> at <= now } == true
    refreshProblem == null && (it.retryAfter ?: 0) <= now && (it.historyPending || it.historyStalled && !walkEnded)
}

// Keep the caption stable as each new page changes the progress description.
internal fun historyNotice(accounts: List<Account>, scope: String?, health: Map<String, Health>, now: Long, clock: Clock,
                           offlineAccounts: Set<String> = emptySet()): MailNote? {
    val visible = accounts.filter { !it.sample && (scope == null || scope == it.id) }
    val progress = visible.mapNotNull { account ->
        if (account.id in offlineAccounts) return@mapNotNull null
        val status = health[account.id]?.historyStatus(now) ?: return@mapNotNull null
        account to status.forAccount(account)
    }
    if (progress.isEmpty()) return null
    val issues = progress.filter { it.second.hasFolderFailure(now) }
    val paused = progress.filter { (it.second.historyDeadline(now) ?: 0) > now }
    val targets = issues.ifEmpty { paused.ifEmpty { progress } }
    val ids = targets.map { it.first.id }
    val detail = historyProgress(progress, targets)
    if (targets.size == 1) {
        val (account, status) = targets.first()
        val warning = status.folderNote(now, clock)
        val title = warning ?: if (status.rechecking) "Mail recheck" else "Older mail"
        val caption = if (visible.size == 1) title else "${account.email} · $title"
        return MailNote(caption, historyAccounts = ids, progress = detail)
    }
    val checking = targets.count { it.second.rechecking }
    val title = when {
        issues.isNotEmpty() -> "Folder sync issues"
        paused.isNotEmpty() -> "Folders paused"
        checking == targets.size -> "Mail recheck"
        checking > 0 -> "Mail history"
        else -> "Older mail"
    }
    return MailNote("$title in ${targets.size} accounts", historyAccounts = ids, progress = detail)
}

internal data class MailNote(val text: String, val historyAccounts: List<String> = emptyList(), val progress: String? = null)

// Old engines and saved pages can report an incomplete list without an
// account status. Once we know the cause, never turn a single missing body
// or a separately displayed refresh error into a perpetual import notice.
internal fun incompleteMailNote(accounts: List<Account>, scope: String?, health: Map<String, Health>, now: Long, clock: Clock,
                                offlineAccounts: Set<String> = emptySet()): MailNote? {
    historyNotice(accounts, scope, health, now, clock, offlineAccounts)?.let { return it }
    if (offlineAccounts.isNotEmpty()) return null
    val visible = accounts.filter { scope == null || scope == it.id }
    return if (visible.any { account ->
        val state = health[account.id]
        account.sample || state?.status == null && state?.refreshProblem == null
    }) MailNote("Some mail has not been downloaded yet.") else null
}

/**
 * Keeps connected mailboxes current while a window is visible. WorkManager covers the rest of the time.
 * [changed] runs after every part of a sync, because a sync also sends mail and uploads drafts.
 */
internal class Sync(
    private val host: Host, private val engine: Engine,
    private val accounts: () -> List<Account>, private val alerts: ReminderAlerts? = null,
    private val showingAccounts: () -> Boolean = { false }, private val changed: () -> Unit,
) {
    companion object {
        const val IDLE = 60L
        private const val OUTLOOK = 15L
        private const val OFFLINE_RECHECK = 10L
        const val MORE = 5L
        const val LONGEST = 300L
        const val PAGES = 3
        private val connectionFailures = setOf("offline", "cancelled")
    }
    private class InboxCheck(val login: Account, val retryOnReconnect: Boolean)

    /** [mail] holds the times at which queued mail goes out. */
    private class Turn {
        var due = 0L
        var blockedUntil = 0L
        var readAfter = 0L
        var lastCheck: Long? = null
        var checksStarted = 0L
        var successfulCheck by mutableStateOf(0L)
        // The early offline check must not move an existing ordinary retry later.
        var regularRetryAt: Long? = null
        var requested = false
        var renewed = false
        var inboxFirst: InboxCheck? = null
        val pendingCheck get() = renewed || inboxFirst != null
        var interruptedInbox: Account? = null
        var checkingInbox = false
        var reconnected = false
        var failures = 0
        val mail = mutableSetOf<Long>()
        var mailVersion = 0L
        // A manual refresh or a delivery deadline can shorten local backoff only.
        val next get() = maxOf(due, blockedUntil)
        val readsAllowedAt get() = maxOf(blockedUntil, readAfter)
    }
    private val turns = mutableMapOf<String, Turn>()
    private val wake = Channel<Unit>(Channel.CONFLATED)
    private var online: Boolean? = null
    private fun turn(id: String) = turns.getOrPut(id) { Turn() }
    private val connected get() = accounts().filterNot { it.sample }

    /** Only true for a refresh that a person asked for. Routine syncs stay quiet. */
    var refreshing by mutableStateOf(false); private set
    var refreshingAccounts by mutableStateOf(emptySet<String>()); private set
    // Cached Inbox counts are not confirmation from this visit. Routine polls stay quiet.
    var checkingOnOpen by mutableStateOf(emptySet<String>()); private set
    var health by mutableStateOf(emptyMap<String, Health>()); private set

    suspend fun reread(id: String) {
        val latest = engine.status(id)
        val account = connected.firstOrNull { it.id == id } ?: return
        applyStatus(account, latest)
    }

    /** The chooser can open before the first refresh finishes. A late read must not replace its result. */
    suspend fun readMissingStatus(account: Account) {
        fun needed() = health[account.id]?.status == null && connected.any { it === account }
        if (!needed()) return
        val latest = engine.status(account.id)
        if (needed()) applyStatus(account, latest)
    }

    private fun applyStatus(account: Account, latest: Status) {
        val previous = health[account.id] ?: Health()
        health = health + (account.id to previous.copy(status = latest.forAccount(account)))
    }

    private fun requestInbox(account: Account, retryOnReconnect: Boolean = true) {
        if (account.provider != Provider.graph) return
        val turn = turn(account.id)
        if (turn.readsAllowedAt <= host.elapsed() && (retryOnReconnect || turn.inboxFirst == null))
            turn.inboxFirst = InboxCheck(account, retryOnReconnect)
    }

    fun refresh(filter: String? = null, manual: Boolean = true) {
        val active = connected
        if (active.isEmpty()) return
        if (manual) active.forEach { if (filter == null || filter == it.id) requestInbox(it) }
        refreshing = true; hurry(manual = manual)
    }
    fun canRefresh(account: Account, manual: Boolean = true): Boolean {
        if (account.sample || account !in accounts() || (manual && account.id in refreshingAccounts)) return false
        val turn = turns[account.id] ?: return true
        return turn.readsAllowedAt <= host.elapsed()
    }

    // A check already underway when a reader request failed cannot confirm recovery.
    fun afterNextCheck(account: Account): () -> Boolean {
        val turn = turn(account.id)
        val failedAfter = turn.checksStarted
        return {
            turn.successfulCheck > failedAfter && accounts().any { it === account } &&
                (health[account.id]?.status?.retryAfter ?: 0L) <= host.now() &&
                turn.readsAllowedAt <= host.elapsed()
        }
    }
    /** An account tap joins its current pass or moves just that mailbox ahead of local backoff. */
    fun refreshAccount(account: Account, manual: Boolean = true) {
        if (!canRefresh(account, manual)) return
        refreshingAccounts += account.id
        val turn = turn(account.id)
        // A page started before sign-in cannot confirm the renewed credentials.
        if (!manual) turn.renewed = true
        else if (!turn.checkingInbox) requestInbox(account)
        turn.due = 0
        turn.failures = 0
        wake.trySend(Unit)
    }
    private fun checkOnReturn(id: String, turn: Turn, now: Long): Boolean {
        val offline = health[id]?.refreshProblem == "offline"
        if (turn.readsAllowedAt > now || turn.failures != 0 && !offline) return false
        if (offline && turn.regularRetryAt == null && turn.due > now) turn.regularRetryAt = turn.due
        turn.due = 0
        return true
    }

    /** A paused Activity can resume without ever leaving STARTED. Avoid two pulls at launch. */
    fun resume() {
        val now = host.elapsed()
        var ready = false
        for ((id, turn) in turns) {
            val last = turn.lastCheck ?: continue
            if (now - last >= MORE && turn.due > now && checkOnReturn(id, turn, now)) {
                checkingOnOpen += id
                ready = true
            }
        }
        if (ready) wake.trySend(Unit)
    }
    private fun hurry(reconnected: Boolean = false, manual: Boolean = false) {
        for ((id, turn) in turns) {
            if (manual && turn.readsAllowedAt > host.elapsed()) continue
            if (reconnected) {
                // An in-flight attempt may still be showing the previous attempt's error.
                turn.reconnected = true
                if (turn.readAfter > host.elapsed() ||
                    turn.failures != 0 && health[id]?.refreshProblem !in connectionFailures) continue
            } else if (!manual || turn.inboxFirst == null) turn.requested = true
            turn.due = 0; turn.failures = 0
        }
        wake.trySend(Unit)
    }
    /** Brings a mailbox's next sync forward to when its queued mail goes out. */
    fun expect(id: String, at: Long) {
        val turn = turn(id)
        turn.mailVersion++
        turn.mail += host.elapsed() + (at - host.now()).coerceAtLeast(0) + 1
        if (turn.failures == 0) turn.due = minOf(turn.due, turn.mail.min())
        wake.trySend(Unit)
    }

    // On startup we can reach the second page of one mailbox before we've
    // checked the others. Read their saved deadlines in one call.
    private suspend fun savedDeadlines(): Map<String, Long> {
        val active = connected
        if (active.size < 2 || active.all { it.id in health }) return emptyMap()
        return try { engine.deliverySchedule() } catch (_: MailError) { emptyMap() }
    }

    private inner class Window(val saved: Map<String, Long>) {
        val running = mutableSetOf<String>()
        var occupied = 0

        fun earliestDelivery(ready: List<Account>): Account? {
            // Compare the time left on each clock. Stored deadlines use wall time, local wakes use elapsed time.
            val wall = host.now()
            val elapsed = host.elapsed()
            fun remaining(account: Account): Long {
                val id = account.id
                val send = if (id in health) health[id]?.status?.nextSendAt else saved[id]
                return minOf(send?.minus(wall) ?: Long.MAX_VALUE,
                    turn(id).mail.minOrNull()?.minus(elapsed) ?: Long.MAX_VALUE)
            }
            return ready.minByOrNull(::remaining)?.takeIf { remaining(it) <= 0 }
        }

        suspend fun refresh(account: Account) {
            running += account.id
            try { alerts.syncPass(account.id) { pass(account, this) } }
            finally {
                running -= account.id
                if (account.id in checkingOnOpen) checkingOnOpen -= account.id
                if (account.id in refreshingAccounts && !turn(account.id).pendingCheck) refreshingAccounts -= account.id
            }
        }
    }

    suspend fun run(preferred: () -> String? = { null }) = coroutineScope {
        val opened = host.elapsed()
        if (engine.claimLaunchRefresh()) connected.forEach { requestInbox(it) }
        for ((id, turn) in turns) checkOnReturn(id, turn, opened)
        checkingOnOpen = connected.filter { (turns[it.id]?.next ?: 0L) <= opened }.mapTo(mutableSetOf()) { it.id }
        launch(start = CoroutineStart.UNDISPATCHED) { engine.windows.collect { hurry() } }
        launch {
            host.networkAvailable.collect { available ->
                if (available && online == false) hurry(reconnected = true)
                online = available
            }
        }
        try {
            val window = Window(savedDeadlines())
            while (true) {
                currentCoroutineContext().ensureActive()
                // Never wait for a whole batch. A second mailbox can become due again while
                // the first is still signing in or downloading a page.
                if (window.occupied == RefreshGate.LIMIT) {
                    wake.receive()
                    continue
                }
                val now = host.elapsed()
                val waiting = connected.filter { it.id !in window.running }
                val ready = waiting.filter { turn(it.id).next <= now }
                val first = preferred()
                // Start with the selection on open or manual refresh. For subsequent pages,
                // the oldest deadline wins so another import cannot starve a later mailbox.
                val account = window.earliestDelivery(ready)
                    ?: ready.firstOrNull { it.id == first && turn(it.id).due == 0L }
                    ?: ready.minByOrNull { turn(it.id).next }
                if (account != null) {
                    launch(start = CoroutineStart.UNDISPATCHED) {
                        window.occupied++
                        try { window.refresh(account) }
                        finally {
                            window.occupied--
                            wake.trySend(Unit)
                        }
                    }
                    continue
                }
                if (window.occupied == 0) refreshing = false
                val next = waiting.minOfOrNull { turn(it.id).next - now } ?: IDLE
                withTimeoutOrNull(next.coerceIn(1, LONGEST) * 1000) { wake.receive() }
            }
        } finally {
            turns.values.forEach { it.inboxFirst = null }
            refreshing = false
            refreshingAccounts = emptySet()
            checkingOnOpen = emptySet()
        }
    }

    private suspend fun pass(account: Account, window: Window) {
        val turn = turn(account.id)
        // Launch and manual checks can use the existing reconnect retry once.
        if (turn.interruptedInbox === account && turn.reconnected && online == true)
            requestInbox(account, retryOnReconnect = false)
        turn.interruptedInbox = null
        // A provider hold can predate launch or come from another window during a disconnect.
        if (turn.inboxFirst?.login === account || turn.regularRetryAt != null ||
            health[account.id]?.refreshProblem == "offline") {
            val saved = try { engine.status(account.id) } catch (_: MailError) { null }
            if (connected.none { it === account }) {
                turn.inboxFirst = null
                return
            }
            val wait = (saved?.retryAfter ?: 0L) - host.now()
            if (saved == null || wait > 0) turn.inboxFirst = null
            if (wait > 0) {
                turn.successfulCheck = 0L
                turn.renewed = false
                turn.blockedUntil = host.elapsed() + wait
                health = health + (account.id to Health("rateLimited", saved?.forAccount(account), health[account.id]?.incomplete == true))
                return
            }
        }
        val inbox = turn.inboxFirst?.takeIf { it.login === account }
        turn.inboxFirst = null
        turn.requested = false
        turn.renewed = false
        val started = host.elapsed()
        val startedAt = host.now()
        val sendAt = health[account.id]?.status?.nextSendAt
        val mailVersion = turn.mailVersion
        var problem: String? = null
        var result: SyncResult? = null
        val check = ++turn.checksStarted
        var partial = false
        for (page in 1..PAGES) {
            if (page > 1) {
                // Lend this slot to due mail between pages without restarting the import.
                while (true) {
                    val due = window.earliestDelivery(connected.filter {
                        it.id !in window.running && turn(it.id).next <= host.elapsed()
                    }) ?: break
                    window.refresh(due)
                }
                if (connected.none { it.id == account.id }) return
                // Do not keep importing older pages while another mailbox is ready for its first.
                if (connected.any { it.id !in window.running && turn(it.id).next <= host.elapsed() }) break
                // Outlook polls and requested refreshes can save an Inbox check on the first page.
                // Keep the account chooser current even if older mail takes a while to download.
                val updateChooser = page == 2 && (account.provider == Provider.graph || account.id in refreshingAccounts)
                if (!account.provider.standard && (showingAccounts() || updateChooser)) {
                    try { reread(account.id) } catch (_: MailError) { /* Read again at the end of the pass. */ }
                }
            }
            // A new Inbox check or sign-in during an older page starts a fresh pass.
            if (page > 1 && turn.pendingCheck) break
            turn.reconnected = false
            try {
                // Mail can go out or a draft can be refused before the rest of the sync fails.
                turn.checkingInbox = inbox != null && page == 1
                val part = try { host.auth.refresh(engine, account, inboxFirst = turn.checkingInbox) } finally {
                    turn.checkingInbox = false
                    changed()
                }
                result = part
                partial = partial || part.partial
                if (!part.more || part.resumeAt != null) break
            } catch (e: CancellationException) {
                // A provider can cancel its own request while this window is still active.
                currentCoroutineContext().ensureActive()
                problem = "cancelled"
                break
            }
            catch (e: Exception) { problem = e.code; break }
        }
        if (connected.none { it.id == account.id }) return
        val status = try { engine.status(account.id) } catch (_: MailError) { null }
        if (connected.none { it.id == account.id }) return
        val now = host.elapsed()
        val wall = host.now()
        val retry = ((status?.retryAfter ?: 0) - wall).coerceAtLeast(0)
        val resumeAt = result?.resumeAt
        if (retry > 0 || resumeAt != null) {
            turn.inboxFirst = null
            turn.renewed = false
        } else if (inbox?.retryOnReconnect == true && result == null && problem in connectionFailures)
            turn.interruptedInbox = account
        // Retry a stale connection failure once, even if there was no mail waiting to go out.
        val again = turn.requested || turn.pendingCheck ||
            (turn.reconnected && online == true && problem in connectionFailures)
        // The same route can recover without a validation callback. Allow one extra attempt
        // before ordinary backoff. A reconnect during the pull takes precedence, even if
        // that connection was lost again before the pull finished.
        val firstFailure = turn.failures == 0 && health[account.id]?.refreshProblem !in connectionFailures
        val retryOffline = problem == "offline" && !again && !turn.reconnected &&
            (account.id in checkingOnOpen || firstFailure)
        // A slow request or a provider hold can carry the recheck past the original
        // deadline. In that case wait a full minute instead of pulling twice in a row.
        val regularRetry = turn.regularRetryAt
        val remaining = regularRetry?.takeIf { it > now }?.minus(now)?.coerceAtMost(IDLE) ?: IDLE
        turn.failures = when {
            problem == null || again -> 0
            retryOffline || regularRetry != null -> 1
            else -> turn.failures + 1
        }
        turn.regularRetryAt = if (retryOffline) now + remaining else null
        turn.lastCheck = now
        // A delivery can run before the read budget refills. A failed attempt cannot release it.
        if (problem == null) turn.readAfter = if (resumeAt == null) 0L else now + (resumeAt - wall).coerceAtLeast(1)
        val pause = when {
            again -> 0L
            retryOffline -> minOf(OFFLINE_RECHECK, remaining)
            problem == "offline" && regularRetry != null -> remaining
            // Combine a send just after expiry with the retry, but don't wait for a distant send.
            problem == "rateLimited" && retry > 0 -> {
                val send = (status?.nextSendAt ?: wall) - wall
                if (send - retry in 1L..MORE) send else retry
            }
            problem != null -> (IDLE shl (turn.failures - 1).coerceAtMost(4)).coerceAtMost(LONGEST)
            // The local read budget only changes the next routine pull. Sends can still wake it.
            resumeAt != null -> turn.readAfter - now
            result?.more == true -> MORE
            account.provider == Provider.graph -> OUTLOOK
            else -> IDLE
        }
        turn.blockedUntil = now + retry
        turn.due = now + pause
        if (problem != null) turn.due = maxOf(turn.due, turn.readAfter)
        turn.mail.removeAll { it <= started }
        // The store can beat expect's fallback by one second. Keep any request made during this pass.
        if (sendAt == startedAt && mailVersion == turn.mailVersion &&
            problem == null && status != null && status.nextSendAt == null)
            turn.mail.remove(started + 1)
        // The store accounts for provider pauses even on the first pass after
        // restart. Only successful pulls may accelerate a message already due.
        status?.nextSendAt?.let { due ->
            if (problem == null || (problem == "rateLimited" && due > wall)) {
                val wait = when {
                    due > wall -> due - wall
                    due > startedAt -> 0L // The deadline passed during this pull.
                    else -> MORE
                }
                turn.due = minOf(turn.due, now + wait)
            }
        }
        if (problem == null) turn.due = minOf(turn.due, turn.mail.minOrNull() ?: turn.due)
        val incomplete = result?.incomplete ?: (health[account.id]?.incomplete == true)
        health = health + (account.id to Health(problem, status?.forAccount(account), incomplete))
        // Older history can still be incomplete after a good check. A failed folder on
        // any page, or a provider pause, cannot authorize another reader request.
        turn.successfulCheck = if (problem == null && result != null && !partial && status != null &&
            retry == 0L && resumeAt == null && connected.any { it === account }) check else 0L
    }
}
