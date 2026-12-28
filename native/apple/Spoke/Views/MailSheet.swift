import SwiftUI

struct SheetFrame<Content: View>: View {
    let title: String
    let doneTitle: String
    let done: () -> Void
    let content: Content
    init(_ title: String, doneTitle: String = "Done", done: @escaping () -> Void, @ViewBuilder content: () -> Content) {
        self.title = title
        self.doneTitle = doneTitle
        self.done = done
        self.content = content()
    }
    var body: some View {
        VStack(spacing: 0) {
            #if os(macOS)
            HStack(spacing: 8) {
                Text(verbatim: title)
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(MailColor.ink)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                Button(action: done) {
                    if doneTitle == "Done" {
                        Image(systemName: "xmark").font(.system(size: 11, weight: .semibold))
                            .frame(width: 26, height: 26)
                    } else {
                        Text(doneTitle).font(.system(size: 13, weight: .medium))
                            .padding(.horizontal, 8).frame(height: 26)
                    }
                }
                .accessibilityLabel(doneTitle == "Done" ? "Close" : doneTitle)
                .help(doneTitle == "Done" ? "Close" : doneTitle)
                .keyboardShortcut(.cancelAction)
                .buttonStyle(QuietButton())
                .foregroundStyle(MailColor.muted)
            }
            .padding(.leading, 19).padding(.trailing, 12)
            .frame(height: 48)
            MailColor.line.frame(height: 1)
            #else
            HStack {
                Text(title).font(.title3.bold()).accessibilityAddTraits(.isHeader)
                Spacer()
                Button(doneTitle, action: done)
                    .buttonStyle(.borderless).foregroundStyle(MailColor.ink)
                    .keyboardShortcut(.cancelAction).touchTarget()
            }.padding(17)
            Divider()
            #endif
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        #if os(macOS)
        .frame(minWidth: 460, idealWidth: 490, minHeight: 435, idealHeight: 535)
        .background(MailColor.paper)
        .presentationBackground(MailColor.paper)
        #endif
    }
}

struct MailSheet: View {
    @Environment(Workspace.self) private var model
    let screen: Workspace.Screen
    @State private var date = TimeSheet.minute(Date(timeIntervalSinceNow: 3600))
    @State private var snoozeProblem: String?
    @State private var label = ""
    @State private var uncertain: DeliveryIssues.Unconfirmed?
    private func close() { model.sheet = nil }

    var body: some View {
        switch screen {
        case .commands: Palette()
        case .folders: SheetFrame("Mailboxes", done: close) { Sidebar(isModal: true).modifier(InboxCountSource()) }
        case .options, .accounts: SettingsPane()
        case .firstServer, .servers: ServerSetup(existing: model.serverAccount)
        case .connect: SheetFrame("Add account", done: close) { ConnectionPane() }
        case .drafts: SheetFrame("Drafts", done: close) { DraftList() }
        case .threadDrafts: ThreadDraftSheet()
        case .related: SheetFrame("Conversation", done: close) { RelatedConversation().id(model.relatedRefresh) }
        case .outbox: queue
        case .snooze: snooze
        case .followUp: FollowUpTime()
        case .chooseFrom: chooseFrom
        case .label: move
        case .autoLabels:
            if let context = model.labelContext, model.accounts.contains(where: { $0.id == context.account.id }) {
                AutoLabels(account: context.account, context: context)
            } else {
                SheetFrame("Auto-labels", done: close) { Text("Open a conversation to review its labels.") }
            }
        case .saved: SavedSearches()
        case .ai:
            if let account = model.accounts.first(where: { $0.id == model.setupAccount }) {
                AISettings(account: account)
            } else {
                SheetFrame("Set up AI", done: close) { Text("Select an account in Settings.") }
            }
        }
    }

