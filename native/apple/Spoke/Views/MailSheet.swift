import SwiftUI

struct SheetFrame<Content: View>: View {
    let title: String
    let doneTitle: String
    let idealHeight: CGFloat?
    let done: () -> Void
    let content: Content
    init(_ title: String, doneTitle: String = "Done", idealHeight: CGFloat? = 535,
         done: @escaping () -> Void, @ViewBuilder content: () -> Content) {
        self.title = title
        self.idealHeight = idealHeight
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
        .frame(minWidth: 460, idealWidth: 490, minHeight: idealHeight.map { min(435, $0) }, idealHeight: idealHeight)
        .background(MailColor.paper)
        .presentationBackground(MailColor.paper)
        #endif
    }
}

private extension View {
    func outboxIdentifier(_ name: String) -> some View {
        #if os(macOS)
        desktopIdentifier("outbox." + name)
        #else
        accessibilityIdentifier("outbox." + name)
        #endif
    }
}

extension Workspace {
    var outboxPlaceholder: OutboxLoad? {
        visibleOutbox.isEmpty ? outboxLoad : nil
    }

    var showingSavedOutbox: Bool {
        outboxLoad == .failed && !visibleOutbox.isEmpty
    }

    var canOpenSentFromOutbox: Bool {
        sheet == .outbox && outboxThread == nil && replyListAccount == nil && outboxPlaceholder == .loaded
            && editor == nil && pendingEditor == nil && afterSheet == nil && !working
    }

    func openSentFromOutbox(account: String?) {
        guard canOpenSentFromOutbox, account == accountId,
              account == nil || accounts.contains(where: { $0.id == account }) else { return }
        sheet = nil
        navigate(.sent, account: account)
    }
}

struct MailSheet: View {
    #if os(macOS) && SPOKE_TEST_HOST
    @Environment(\.sheetControlBounds) private var sheetControlBounds
    #endif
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
        #if os(macOS)
        case .shortcuts: SettingsPane()
        #endif
        case .firstServer, .servers: ServerSetup(existing: model.serverAccount)
        case .connect: ConnectionPane()
        case .drafts: SheetFrame("Drafts", done: close) { DraftList() }
        case .threadDrafts: ThreadDraftSheet()
        case .related: SheetFrame("Conversation", done: close) { RelatedConversation().id(model.relatedRefresh) }
        case .outbox:
            queue
                #if os(macOS) && SPOKE_TEST_HOST
                .coordinateSpace(name: "contentWindow")
                .onPreferenceChange(DesktopControlBounds.self) { frames in
                    MainActor.assumeIsolated { sheetControlBounds?(frames) }
                }
                #endif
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
    @State private var busyTicket: String?
    @State private var editingTime: MailQueue?
    @State private var timeProblem: String?
    @State private var queueAttempt = 0

    private var outboxHeight: CGFloat? {
        guard !model.visibleOutbox.isEmpty else { return 265 }
        #if os(macOS)
        // A single row determines the size, including a wrapping subject or inline time editor.
        if model.visibleOutbox.count == 1 { return nil }
        #endif
        let height = model.visibleOutbox.prefix(4).reduce(CGFloat(100)) { height, item in
            let lines = [item.recipientLine, item.senderLine, item.separateLabel].compactMap { $0 }
            return height + (item.state == "uncertain" ? 174 : 115) + CGFloat(lines.count) * 23
                + (item.heldSeparateNote == nil ? 0 : 60)
        }
        return min(height + (editingTime == nil ? 0 : 118), 535)
    }

    private var queueTitle: String {
        if editingTime != nil && model.visibleOutbox.count == 1 { return "Change send time" }
        return model.outboxThread == nil ? "Outbox" : "Outbox · This thread"
    }

