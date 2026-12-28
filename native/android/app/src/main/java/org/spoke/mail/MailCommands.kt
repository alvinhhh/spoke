package org.spoke.mail

import android.view.KeyEvent
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.*

internal enum class MailCommand(val title: String, val shortcut: String = "", val aliases: String = "",
                                val folder: Folder? = null) {
    Reply("Reply", "Enter", "respond"),
    ReplyAll("Reply all", "A", "respond all"),
    Forward("Forward", "F"),
    Compose("Compose", "C", "new message write"),
    Search("Search mail", "/", "find"),
    Undo("Undo", "Z"),
    Done("Done", "E", "archive"),
    Restore("Move to Inbox", aliases = "restore unarchive"),
    Inbox("Go to Inbox", "G I", folder = Folder.inbox),
    Drafts("Go to Drafts", "G D"),
    Outbox("Go to Outbox", "G L", "scheduled send later"),
    Archived("Go to Done", "G E", "archived archive", Folder.archive),
    Sent("Go to Sent", "G T", folder = Folder.sent),
    Starred("Go to Starred", "G S", folder = Folder.starred),
    FollowUps("Go to Follow-ups", "G H", "reminders followups", Folder.reminders),
    Snoozed("Go to Snoozed", folder = Folder.snoozed),
    Unread("Go to All unread", folder = Folder.unread),
    AllMail("Go to All mail", "G A", folder = Folder.all),
    Spam("Go to Spam", aliases = "junk", folder = Folder.spam),
    Trash("Go to Trash", aliases = "deleted bin", folder = Folder.trash),
    Refresh("Refresh", aliases = "check mail sync"),
    Settings("Settings", aliases = "accounts preferences");
}

internal fun List<MailCommand>.matchingCommands(query: String, reading: Boolean = false): List<MailCommand> {
    val words = query.trim().lowercase().split(Regex("\\s+"))
    if (words.first().isEmpty()) return this
    if (words.singleOrNull() in listOf("done", "archive")) {
        // "Archive" is also a substring of "unarchive". It must never move a message back.
        val target = if (reading || MailCommand.Done in this) MailCommand.Done else MailCommand.Archived
        return filter { it == target }
    }
    return filter { command ->
        val title = command.title.lowercase()
        words.all { word -> word in title || command.aliases.split(' ').any { it.startsWith(word) } }
    }.sortedBy { command ->
        val title = command.title.lowercase().removePrefix("go to ")
        when {
            title == words.joinToString(" ") -> 0
            title.startsWith(words.first()) -> 1
            else -> 2
        }
    }
}

internal fun Mailbox.acceptsCommands() = (place == Place.Mail || place == Place.Drafts || place == Place.Outbox) &&
    (!searching || opened != null) && selected == null && editor == null && setup == null && labeling == null &&
    !removing && removal == null && signingIn == null && senderChoice == null && savedReply == null &&
    otherReply == null && !openingThreadDraft && threadDraftDialog == null && contactPreview == null && senderEdit == null

internal fun Mailbox.goTo(command: MailCommand): Boolean {
    if (!acceptsCommands()) return false
    when (command) {
        MailCommand.Drafts -> show(Place.Drafts)
        MailCommand.Outbox -> show(Place.Outbox)
        MailCommand.Settings -> show(Place.Settings)
        else -> choose(filter, command.folder ?: return false)
    }
    return true
}

internal fun Mailbox.visibleUndo(host: SnackbarHostState) = host.currentSnackbarData?.takeIf {
    val action = (it.visuals as? NoticeVisuals)?.notice ?: return@takeIf false
    action === notice && (action === sendUndo || action.action == "Undo")
}

internal fun Mailbox.replyTarget(): Message? {
    val key = opened ?: return null
    if (draftOnlySubject != null) return null
    return messages.getOrNull(latestIndex(messages))?.takeIf {
        it.folder != "drafts" && it.accountId == key.accountId && it.threadId == key.threadId
    }
}

