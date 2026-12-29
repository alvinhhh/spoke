#if os(iOS)
import SwiftUI
import UniformTypeIdentifiers

private struct ContactPaneKey: EnvironmentKey {
    static let defaultValue: Binding<Bool>? = nil
}

extension EnvironmentValues {
    /// Set only where the contact has its own column. Elsewhere it opens over the reader.
    var contactPane: Binding<Bool>? {
        get { self[ContactPaneKey.self] }
        set { self[ContactPaneKey.self] = newValue }
    }
}

/// Shows or hides the contact column. Without one it opens a popover, which
/// the system turns into a sheet on iPhone and in narrow windows.
struct ContactButton: View {
    @Environment(\.contactPane) private var pane
    @Environment(\.dynamicTypeSize) private var textSize
    @State private var presented = false
    @State private var next: (() -> Void)?

    var body: some View {
        let open = pane?.wrappedValue == true
        Button {
            if let pane { pane.wrappedValue.toggle() } else { presented = true }
        } label: {
            Image(systemName: open ? "person.crop.circle.fill" : "person.crop.circle")
                .font(.body).foregroundStyle(MailColor.secondary).touchTarget()
        }
        .buttonStyle(.plain)
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .accessibilityLabel(open ? "Hide contact" : "Show contact")
        .accessibilityIdentifier("reader.contact")
        .onChange(of: pane != nil) { presented = false }
        .popover(isPresented: $presented) {
            MobileContact(close: { presented = false }) { action in
                next = action
                presented = false
            }
            .frame(idealWidth: 340, idealHeight: 480)
            .presentationDetents(textSize.isAccessibilitySize ? [.large] : [.medium, .large])
            .presentationBackground(MailColor.paper)
            .onDisappear {
                // The composer can't open until this presentation is gone.
                next?()
                next = nil
            }
        }
    }
}

