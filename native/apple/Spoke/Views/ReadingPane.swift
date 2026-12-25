import SwiftUI
import UniformTypeIdentifiers

struct ReadingPane: View {
    @State private var earlierOpen = false
    @State private var expanded = Set<String>()

    @Environment(Workspace.self) private var model
    #if os(macOS)
    @AppStorage("readerBesideList") private var split = false
    #endif

    var body: some View {
        Group {
            if let row = model.selectedRow {
                VStack(spacing: 0) {
                    #if os(macOS)
                    if split {
                        HStack {
                            if let a = model.currentAccount {
                                Text(a.shortName).font(.callout).foregroundStyle(MailColor.secondary)
                            }
                            Spacer()
                            ReaderControls(row: row)
                        }.frame(height: 44).padding(.horizontal, 18)
                        Divider()
                    }
                    #else
                    if !model.mobileThread {
                        HStack { Spacer(); ReaderControls(row: row) }.padding(.horizontal, 14)
                        Divider()
                    }
                    #endif
                    conversation(row)
                    #if os(iOS)
                    ReplyTools(row: row).padding(.horizontal, 21).padding(.vertical, 4)
                        .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
                    #endif
                }
                #if os(iOS)
                .navigationBarTitleDisplayMode(.inline)
                .toolbar(model.mobileThread ? .visible : .hidden, for: .navigationBar)
                .toolbar {
                    if model.mobileThread {
                        ToolbarItem(placement: .topBarTrailing) { ReaderControls(row: row) }
                    }
                }
                #endif
            } else {
                Text("Select a conversation").foregroundStyle(MailColor.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MailColor.paper)
    }

    private func conversation(_ row: MailRow) -> some View {
        ScrollViewReader { scroll in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: row.subject.isEmpty ? "(No subject)" : row.subject)
                        #if os(macOS)
                        .font(.system(size: split ? 19 : 22, weight: .semibold))
                        #else
                        .font(.title2.weight(.semibold))
                        #endif
                        .foregroundStyle(MailColor.ink)
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityAddTraits(.isHeader)
                    if let account = model.currentAccount {
                        Text(verbatim: account.sample ? account.shortName + " · " + account.email : account.email)
                            .font(.callout).foregroundStyle(MailColor.secondary)
                            .lineLimit(2).truncationMode(.middle).padding(.top, 6)
                            .accessibilityLabel("Mailbox " + account.email)
                    }
                    if model.summaryLoading {
                        ProgressView().controlSize(.small).padding(.top, 18)
                    }
                    if let result = model.summary {
                        SummaryView(result: result) { ref in
                            model.sourceID = ref
                            earlierOpen = true
                            expanded.insert(ref)
                            Task { @MainActor in
                                await Task.yield()
                                if model.selection == row.id { scroll.scrollTo(ref, anchor: .top) }
                            }
                        }.padding(.top, 22)
                    }
                    if model.messages.isEmpty {
                        ProgressView().frame(maxWidth: .infinity).padding(24)
                    }
                    let delivered = model.messages.filter { $0.folder != "drafts" }
                    let visible = delivered.isEmpty ? model.messages : delivered
                    if visible.count > 3 {
                        Button {
                            earlierOpen.toggle()
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: earlierOpen ? "chevron.down" : "chevron.right")
                                    .font(.caption.weight(.medium))
                                Text("\(visible.count - 1) earlier messages")
                                    .font(.callout.weight(.medium))
                                Spacer()
                            }
                            .foregroundStyle(MailColor.secondary).frame(minHeight: 38).touchTarget()
                            .contentShape(Rectangle())
                        }.buttonStyle(.plain).padding(.top, 13)
                    }
                    if visible.count <= 3 || earlierOpen {
                        ForEach(visible.dropLast()) { message in
                            earlier(message)
                                .background(model.sourceID == message.id ? MailColor.selected : .clear)
                                .id(message.id)
                        }.padding(.top, visible.count <= 3 ? 12 : 0)
                    }
                    if let latest = visible.last {
                        MessageCard(record: latest)
                            #if SPOKE_BENCHMARK
                            .background { BenchmarkMarker(.message(MailKey(accountId: latest.accountId, threadId: latest.threadId))) }
                            #endif
                            .padding(.top, 20)
                            .background(model.sourceID == latest.id ? MailColor.selected : .clear)
                            .id(latest.id)
                    }
                    #if os(macOS)
                    Rectangle().fill(MailColor.line).frame(height: 0.5).padding(.top, 16)
                    ReplyTools(row: row).padding(.top, 7)
                    #endif
                }
                #if os(macOS)
                .padding(.top, split ? 20 : 30).padding(.horizontal, 32).padding(.bottom, 70)
                #else
                .padding(.top, 15).padding(.horizontal, 21).padding(.bottom, 32)
                #endif
                .frame(maxWidth: 640, alignment: .leading)
                .frame(maxWidth: .infinity)
            }.id(row.id)
                .onChange(of: row.id) { earlierOpen = false; expanded.removeAll() }
        }
    }

    private func earlier(_ message: MailMessage) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if expanded.contains(message.id) {
                MessageCard(record: message, collapse: { expanded.remove(message.id) })
                    .padding(.vertical, 12)
            } else {
                Button { expanded.insert(message.id) } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.medium)).frame(width: 18)
                        Text(verbatim: message.sender).font(.callout.weight(.medium)).lineLimit(1)
                            .foregroundStyle(MailColor.read).layoutPriority(1)
                        Text(verbatim: message.body.prefix(300).split(whereSeparator: \.isWhitespace).joined(separator: " "))
                            .font(.callout).lineLimit(1)
                        Spacer(minLength: 0)
                        if !message.attachments.isEmpty { Image(systemName: "paperclip").imageScale(.small) }
                        MessageTime(date: message.date)
                    }
                    .foregroundStyle(MailColor.secondary).frame(minHeight: 35).touchTarget()
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                #if os(macOS)
                .padding(.leading, -26)
                #endif
                .accessibilityLabel("Expand message from " + message.sender)
                .accessibilityIdentifier("history." + message.id)
            }
            Rectangle().fill(MailColor.line).frame(height: 0.5)
        }
    }
}

