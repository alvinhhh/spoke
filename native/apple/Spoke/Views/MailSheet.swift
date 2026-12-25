import SwiftUI

struct SheetFrame<Content: View>: View {
    let title: String
    let done: () -> Void
    let content: Content
    init(_ title: String, done: @escaping () -> Void, @ViewBuilder content: () -> Content) {
        self.title = title
        self.done = done
        self.content = content()
    }
    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(title).font(.title3.bold()).accessibilityAddTraits(.isHeader)
                Spacer()
                Button("Done", action: done).buttonStyle(.borderless).keyboardShortcut(.cancelAction)
            }.padding(17)
            Divider()
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        #if os(macOS)
        .frame(minWidth: 460, idealWidth: 490, minHeight: 435, idealHeight: 535)
        #endif
    }
}

struct MailSheet: View {
    @Environment(Workspace.self) private var model
    let screen: Workspace.Screen
    @State private var date = Date(timeIntervalSinceNow: 3600)
    @State private var label = ""
    @Environment(\.scenePhase) private var scenePhase
    @State private var deletion: (MailDraftRow.Key, Int64)?
    private var confirmDelete: MailDraftRow? {
        guard let (key, revision) = deletion, scenePhase != .background else { return nil }
        return model.drafts.first { $0.key == key && $0.revision == revision }
    }
    @State private var uncertain: DeliveryIssues.Unconfirmed?
    private func close() { model.sheet = nil }