/// The sender of the selected conversation, from mail already on this device.
/// Looking someone up doesn't open or mark any of their mail.
struct MobileContact: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.horizontalSizeClass) private var width
    @Environment(\.verticalSizeClass) private var height
    let close: () -> Void
    var perform: (@escaping () -> Void) -> Void = { $0() }
    @State private var result: ContactResult?
    @State private var retry = 0
    @State private var copied: ContactVisit?
    @State private var activity = OpenActivitySession()
    @State private var showingOpens = false
    @State private var activityRefresh = 0

    var body: some View {
        let row = model.marked.isEmpty && !model.selecting ? model.selectedRow : nil
        let visit = row.flatMap { model.contactDisplayVisit(for: $0.id) }
        let refreshing = visit.map { model.isOpeningContact($0.key) } ?? false
        let current = result?.visit == visit ? result : nil
        let contact = current?.contact
        let failed = current?.failed == true
        let scope = model.openActivityScope(accountId: model.accountId, revision: activity.revision)
        let opens = showingOpens && activity.visible(in: scope)
        // Leave the full height for scrolling in landscape and at accessibility sizes.
        let pinCompose = width == .compact && height == .regular && !textSize.isAccessibilitySize
        VStack(spacing: 0) {
            HStack {
                Text(opens ? "Opens" : "Contact").font(.headline).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                if activity.visible(in: scope) {
                    Button { showingOpens.toggle() } label: {
                        Image(systemName: opens ? "person.crop.circle" : "eye")
                            .font(.body).foregroundStyle(MailColor.secondary).touchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(opens ? "Show contact" : "Recent opens")
                    .help(opens ? "Show contact" : "Recent opens")
                    .accessibilityIdentifier("contact.opens")
                }
                Button(action: close) {
                    Image(systemName: "xmark").font(.callout.weight(.medium))
                        .foregroundStyle(MailColor.secondary).touchTarget()
                }
                .buttonStyle(.plain).accessibilityLabel("Close contact")
                .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            }
            .padding(.leading, 18).padding(.trailing, 6)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if opens {
                        OpenActivityPane(session: activity, scope: scope, refresh: { activityRefresh &+= 1 },
                                         open: { model.requestOpenActivity($0, in: $1); close() })
                    } else if let row, let visit {
                        if let contact {
                            identity(contact, visit: visit).disabled(failed)
                            if !pinCompose { compose(contact, visit: visit).disabled(failed) }
                        }
                        if failed {
                            Button { retry &+= 1 } label: { Text("Retry contact lookup").touchTarget() }
                        } else if current == nil {
                            Text(verbatim: row.sender).font(.title3.weight(.semibold))
                        } else if contact == nil {
                            Text("No contact for this conversation.").foregroundStyle(MailColor.secondary)
                        }
                        if let contact { recent(contact, visit: visit).disabled(failed) }
                    } else if let row, model.hasNewMessage {
                        Button {
                            guard model.selectedRow?.id == row.id, !model.selecting, model.marked.isEmpty else { return }
                            model.revealLatest()
                        } label: { Text("Show new message").touchTarget() }
                    } else if row != nil {
                        if model.threadFailure != nil {
                            Text("Contact unavailable").foregroundStyle(MailColor.secondary)
                        }
                    } else {
                        Text("No conversation selected").foregroundStyle(MailColor.secondary)
                    }
                }
                .padding(18)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .id(visit?.key)
            .disabled(!opens && refreshing)
            if !opens, pinCompose, let visit, let contact {
                compose(contact, visit: visit).disabled(failed || refreshing)
                    .padding(.horizontal, 18).padding(.vertical, 8)
            }
        }
        .foregroundStyle(MailColor.ink)
        .background(MailColor.paper)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Contact")
        .modifier(ContactLookup(visit: opens ? nil : visit, retry: retry, result: $result,
                                refreshing: refreshing))
        .modifier(OpenActivityLookup(session: activity, accountId: model.accountId,
                                     opened: showingOpens, refresh: activityRefresh))
        .onChange(of: activity.visible(in: scope)) { _, visible in
            if !visible { showingOpens = false }
        }
    }

    private func identity(_ contact: MailContact, visit: ContactVisit) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(verbatim: contact.name).mailAddressLayout().font(.title3.weight(.semibold))
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            Button {
                guard model.canActOnContact(visit) else { return }
                UIPasteboard.general.setItems([[UTType.utf8PlainText.identifier: contact.email]],
                                              options: [.localOnly: true])
                copied = visit
                AccessibilityNotification.Announcement("Address copied").post()
            } label: {
                HStack(spacing: 8) {
                    Text(verbatim: contact.email).mailAddressLayout().multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                    Image(systemName: copied == visit ? "checkmark" : "doc.on.doc").font(.footnote)
                }
                .font(.callout).foregroundStyle(MailColor.secondary)
                .frame(maxWidth: .infinity, alignment: .leading).touchTarget()
            }
            .buttonStyle(.plain)
            .disabled(!model.canActOnContact(visit))
            .accessibilityLabel("Copy address, " + contact.email)
            .task(id: copied) {
                guard copied == visit else { return }
                do { try await Task.sleep(for: .seconds(2)) } catch { return }
                copied = nil
            }
        }
    }

    private func compose(_ contact: MailContact, visit: ContactVisit) -> some View {
        let account = visit.account
        return Button { perform { model.writeTo(contact, for: visit.key) } } label: {
            Label("New message · " + account.shortName, systemImage: "square.and.pencil")
                .lineLimit(textSize.isAccessibilitySize ? nil : 2).truncationMode(.middle)
                .multilineTextAlignment(.center).mailAddressLayout()
                .font(.callout.weight(.semibold)).padding(.horizontal, 10).padding(.vertical, 8)
                .frame(maxWidth: .infinity, minHeight: 48)
                .background(MailColor.field, in: RoundedRectangle(cornerRadius: 12))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!model.canActOnContact(visit) || model.working)
        .accessibilityLabel("New message to \(contact.email) from \(account.email)")
        .accessibilityIdentifier("contact.compose")
    }

    private func recent(_ contact: MailContact, visit: ContactVisit) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: "Recent in " + visit.account.shortName)
                .lineLimit(textSize.isAccessibilitySize ? nil : 2).truncationMode(.middle)
                .mailAddressLayout().font(.footnote.weight(.medium))
                .foregroundStyle(MailColor.secondary).accessibilityAddTraits(.isHeader)
            if contact.recent.isEmpty {
                Text("No other conversations in this mailbox.")
                    .font(.callout).foregroundStyle(MailColor.secondary).padding(.top, 4)
            }
            ForEach(contact.recent) { thread in
                Button { perform { model.openRelated(thread, for: visit.key) } } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: thread.subject.isEmpty ? "(No subject)" : thread.subject)
                            .font(.callout.weight(thread.unread ? .semibold : .regular))
                            .lineLimit(textSize.isAccessibilitySize ? nil : 2).multilineTextAlignment(.leading)
                        Text(day(thread.at)).font(.footnote).foregroundStyle(MailColor.secondary)
                    }
                    .padding(.vertical, 6)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(RowPress())
                .disabled(!model.canActOnContact(visit) || model.working)
                .accessibilityValue(thread.unread ? "Unread" : "")
                .accessibilityIdentifier("contact.recent")
            }
        }
    }

    private func day(_ seconds: Int64) -> String {
        let date = Date(unixSeconds: seconds)
        let style = Date.FormatStyle.dateTime.month(.abbreviated).day()
        return date.formatted(Calendar.current.isDate(date, equalTo: .now, toGranularity: .year) ? style : style.year())
    }
}
#endif
