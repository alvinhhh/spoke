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
    Snooze("Snooze", "H"),
    Move("Move to", "V"),
    Labels("Labels", "L"),
    Restore("Move to Inbox", aliases = "restore unarchive"),
    // Each direction is its own command, so the menu names what will happen.
    Star("Star", "S"),
    Unstar("Remove star", "S", "unstar"),
    MarkRead("Mark read", "U"),
    MarkUnread("Mark unread", "U"),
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

    val actsOnConversation get() = when (this) {
        Reply, ReplyAll, Forward, Done, Snooze, Move, Labels, Restore, Star, Unstar, MarkRead, MarkUnread -> true
        else -> false
    }
}

internal fun List<MailCommand>.matchingCommands(query: String, reading: Boolean = false): List<MailCommand> {
    val words = query.trim().lowercase().split(Regex("\\s+"))
    if (words.first().isEmpty()) return this
    // Without an eligible picker, "move" could immediately restore mail or remove a star.
    if (reading && (words.singleOrNull() == "move" || words == listOf("move", "to")))
        return filter { it == MailCommand.Move }
    if (reading && words.singleOrNull() == "snooze") return filter { it == MailCommand.Snooze }
    if (words.singleOrNull() in listOf("done", "archive")) {
        // Keep Enter on Done when available. Always offer the folder, never unarchive.
        return listOf(MailCommand.Done, MailCommand.Archived).filter { it in this }
    }
    return filter { command ->
        val title = command.title.lowercase()
        // "Read" is also a substring of "unread". It must never mark a conversation unread.
        val whole = command == MailCommand.MarkUnread
        words.all { word ->
            (if (whole) title.split(' ').any { it.startsWith(word) } else word in title) ||
                command.aliases.split(' ').any { it.startsWith(word) }
        }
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
        MailCommand.Drafts -> showBox(Place.Drafts)
        MailCommand.Outbox -> showBox(Place.Outbox)
        MailCommand.Settings -> show(Place.Settings)
        else -> chooseFolder(command.folder ?: return false)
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

/** The reply target as it is on screen now. Take it when an action is offered, never when it runs. */
internal fun Mailbox.replyAnchor(): ReplyAnchor? {
    val source = visit ?: return null
    val message = replyTarget() ?: return null
    return ReplyAnchor(source, account(message.accountId) ?: return null, message.composeSource)
}

/** Hold the same conversation from keypress (or command search) through confirmation. */
internal class FilingTarget(private val vm: Mailbox, val target: Target.One, private val row: Row? = null) {
    private val visit = vm.visit
    private val listing = vm.listing
    private val owner = vm.account(target.key.accountId)
    private val messages = vm.messages
    val more = MoreState()

    fun current(): Boolean {
        if (vm.place != Place.Mail || !vm.acceptsCommands() || vm.listing != listing || vm.visit !== visit ||
            owner == null || vm.account(owner.id) != owner || vm.filter?.let { it != owner.id } == true) return false
        return if (visit != null) visit.key == target.key && vm.messages == messages &&
            vm.replyTarget() != null && vm.readerFlags()?.seen == true
        else row != null && row.key == target.key && row.folder != "drafts" && row in vm.page?.rows.orEmpty()
    }

    fun available(command: MailCommand) = current() && when (command) {
        MailCommand.Snooze -> true
        MailCommand.Move -> moveItems(vm, target).isNotEmpty()
        MailCommand.Labels -> labelItem(vm, listOf(target.key.accountId), more).isNotEmpty()
        else -> false
    }
}

internal class CommandSelection(val mailbox: String, val conversation: String)

private val headerSpaces = Regex("""[\p{Z}\p{Cc}]+""")
private fun String.headerLine() = replace(headerSpaces, " ").trim()

/** Keep a menu stable while typing. A refresh must never silently retarget a command. */
internal class CommandSession(private val vm: Mailbox, host: SnackbarHostState) {
    private val place = vm.place
    private val listing = vm.listing
    private val visit = vm.visit
    private val latest = vm.replyTarget()
    private val anchor = vm.replyAnchor()
    private val undo = vm.visibleUndo(host)
    private val target = vm.opened?.let { Target.One(it) }
    private val flags = vm.readerFlags()
    private val filing = target?.let { FilingTarget(vm, it) }
    val reading = visit != null
    val commands = MailCommand.entries.filter { command ->
        when (command) {
            MailCommand.Snooze, MailCommand.Move, MailCommand.Labels -> filing?.available(command) == true
            MailCommand.Star -> flags?.starred == false
            MailCommand.Unstar -> flags?.starred == true
            MailCommand.MarkRead -> flags?.unread == true
            MailCommand.MarkUnread -> flags?.unread == false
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

    // A row can describe an unsent draft. Only name the delivered message held by this menu.
    val selection: CommandSelection? get() {
        if (place != Place.Mail || !current(vm) || anchor == null || latest == null || latest.isUnsent ||
            vm.threadProblem != null || vm.account(anchor.owner.id) != anchor.owner || vm.readerFlags()?.seen != true) return null
        val now = vm.replyTarget() ?: return null
        if (now.isUnsent || !anchor.answers(now) || now.sender != latest.sender || now.subject != latest.subject) return null
        val mailbox = anchor.owner.email.headerLine()
        val conversation = listOf(latest.sender, latest.subject).map { it.headerLine() }
            .filter { it.isNotEmpty() }.joinToString(" · ")
        if (mailbox.isEmpty() || conversation.isEmpty()) return null
        return CommandSelection(mailbox, conversation)
    }

    fun perform(command: MailCommand, vm: Mailbox, host: SnackbarHostState,
                menu: MailCommandMenu? = null, chooseSender: () -> Unit): Boolean {
        if (command !in commands || !current(vm)) return false
        fun press(key: Int) = vm.mailShortcut(key, host, chooseSender, { null }, { false })
        when (command) {
            MailCommand.Reply, MailCommand.ReplyAll, MailCommand.Forward -> {
                if (anchor == null || place != Place.Mail) return false
                vm.reply(anchor, when (command) {
                    MailCommand.ReplyAll -> Mode.replyAll
                    MailCommand.Forward -> Mode.forward
                    else -> Mode.reply
                })
            }
            MailCommand.Snooze, MailCommand.Move, MailCommand.Labels ->
                return filing != null && menu?.file(command, filing) == true
            MailCommand.Done -> return press(KeyEvent.KEYCODE_E)
            MailCommand.Star, MailCommand.Unstar, MailCommand.MarkRead, MailCommand.MarkUnread -> {
                // The menu named one direction. If the mail no longer matches, refuse rather than apply the other.
                val now = vm.readerFlags() ?: return false
                val star = command == MailCommand.Star || command == MailCommand.Unstar
                if (flags == null || (if (star) now.starred != flags.starred else now.unread != flags.unread)) return false
                return press(if (star) KeyEvent.KEYCODE_S else KeyEvent.KEYCODE_U)
            }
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
    var filing by mutableStateOf<FilingTarget?>(null)
        private set
    val active get() = pending || session != null || choosing || filing != null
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

    fun filingShortcut(code: Int, selected: () -> Row?): Boolean {
        val command = when (code) {
            KeyEvent.KEYCODE_H -> MailCommand.Snooze
            KeyEvent.KEYCODE_V -> MailCommand.Move
            KeyEvent.KEYCODE_L -> MailCommand.Labels
            else -> return false
        }
        val row = if (vm.opened == null) selected() ?: return false else null
        val key = vm.opened ?: row?.key ?: return false
        return file(command, FilingTarget(vm, Target.One(key), row))
    }

    fun file(command: MailCommand, source: FilingTarget): Boolean {
        if (active || !source.available(command)) return false
        when (command) {
            MailCommand.Snooze -> source.more.snoozing = true
            MailCommand.Move -> source.more.moving = true
            MailCommand.Labels -> source.more.labeling = true
            else -> return false
        }
        filing = source
        return true
    }

    fun dismiss(source: FilingTarget) {
        if (filing === source) filing = null
    }

    // Choice and TextPrompt dismiss before calling back. Check ownership here, before the next frame.
    fun confirm(source: FilingTarget): Boolean {
        if (filing !== source) return false
        filing = null
        return source.current()
    }

    fun consumeWhileOpening(event: KeyEvent): Boolean {
        if (!active || !event.isPhysicalKeyDown()) return false
        if (event.keyCode == KeyEvent.KEYCODE_ESCAPE) {
            pending = false
            session = null
            choosing = false
            filing = null
        }
        return true
    }
}

@Composable internal fun mailCommandMenu(vm: Mailbox, host: SnackbarHostState): MailCommandMenu {
    val menu = remember(vm, host, vm.place, vm.listing, vm.visit) { MailCommandMenu(vm, host) }
    if (menu.pending && !menu.loading) SideEffect { menu.finishLoading() }
    menu.filing?.let { source ->
        if (!source.more.filing || !source.current()) SideEffect { menu.dismiss(source) }
        else MoreDialogs(vm, source.target, source.more) { menu.confirm(source) }
    }
    if (menu.choosing) {
        Choice("Send from", vm.accounts.map { it.id to it.email }, null, dismiss = { menu.choosing = false }) {
            menu.choosing = false
            vm.compose(it)
        }
    }
    menu.session?.let { session ->
        if (!session.current(vm)) SideEffect { menu.session = null }
        else MailCommandDialog(session, dismiss = { menu.session = null }) { command ->
            if (menu.session === session) {
                menu.session = null
                if (!session.perform(command, vm, host, menu) { menu.choosing = true }) {
                    vm.notice = Notice(when {
                        command == MailCommand.Undo -> "Undo expired"
                        command == MailCommand.Done && vm.visit?.hasNewMessage == true -> "Read the new message before marking Done"
                        command == MailCommand.MarkRead && vm.visit?.hasNewMessage == true -> "Read the new message before marking it read"
                        else -> "Conversation changed"
                    })
                }
            }
        }
    }
    return menu
}