private struct MessageTime: View {
    let date: Date
    var body: some View {
        Text(date, format: Calendar.current.isDateInToday(date) ?
             .dateTime.hour().minute() : .dateTime.month(.abbreviated).day().hour().minute())
            .font(.footnote.monospacedDigit()).foregroundStyle(MailColor.secondary).fixedSize()
    }
}

struct ReaderControls: View {
    @Environment(Workspace.self) private var model
    let row: MailRow
    var body: some View {
        HStack(spacing: 6) {
            tool("Archive", "archivebox", .archive)
            tool("Snooze", "clock", .snooze)
            tool(row.starred ? "Remove star" : "Star", row.starred ? "star.fill" : "star", .star)
            Menu {
                Button(row.unread ? "Mark as read" : "Mark as unread") { SwipeCommand.read.run(row, in: model) }
                Button("Move to Inbox") { model.perform(.restore, label: "Moved to Inbox", on: [row.id]) }
                Button("Move or label") { model.sheet = .label }
                Button("Auto-labels and cleanup…") {
                    guard let snapshot = LabelContext(row: row, accounts: model.accounts, messages: model.messages) else { return }
                    model.labelContext = snapshot
                    model.sheet = .autoLabels
                }.disabled(model.messages.isEmpty || model.selection != row.id)
                Menu("Group · " + (MailView(rawValue: row.category)?.title ?? "Other")) {
                    Text(verbatim: row.reason)
                    Divider()
                    ForEach([MailView.important, .needsReply, .waiting, .newsletters]) { item in
                        Button(item.title) { model.classify(item.rawValue, key: row.id) }
                    }
                    Button("Other") { model.classify("other", key: row.id) }
                    Button("Use automatic group") { model.classify(nil, key: row.id) }
                }
                Divider()
                Button("Summarize") { model.summarize() }.disabled(model.summaryLoading || model.messages.isEmpty)
                Button("AI settings") { model.setupAccount = row.accountId; model.sheet = .ai }
                Divider()
                Button("Move to Trash", role: .destructive) { SwipeCommand.trash.run(row, in: model) }
            } label: { icon("ellipsis") }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("More actions")
        }
        .foregroundStyle(MailColor.secondary)
        #if os(macOS)
        .tint(MailColor.secondary)
        #else
        .tint(.primary)
        #endif
    }

