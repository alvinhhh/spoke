import SwiftUI
import UniformTypeIdentifiers

struct ReadingPane: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        Group {
            if let row = model.selectedRow {
                VStack(spacing: 0) {
                    actions(row)
                    Divider()
                    ScrollViewReader { scroll in
                        ScrollView {
                            VStack(alignment: .leading, spacing: 18) {
                                Text(row.subject.isEmpty ? "(No subject)" : row.subject)
                                    .font(.title2.weight(.semibold)).textSelection(.enabled)
                                    .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
                                    .accessibilityAddTraits(.isHeader)
                                HStack(spacing: 10) {
                                    classification(row)
                                    Spacer(minLength: 2)
                                    Button { model.summarize() } label: {
                                        Label(model.summaryLoading ? "Summarizing" : "Summarize", systemImage: "text.alignleft")
                                            .font(.callout.weight(.medium))
                                    }.buttonStyle(.borderless).disabled(model.summaryLoading)
                                }
                                if let result = model.summary {
                                    SummaryView(result: result) { ref in
                                        model.sourceID = ref
                                        scroll.scrollTo(ref, anchor: .top)
                                    }
                                }
                                if model.messages.isEmpty {
                                    ProgressView().frame(maxWidth: .infinity).padding()
                                }
                                ForEach(model.messages) { message in
                                    Divider()
                                    MessageCard(record: message)
                                        .id(message.id)
                                        .background {
                                            if model.sourceID == message.id {
                                                RoundedRectangle(cornerRadius: 9).fill(ComposerStyle.accent.opacity(0.09)).padding(-9)
                                            }
                                        }
                                }
                            }
                            .padding(.vertical, 22)
                            #if os(macOS)
                            .padding(.horizontal, 28)
                            #else
                            .padding(.horizontal, 19)
                            #endif
                            .frame(maxWidth: 850, alignment: .leading)
                        }.id(row.id)
                    }
                    Divider()
                    replyBar(row)
                }
            } else {
                ContentUnavailableView("Select a conversation", systemImage: "envelope.open")
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ComposerStyle.surface)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
    }

    private func actions(_ row: MailRow) -> some View {
        HStack(spacing: 17) {
            if let account = model.currentAccount {
                AccountMark(account: account).font(.callout.weight(.medium))
            }
            Spacer(minLength: 0)
            action("Archive", "archivebox") { SwipeCommand.archive.run(row, in: model) }
            action("Snooze", "clock") { SwipeCommand.snooze.run(row, in: model) }
            action(row.starred ? "Remove star" : "Star", row.starred ? "star.fill" : "star") {
                SwipeCommand.star.run(row, in: model)
            }.foregroundStyle(row.starred ? Color.orange : .primary)
            action("Move to Trash", "trash") { SwipeCommand.trash.run(row, in: model) }
            Menu {
                Button(row.unread ? "Mark as read" : "Mark as unread") { SwipeCommand.read.run(row, in: model) }
                Button("Move to Inbox") { model.perform(.restore, label: "Moved to Inbox", on: [row.id]) }
                Button("Move or label") { model.sheet = .label }
                Button("Forward") { model.compose(.forward) }
                Button("AI settings") { model.setupAccount = row.accountId; model.sheet = .ai }
            } label: { Image(systemName: "ellipsis.circle") }
                .menuStyle(.borderlessButton).fixedSize().accessibilityLabel("More actions")
        }.font(.title3).padding(.horizontal, 20).frame(minHeight: 54)
    }

    private func action(_ name: String, _ symbol: String, _ block: @escaping () -> Void) -> some View {
        Button(action: block) {
            Image(systemName: symbol).frame(minWidth: 22, minHeight: 42).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityLabel(name).help(name)
    }

    private func classification(_ row: MailRow) -> some View {
        let name = MailView(rawValue: row.category)?.title ?? "Other"
        return Menu {
            Text(row.reason)
            Divider()
            ForEach([MailView.important, .needsReply, .waiting, .newsletters]) { item in
                Button(item.title) { model.classify(item.rawValue, key: row.id) }
            }
            Button("Other") { model.classify("other", key: row.id) }
            Button("Use automatic group") { model.classify(nil, key: row.id) }
        } label: { Label(name, systemImage: "tag").font(.callout) }
            .menuStyle(.borderlessButton).fixedSize().help(row.reason)
    }

    private func replyBar(_ row: MailRow) -> some View {
        HStack(spacing: 18) {
            Button { model.compose(.reply) } label: {
                Label("Reply", systemImage: "arrowshape.turn.up.left").fontWeight(.semibold)
                    .padding(.vertical, 4).padding(.horizontal, 4)
            }.buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill).accessibilityIdentifier("reply")
            Button("Reply all") { model.compose(.replyAll) }.buttonStyle(.borderless)
            Spacer()
            Button { model.compose(.forward) } label: {
                Label("Forward", systemImage: "arrowshape.turn.up.right")
            }.buttonStyle(.borderless)
        }.padding(.horizontal, 19).padding(.vertical, 13)
            .disabled(model.messages.isEmpty || model.working || model.selection != row.id)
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
            if result.text.isEmpty { Text("No supported details found.").foregroundStyle(.secondary) }
        }.padding(15).background(ComposerStyle.accent.opacity(0.075), in: RoundedRectangle(cornerRadius: 12))
    }
}