    private var queue: some View {
        SheetFrame(queueTitle, idealHeight: outboxHeight, done: close) {
            switch model.outboxPlaceholder {
            case .loading:
                ProgressView("Loading Outbox")
            case .failed:
                ContentUnavailableView {
                    Label("Couldn’t load Outbox", systemImage: "tray.and.arrow.up")
                } actions: {
                    Button("Try again") { queueAttempt += 1 }
                }
            case .loaded:
                ContentUnavailableView {
                    Label(model.outboxThread == nil ? "Outbox is empty" : "No pending replies", systemImage: "tray.and.arrow.up")
                } actions: {
                    if model.canOpenSentFromOutbox {
                        Button("Open Sent") { [account = model.accountId] in
                            model.openSentFromOutbox(account: account)
                        }
                        .outboxIdentifier("openSent")
                    }
                }
            case nil:
                // Keep the footer at its natural height. SheetFrame otherwise
                // gives it half the available space, clipping the send controls.
                VStack(spacing: 0) {
                    #if os(macOS)
                    if model.visibleOutbox.count == 1, let message = model.visibleOutbox.first {
                        if model.showingSavedOutbox {
                            outboxRetry.padding(.horizontal, 19).padding(.top, 12)
                        }
                        queueRow(message)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 19).padding(.vertical, 14)
                            .fixedSize(horizontal: false, vertical: true)
                    } else {
                        queueList
                    }
                    #else
                    queueList
                    #endif
                    if model.visibleOutbox.contains(where: { $0.state == "queued" && !$0.waitingForSignIn }) {
                        ComposerRule()
                        VStack(alignment: .leading, spacing: 6) {
                            #if os(iOS)
                            if model.refreshSchedule.failedDeadline != nil, !model.isSample {
                                Text("iOS didn’t schedule a background check. Keep Spoke open and online to send.")
                                Button("Retry scheduling") {
                                    Task { await model.scheduleRefresh(sendAt: await model.nextQueuedSend()) }
                                }
                            } else {
                                Text(MailQueue.outboxNote).foregroundStyle(MailColor.secondary)
                            }
                            #else
                            Text(MailQueue.outboxNote).foregroundStyle(MailColor.secondary)
                            #endif
                        }
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 19).padding(.vertical, 12)
                    }
                }
            }
        }.task(id: queueAttempt) {
                if let item = model.takeTimeChange() { editTime(item) }
                await model.refreshOutbox()
            }
            .onChange(of: model.visibleOutbox) {
                if let item = editingTime, !model.visibleOutbox.contains(item) {
                    // A login change leaves the same queued send and its chosen time intact.
                    editingTime = model.visibleOutbox.first { $0.sameQueuedMessage(as: item) }
                    timeProblem = nil
                }
            }
            .mailPrompt("Move this message to Drafts?", isPresented: Binding(get: { uncertain != nil },
                set: { if !$0 { uncertain = nil } }), titleVisibility: .visible, presenting: uncertain) { item in
                MailPromptAction("Move to Drafts") {
                    model.editOutbox { try await model.withdraw(item) }
                }
                MailPromptAction("Cancel", role: .cancel) {}
            } message: { item in
                if let note = model.visibleOutbox.first(where: {
                    $0.accountId == item.accountId && $0.draftId == item.draftId
                })?.heldSeparateNote {
                    Text(verbatim: note + " Moving it to Drafts doesn’t send anything.")
                } else {
                    Text("It may already have been delivered. This won’t recall it. Sending again could deliver a second copy.")
                }
            }
    }

    private var outboxRetry: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Couldn’t update Outbox. Delivery status may have changed.")
                .fixedSize(horizontal: false, vertical: true)
            Button("Try again") { queueAttempt += 1 }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .font(.callout)
    }

    private var queueList: some View {
        List {
            if model.showingSavedOutbox {
                outboxRetry.listRowBackground(MailColor.paper)
            }
            ForEach(model.visibleOutbox) { item in
                queueRow(item)
                    .listRowInsets(EdgeInsets(top: 14, leading: 19, bottom: 14, trailing: 16))
                    .listRowBackground(MailColor.paper)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(MailColor.paper)
    }

    private func queueRow(_ item: MailQueue) -> some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 10) {
                if let account = model.accounts.first(where: { $0.id == item.accountId }) {
                    AccountMark(account: account).font(.callout).foregroundStyle(MailColor.read)
                }
                Spacer(minLength: 0)
                if item.state == "queued", item.doneAfterSend == true {
                    Text("Moves to Done after sending").font(.callout).foregroundStyle(MailColor.secondary)
                } else if item.state == "sending" {
                    Text("Sending…").foregroundStyle(MailColor.secondary)
                } else if item.state == "failed" {
                    Text("Couldn’t send").foregroundStyle(MailColor.accent)
                }
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: item.subject.isEmpty ? "(No subject)" : item.subject)
                    .font(.headline).foregroundStyle(MailColor.ink).lineLimit(3)
                if let recipient = item.recipientLine {
                    Text(verbatim: recipient).font(.callout).foregroundStyle(MailColor.read)
                        .lineLimit(1).truncationMode(.middle)
                        .help(Text(verbatim: recipient))
                }
                if let sender = item.senderLine {
                    Text(verbatim: sender).font(.callout).foregroundStyle(MailColor.read)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
                if let separate = item.separateLabel {
                    Text(verbatim: "\(separate). Each person sees only their own address.")
                        .font(.callout).foregroundStyle(MailColor.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .outboxIdentifier("separate")
                }
                if let note = item.heldSeparateNote {
                    Text(verbatim: note).font(.callout).foregroundStyle(MailColor.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                        .outboxIdentifier("separateHeld")
                }
            }
            if item.state == "uncertain" {
                if item.heldSeparateNote == nil {
                    Text("Delivery unconfirmed. Check Sent before trying again.").foregroundStyle(MailColor.accent)
                }
                if let issue = model.delivery[item.accountId]?.uncertain.first(where: { $0.draftId == item.draftId }) {
                    if issue.replied { Text("A recipient has already replied.").font(.callout) }
                    Button("Return to Drafts…") { uncertain = issue }.buttonStyle(.borderless)
                }
            } else if editingTime == item {
                timeEditor(item)
            } else if item.state != "sending" {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) {
                        sendTime(item).fixedSize()
                        Spacer(minLength: 0)
                        changeTime(item).fixedSize()
                        cancelSend(item).fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        sendTime(item)
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 8) { changeTime(item).fixedSize(); cancelSend(item).fixedSize() }
                            VStack(alignment: .leading, spacing: 0) { changeTime(item); cancelSend(item) }
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func sendTime(_ item: MailQueue, proposed: Date? = nil) -> some View {
        if item.state != "failed" {
            TimelineView(.periodic(from: .now, by: 60)) { context in
                if let proposed {
                    let time = item.date.deliveryTime(relativeTo: context.date)
                    let next = proposed.deliveryTime(relativeTo: context.date)
                    Label("\(time) → \(next)", systemImage: "clock")
                        .accessibilityLabel("Change send time from \(time) to \(next)")
                        .font(.callout).foregroundStyle(MailColor.ink)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    Label(item.queuedLabel(at: context.date), systemImage: item.waitingForSignIn ? "person.crop.circle.badge.exclamationmark" : "clock")
                        .font(.callout).foregroundStyle(MailColor.read)
                }
            }
        }
    }

    private func editTime(_ item: MailQueue) {
        timeProblem = nil
        date = TimeSheet.minute(item.date)
        editingTime = item
    }

    @ViewBuilder
    private func changeTime(_ item: MailQueue) -> some View {
        if item.state == "queued" && !item.ticket.isEmpty {
            Button { editTime(item) } label: {
                Text("Change time").fontWeight(.medium)
                    .padding(.horizontal, 7).padding(.vertical, 5)
                    .foregroundStyle(MailColor.ink).contentShape(Rectangle()).touchTarget()
            }
            #if os(macOS)
            .buttonStyle(QuietButton())
            #else
            .buttonStyle(.borderless)
            #endif
            .disabled(busyTicket != nil || editingTime != nil)
            .outboxIdentifier("changeTime")
        }
    }

    private var sendDate: some View {
        DatePicker("Send at", selection: $date, displayedComponents: [.date, .hourAndMinute])
            .datePickerStyle(.compact)
            .onChange(of: date) { timeProblem = nil }
    }

    private var laterButtons: some View {
        HStack(spacing: 4) {
            laterButton(.hour, label: "+1 hour", name: "One hour later")
            laterButton(.day, label: "+1 day", name: "One day later")
        }
        .font(.callout.weight(.medium))
        .buttonStyle(ComposerToolStyle())
        .foregroundStyle(ComposerStyle.accent)
    }

    @ViewBuilder
    private func laterButton(_ unit: Calendar.Component, label: String, name: String) -> some View {
        if let next = Calendar.current.date(byAdding: unit, value: 1, to: date) {
            Button { date = next } label: {
                Text(verbatim: label)
                    .padding(.horizontal, 8).padding(.vertical, 5)
                    .contentShape(Rectangle()).touchTarget()
            }
            .accessibilityLabel(name)
            .accessibilityValue(next.composerText)
            .outboxIdentifier(unit == .day ? "day" : "hour")
            .help(Text(verbatim: next.composerText))
        }
    }

    private func timeEditor(_ item: MailQueue) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            sendTime(item, proposed: TimeSheet.replacement(for: item.date, selection: date))
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) {
                    sendDate.fixedSize()
                    Spacer(minLength: 0)
                    laterButtons.fixedSize()
                }
                VStack(alignment: .leading, spacing: 4) {
                    sendDate
                    laterButtons
                }
            }
            if Calendar.current.timeZone.secondsFromGMT(for: date) != Calendar.current.timeZone.secondsFromGMT(for: item.date) {
                Text(date, format: .dateTime.month(.abbreviated).day().hour().minute().timeZone())
                    .font(.callout).foregroundStyle(MailColor.secondary)
            }
            if let timeProblem {
                Text(timeProblem).font(.callout).foregroundStyle(MailColor.ink)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 12) {
                Spacer(minLength: 0)
                Button("Keep current time") { editingTime = nil }
                    .outboxIdentifier("keepTime")
                    .buttonStyle(ComposerToolStyle()).foregroundStyle(MailColor.read).touchTarget()
                Button("Save") {
                    guard busyTicket == nil, editingTime == item, model.visibleOutbox.contains(item),
                          let chosen = TimeSheet.replacement(for: item.date, selection: date) else { return }
                    guard chosen.unixSeconds >= Date.now.unixSeconds + 10 else {
                        timeProblem = "Choose a time at least 10 seconds from now."
                        return
                    }
                    busyTicket = item.ticket
                    model.editOutbox {
                        defer { busyTicket = nil }
                        try await model.changeSendTime(item, to: chosen)
                        editingTime = nil
                    } onError: { error in
                        if (error as? MailFailure)?.code == "invalid" {
                            timeProblem = "Choose a future time before the follow-up."
                        } else if error is CancellationError {
                            editingTime = nil
                        } else {
                            guard model.sheet == .outbox, editingTime == item else { return }
                            editingTime = nil
                            model.show(error)
                            await model.refreshOutbox()
                        }
                    }
                }
                .buttonStyle(DeliveryButtonStyle())
                .disabled(TimeSheet.replacement(for: item.date, selection: date) == nil)
                .keyboardShortcut(.defaultAction)
                .outboxIdentifier("saveTime")
            }
        }
        .disabled(busyTicket != nil)
    }

    private func cancelSend(_ item: MailQueue) -> some View {
        Button {
            guard busyTicket == nil else { return }
            busyTicket = item.ticket
            model.editOutbox {
                defer { busyTicket = nil }
                try await model.restore(item)
            }
        } label: {
            Text(item.state == "failed" ? "Edit draft" : "Cancel and edit")
                .fontWeight(.medium).padding(.horizontal, 7).padding(.vertical, 5)
                .foregroundStyle(MailColor.read).contentShape(Rectangle()).touchTarget()
        }
        #if os(macOS)
        .buttonStyle(QuietButton())
        #else
        .buttonStyle(.borderless)
        #endif
        .disabled(busyTicket != nil || editingTime != nil)
        .help("Return to Drafts and open for editing")
        .accessibilityHint("Returns the message to Drafts and opens it for editing")
        .outboxIdentifier("cancelSend")
    }

    private var snooze: some View {
        let request = model.snoozeRequest
        func snoozeUntil(_ date: Date?) {
            guard request?.id == model.snoozeRequest?.id else { return }
            if let message = TimeSheet.timeProblem(for: date, now: Date()) {
                snoozeProblem = message
                AccessibilityNotification.Announcement(message).post()
                return
            }
            model.confirmSnooze(request, until: date ?? Date(timeIntervalSince1970: 0))
        }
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
    @State private var saving = false
    @State private var issue: String?
    @State private var removed: Workspace.RemovedSearch?
    @State private var savedIn: String?

    private func receipt(_ undo: Workspace.RemovedSearch) -> String {
        switch undo.result {
        case .removed: "Removed \(model.savedSearchTitle(undo.search))"
        case .partial: "Removed \(undo.search.name) from some accounts."
        case .unknown: "Couldn’t confirm removal of \(undo.search.name)."
        }
    }

    var body: some View {
        let revision = model.savedSearchRevision
        let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let query = filter.trimmingCharacters(in: .whitespacesAndNewlines)
        SheetFrame("Saved searches", done: { model.sheet = nil }) {
            Form {
                if model.savedSearchNeedsRefresh {
                    Section {
                        Text("Couldn’t refresh saved searches.")
                        Button("Retry") {
                            edit(conflict: "Try again.") { await model.reloadSavedSearches() }
                        }
                    }
                }
                Section("Save in \(model.searchScope)") {
                    TextField("Name", text: $name)
                    TextField("Search filters", text: $filter)
                    if title.utf8.count > 120 {
                        Text("Shorten the name.").foregroundStyle(.secondary)
                    }
                    Button("Save") {
                        edit(conflict: "Name in use. Choose another name.") {
                            try await model.saveSearch(name: title, filter: query, revision: revision)
                            if model.accountId != model.folderAccountId { savedIn = model.searchScope }
                            name = ""
                            removed = nil
                        }
                    }
                    .disabled(title.isEmpty || title.utf8.count > 120 || query.isEmpty)
                    if let savedIn { Text("Saved in \(savedIn)").foregroundStyle(.secondary) }
                }
                .disabled(model.savedSearchNeedsRefresh)
                if let issue { Text(issue).foregroundStyle(.secondary) }
                if let undo = removed {
                    HStack {
                        Text(verbatim: receipt(undo))
                        Spacer()
                        Button("Undo") {
                            edit(conflict: "A different search now uses that name.") {
                                try await model.restoreSavedSearch(undo)
                                removed = nil
                            }
                        }.disabled(model.savedSearchNeedsRefresh)
                    }.buttonStyle(.borderless)
                }
                if !model.savedSearches.isEmpty {
                    Section(model.savedSearchScope) { savedRows }
                        .disabled(model.savedSearchNeedsRefresh)
                }
            }.formStyle(.grouped).disabled(saving)
        }
        .onAppear { filter = model.query }
        .onChange(of: revision) { removed = nil; issue = nil; savedIn = nil; name = ""; filter = model.query }
    }

    private var savedRows: some View {
        ForEach(model.savedSearches) { search in
            let title = model.savedSearchTitle(search)
            HStack {
                Button { model.openSavedSearch(search) } label: {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(verbatim: title)
                        if search.name != search.query {
                            Text(verbatim: search.query).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
                Spacer()
                Button("Remove", role: .destructive) {
                    edit(conflict: "This saved search changed. Check the list and try again.") {
                        removed = try await model.removeSavedSearch(search)
                    }
                }
                .accessibilityLabel(Text("Remove \(title)"))
            }.buttonStyle(.borderless)
        }
    }

    private func edit(conflict: String, _ action: @escaping @MainActor () async throws -> Void) {
        guard !saving else { return }
        issue = nil
        savedIn = nil
        saving = true
        let revision = model.savedSearchRevision
        Task {
            defer {
                saving = false
                if revision != model.savedSearchRevision { removed = nil; issue = nil; savedIn = nil }
            }
            do { try await action() }
            catch let failure as MailFailure where failure.code == "conflict" { issue = conflict }
            catch let failure as MailFailure where failure.code == "invalid" { issue = "Check the name and search filters." }
            catch let failure as MailFailure where failure.code == "storage" { issue = "Couldn’t confirm the change. Check the list before trying again." }
            catch { issue = error.localizedDescription }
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