/** Keep a menu stable while typing. A refresh must never silently retarget a command. */
internal class CommandSession(vm: Mailbox, host: SnackbarHostState) {
    private val place = vm.place
    private val listing = vm.listing
    private val visit = vm.visit
    private val latest = vm.replyTarget()
    private val undo = vm.visibleUndo(host)
    private val target = vm.opened?.let { Target.One(it) }
    val reading = visit != null
    val commands = MailCommand.entries.filter { command ->
        when (command) {
            MailCommand.Reply, MailCommand.Forward -> latest != null
            MailCommand.ReplyAll -> latest != null &&
                vm.account(latest.accountId)?.let { latest.hasAdditionalReplyRecipients(it) } == true
            MailCommand.Done -> visit != null && latest != null && vm.inInbox(visit.key)
            MailCommand.Restore -> visit != null && vm.canRestoreToInbox(visit.key)
            MailCommand.Search -> place == Place.Mail
            MailCommand.Undo -> undo != null
            else -> true
        }
    }

    fun current(vm: Mailbox) = vm.place == place && vm.visit === visit && vm.listing == listing && vm.acceptsCommands()

    fun perform(command: MailCommand, vm: Mailbox, host: SnackbarHostState, chooseSender: () -> Unit): Boolean {
        if (command !in commands || !current(vm)) return false
        fun press(key: Int) = vm.mailShortcut(key, host, chooseSender, { null }, { false })
        when (command) {
            MailCommand.Reply, MailCommand.ReplyAll, MailCommand.Forward -> {
                val message = vm.replyTarget() ?: return false
                if (latest?.id != message.id || latest.revision != message.revision) return false
                return press(when (command) {
                    MailCommand.ReplyAll -> KeyEvent.KEYCODE_A
                    MailCommand.Forward -> KeyEvent.KEYCODE_F
                    else -> KeyEvent.KEYCODE_ENTER
                })
            }
            MailCommand.Done -> return press(KeyEvent.KEYCODE_E)
            MailCommand.Restore -> {
                if (target == null || visit == null || !vm.canRestoreToInbox(visit.key)) return false
                vm.act(target, Mutation.move("inbox"))
            }
            MailCommand.Undo -> {
                if (undo == null || undo !== vm.visibleUndo(host)) return false
                undo.performAction()
            }
            MailCommand.Compose -> vm.newMessage(chooseSender)
            MailCommand.Search -> return press(KeyEvent.KEYCODE_SLASH)
            MailCommand.Refresh -> vm.refresh()
            else -> return vm.goTo(command)
        }
        return true
    }
}

/** Track ownership synchronously, including the frame before a dialog acquires focus. */
internal class MailCommandMenu(private val vm: Mailbox, private val host: SnackbarHostState) : () -> Unit {
    var session by mutableStateOf<CommandSession?>(null)
    var choosing by mutableStateOf(false)
    var pending by mutableStateOf(false)
        private set
    val active get() = pending || session != null || choosing
    val loading get() = vm.opened != null && vm.messages.isEmpty() && vm.draftOnlySubject == null && vm.threadProblem == null

    override fun invoke() {
        if (active || !vm.acceptsCommands()) return
        if (loading) pending = true else session = CommandSession(vm, host)
    }

    fun finishLoading() {
        if (!pending || loading) return
        pending = false
        invoke()
    }

    fun consumeWhileOpening(event: KeyEvent): Boolean {
        if (!active || !event.isPhysicalKeyDown()) return false
        if (event.keyCode == KeyEvent.KEYCODE_ESCAPE) {
            pending = false
            session = null
            choosing = false
        }
        return true
    }
}

@Composable internal fun mailCommandMenu(vm: Mailbox, host: SnackbarHostState): MailCommandMenu {
    val menu = remember(vm, host, vm.place, vm.listing, vm.visit) { MailCommandMenu(vm, host) }
    if (menu.pending && !menu.loading) SideEffect { menu.finishLoading() }
    if (menu.choosing) {
        Choice("Send from", vm.accounts.map { it.id to it.email }, null, dismiss = { menu.choosing = false }) {
            menu.choosing = false
            vm.compose(it, Mode.new)
        }
    }
    menu.session?.let { session ->
        if (!session.current(vm)) SideEffect { menu.session = null }
        else MailCommandDialog(session, dismiss = { menu.session = null }) { command ->
            if (menu.session === session) {
                menu.session = null
                if (!session.perform(command, vm, host) { menu.choosing = true }) {
                    vm.notice = Notice(when {
                        command == MailCommand.Undo -> "Undo expired"
                        command == MailCommand.Done && vm.visit?.hasNewMessage == true -> "Read the new message before marking Done"
                        else -> "Conversation changed"
                    })
                }
            }
        }
    }
    return menu
}
