package org.spoke.mail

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
import androidx.compose.ui.unit.dp

/** Submission numbers identify receipts without exposing connected-mail content. */
internal class ArchiveNotices(private val isShowing: (Notice) -> Boolean) {
    private class Offer(val plain: Notice, val named: Notice?, val eligible: () -> Boolean)
    private var sequence = 0L
    private var groupStart = 0L
    private val pending = mutableSetOf<Long>()
    private var offers by mutableStateOf(emptyList<Offer>())
    val current: Notice? get() = offers.firstOrNull()?.let { if (it.eligible()) it.named ?: it.plain else it.plain }

    fun submit(): Long {
        if (pending.isEmpty() && offers.isEmpty()) groupStart = sequence
        return (++sequence).also { pending += it }
    }

    fun complete(number: Long, count: Int, name: String? = null, eligible: () -> Boolean = { false }, undo: () -> Unit) {
        if (!pending.remove(number) || count <= 0) return
        val moved = if (count == 1) "Moved to Done" else "$count threads moved to Done"
        // Only overlapping actions need a number. Never relabel an Undo already on screen.
        val text = if (sequence == groupStart + 1) moved else "$moved · Action ${number - groupStart}"
        fun restore(shown: Notice) { if (isShowing(shown) && dismiss(shown)) undo() }
        lateinit var plain: Notice
        plain = Notice(text, "Undo") { restore(plain) }
        val named = name?.let {
            lateinit var shown: Notice
            shown = Notice("$text: $it", "Undo") { restore(shown) }
            shown
        }
        // Keep the current offer stable even when an earlier submission finishes later.
        offers = offers + Offer(plain, named, eligible)
    }

    fun dismiss(shown: Notice): Boolean {
        if (current !== shown) return false
        offers = offers.drop(1)
        return true
    }

    fun finish(shown: Notice, performed: Boolean): Boolean {
        if (current !== shown || !isShowing(shown)) return false
        if (performed) shown.perform() else dismiss(shown)
        return true
    }
}

/** The wording and action belong to the same immutable notice as its undo receipt. */
internal class NoticeVisuals(val notice: Notice, override val duration: SnackbarDuration) : SnackbarVisuals {
    override val message = notice.text
    override val actionLabel = notice.action
    override val withDismissAction = false
}

/** Shared by the existing page hosts; keep the Material host's timing, live region and focus behavior. */
@Composable internal fun SnackbarHost(hostState: SnackbarHostState, modifier: Modifier = Modifier) {
    androidx.compose.material3.SnackbarHost(hostState, modifier) { data ->
        val notice = (data.visuals as? NoticeVisuals)?.notice
        val action = notice?.action
        if (notice == null || action == null) Snackbar(data)
        else Snackbar(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
            shape = MaterialTheme.shapes.medium,
            actionOnNewLine = LocalDensity.current.fontScale >= 1.5f,
            action = {
                TextButton(onClick = data::performAction,
                    colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.inversePrimary),
                    modifier = Modifier.semantics { contentDescription = "$action: ${notice.text}" }) {
                    Text(action)
                }
            }
        ) { Text(notice.text) }
    }
}
