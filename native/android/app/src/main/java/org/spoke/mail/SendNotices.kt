package org.spoke.mail

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

internal fun Outbox.sameSend(other: Outbox) =
    accountId == other.accountId && draftId == other.draftId && ticket == other.ticket && separateCount == other.separateCount

private val Outbox.dueMillis get() = TimeUnit.SECONDS.toMillis(due)

internal class SendNoticeText(val status: String, val to: String? = null, val more: Int = 0) {
    val message get() = when {
        to == null -> status
        more == 0 -> "$status, To $to"
        else -> "$status, To $to and $more more"
    }
}

/** Only To is captured here. A clipped preview can identify the first address but not the total. */
internal fun Outbox.sendNoticeText(status: String, showTo: Boolean): SendNoticeText {
    if (separateCount != null || !showTo || toPreview.isNullOrBlank()) return SendNoticeText(status)
    val entries = recipients(toPreview)
    val first = entries.firstOrNull()?.takeIf(::validRecipient) ?: return SendNoticeText(status)
    fun address(entry: String) = entry.substringAfter('<').removeSuffix(">").trim()
    val complete = !toPreview.trimEnd().endsWith('…') && entries.all(::validRecipient)
    val more = if (complete) entries.distinctBy { address(it).lowercase() }.size - 1 else 0
    return SendNoticeText(status, address(first), more)
}

/** Undo belongs to a particular enqueue, even when a draft is taken back and sent again. */
internal class SendNotices(
    private val scope: CoroutineScope,
    private val host: Host,
    private val eligible: (Account, Outbox) -> Boolean,
    private val perform: (Notice) -> Unit,
) {
    private class Offer(
        val number: Long, val owner: Account, val item: Outbox, val expiresElapsedMillis: Long,
        val notice: Notice, val queued: String, val blocked: String,
    ) {
        fun updateLabel(row: Outbox) {
            notice.text = if (row.needsSignIn) blocked else queued
        }

        fun remainingMillis(host: Host) =
            minOf(expiresElapsedMillis - host.elapsedMillis(), item.dueMillis - host.nowMillis())
    }
    private var sequence = 0L
    private var offers by mutableStateOf(emptyList<Offer>())
    private val active get() = offers.firstOrNull {
        scope.isActive && eligible(it.owner, it.item) && it.remainingMillis(host) > 0
    }
    val current get() = active?.notice
    fun itemFor(shown: Notice): Outbox? = active?.takeIf { it.notice === shown }?.item
    fun submit() = ++sequence

    fun complete(number: Long, owner: Account, item: Outbox, label: String, undoSend: UndoSend = UndoSend.Ten,
                 action: String = "Undo send") {
        if (item.accountId != owner.id || item.state != "queued" || item.ticket.isBlank()) return
        // Capture the shorter window on the elapsed clock so a wall clock rollback cannot extend it.
        val elapsed = host.elapsedMillis()
        val now = host.nowMillis()
        if (item.dueMillis <= now) return
        val window = minOf(undoSend.seconds * 1000L, item.dueMillis - now)
        fun sameDraft(offer: Offer) = offer.item.accountId == item.accountId && offer.item.draftId == item.draftId
        if (offers.any { sameDraft(it) && (it.number >= number || it.item.sameSend(item)) }) return
        fun numbered(text: String) = if (number == 1L) text else "$text · #$number"
        lateinit var shown: Notice
        shown = Notice(numbered(label), action) { perform(shown) }
        val blocked = item.separateCount?.let { "$SIGN_IN_TO_SEND · $it separate emails" } ?: SIGN_IN_TO_SEND
        val offer = Offer(number, owner, item, elapsed + window, shown, shown.text, numbered(blocked))
        offer.updateLabel(item)
        offers = (offers.filterNot(::sameDraft) + offer).sortedByDescending { it.number }
        scope.launch {
            // Android delays can pause in deep sleep, and wall time can jump while a delay runs.
            var budget = window
            while (offer in offers) {
                val remaining = minOf(budget, offer.remainingMillis(host))
                if (remaining <= 0) {
                    offers = offers - offer
                    break
                }
                val wait = minOf(remaining, 250L)
                delay(wait)
                budget -= wait
            }
        }
    }

    fun take(shown: Notice): Outbox? {
        val offer = active?.takeIf { it.notice === shown } ?: return null
        offers = offers - offer
        return offer.item
    }

    fun retire(item: Outbox) {
        offers = offers.filterNot { it.item.sameSend(item) }
    }

    fun reconcile(outbox: List<Outbox>) {
        offers = offers.filter { offer ->
            val row = outbox.firstOrNull { it.state == "queued" && it.sameSend(offer.item) } ?: return@filter false
            offer.updateLabel(row)
            true
        }
    }
}
