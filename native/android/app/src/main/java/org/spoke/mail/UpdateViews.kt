package org.spoke.mail

import android.content.Intent
import android.net.Uri
import android.provider.Settings
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

@Composable internal fun UpdateNotice() {
    val updates = LocalUpdates.current?.takeIf { it.badge } ?: return
    HStack(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        TextButton(onClick = updates::show, modifier = Modifier.weight(1f, fill = false)) { Text(updates.label) }
        TextButton(onClick = updates::postpone) { Text("Later") }
    }
}

@Composable internal fun UpdateDialog(updates: AppUpdates) {
    val context = LocalContext.current
    val browser = LocalUriHandler.current
    var linkFailed by remember { mutableStateOf(false) }
    val offer = updates.release
    val downloading = updates.progress
    var permission by remember(updates.ready) {
        mutableStateOf(updates.ready && context.packageManager.canRequestPackageInstalls())
    }
    var settingsFailed by remember { mutableStateOf(false) }
    val scroll = rememberScrollState()
    // The action button stays on screen while the user reads the release notes.
    LaunchedEffect(updates.busy, updates.ready, updates.issue, settingsFailed, offer?.version) {
        if (updates.busy || updates.ready || updates.issue != null || settingsFailed || offer != null) {
            scroll.scrollTo(0)
        }
    }
    val settings = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        permission = context.packageManager.canRequestPackageInstalls()
    }
    AlertDialog(
        onDismissRequest = updates::dismiss,
        title = { Text(if (updates.supported) "Spoke updates" else "What’s new") },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(scroll),
                verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Installed version ${BuildConfig.VERSION_NAME}", style = MaterialTheme.typography.labelLarge)
                if (updates.supported) {
                    if (offer != null) {
                        Text("Spoke ${offer.version}", Modifier.semantics { heading() },
                            style = MaterialTheme.typography.titleMedium)
                    }
                    when {
                        downloading != null -> {
                            LinearProgressIndicator(progress = { downloading }, modifier = Modifier.fillMaxWidth())
                            Text("Downloading update · ${(downloading * 100).toInt()}%")
                        }
                        updates.busy -> LinearProgressIndicator(Modifier.fillMaxWidth())
                        updates.ready && !permission -> Text("Allow Spoke to install apps in Android settings, then return here to install the update.")
                        updates.ready -> Text("Ready to install. Android will ask you to confirm.")
                        updates.checked > 0L && offer == null && updates.issue == null -> {
                            val time = DateUtils.getRelativeTimeSpanString(updates.checked)
                            Text("Up to date · Checked $time")
                        }
                    }
                    updates.issue?.let {
                        Text(it, Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                            color = MaterialTheme.colorScheme.error)
                    }
                    if (settingsFailed) Text("Open Android settings and allow Spoke to install unknown apps.",
                        color = MaterialTheme.colorScheme.error)
                    offer?.changes?.forEach { Text("•  $it") }
                    HorizontalDivider()
                    Toggle("Check for updates automatically", updates.automatic, change = updates::changeChecks)
                    if (updates.automatic) {
                        Toggle("Start downloads on unmetered connections", updates.prepare, change = updates::changeDownloads)
                    }
                    Text("Updates come from GitHub. Installing keeps your accounts, mail and drafts.",
                        style = MaterialTheme.typography.bodySmall)
                    HorizontalDivider()
                    Text("What’s new", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium)
                }
                updates.history.forEach { note ->
                    Text("${note.version} · ${note.date}", Modifier.semantics { heading() }, style = MaterialTheme.typography.labelLarge)
                    note.changes.forEach { Text("•  $it") }
                }
                if (updates.historyUnavailable) Text("Release notes are unavailable.")
                TextButton(onClick = {
                    try {
                        linkFailed = false
                        browser.openUri("https://github.com/alvinhhh/spoke/releases")
                    } catch (_: IllegalArgumentException) { linkFailed = true }
                }) { Text("All releases on GitHub") }
                if (linkFailed) Text("Couldn’t open the browser.", color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = {
            when {
                !updates.supported -> TextButton(onClick = updates::dismiss) { Text("Done") }
                updates.ready && !permission -> TextButton(enabled = !updates.busy, onClick = {
                    try {
                        settingsFailed = false
                        settings.launch(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                            Uri.fromParts("package", context.packageName, null)))
                    } catch (_: RuntimeException) { settingsFailed = true }
                }) { Text("Open settings") }
                updates.ready -> TextButton(enabled = !updates.busy, onClick = { updates.install(context) }) { Text("Install") }
                offer?.apk != null -> TextButton(enabled = !updates.busy, onClick = { updates.download() }) {
                    Text("Download ${Formatter.formatShortFileSize(context, offer.apk.size)}")
                }
                else -> TextButton(enabled = !updates.busy, onClick = updates::check) { Text("Check for updates") }
            }
        },
        dismissButton = {
            if (updates.supported) {
                if (offer != null) TextButton(onClick = updates::postpone) { Text("Later") }
                else TextButton(onClick = updates::dismiss) { Text("Close") }
            }
        },
    )
}