    private func icon(_ symbol: String) -> some View {
        Image(systemName: symbol)
            .foregroundStyle(symbol == "star.fill" ? MailColor.flag : MailColor.secondary)
            #if os(macOS)
            .font(.system(size: 15)).frame(width: 30, height: 28)
            #else
            .font(.body).frame(width: 44, height: 44)
            #endif
            .contentShape(Rectangle())
    }
    private func tool(_ name: String, _ symbol: String, _ command: SwipeCommand) -> some View {
        Button { command.run(row, in: model) } label: { icon(symbol) }
            #if os(macOS)
            .buttonStyle(QuietButton())
            #else
            .buttonStyle(.plain)
            #endif
            .accessibilityLabel(name).help(name)
    }
}

struct ReplyTools: View {
    @Environment(Workspace.self) private var model
    let row: MailRow

    var body: some View {
        ViewThatFits(in: .horizontal) {
            actions
            actions.labelStyle(.iconOnly)
        }
        #if os(macOS)
        .font(.system(size: 13, weight: .medium))
        #else
        .font(.callout.weight(.medium))
        #endif
        .foregroundStyle(.primary).buttonStyle(.plain)
        .disabled(model.messages.isEmpty || model.working || model.selection != row.id)
    }

    private var actions: some View {
        HStack(spacing: 0) {
            action("Reply", icon: "arrowshape.turn.up.left", id: "reply") { model.compose(.reply) }
            action("Reply all", icon: "arrowshape.turn.up.left.2", id: "replyAll") { model.compose(.replyAll) }
            action("Forward", icon: "arrowshape.turn.up.right", id: "forward") { model.compose(.forward) }
        }
    }

    private func action(_ title: String, icon: String, id: String, run: @escaping () -> Void) -> some View {
        Button(action: run) {
            Label(title, systemImage: icon)
                .fixedSize()
                #if os(macOS)
                .frame(height: 32).padding(.trailing, 22)
                .foregroundStyle(id == "reply" ? MailColor.focus : MailColor.read)
                #else
                .frame(maxWidth: .infinity, minHeight: 44)
                #endif
                .contentShape(Rectangle())
        }
        .accessibilityIdentifier(id).accessibilityLabel(title)
    }
}

struct SummaryView: View {
    @Environment(Workspace.self) private var model
    let result: MailProposal
    let jump: (String) -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Summary").font(.headline)
                Spacer()
                Button { model.summary = nil } label: { Image(systemName: "xmark") }
                    .buttonStyle(.plain).accessibilityLabel("Close summary")
            }
            let facts = result.text.components(separatedBy: "\n\n")
            ForEach(facts.indices, id: \.self) { i in
                VStack(alignment: .leading, spacing: 6) {
                    Text(facts[i]).lineSpacing(3).textSelection(.enabled)
                    if result.sourceIds.indices.contains(i), let ref = model.messages.first(where: { $0.id == result.sourceIds[i] }) {
                        Button { jump(ref.id) } label: {
                            Label(ref.sender + " · " + ref.date.formatted(date: .abbreviated, time: .shortened), systemImage: "arrow.down.right")
                        }.buttonStyle(.borderless).font(.caption)
                    }
                }
            }
            if result.text.isEmpty { Text("No supported details found.").foregroundStyle(MailColor.secondary) }
        }.padding(15).background(ComposerStyle.accent.opacity(0.075), in: RoundedRectangle(cornerRadius: 12))
    }
}

struct FileExport: FileDocument {
    static var readableContentTypes: [UTType] { [.data] }
    let bytes: Data
    init(data: Data) { bytes = data }
    init(configuration: ReadConfiguration) throws {
        guard let data = configuration.file.regularFileContents else { throw CocoaError(.fileReadCorruptFile) }
        bytes = data
    }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: bytes) }
}