    var body: some View {
        switch screen {
        case .commands: Palette()
        case .folders: SheetFrame("Mailboxes", done: close) { Sidebar(isModal: true) }
        case .options: SettingsPane()
        case .servers: ServerSetup(existing: model.serverAccount)
        case .connect: SheetFrame("Add account", done: close) { ConnectionPane() }
        case .drafts: drafts
        case .outbox: queue
        case .snooze: snooze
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
        let options = model.accounts.filter { model.pendingMode == .new || model.selection?.accountId == $0.id }
        return SheetFrame("Send from", done: close) {
            List {
                ForEach(options) { account in
                    Section(account.shortName) {
                        ForEach([account.email] + account.aliases, id: \.self) { address in
                            Button(address) { model.compose(model.pendingMode, from: account, address: address) }
                                .buttonStyle(.borderless).disabled(model.working)
                        }
                    }
                }
            }
        }
    }
    private var drafts: some View {
        SheetFrame("Drafts", done: close) {
            if model.drafts.isEmpty {
                ContentUnavailableView("No drafts", systemImage: "doc")
            } else {
                List {
                    ForEach(model.drafts, id: \.key) { draft in
                        VStack(alignment: .leading, spacing: 4) {
                            draftRow(draft)
                            if let issues = model.delivery[draft.accountId] {
                                if issues.earlier.contains(where: { $0.draftId == draft.id }) {
                                    Label("An earlier version was sent. Check Sent before sending again.", systemImage: "exclamationmark.triangle")
                                        .font(.callout)
                                }
                                if let issue = issues.drafts.first(where: { $0.draftId == draft.id }) {
                                    DraftProblem(draft: draft, issue: issue)
                                }
                            }
                        }
                    }
                    if model.moreDrafts {
                        Button("More drafts") { Task {
                            do { try await model.nextDrafts() } catch { model.show(error) }
                        } }
                    }
                }
                .confirmationDialog("Discard draft?", isPresented: Binding(get: { confirmDelete != nil }, set: { if !$0 { deletion = nil } }),
                                    titleVisibility: .visible, presenting: confirmDelete) { d in
                    Button("Discard", role: .destructive) {
                        Task {
                            do {
                                try await model.engine?.perform(.init(op: "discard", accountId: d.accountId, draftId: d.id, expectedRevision: d.revision))
                                try await model.loadSideLists()
                            } catch { model.show(error) }
                        }
                    }
                } message: { d in
                    Text(verbatim: [d.subject, d.preview].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "\n"))
                }
                .onChange(of: scenePhase) { if scenePhase == .background { deletion = nil } }
            }
        }.task { try? await model.loadSideLists() }
    }
    private func draftRow(_ draft: MailDraftRow) -> some View {
        let account = model.accounts.first { $0.id == draft.accountId }
        let title = draft.subject.isEmpty ? "No subject" : draft.subject
        let date = draft.editDate
        let time = date?.formatted(date: .abbreviated, time: .shortened)
        let description = [title, account?.email, draft.to.isEmpty ? nil : "To \(draft.to)", draft.copies,
                           draft.hasAttachments ? "Has attachments" : nil, draft.preview, time.map { "Edited \($0)" }]
            .compactMap { $0 }.joined(separator: ", ")
        return HStack(spacing: 10) {
            Button {
                Task {
                    do { try await model.present(draft) }
                    catch { model.show(error) }
                }
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(verbatim: title).font(.body.weight(.semibold)).lineLimit(1)
                        Spacer(minLength: 0)
                        if draft.hasAttachments { Image(systemName: "paperclip").font(.caption).foregroundStyle(MailColor.secondary) }
                        if let date {
                            Text(date.formatted(date: Calendar.current.isDateInToday(date) ? .omitted : .abbreviated, time: .shortened))
                                .font(.caption.monospacedDigit()).foregroundStyle(MailColor.secondary).lineLimit(1)
                        }
                    }
                    if let preview = draft.preview, !preview.isEmpty {
                        Text(verbatim: preview).font(.callout).lineLimit(2).multilineTextAlignment(.leading)
                    }
                    HStack(spacing: 7) {
                        if let account { AccountMark(account: account).layoutPriority(1) }
                        if !draft.to.isEmpty {
                            Text(verbatim: "To \(draft.to)").lineLimit(1).truncationMode(.tail)
                        } else if draft.copies == nil {
                            Text("No recipients")
                        }
                        if let copies = draft.copies { Text(copies).layoutPriority(1) }
                    }.font(.caption).foregroundStyle(MailColor.secondary)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 7).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text(verbatim: description))
            Button { deletion = (draft.key, draft.revision) } label: {
                Image(systemName: "trash").foregroundStyle(MailColor.secondary).frame(width: 28, height: 28).touchTarget()
            }
            .buttonStyle(.plain).help("Discard draft").accessibilityLabel("Discard draft").accessibilityValue(Text(verbatim: description))
        }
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
            .confirmationDialog("Move this message to Drafts?", isPresented: Binding(get: { uncertain != nil },
                set: { if !$0 { uncertain = nil } }), titleVisibility: .visible, presenting: uncertain) { item in
                Button("Move to Drafts") {
                    Task {
                        do { try await model.withdraw(item) }
                        catch { model.show(error) }
                    }
                }
                Button("Cancel", role: .cancel) {}
            } message: { _ in
                Text("It may already have been delivered. This won’t recall it. Sending again could deliver a second copy.")
            }
    }

    private var snooze: some View {
        SheetFrame("Snooze", done: close) {
            Form {
                Section {
                    Button("In one hour") { snoozeUntil(Date(timeIntervalSinceNow: 3600)) }
                    Button("Tomorrow morning") {
                        if let tomorrow = Calendar.current.date(byAdding: .day, value: 1, to: Date()),
                           let nine = Calendar.current.date(bySettingHour: 9, minute: 0, second: 0, of: tomorrow) {
                            snoozeUntil(nine)
                        }
                    }
                    if model.folder == .snoozed { Button("Return to Inbox") { snoozeUntil(.init(timeIntervalSince1970: 0)) } }
                }
                Section {
                    DatePicker("Until", selection: $date, in: Date()...)
                    Button("Snooze until \(date.formatted())") { snoozeUntil(date) }.disabled(date <= Date())
                } footer: { Text("Snooze applies on this device.") }
            }.formStyle(.grouped)
        }
    }
    private func snoozeUntil(_ date: Date) {
        model.snooze(to: date, keys: model.snoozeKeys)
        close()
    }

    private var move: some View {
        SheetFrame("Move or label", done: close) {
            Form {
                Section("Move to") {
                    Button("Inbox") { model.perform(.restore, label: "Moved to Inbox"); close() }
                    Button("Archive") { model.perform(.archive, label: "Archived"); close() }
                    Button("Trash") { model.perform(.trash, label: "Moved to Trash"); close() }
                }
                Section {
                    TextField("Label", text: $label)
                    Button("Add label") { changeLabel(true) }.disabled(label.trimmingCharacters(in: .whitespaces).isEmpty)
                    Button("Remove label") { changeLabel(false) }.disabled(label.trimmingCharacters(in: .whitespaces).isEmpty)
                } footer: { Text("Use an existing provider label or category.") }
            }.formStyle(.grouped)
        }
    }
    private func changeLabel(_ add: Bool) {
        model.perform(.init(kind: "label", value: add, label: label.trimmingCharacters(in: .whitespaces)), label: add ? "Label added" : "Label removed")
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

private struct DraftProblem: View {
    @Environment(Workspace.self) private var model
    let draft: MailDraftRow
    let issue: DeliveryIssues.Problem
    @State private var confirming = false
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if issue.state == "conflict" {
                Text("The provider’s copy may have changed. Keep both copies or discard this one.")
                HStack {
                    Button("Keep both") { update("keepLocal") }
                    Button("Discard local copy…", role: .destructive) { confirming = true }
                }
                .confirmationDialog("Discard local changes?", isPresented: $confirming, titleVisibility: .visible) {
                    Button("Discard local copy", role: .destructive) { update("discard") }
                } message: { Text("The provider’s copy will remain unchanged.") }
            } else {
                Text(issue.state == "missing" ? "Saved on this device. The draft may have been sent or deleted elsewhere. Check Sent before sending." :
                     issue.state == "rejected" ? "Saved on this device. The provider couldn’t update this draft." :
                     issue.state == "unconfirmed" ? "Saved on this device. Upload unconfirmed." :
                     "Saved on this device. Waiting to retry.")
                Button(issue.state == "missing" ? "Upload again" : "Retry sync") { update("retryDraft") }
            }
        }.font(.callout).buttonStyle(.borderless).disabled(busy).padding(.bottom, 6)
    }

    private func update(_ op: String) {
        guard let engine = model.engine else { return }
        busy = true
        Task {
            defer { busy = false }
            do {
                let request = MailRequest(op: op, accountId: draft.accountId, draftId: draft.id,
                                          expectedRevision: op == "discard" ? draft.revision : nil)
                if op == "keepLocal" {
                    let _: ComposeDraft = try await engine.call(request, lane: .write)
                } else { try await engine.perform(request) }
                try await model.loadSideLists()
                model.refresh()
            } catch { model.show(error) }
        }
    }
}
