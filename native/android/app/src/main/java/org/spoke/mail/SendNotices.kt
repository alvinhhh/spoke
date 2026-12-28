package org.spoke.mail

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

internal fun Outbox.sameSend(other: Outbox) =
    accountId == other.accountId && draftId == other.draftId && ticket == other.ticket

/** Undo belongs to a particular enqueue, even when a draft is taken back and sent again. */
internal class SendNotices(
    private val scope: CoroutineScope,
    private val host: Host,
    private val eligible: (Account, Outbox) -> Boolean,
    private val perform: (Notice) -> Unit,
) {
    private class Offer(
        val number: Long, val owner: Account, val item: Outbox, val expires: Long, val notice: Notice,
    )
    private var sequence = 0L
    private var offers by mutableStateOf(emptyList<Offer>())
    private val active get() = offers.firstOrNull {
        scope.isActive && eligible(it.owner, it.item) && host.elapsed() < it.expires && host.now() < it.item.due
    }
    val current get() = active?.notice
    fun submit() = ++sequence

    fun complete(number: Long, owner: Account, item: Outbox, label: String, undoSend: UndoSend = UndoSend.Ten,
                 action: String = "Undo send") {
        if (item.accountId != owner.id || item.state != "queued" || item.ticket.isBlank()) return
        // Scheduling a message for tomorrow must not pin its snackbar until tomorrow.
        val seconds = minOf(undoSend.seconds.toLong(), item.due - host.now())
        if (seconds <= 0) return
        fun sameDraft(offer: Offer) = offer.item.accountId == item.accountId && offer.item.draftId == item.draftId
        if (offers.any { sameDraft(it) && (it.number >= number || it.item.sameSend(item)) }) return
        lateinit var shown: Notice
        shown = Notice(if (number == 1L) label else "$label · #$number", action) { perform(shown) }
        val offer = Offer(number, owner, item, host.elapsed() + seconds, shown)
        offers = (offers.filterNot(::sameDraft) + offer).sortedByDescending { it.number }
        scope.launch {
            delay(seconds * 1000)
            offers = offers - offer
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
        offers = offers.filter { offer -> outbox.any { it.state == "queued" && it.sameSend(offer.item) } }
    }
}