struct MessageCard: View {
    @Environment(Workspace.self) private var model
    let record: MailMessage
    var collapse: (() -> Void)? = nil
    @State private var showDetails = false
    @State private var downloading = false
    @State private var document: FileExport?
    @State private var fileName = ""
    @State private var exporting = false
    var body: some View {
        VStack(alignment: .leading, spacing: 15) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                if let collapse {
                    Button(action: collapse) {
                        Image(systemName: "chevron.down")
                            .font(.caption.weight(.medium)).foregroundStyle(MailColor.secondary)
                            #if os(macOS)
                            .frame(width: 18, height: 20)
                            #else
                            .frame(width: 44, height: 44)
                            #endif
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Collapse message from " + record.sender)
                    .accessibilityIdentifier("history." + record.id)
                }
                Button { showDetails.toggle() } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(verbatim: record.sender).lineLimit(2).font(.body.weight(.semibold))
                            .foregroundStyle(MailColor.ink).layoutPriority(1)
                        #if os(macOS)
                        if record.sender != record.from {
                            Text(verbatim: record.from).font(.callout)
                                .lineLimit(1).truncationMode(.middle)
                        }
                        #endif
                        Image(systemName: showDetails ? "chevron.up" : "chevron.down")
                            .font(.caption.weight(.medium))
                    }.foregroundStyle(MailColor.secondary).touchTarget().contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("From \(record.sender), \(record.from)")
                .accessibilityHint(showDetails ? "Hide message details" : "Show message details")
                Spacer(minLength: 0)
                MessageTime(date: record.date)
            }
            #if os(macOS)
            .padding(.leading, collapse == nil ? 0 : -26)
            #endif
            if showDetails {
                VStack(alignment: .leading, spacing: 6) {
                    Text("From  \(record.from)")
                    Text("To  \(record.to.joined(separator: ", "))")
                    if !record.cc.isEmpty { Text("Cc  \(record.cc.joined(separator: ", "))") }
                    Text(record.date.formatted(date: .complete, time: .shortened))
                }.font(.callout).foregroundStyle(MailColor.secondary).textSelection(.enabled)
            }
            if record.labels.contains("spoke:body-unavailable") {
                Text("Message body unavailable. Refresh to try again.").foregroundStyle(MailColor.secondary)
            }
            if (record.suspectedTrackers ?? 0) > 0 {
                Label("Possible tracking image blocked", systemImage: "eye.slash")
                    .font(.callout).foregroundStyle(MailColor.secondary)
            } else if (record.remoteImages ?? 0) > 0 {
                Label("Remote images blocked", systemImage: "photo")
                    .font(.callout).foregroundStyle(MailColor.secondary)
            }
            if record.receiptRequested == true {
                Text("The sender requested a read receipt. No receipt was sent.")
                    .font(.callout).foregroundStyle(MailColor.secondary)
            }
            MessageText(bodyText: record.body, runs: record.bodyRuns ?? [])
                .foregroundStyle(MailColor.ink).textSelection(.enabled).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            ForEach(record.attachments.indices, id: \.self) { index in
                Button { save(index) } label: {
                    HStack(spacing: 9) {
                        Image(systemName: "doc.text").foregroundStyle(ComposerStyle.accent)
                        Text(record.attachments[index].name).lineLimit(1).truncationMode(.middle)
                        Text("Save").foregroundStyle(MailColor.focus)
                    }.font(.callout.weight(.medium)).frame(minHeight: 32).touchTarget()
                        .contentShape(Rectangle())
                }.buttonStyle(.plain).disabled(downloading).accessibilityHint("Save attachment to a location you choose")
            }
            let visibleLabels = record.labels.filter { !$0.hasPrefix("spoke:") }
            if !visibleLabels.isEmpty {
                Text(visibleLabels.joined(separator: "  ·  ")).font(.caption).foregroundStyle(MailColor.secondary)
            }
        }
        .fileExporter(isPresented: $exporting, document: document, contentType: .data, defaultFilename: fileName) { result in
            if case .failure = result { model.failure = "Couldn’t save the attachment." }
            document = nil
        }
    }

    private func save(_ index: Int) {
        guard let engine = model.engine, !downloading else { return }
        downloading = true
        Task {
            defer { downloading = false }
            do {
                let attachment: ComposeAttachment = try await engine.call(.init(op: "attachment", accountId: record.accountId, messageId: record.id, index: index))
                guard let data = await Task.detached(operation: { Data(base64Encoded: attachment.data) }).value else {
                    throw MailFailure(code: "invalid")
                }
                let name = String(attachment.name.unicodeScalars.filter {
                    !CharacterSet.controlCharacters.contains($0) && !CharacterSet(charactersIn: "/:\\").contains($0)
                }).trimmingCharacters(in: CharacterSet(charactersIn: ". ").union(.whitespacesAndNewlines))
                fileName = name.isEmpty ? "attachment" : String(name.prefix(160))
                document = FileExport(data: data)
                exporting = true
            } catch { model.show(error) }
        }
    }
}
