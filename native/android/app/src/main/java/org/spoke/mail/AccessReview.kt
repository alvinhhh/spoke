package org.spoke.mail

import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.platform.LocalUriHandler

/** The only pages where Spoke sends someone to withdraw its access. The addresses are fixed and never name an account. */
internal enum class AccessPage(val title: String, val address: String) {
    Google("Google account", "https://myaccount.google.com/linkedapps"),
    Work("Work or school account", "https://myapplications.microsoft.com/"),
    Personal("Personal Microsoft account", "https://account.live.com/consent/Manage"),
}

/** Sample mail has no access to withdraw, and an app password is managed wherever it was made. */
internal val Account.accessPages: List<AccessPage> get() = if (sample) emptyList() else when (provider) {
    Provider.gmail -> listOf(AccessPage.Google)
    Provider.graph -> listOf(AccessPage.Work, AccessPage.Personal)
    Provider.imap, Provider.pop3 -> emptyList()
}

/** Opens the provider's page in the browser. Spoke revokes nothing itself and does not learn what was changed there. */
@Composable internal fun AccessReview(vm: Mailbox, account: Account, enabled: Boolean) {
    val pages = account.accessPages
    if (pages.isEmpty()) return
    val browser = LocalUriHandler.current
    var choosing by rememberSaveable(account.id) { mutableStateOf(false) }
    fun open(page: AccessPage) {
        try { browser.openUri(page.address) }
        catch (_: IllegalArgumentException) { vm.notice = Notice("No browser found. See ${page.address.removePrefix("https://")}.") }
        catch (_: SecurityException) { vm.notice = Notice("This device blocks browser links.") }
    }
    TextButton(enabled = enabled, onClick = { pages.singleOrNull()?.let(::open) ?: run { choosing = true } }) {
        Text("Review ${account.provider.company} access")
    }
    if (choosing) Choice("Which kind of account is this?", pages.map { it to it.title }, null, dismiss = { choosing = false }, choose = ::open)
}
