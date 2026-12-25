package org.spoke.mail

import android.Manifest
import android.content.Intent
import android.os.Build
import android.provider.Settings as AndroidSettings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp

@Composable internal fun ReminderAlertSettings(vm: Mailbox, alerts: ReminderAlerts) {
    val state by alerts.settings.collectAsState()
    val context = LocalContext.current
    var requesting by remember { mutableStateOf<String?>(null) }
    var denied by remember { mutableStateOf(false) }
    val permission = rememberLauncherForActivityResult(RequestPermission()) { granted ->
        val id = requesting
        requesting = null
        denied = !granted
        if (granted && id != null && vm.account(id) != null) vm.setAlerts(id, true)
        else alerts.refresh()
    }
    LaunchedEffect(vm.accounts) { alerts.refresh() }
    Section("Follow-up alerts")
    Text("Alerts can be late when Spoke is in the background or this device is asleep.",
        Modifier.padding(horizontal = Edge, vertical = 4.dp), MaterialTheme.colorScheme.onSurfaceVariant,
        style = MaterialTheme.typography.bodyMedium)
    for (account in vm.accounts) {
        val checked = state.enabled[account.id] ?: continue
        val ready = requesting == null && !vm.savingAlert &&
            (checked || state.access == AlertAccess.Ready || state.access == AlertAccess.Permission)
        Line(vm.labels.getValue(account.id), Modifier.toggleable(checked, enabled = ready, role = Role.Switch) { enable ->
            if (enable && state.access == AlertAccess.Permission && Build.VERSION.SDK_INT >= 33) {
                requesting = account.id
                try { permission.launch(Manifest.permission.POST_NOTIFICATIONS) }
                catch (_: RuntimeException) { requesting = null; denied = true }
            } else vm.setAlerts(account.id, enable)
        }, trailing = { Switch(checked, onCheckedChange = null, Modifier.padding(start = 16.dp), enabled = ready) })
    }
    if (state.failed || state.access == AlertAccess.Unavailable) {
        Problem("Couldn’t check alerts. Reminders are still available in Spoke.", Modifier.padding(horizontal = Edge),
            action = "Try again", perform = alerts::refresh)
    } else if (state.access == AlertAccess.Blocked || state.access == AlertAccess.ChannelBlocked ||
        state.access == AlertAccess.Permission && (denied || state.enabled.containsValue(true))) {
        val channel = state.access == AlertAccess.ChannelBlocked
        Problem(if (channel) "Android has turned off follow-up alerts." else "Android notifications are off for Spoke.",
            Modifier.padding(horizontal = Edge), action = "Notification settings") {
            val intent = Intent(if (channel) AndroidSettings.ACTION_CHANNEL_NOTIFICATION_SETTINGS else
                AndroidSettings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(AndroidSettings.EXTRA_APP_PACKAGE, context.packageName)
            if (channel) intent.putExtra(AndroidSettings.EXTRA_CHANNEL_ID, FOLLOW_UP_CHANNEL)
            try { context.startActivity(intent) }
            catch (_: RuntimeException) { vm.notice = Notice("Open Android settings and select Spoke under Notifications.") }
        }
    }
}
