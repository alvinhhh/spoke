package org.spoke.mail

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarVisuals
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

/** Submission numbers identify receipts without exposing connected-mail content. */
internal class MailActionNotices(
    private val inScope: (ThreadKey) -> Boolean = { true },
    private val elapsed: () -> Long = { android.os.SystemClock.elapsedRealtime() },
    private val isShowing: (Notice) -> Boolean,
) {
    private class Offer(
        val number: Long,
        val keys: Set<ThreadKey>,
        val destination: Folder?,
        val plain: Notice,
        val named: Notice?,
        val eligible: () -> Boolean,
    ) {
        var hiddenAt: Long? = null
        val notice get() = if (named != null && eligible()) named else plain
    }

    private var sequence = 0L
    private var groupStart = 0L
    private val pending = mutableMapOf<Long, MutableSet<ThreadKey>>()
    private var offers by mutableStateOf(emptyList<Offer>())
    private var selected by mutableStateOf<Long?>(null)
    private val visible get() = offers.filter { it.keys.all(inScope) }
    private fun List<Offer>.active() = firstOrNull { it.number == selected } ?: maxByOrNull { it.number }
    val current: Notice? get() = visible.active()?.notice

    // A mailbox switch cancels the snackbar's own timeout. Allow a quick return,
    // but do not offer an old action on a later visit. Visible timing stays with TalkBack.
    fun scopeChanged() {
        val now = elapsed()
        offers = offers.filter { offer ->
            val hidden = offer.hiddenAt
            if (hidden != null && now - hidden >= 60_000L) return@filter false
            offer.hiddenAt = if (offer.keys.all(inScope)) null else hidden ?: now
            true
        }
    }

    fun submit(): Long {
        if (pending.isEmpty() && offers.isEmpty()) groupStart = sequence
        return (++sequence).also { pending[it] = mutableSetOf() }
    }

    fun complete(
        number: Long, count: Int, keys: List<ThreadKey> = emptyList(), destination: Folder? = Folder.archive,
        message: String = if (count == 1) "Moved to Done" else "$count threads moved to Done",
        name: String? = null, eligible: () -> Boolean = { false }, undo: () -> Unit,
    ) {
        val superseded = pending.remove(number) ?: return
        if (count <= 0) return
        // A later change to any affected thread conflicts with the entire receipt.
        // Its completion may reach the UI before the earlier one, even after dismissal.
        val affected = keys.toSet()
        for ((earlier, blocked) in pending) if (earlier < number) blocked += affected
        val kept = offers.filterNot { it.number < number && it.keys.any(affected::contains) }
        if (affected.any(superseded::contains)) {
            offers = kept
            return
        }
        val text = if (sequence == groupStart + 1) message else "$message · Action ${number - groupStart}"
        fun action(label: String): Notice {
            lateinit var shown: Notice
            shown = Notice(label, "Undo") { if (isShowing(shown) && dismiss(shown)) undo() }
            return shown
        }
        val next = Offer(number, affected, destination, action(text), name?.let { action("$text: $it") }, eligible)
        val previous = visible.active()
        if (!affected.all(inScope)) next.hiddenAt = elapsed()
        else if (previous != null && previous in kept) {
            // Repeated moves can look identical with private previews. Pin the displayed
            // target. A different action has its own label and becomes the new Undo.
            selected = if (number < previous.number || destination != null && destination == previous.destination)
                previous.number else number
        }
        // A slower first write must not make “Action 2” appear as “1 of 2”.
        offers = (kept + next).sortedBy { it.number }
    }

    fun position(shown: Notice): String? {
        val list = visible
        if (list.size < 2) return null
        val active = list.active()?.takeIf { it.notice === shown } ?: return null
        return "${list.indexOf(active) + 1} of ${list.size}"
    }

    fun next(shown: Notice) {
        val list = visible
        if (list.size < 2 || !isShowing(shown)) return
        val active = list.active()?.takeIf { it.notice === shown } ?: return
        // Reach the latest of a burst in one tap, then walk back through the others.
        selected = list[(list.indexOf(active) + list.size - 1) % list.size].number
    }

    fun dismiss(shown: Notice): Boolean {
        val active = visible.active()?.takeIf { it.notice === shown } ?: return false
        offers = offers - active
        selected = null
        return true
    }

    fun finish(shown: Notice, performed: Boolean): Boolean {
        if (current !== shown || !isShowing(shown)) return false
        if (performed) shown.perform() else dismiss(shown)
        return true
    }
}

/** The wording and action belong to the same immutable notice as its undo receipt. */
internal class NoticeVisuals(
    val notice: Notice, override val duration: SnackbarDuration, val actions: MailActionNotices? = null,
    private val sendText: ((Notice) -> SendNoticeText?)? = null,
) : SnackbarVisuals {
    // Read the visibility setting again without replacing the notice or restarting Undo.
    val send get() = sendText?.invoke(notice)
    override val message get() = send?.message ?: notice.text
    override val actionLabel = notice.action
    override val withDismissAction = false
}

/** Shared by the existing page hosts; keep the Material host's timing, live region and focus behavior. */
@Composable internal fun SnackbarHost(hostState: SnackbarHostState, modifier: Modifier = Modifier) {
    androidx.compose.material3.SnackbarHost(hostState, modifier) { data ->
        val visuals = data.visuals as? NoticeVisuals
        val notice = visuals?.notice
        val action = notice?.action
        val actions = visuals?.actions
        val send = visuals?.send
        val position = if (notice != null) actions?.position(notice) else null
        if (notice == null || action == null) Snackbar(data)
        else Snackbar(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            shape = MaterialTheme.shapes.medium,
            actionOnNewLine = position != null || LocalDensity.current.fontScale >= 1.5f,
            action = {
                val colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.inversePrimary)
                Row {
                    if (position != null) TextButton(
                        onClick = { actions?.next(notice) }, colors = colors,
                        modifier = Modifier.semantics { contentDescription = "Next action, $position" },
                    ) { Text("$position ›") }
                    TextButton(onClick = data::performAction, colors = colors,
                        modifier = Modifier.semantics { contentDescription = "$action: ${send?.message ?: notice.text}" }) {
                        Text(action)
                    }
                }
            }
        ) {
            if (send?.to == null) Text(send?.status ?: notice.text)
            else Column {
                Text(send.status)
                Row {
                    val style = MaterialTheme.typography.bodySmall
                    Text("To ${send.to}", Modifier.weight(1f, fill = false), style = style,
                        maxLines = if (LocalDensity.current.fontScale >= 1.5f) 2 else 1, overflow = TextOverflow.Ellipsis)
                    if (send.more > 0) Text("+${send.more}", Modifier.padding(start = 4.dp), style = style)
                }
            }
        }
    }
}