    private var chooseFrom: some View {
        let options = model.accounts.filter {
            (model.pendingMode == .new || model.selection?.accountId == $0.id) && model.senderChoices[$0] != nil
        }
        #if os(macOS)
        return SenderChoices(
            senders: options.map { .init(account: $0, addresses: model.senderChoices[$0] ?? []) },
            working: model.working,
            choose: { account, address in model.compose(model.pendingMode, from: account, address: address) },
            close: close)
        #else
        return SheetFrame("Send from", done: close) {
            List {
                ForEach(options) { account in
                    let addresses = model.senderChoices[account] ?? []
                    Section {
                        ForEach(addresses, id: \.self) { address in
                            Button {
                                model.compose(model.pendingMode, from: account, address: address)
                            } label: {
                                Text(verbatim: address).foregroundStyle(MailColor.ink)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(.vertical, 6).contentShape(Rectangle())
                            }
                            .buttonStyle(.borderless).disabled(model.working)
                        }
                    } header: {
                        if account.sample || addresses.count > 1 {
                            Text(verbatim: account.sampleLabel).textCase(nil)
                        }
                    }
                }
            }
        }
        #endif
    }
    private var queue: some View {
        SheetFrame("Outbox", done: close) {
            if model.outbox.isEmpty {
                ContentUnavailableView("Outbox is empty", systemImage: "tray.and.arrow.up")
            } else {
                List {
                    Text("Scheduled mail waits for this device to wake and reconnect.").font(.callout).foregroundStyle(.secondary)
                    ForEach(model.outbox) { item in
                        VStack(alignment: .leading, spacing: 7) {
                            Text(item.subject.isEmpty ? "(No subject)" : item.subject).font(.headline)
                            if let a = model.accounts.first(where: { $0.id == item.accountId }) { AccountMark(account: a) }
                            if item.state == "uncertain" {
                                Text("Delivery unconfirmed. Check Sent before trying again.").foregroundStyle(.orange)
                                if let item = model.delivery[item.accountId]?.uncertain.first(where: { $0.draftId == item.draftId }) {
                                    if item.replied { Text("A recipient has already replied.").font(.callout) }
                                    Button("Return to Drafts…") { uncertain = item }.buttonStyle(.borderless)
                                }
                            } else if item.state == "sending" {
                                Text("Submitting to provider")
                            } else {
                                Text(item.state == "failed" ? "Couldn’t send" : item.date.formatted()).foregroundStyle(.secondary)
                                Button(item.state == "failed" ? "Edit draft" : "Cancel send") {
                                    Task {
                                        do { try await model.restore(item) }
                                        catch { model.show(error) }
                                    }
                                }.buttonStyle(.borderless)
                            }
                        }.padding(.vertical, 7)
                    }
                }
            }
        }.task { try? await model.loadSideLists() }
            .mailPrompt("Move this message to Drafts?", isPresented: Binding(get: { uncertain != nil },
                set: { if !$0 { uncertain = nil } }), titleVisibility: .visible, presenting: uncertain) { item in
                MailPromptAction("Move to Drafts") {
                    Task {
                        do { try await model.withdraw(item) }
                        catch { model.show(error) }
                    }
                }
                MailPromptAction("Cancel", role: .cancel) {}
            } message: { _ in
                Text("It may already have been delivered. This won’t recall it. Sending again could deliver a second copy.")
            }
    }

    private var snooze: some View {
        #if os(macOS)
        return SnoozeChoices(
            date: $date, problem: $snoozeProblem, returnsToInbox: model.folder == .snoozed,
            choose: snoozeUntil, close: close)
        #else
        return SheetFrame("Snooze", done: close) {
            Form {
                Section {
                    Button("In one hour") { snoozeUntil(Date(timeIntervalSinceNow: 3600)) }
                    Button("Tomorrow morning") {
                        if let tomorrow = Calendar.current.date(byAdding: .day, value: 1, to: Date()),
                           let nine = Calendar.current.date(bySettingHour: 9, minute: 0, second: 0, of: tomorrow) {
                            snoozeUntil(nine)
                        }
                    }
                    if model.folder == .snoozed { Button("Return to Inbox") { snoozeUntil(nil) } }
                }
                Section {
                    DatePicker("Until", selection: $date, in: min(date, Date())...)
                        .onChange(of: date) { snoozeProblem = nil }
                    Button("Snooze until \(date.formatted())") { snoozeUntil(TimeSheet.minute(date)) }
                        .keyboardShortcut(.defaultAction)
                } footer: {
                    if let snoozeProblem { Text(snoozeProblem) }
                    else { Text("Snooze applies on this device.") }
                }
            }.formStyle(.grouped)
        }
        #endif
    }
    private func snoozeUntil(_ date: Date?) {
        if let message = TimeSheet.timeProblem(for: date, now: Date()) {
            snoozeProblem = message
            AccessibilityNotification.Announcement(message).post()
            return
        }
        model.snooze(to: date ?? Date(timeIntervalSince1970: 0), keys: model.snoozeKeys)
        close()
    }

