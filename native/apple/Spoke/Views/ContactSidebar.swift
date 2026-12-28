#if os(macOS)
import SwiftUI

/// Contact, attachments and actions follow the selection. Opens follows the
/// mailbox and remains available without a selected conversation.
struct ContactSidebar: View {
    @Environment(Workspace.self) private var model
    let collapse: () -> Void
    @State private var pane: Pane = .contact
    @State private var result: ContactResult?
    @State private var retry = 0
    @State private var activity = OpenActivitySession()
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
        let row = model.marked.isEmpty && !model.selecting ? model.selectedRow : nil
        let visit = row.flatMap { model.contactVisit(for: $0.id) }
        let scope = model.openActivityScope(accountId: model.accountId, revision: activity.revision)
        VStack(spacing: 0) {
            header
            if pane == .opens, activity.visible(in: scope) {
                ScrollView {
                    OpenActivityPane(session: activity, scope: scope, refresh: { activityRefresh &+= 1 },
                                     open: { model.requestOpenActivity($0, in: $1) })
                        .padding(.horizontal, 20).padding(.top, 10).padding(.bottom, 20)
                }
            } else if let row, let visit {
                ScrollView {
                    VStack(alignment: .leading, spacing: 20) {
                        switch pane {
                        case .contact:
                            if let result, result.visit == visit {
                                if let contact = result.contact {
                                    identity(contact, visit: visit).disabled(result.failed)
                                    if !result.failed && !model.readerVisible && !contact.followUps.isEmpty {
                                        followUps(contact.followUps, key: row.id)
                                    }
                                }
                                if result.failed {
                                    Button("Retry contact lookup") { retry &+= 1 }
                                        .buttonStyle(QuietButton())
                                } else if result.contact == nil {
                                    Text("No contact for this conversation.").foregroundStyle(MailColor.secondary)
                                }
                                if let contact = result.contact {
                                    recent(contact, visit: visit).disabled(result.failed)
                                }
                            } else {
                                Text(verbatim: row.sender).font(.system(size: 16, weight: .semibold)).lineLimit(2)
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
            } else {
                empty
            }
        }
        .foregroundStyle(MailColor.ink)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(MailColor.sidebar.opacity(0.6))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Conversation sidebar")
        .modifier(ContactLookup(visit: pane == .contact ? visit : nil, retry: retry, result: $result))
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
            ForEach(Pane.allCases.filter { $0 != .opens || activity.visible(in:
                model.openActivityScope(accountId: model.accountId, revision: activity.revision)) }, id: \.self) { item in
                let active = pane == item
                Button { pane = item } label: {
                    Image(systemName: item.icon)
                        .frame(width: 29, height: 27)
                        .foregroundStyle(active ? MailColor.ink : MailColor.muted)
                        .background(active ? MailColor.inboxSelection : .clear, in: RoundedRectangle(cornerRadius: 6))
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
            } else {
                Text("Select a conversation").foregroundStyle(MailColor.secondary)
            }
        }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
    }

    private func identity(_ contact: MailContact, visit: ContactVisit) -> some View {
        let account = visit.account
        let color = account.color
        let isNamed = !contact.name.isEmpty && contact.name != contact.email
        let monogram = (isNamed ? contact.name : contact.email).split(whereSeparator: \.isWhitespace)
            .prefix(2).compactMap(\.first).map(String.init).joined().uppercased()
        return VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .top, spacing: 10) {
                Text(verbatim: monogram).font(.system(size: 14, weight: .medium))
                    .frame(width: 36, height: 36).foregroundStyle(color)
                    .background(color.opacity(0.10), in: Circle())
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    if isNamed {
                        Text(verbatim: contact.name).font(.system(size: 15, weight: .semibold))
                            .lineLimit(2).truncationMode(.middle).textSelection(.enabled)
                    }
                    Button {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(contact.email, forType: .string)
                        model.announce("Email address copied")
                    } label: {
                        Text(verbatim: contact.email).mailAddressLayout().lineLimit(2).truncationMode(.middle)
                            .multilineTextAlignment(.leading)
                            .font(.system(size: 12, weight: isNamed ? .regular : .medium))
                            .foregroundStyle(isNamed ? MailColor.muted : MailColor.ink)
                    }
                    .buttonStyle(.plain).help("Copy " + contact.email)
                    .accessibilityLabel("Copy email address, " + contact.email)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            if model.editor?.replyThread == nil {
                Button { model.writeTo(contact, for: visit.key) } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                        Image(systemName: "square.and.pencil").font(.system(size: 12))
                        Text("New message")
                            .multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }.font(.system(size: 12, weight: .medium)).foregroundStyle(MailColor.read)
                        .padding(.vertical, 7).padding(.horizontal, 4).contentShape(Rectangle())
                }
                .buttonStyle(QuietButton()).help("New message from " + account.email).padding(.leading, 42)
                .accessibilityLabel("New message to \(contact.email) from \(account.email)")
                .accessibilityIdentifier("contact.compose").disabled(model.working)
            }
        }
    }

    private func section(_ name: String) -> some View {
        Text(name).font(.system(size: 12, weight: .medium))
            .foregroundStyle(MailColor.muted).accessibilityAddTraits(.isHeader)
    }

    private func recent(_ contact: MailContact, visit: ContactVisit) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            let account = visit.account
            let label = MailAccount.inboxLabels(model.accounts)[account.id] ?? account.shortName
            section("Recent in " + label)
                .lineLimit(1).truncationMode(.middle).help(account.email)
                .accessibilityLabel("Recent conversations in " + account.inboxAccessibilityName)
                .padding(.bottom, 3)
            if contact.recent.isEmpty {
                Text("No other conversations in this mailbox.").font(.system(size: 13))
                    .foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
            }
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
                    .padding(.vertical, 6).padding(.horizontal, 6).contentShape(Rectangle())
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
            command(.replyAll)
            command(.forward)
            command(.summarize)
            Divider().padding(.vertical, 8)
            command(.snooze)
            command(.move)
            command(.archive)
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
                Text(item.spec.2).font(.system(size: 11, design: .monospaced)).foregroundStyle(MailColor.secondary)
            }
            .font(.system(size: 13)).padding(.horizontal, 6).frame(minHeight: 28).contentShape(Rectangle())
        }
        .buttonStyle(QuietButton()).padding(.horizontal, -6)
        .disabled(model.working || !item.available(in: model))
        .accessibilityIdentifier("context." + item.rawValue)
    }
}
#endif
