package org.spoke.mail

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.delay
import kotlinx.serialization.Serializable

internal val Account.canChangeAddress get() = !sample && (provider == Provider.gmail || provider == Provider.graph)

@Serializable data class AddressChange(
    val accountId: String, val previousAddress: String, val newAddress: String, val challenge: String, val expiresAt: Long,
) {
    internal fun matches(account: Account) = account.canChangeAddress && accountId.isNotBlank() && accountId == account.id &&
        previousAddress.isNotBlank() && previousAddress == account.email && newAddress.isNotBlank() &&
        newAddress != previousAddress && challenge.isNotBlank()

    override fun toString() = "AddressChange([redacted])"
}

@Composable internal fun AddressChangeSettings(vm: Mailbox, account: Account) {
    val health = vm.sync.health[account.id]
    val change = health?.status?.addressChange?.takeIf { it.matches(account) }
    var expired by remember(change) { mutableStateOf(change == null || change.expiresAt <= vm.now()) }
    if (change == null || expired) {
        if (health?.problem == "addressChanged" || change != null)
            Problem("Sign in again to verify the new address.", Modifier.padding(horizontal = Edge))
        return
    }
    LaunchedEffect(change) {
        delay((change.expiresAt - vm.now()).seconds)
        expired = true
    }
    // Only the exact offer on screen can be accepted. Never restore consent after replacement or rotation.
    var reviewing by remember(account, change) { mutableStateOf(false) }
    val ready = vm.signingIn == null && !vm.removing && !vm.changingAddress
    TextButton(enabled = ready, modifier = Modifier.padding(horizontal = Edge), onClick = { reviewing = true }) {
        Text("Review address change")
    }
    if (reviewing && ready) Confirm("Change mailbox address?",
        "Current address\n${change.previousAddress}\n\nNew address\n${change.newAddress}\n\n" +
            "Saved drafts will use the new address. Queued messages will stay in Outbox for review. Sign in again to resume sync.",
        "Change address", dismiss = { reviewing = false }) { vm.confirmAddress(account, change) }
}