    private var move: some View {
        let count = model.filingKeys.count
        #if os(macOS)
        return FilingChoices(
            situation: .init(
                count: count, inInbox: model.areInInbox(model.filingKeys),
                canMarkDone: model.canMarkDone(model.filingKeys), working: model.working),
            isOpen: model.sheet == .label, label: $label,
            move: { action, notice in model.file(action, label: notice); close() },
            changeLabel: changeLabel, close: close)
        #else
        return SheetFrame("Move or label", done: close) {
            Form {
                if count == 0 {
                    Text("The selection changed. Close this window and select the conversation again.")
                }
                Section(count > 1 ? "Move \(count) conversations to" : "Move to") {
                    Button("Inbox") { model.file(.restore, label: "Moved to Inbox"); close() }
                    if model.areInInbox(model.filingKeys) {
                        Button("Done") { model.file(.archive, label: "Done"); close() }
                            .disabled(!model.canMarkDone(model.filingKeys))
                    }
                    Button("Trash") { model.file(.trash, label: "Moved to Trash"); close() }
                }
                Section {
                    TextField("Label", text: $label)
                    Button("Add label") { changeLabel(true) }.disabled(label.trimmingCharacters(in: .whitespaces).isEmpty)
                    Button("Remove label") { changeLabel(false) }.disabled(label.trimmingCharacters(in: .whitespaces).isEmpty)
                } footer: { Text("Use an existing provider label or category.") }
            }.formStyle(.grouped)
                .disabled(model.working || count == 0)
        }
        #endif
    }
    private func changeLabel(_ add: Bool) {
        model.file(.init(kind: "label", value: add, label: label.trimmingCharacters(in: .whitespaces)), label: add ? "Label added" : "Label removed")
        close()
    }
}

struct SavedSearches: View {
    @Environment(Workspace.self) private var model
    @State private var name = ""
    @State private var filter = ""
    var body: some View {
        SheetFrame("Saved searches", done: { model.sheet = nil }) {
            Form {
                Section(model.searchScope) {
                    TextField("Name", text: $name)
                    TextField("Search filters", text: $filter)
                    Button("Save") { save(name, filter) }.disabled(name.isEmpty || filter.isEmpty)
                }
                ForEach(model.savedSearches.keys.sorted(), id: \.self) { key in
                    HStack {
                        Button(key) {
                            model.navigate(.all, account: model.accountId, search: model.savedSearches[key] ?? "")
                            model.sheet = nil
                        }
                        Spacer()
                        Button("Remove", role: .destructive) { save(key, nil) }
                    }.buttonStyle(.borderless)
                }
            }.formStyle(.grouped)
        }.onAppear { filter = model.query }
    }
    private func save(_ name: String, _ query: String?) {
        Task {
            do { try await model.saveSearch(name: name, filter: query); self.name = "" }
            catch { model.show(error) }
        }
    }
}

private struct RelatedConversation: View {
    @Environment(Workspace.self) private var model
    @State private var messages: [MailMessage]?
    @State private var failed = false
    @State private var attempt = 0

    var body: some View {
        Group {
            if let thread = model.relatedThread, let visit = thread.visit, model.canReadRelated(thread) {
                Group {
                    if let messages, let latest = messages.first {
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 18) {
                                VStack(alignment: .leading, spacing: 5) {
                                    Text(verbatim: latest.subject.isEmpty ? "(No subject)" : latest.subject)
                                        .font(.title2.bold()).accessibilityAddTraits(.isHeader)
                                    Text(verbatim: visit.account.email).font(.callout).foregroundStyle(MailColor.muted)
                                }
                                ForEach(messages) { record in
                                    Divider()
                                    MessageCard(record: record, reviewsLinks: true)
                                }
                            }.padding(22)
                        }
                        .accessibilityIdentifier("contact.conversation")
                    } else if failed {
                        Button("Retry opening conversation") { attempt += 1 }
                    } else if messages == nil {
                        ProgressView("Opening conversation")
                    } else {
                        unavailable
                    }
                }
                .task(id: attempt) {
                    failed = false
                    do { messages = try await model.relatedMessages(thread) }
                    catch { if !Task.isCancelled { failed = true } }
                }
            } else {
                unavailable
            }
        }
        #if os(macOS)
        .frame(minWidth: 560, idealWidth: 680, minHeight: 360, idealHeight: 520)
        #endif
    }

    private var unavailable: some View {
        ContentUnavailableView("Conversation unavailable", systemImage: "envelope")
    }
}
