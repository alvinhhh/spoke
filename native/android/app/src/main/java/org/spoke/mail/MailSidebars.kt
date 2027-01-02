package org.spoke.mail

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Send
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

internal val LocalContactPaneVisible = compositionLocalOf { false }

internal data class MailLayout(val list: Dp? = null, val navigation: Dp? = null, val contact: Dp? = null)

private val RailWidth = 68.dp
private val MinSidebarWidth = 168.dp
private val OutboxIcon by lazy {
    ImageVector.Builder("Outbox", 24.dp, 24.dp, 24f, 24f).addPath(
        PathParser().parsePathString("M11,15V6.8L7.4,10.4L6,9L12,3L18,9L16.6,10.4L13,6.8V15Z M3,13H5V19H19V13H21V21H3Z").toNodes(),
        fill = SolidColor(Color.Black),
    ).build()
}

/** Reserve the original 360dp list, divider and 479dp reader before adding either sidebar. */
internal fun mailLayout(width: Dp): MailLayout {
    if (width < 840.dp) return MailLayout()
    val contact = if (width >= 1184.dp) 268.dp else null
    val room = width - 840.dp - (contact?.plus(1.dp) ?: 0.dp)
    val navigation = when {
        room >= MinSidebarWidth + 1.dp -> minOf(216.dp, room - 1.dp)
        room >= RailWidth + 1.dp -> RailWidth
        else -> null
    }
    val extra = room - (navigation?.plus(1.dp) ?: 0.dp)
    return MailLayout(360.dp + (extra / 2).coerceAtMost(52.dp), navigation, contact)
}

@Composable internal fun MailboxSidebar(vm: Mailbox, width: Dp, choose: () -> Unit) {
    val rail = width == RailWidth
    val colors = MaterialTheme.colorScheme
    val counts = visibleInboxCounts(vm)
    @Composable fun Section(title: String, modifier: Modifier) =
        Text(title, modifier.padding(start = 10.dp).semantics { heading() }, color = colors.onSurfaceVariant,
            style = MaterialTheme.typography.labelMedium)
    Column(Modifier.width(width).fillMaxHeight().background(colors.surfaceContainerLow)
        .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Vertical))
        .semantics { paneTitle = "Mailboxes" }.padding(horizontal = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        HStack(Modifier.fillMaxWidth().heightIn(min = 64.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center) {
            if (!rail) Section("Mailboxes", Modifier.weight(1f))
            Action(Icons.Outlined.Menu, "Mailboxes", onClick = choose)
        }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(bottom = 8.dp)) {
            @Composable fun FolderLink(folder: Folder, icon: ImageVector? = null) {
                // In the icon rail, distinguish navigating to Done from filing the current selection.
                val title = if (rail && folder == Folder.archive) "Done folder" else folder.title
                SidebarLink(title, icon, rail, vm.place == Place.Mail && vm.folder == folder && !vm.searching,
                    unread = counts?.forFolder(folder),
                    partialInbox = rail && folder == Folder.inbox && counts?.incomplete == true) {
                    vm.chooseFolder(folder)
                }
            }
            FolderLink(Folder.inbox, Icons.Outlined.Email)
            FolderLink(Folder.starred, Icons.Outlined.Star)
            FolderLink(Folder.snoozed, Symbols.Snooze)
            SidebarLink("Drafts", Icons.Outlined.Edit, rail, vm.place == Place.Drafts, vm.draftCount) {
                vm.showBox(Place.Drafts)
            }
            SidebarLink("Outbox", OutboxIcon, rail, vm.place == Place.Outbox, vm.outboxCount) {
                vm.showBox(Place.Outbox)
            }
            FolderLink(Folder.sent, Icons.AutoMirrored.Outlined.Send)
            FolderLink(Folder.archive, if (rail) Symbols.Archive else Icons.Outlined.CheckCircle)
            FolderLink(Folder.spam, Icons.Outlined.Warning)
            FolderLink(Folder.trash, Icons.Outlined.Delete)
            if (!rail) {
                Section("Views", Modifier.padding(top = 16.dp, bottom = 4.dp))
                FolderLink(Folder.all)
                FolderLink(Folder.unread)
                FolderLink(Folder.reminders)
                Section("Groups", Modifier.padding(top = 16.dp, bottom = 4.dp))
                FolderLink(Folder.important)
                FolderLink(Folder.needsReply)
                FolderLink(Folder.waiting)
                FolderLink(Folder.newsletters)
                InboxCountNote(counts)
            }
        }
        LocalUpdates.current?.let { updates ->
            if (updates.badge) SidebarLink("Update Spoke", Icons.Outlined.Refresh, rail, false) { updates.show() }
            else if (updates.newNotes && updates.release == null)
                SidebarLink("What’s new", Icons.Outlined.Info, rail, false) { updates.show() }
        }
        SidebarLink("Settings", Icons.Outlined.Settings, rail, false) { vm.show(Place.Settings) }
    }
}

@Composable internal fun InboxCountNote(counts: InboxCounts?) {
    if (counts?.incomplete == true) {
        Text("* Unread counts include downloaded mail only.", Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
    }
}

@Composable internal fun UnreadCount(count: InboxCount) {
    Text(count.label(rail = false), Modifier.clearAndSetSemantics { stateDescription = count.description },
        color = LocalPalette.current.unread, style = MaterialTheme.typography.labelMedium,
        maxLines = 1)
}

@Composable private fun SidebarLink(
    title: String, icon: ImageVector?, rail: Boolean, current: Boolean, count: Int = 0,
    unread: InboxCount? = null, partialInbox: Boolean = false, open: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val ink = if (current) colors.onSecondaryContainer else colors.onSurfaceVariant
    val interactions = remember { MutableInteractionSource() }
    val target = Modifier.fillMaxWidth().clip(MaterialTheme.shapes.large)
        .background(if (current) colors.secondaryContainer else Color.Transparent)
        .rowHover(interactions).clickable(interactionSource = interactions, indication = LocalIndication.current,
            role = Role.Button, onClickLabel = "Open $title", onClick = open).semantics { selected = current }
        .heightIn(min = 48.dp)
    if (rail) {
        val name = when {
            unread != null -> "$title, ${unread.description}"
            partialInbox -> "$title, unread count incomplete"
            count > 0 -> "$title, $count"
            else -> title
        }
        Hint(name) {
            Column(target, horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
                Icon(requireNotNull(icon), name, Modifier.size(20.dp), tint = ink)
                if (unread != null || partialInbox) {
                    Text(unread?.label(rail = true) ?: "*", Modifier.clearAndSetSemantics {},
                        color = if (unread != null) LocalPalette.current.unread else ink,
                        style = MaterialTheme.typography.labelSmall, maxLines = 1)
                }
            }
        }
    } else {
        HStack(target.padding(horizontal = 10.dp, vertical = 6.dp), Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
            if (icon != null) Icon(icon, null, Modifier.size(19.dp), tint = ink)
            Text(title, Modifier.weight(1f), color = if (current) ink else colors.onSurface, style = MaterialTheme.typography.bodyMedium,
                fontWeight = if (current) FontWeight.SemiBold else FontWeight.Normal)
            if (unread != null) UnreadCount(unread)
            if (count > 0) Text("$count", color = ink, style = MaterialTheme.typography.labelMedium)
        }
    }
}