struct Avatar: View {
    let name: String
    private var tint: Color {
        let palette = [ComposerStyle.accent, Color.indigo, .purple, .brown, .blue, .pink]
        return palette[name.utf8.reduce(0) { ($0 + Int($1)) % palette.count }]
    }
    var body: some View {
        Text(name.split(separator: " ").prefix(2).compactMap(\.first).map(String.init).joined().uppercased())
            .font(.system(size: 13, weight: .semibold, design: .rounded))
            .foregroundStyle(tint).frame(width: 37, height: 37)
            .background(tint.opacity(0.12), in: Circle()).accessibilityHidden(true)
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
    @State private var showDetails = false
    @State private var downloading = false
    @State private var document: FileExport?
    @State private var fileName = ""
    @State private var exporting = false
    var body: some View {
        VStack(alignment: .leading, spacing: 15) {
            HStack(alignment: .top, spacing: 11) {
                Avatar(name: record.sender)
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(record.sender).font(.headline).lineLimit(2)
                        Spacer(minLength: 2)
                        Text(record.date, format: .dateTime.hour().minute()).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    Button { showDetails.toggle() } label: {
                        HStack(spacing: 4) {
                            Text(record.from).lineLimit(1).truncationMode(.middle)
                            Image(systemName: showDetails ? "chevron.up" : "chevron.down").imageScale(.small)
                        }.foregroundStyle(.secondary).font(.callout)
                    }.buttonStyle(.plain).accessibilityLabel("From \(record.from), show message details")
                }
            }
            if showDetails {
                VStack(alignment: .leading, spacing: 6) {
                    Text("From  \(record.from)")
                    Text("To  \(record.to.joined(separator: ", "))")
                    if !record.cc.isEmpty { Text("Cc  \(record.cc.joined(separator: ", "))") }
                    Text(record.date.formatted(date: .complete, time: .shortened))
                }.font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
            }
            Text(verbatim: record.body).textSelection(.enabled).lineSpacing(4).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            ForEach(record.attachments.indices, id: \.self) { index in
                Button { save(index) } label: {
                    HStack(spacing: 9) {
                        Image(systemName: "doc.text").foregroundStyle(ComposerStyle.accent)
                        Text(record.attachments[index].name).lineLimit(1).truncationMode(.middle)
                        Image(systemName: "arrow.down.to.line").foregroundStyle(.secondary)
                    }.font(.callout.weight(.medium)).padding(11)
                        .background(ComposerStyle.quietSurface, in: RoundedRectangle(cornerRadius: 8))
                        .contentShape(Rectangle())
                }.buttonStyle(.plain).disabled(downloading).accessibilityHint("Save attachment to a location you choose")
            }
            if !record.labels.isEmpty {
                Text(record.labels.joined(separator: "  ·  ")).font(.caption).foregroundStyle(.secondary)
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
