#if os(macOS)
import SwiftUI

/// Contact, attachments and actions follow the selection. Opens follows the
/// mailbox and remains available without a selected conversation.
struct ContactSidebar: View {
    @Environment(Workspace.self) private var model
    let activity: OpenActivitySession
    let collapse: () -> Void
    @State private var pane: Pane = .contact
    @State private var result: ContactResult?
    @State private var retry = 0
    @State private var activityRefresh = 0

    private enum Pane: String, CaseIterable {
        case contact = "Contact", files = "Attachments", actions = "Actions", opens = "Opens"
        var icon: String {
            switch self {
            case .contact: "person.crop.circle"
            case .files: "paperclip"
            case .actions: "bolt"
            case .opens: "eye"
            }
        }
    }

    var body: some View {
        if let editor = model.editor, let thread = editor.replyThread {
            // While writing, the underlying reader and its controls are inactive.
            // Don't show its files, actions or contact beside a different draft.
            let key = MailKey(accountId: editor.account.id, threadId: thread)
            let visit = model.contactVisit(for: key)
            ScrollView {
                if let visit, let contact = result?.visit == visit ? result?.contact : visit.replySender {
                    VStack(alignment: .leading, spacing: 20) {
                        identity(contact, visit: visit)
                        if !contact.recent.isEmpty {
                            recent(contact, visit: visit)
                        }
                    }
                    .padding(.horizontal, 20).padding(.top, 76).padding(.bottom, 20)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .foregroundStyle(MailColor.ink)
            .background(MailColor.sidebar)
            .modifier(ContactLookup(visit: visit, retry: 0, result: $result))
        } else {
            selectionSidebar
        }
    }

    @ViewBuilder private var selectionSidebar: some View {
        let row = model.marked.isEmpty && !model.selecting ? model.selectedRow : nil
        let visit = pane == .opens ? nil : row.flatMap { model.contactDisplayVisit(for: $0.id) }
        let refreshing = visit.map { model.isOpeningContact($0.key) } ?? false
        let showContact = pane == .contact && result?.canDisplay(for: visit, messages: model.messages) == true
        let scope = model.openActivityScope(accountId: model.accountId, revision: activity.revision)
        VStack(spacing: 0) {
            header
            if pane == .opens, activity.visible(in: scope) {
                ScrollView {
                    OpenActivityPane(session: activity, scope: scope, refresh: { activityRefresh &+= 1 },
                                     open: { model.requestOpenActivity($0, in: $1) })
                        .padding(.horizontal, 20).padding(.top, 10).padding(.bottom, 20)
                }
            } else if pane == .contact, let row, !showContact, visit != nil || model.isOpeningContact(row.id) {
                // Keep the name in place without building the contact scroller during a thread switch.
                Text(verbatim: row.sender)
                    .font(.system(size: 16, weight: .semibold))
                    .lineLimit(2).truncationMode(.middle).multilineTextAlignment(.center)
                    .padding(.horizontal, 20).padding(.top, 80)
            } else if let row, let visit {
                ScrollView {
                    VStack(alignment: .leading, spacing: 20) {
                        switch pane {
                        case .contact:
                            if let result, showContact {
                                let inactive = result.failed || result.visit != visit
                                if let contact = result.contact {
                                    identity(contact, visit: result.visit).disabled(inactive)
                                    if !inactive && !model.readerVisible && !contact.followUps.isEmpty {
                                        followUps(contact.followUps, key: row.id)
                                    }
                                }
                                if result.failed {
                                    Button("Retry contact lookup") { retry &+= 1 }
                                        .buttonStyle(QuietButton())
                                } else if result.contact == nil {
                                    Text("No contact for this conversation.").foregroundStyle(MailColor.secondary)
                                }
                                if let contact = result.contact, !contact.recent.isEmpty {
                                    recent(contact, visit: result.visit).disabled(inactive)
                                }
                            }
                        case .files:
                            attachments(model.messages.filter {
                                $0.accountId == row.accountId && $0.threadId == row.threadId &&
                                    $0.folder != "drafts" && !$0.attachments.isEmpty
                            })
                        case .actions:
                            actions(row, visit: visit)
                        case .opens:
                            EmptyView()
                        }
                    }
                    .padding(.horizontal, 20).padding(.top, 10).padding(.bottom, 20)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .id(row.id)
                .disabled(refreshing)
            } else if model.rows.isEmpty, activity.visible(in: scope) {
                Button("Recent opens") { pane = .opens }
                    .buttonStyle(QuietButton()).padding(.top, 12)
            } else {
                empty
            }
        }
        .foregroundStyle(MailColor.ink)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(MailColor.sidebar)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Conversation sidebar")
        .modifier(ContactLookup(visit: pane == .contact ? visit : nil, retry: retry, result: $result,
                                refreshing: refreshing))
        .modifier(OpenActivityLookup(session: activity, accountId: model.accountId,
                                     opened: pane == .opens, refresh: activityRefresh))
        .onChange(of: activity.visible(in: scope)) { _, visible in
            if !visible, pane == .opens { pane = .contact }
        }
    }

    private var header: some View {
        HStack(spacing: 4) {
            Button(action: collapse) {
                Image(systemName: "sidebar.right").frame(width: 28, height: 28).contentShape(Rectangle())
            }
            .help("Hide contact sidebar  ⌘.").accessibilityLabel("Hide contact sidebar")
            .accessibilityIdentifier("sidebar.toggleContact")
            Spacer(minLength: 10)
            ForEach(Pane.allCases.filter { $0 != .opens ? !model.rows.isEmpty : activity.visible(in:
                model.openActivityScope(accountId: model.accountId, revision: activity.revision)) }, id: \.self) { item in
                let active = pane == item
                Button { pane = item } label: {
                    Image(systemName: item.icon)
                        .frame(width: 29, height: 27)
                        .foregroundStyle(active ? MailColor.accent : MailColor.muted)
                        .background(active ? MailColor.wash : .clear, in: RoundedRectangle(cornerRadius: 6))
                        .contentShape(Rectangle())
                }
                .accessibilityLabel(item.rawValue).help(item == .opens ? "Recent opens" : item.rawValue)
                .accessibilityAddTraits(active ? .isSelected : [])
                .accessibilityIdentifier("sidebar." + item.rawValue)
            }
        }
        .font(.system(size: 14)).foregroundStyle(MailColor.muted).buttonStyle(QuietButton())
        .padding(.horizontal, 12).frame(height: DesktopColumns.bar)

    }

    private var empty: some View {
        VStack(alignment: .leading, spacing: 16) {
            if !model.marked.isEmpty {
                Text("\(model.marked.count) selected").font(.headline)
                command(.archive)
                command(.snooze)
                command(.move)
            } else if model.hasNewMessage {
                Button("Show new message") { model.revealLatest() }
                    .buttonStyle(QuietButton())
            } else if model.selectedRow != nil {
                if model.threadFailure != nil {
                    Text("Contact unavailable").foregroundStyle(MailColor.secondary)
                }
            } else if !model.rows.isEmpty {
                Text("Select a conversation").foregroundStyle(MailColor.secondary)
            }
        }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
    }

    private func identity(_ contact: MailContact, visit: ContactVisit) -> some View {
        let account = visit.account
        let isNamed = !contact.name.isEmpty && contact.name != contact.email
        return VStack(spacing: 0) {
            ContactPortrait(name: contact.name, address: contact.email, size: 58)
                .padding(.bottom, 12)
            if isNamed {
                Text(verbatim: contact.name).font(.system(size: 16, weight: .semibold))
                    .lineLimit(2).truncationMode(.middle).textSelection(.enabled)
                    .padding(.bottom, 2)
            }
            Button {
                guard model.contactVisit(for: visit.key) == visit else { return }
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(contact.email, forType: .string)
                model.announce("Email address copied")
            } label: {
                Text(verbatim: contact.email).mailAddressLayout().lineLimit(2).truncationMode(.middle)
                    .font(.system(size: 12.5, weight: isNamed ? .regular : .medium))
                    .foregroundStyle(isNamed ? MailColor.muted : MailColor.ink)
                    .padding(.vertical, 3).padding(.horizontal, 5)
                    .contentShape(Rectangle())
            }
            .buttonStyle(QuietButton()).help("Copy " + contact.email)
            .accessibilityLabel("Copy email address, " + contact.email)
            if model.editor?.replyThread == nil {
                Button { model.writeTo(contact, for: visit.key) } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "envelope")
                        Text("New message")
                    }
                    .font(.system(size: 12, weight: .medium))
                    .padding(.horizontal, 13).frame(minHeight: 30)
                    .contentShape(Rectangle())
                }
                .buttonStyle(QuietButton())
                .background(MailColor.raised, in: RoundedRectangle(cornerRadius: 8))
                .overlay { RoundedRectangle(cornerRadius: 8).strokeBorder(MailColor.ink.opacity(0.13), lineWidth: 0.75).allowsHitTesting(false) }
                .help("New message from " + account.email)
                .accessibilityLabel("New message to \(contact.email) from \(account.email)")
                .desktopIdentifier("contact.compose").disabled(model.working)
                .padding(.top, 12)
            }
        }
        .multilineTextAlignment(.center)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity)
    }

    private func section(_ name: String) -> some View {
        Text(name).font(.system(size: 12, weight: .medium))
            .foregroundStyle(MailColor.muted).accessibilityAddTraits(.isHeader)
    }

    private func recent(_ contact: MailContact, visit: ContactVisit) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            let account = visit.account
            let label = MailAccount.inboxLabels(model.accounts)[account.id] ?? account.shortName
            Rectangle().fill(MailColor.line).frame(height: 1).padding(.bottom, 13)
            section("Recent in " + label)
                .lineLimit(1).truncationMode(.middle).help(account.email)
                .accessibilityLabel("Recent conversations in " + account.inboxAccessibilityName)
                .padding(.bottom, 3)
            ForEach(contact.recent) { thread in
                Button {
                    model.openRelated(thread, for: visit.key)
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(verbatim: thread.subject.isEmpty ? "(No subject)" : thread.subject)
                            .font(.system(size: 13, weight: thread.unread ? .semibold : .regular))
                            .lineLimit(2).multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                        Text(Date(unixSeconds: thread.at), format: .dateTime.month(.abbreviated).day())
                            .font(.system(size: 11)).foregroundStyle(MailColor.secondary).fixedSize()
                    }
                    .padding(.vertical, 8).padding(.horizontal, 6).contentShape(Rectangle())
                }
                .buttonStyle(QuietButton()).disabled(model.working)
                .padding(.horizontal, -6).help(thread.subject)
                .accessibilityIdentifier("contact.recent")
            }
        }
    }

    private func attachments(_ files: [MailMessage]) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            section("Attachments")
            if files.isEmpty {
                Text(model.messages.isEmpty ? "Open the conversation to see files." : "No attachments in this conversation.")
                    .foregroundStyle(MailColor.secondary)
            }
            ForEach(files) { message in
                MessageAttachments(record: message).id(message.id)
            }
        }
    }

    private func followUps(_ items: [FollowUp], key: MailKey) -> some View {
        TimelineView(.periodic(from: Date(), by: 60)) { timeline in
            VStack(alignment: .leading, spacing: 12) {
                section("Follow-ups")
                ForEach(items, id: \.draftId) { item in
                    FollowUpControls(target: .init(key: key, followUp: item), now: timeline.date, shortcuts: false)
                }
            }
        }
    }

    private func actions(_ row: MailRow, visit: ContactVisit) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: row.subject).font(.headline).lineLimit(3).padding(.bottom, 10)
            command(.reply)
            if MailCommand.replyAll.available(in: model) { command(.replyAll) }
            command(.forward)
            command(.summarize)
            Divider().padding(.vertical, 8)
            command(.snooze)
            command(.move)
            if MailCommand.archive.available(in: model) { command(.archive) }
            if MailCommand.moveToInbox.available(in: model) { command(.moveToInbox) }
            section("Group").padding(.top, 20)
            Menu {
                ForEach([MailView.important, .needsReply, .waiting, .newsletters]) { group in
                    Button(group.title) { model.classify(group.rawValue, key: visit.key) }
                }
                Button("Other") { model.classify("other", key: visit.key) }
                Divider()
                Button("Use automatic group") { model.classify(nil, key: visit.key) }
            } label: {
                Text(MailView(rawValue: row.category)?.title ?? "Other")
            }
            .menuStyle(.borderlessButton).fixedSize()
            Text(verbatim: row.reason).foregroundStyle(MailColor.secondary)
                .font(.system(size: 12)).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func command(_ item: MailCommand) -> some View {
        Button { item.run(in: model) } label: {
            HStack(spacing: 8) {
                Image(systemName: item.spec.1).frame(width: 16)
                let name = item == .reply && model.accounts.count > 1 ? model.currentAccount?.shortName : nil
                Text(verbatim: item.label(in: model) + (name.map { " · " + $0 } ?? "")).lineLimit(1)
                Spacer(minLength: 0)
                Text(item.shortcut(in: model)).font(.system(size: 11, design: .monospaced)).foregroundStyle(MailColor.secondary)
            }
            .font(.system(size: 13)).padding(.horizontal, 6).frame(minHeight: 28).contentShape(Rectangle())
        }
        .buttonStyle(QuietButton()).padding(.horizontal, -6)
        .disabled(model.working || !item.available(in: model))
        .accessibilityIdentifier("context." + item.rawValue)
    }
}
#endif
