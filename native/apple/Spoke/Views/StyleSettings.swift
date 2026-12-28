import SwiftUI

/// How a reply opens.
enum StyleGreeting: String, Codable, CaseIterable, Identifiable, Sendable {
    case none, hi, hello, hey
    var id: Self { self }
    var title: String { rawValue.capitalized }
}

/// The greeting for one person, or for everyone without one of their own.
struct StyleProfile: Codable, Equatable, Sendable {
    let accountId: String
    let recipient: String?
    var greeting: StyleGreeting
    var paragraphBreak: Bool
    /// How each example opened. The engine keeps nothing else from the messages.
    let examples: [StyleGreeting]

    /// Such as "3 Hi, 1 none".
    var counts: String {
        let kinds: [StyleGreeting] = [.hi, .hello, .hey, .none]
        func count(_ kind: StyleGreeting) -> Int { examples.filter { $0 == kind }.count }
        return kinds.filter(examples.contains)
            .sorted { count($0) > count($1) }
            .map { "\(count($0)) \($0 == .none ? "none" : $0.title)" }
            .joined(separator: ", ")
    }
}

/// Replies prepared before anyone asks. The engine replaces all four values at once.
struct PredraftSettings: Codable, Equatable, Sendable {
    var enabled, paused: Bool
    var dailyLimit: Int
    var excludedSenders: [String]

    /// Adds an address or a domain, or returns false if it is neither. This only catches slips.
    /// The engine has the final say.
    mutating func exclude(_ entry: String) -> Bool {
        let sender = Recipient(entry).address
        guard sender.contains(where: { "@.".contains($0) }),
              !sender.contains(where: { $0.isWhitespace || ",;".contains($0) }) else { return false }
        if !excludedSenders.contains(where: { $0.caseInsensitiveCompare(sender) == .orderedSame }) {
            excludedSenders.append(sender)
        }
        return true
    }
}

private struct SavedStyles: Decodable, Sendable { let profiles: [StyleProfile] }
private struct AssistantSettings: Decodable, Sendable {
    let accountId: String
    var predraft: PredraftSettings
}

/// Requests with fields that MailRequest does not have.
struct StyleRequest: Encodable, Sendable {
    let op, accountId: String
    var messageIds: [String]?
    var recipient: String?
    var consent: Bool?
    var profile: StyleProfile?
    var enabled, paused: Bool?
    var dailyLimit: Int?
    var excludedSenders: [String]?
}

/// A message this account sent, which can serve as an example.
struct StyleExample: Identifiable, Equatable, Sendable {
    let id: String
    let accountId: String
    let date: Date
    let to: String
    /// The only recipient, or nil if there were several.
    let person: String?
    /// What the person wrote, without the signature and quoted history.
    let text: String

    /// Nil for any message the engine would refuse, since one of those refuses the whole selection.
    init?(_ message: MailMessage, account: MailAccount) {
        let own = [account.email] + account.aliases
        let from = Recipient(message.from).address
        let folder = message.folder.lowercased()
        let sent = ["sent", "sentitems"].contains(folder) || message.labels.contains("SENT")
        guard sent, message.accountId == account.id,
              !["spam", "junk", "trash", "drafts", "outbox"].contains(folder),
              !message.labels.contains(where: { ["DRAFT", "TRASH", "SPAM"].contains($0) }),
              own.contains(where: { $0.caseInsensitiveCompare(from) == .orderedSame }) else { return nil }
        text = MessageBody(message.body).message.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return nil }
        id = message.id
        accountId = account.id
        date = message.date
        to = message.to.joined(separator: ", ")
        person = message.to.count == 1 && message.cc.isEmpty && message.bcc?.isEmpty != false
            ? Recipient(message.to[0]).address.lowercased() : nil
    }

    /// The first lines, which hold the greeting.
    var opening: String {
        let lines = text.split(maxSplits: 6, omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        return String(lines.prefix(6).joined(separator: "\n").prefix(400)).trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

struct ExampleSelection: Equatable {
    /// The engine accepts no more than this at once.
    static let limit = 50
    private(set) var examples: [StyleExample] = []
    /// The person picked in the menu, or nil for everyone.
    var picked: String?

    var isFull: Bool { examples.count >= Self.limit }

    /// Set while every example went to the same person and nobody else.
    var person: String? {
        examples.allSatisfy { $0.person == examples.first?.person } ? examples.first?.person : nil
    }

    /// Who the greeting will be for, or nil for everyone. Swapping the examples for someone else's
    /// never makes it about that person unless they are picked too.
    var audience: String? { picked == person ? picked : nil }

    func contains(_ example: StyleExample) -> Bool { examples.contains { $0.id == example.id } }

    mutating func toggle(_ example: StyleExample) {
        if let index = examples.firstIndex(where: { $0.id == example.id }) {
            examples.remove(at: index)
        } else if !isFull {
            examples.append(example)
        }
    }
}

/// A setting that is stored as soon as it changes, one write at a time. If a write fails, the
/// stored value comes back.
@MainActor @Observable
final class StoredSetting<Value: Equatable & Sendable>: Identifiable {
    private var shown: Value
    private var stored: Value
    private(set) var failure: Error?
    private var saving: Task<Void, Never>?
    @ObservationIgnored private let write: @MainActor (Value) async throws -> Void

    init(_ value: Value, write: @escaping @MainActor (Value) async throws -> Void) {
        shown = value
        stored = value
        self.write = write
    }

    var value: Value {
        get { shown }
        set {
            guard newValue != shown else { return }
            shown = newValue
            failure = nil
            if saving == nil { saving = Task { await save() } }
        }
    }

    // Reverting an edit can still require a second write after the first completes.
    var isSaving: Bool { saving != nil }

    /// Waits for a change that is still being stored. False if it failed.
    func settle() async -> Bool {
        guard let saving else { return true }
        await saving.value
        return failure == nil
    }

    private func save() async {
        defer { saving = nil }
        while shown != stored {
            let next = shown
            do {
                try await write(next)
                stored = next
            } catch {
                // If it changed again meanwhile, that newer value is still to be stored.
                if shown == next {
                    shown = stored
                    failure = error
                }
            }
        }
    }
}

/// The engine calls used here, so that tests can stand in for Rust.
protocol StyleEngine: Sendable {
    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T
    func extensionOptionalCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T?
    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws
}
extension MailEngine: StyleEngine {}

/// The writing style and pre-draft settings of one account.
@MainActor @Observable
final class StyleStore {
    let account: MailAccount
    /// Nil until they have been read. Nothing can be edited before that, because a write from
    /// defaults would erase what is stored.
    private(set) var styles: [StoredSetting<StyleProfile>]?
    private(set) var predraft: StoredSetting<PredraftSettings>?
    private(set) var stylesFailed = false
    private(set) var isClearing = false
    private(set) var predraftFailed = false
    private(set) var entryRefused = false
    private var typed = ""
    @ObservationIgnored private let engine: any StyleEngine

    init(engine: any StyleEngine, account: MailAccount) {
        self.engine = engine
        self.account = account
    }

    /// The address or domain being typed as an exclusion.
    var entry: String {
        get { typed }
        set { typed = newValue; entryRefused = false }
    }

    var isFinished: Bool { !isClearing && typed.isEmpty && predraft?.isSaving != true && styles?.contains(where: \.isSaving) != true }

    // Erasure does not require decoding a damaged profile.
    var canClear: Bool { !isClearing && (stylesFailed || styles?.isEmpty == false) }

    func loadStyles() async {
        stylesFailed = false
        do {
            let saved: SavedStyles? = try await engine.extensionOptionalCall(request("getStyle"), lane: .read)
            let profiles = saved?.profiles ?? []
            guard profiles.allSatisfy({ $0.accountId == account.id }) else { throw MailFailure(code: "wrongAccount") }
            // Everyone comes first. The rest are exceptions to it.
            styles = profiles.sorted { ($0.recipient ?? "") < ($1.recipient ?? "") }.map(setting)
        } catch {
            guard !(error is CancellationError) else { return }
            styles = nil
            stylesFailed = true
        }
    }

    func loadPredraft() async {
        predraftFailed = false
        do {
            var loaded: AssistantSettings = try await engine.extensionCall(request("getAI"), lane: .read)
            guard loaded.accountId == account.id else { throw MailFailure(code: "wrongAccount") }
            // A new account has a limit of zero, so turning this on would do nothing.
            if !loaded.predraft.enabled && loaded.predraft.dailyLimit == 0 { loaded.predraft.dailyLimit = 10 }
            predraft = StoredSetting(loaded.predraft) { [engine, account] next in
                try await engine.extensionPerform(
                    StyleRequest(op: "setPredraft", accountId: account.id, enabled: next.enabled, paused: next.paused,
                                 dailyLimit: next.dailyLimit, excludedSenders: next.excludedSenders), lane: .write)
            }
        } catch {
            guard !(error is CancellationError) else { return }
            predraft = nil
            predraftFailed = true
        }
    }

    nonisolated func sent(from offset: Int) async throws -> MailPage {
        let page: MailPage = try await engine.extensionCall(
            MailRequest(op: "list", accountId: account.id, view: .sent, limit: 40, offset: offset), lane: .read)
        guard page.rows.allSatisfy({ $0.accountId == account.id }) else { throw MailFailure(code: "wrongAccount") }
        return page
    }

    nonisolated func examples(in threadId: String) async throws -> [StyleExample] {
        let messages: [MailMessage] = try await engine.extensionCall(
            MailRequest(op: "thread", accountId: account.id, threadId: threadId), lane: .read)
        return messages.compactMap { StyleExample($0, account: account) }
    }

    /// Call only when the person has confirmed these messages.
    func learn(from examples: [StyleExample], for person: String?) async throws {
        guard examples.allSatisfy({ $0.accountId == account.id }) else { throw MailFailure(code: "wrongAccount") }
        _ = await settle()
        var command = request("style")
        command.messageIds = examples.map(\.id)
        command.recipient = person
        command.consent = true
        try await engine.extensionPerform(command, lane: .write)
        await loadStyles()
    }

    func clear() async throws {
        guard !isClearing else { return }
        isClearing = true
        defer { isClearing = false }
        _ = await settle()
        do {
            try await engine.extensionPerform(request("clearStyle"), lane: .write)
        } catch {
            // Clearing unreadable suggestion history can report an error after erasing the style.
            await loadStyles()
            throw error
        }
        styles = []
        stylesFailed = false
    }

    /// Excludes the sender that was typed. If it is refused, it goes back in the field.
    @discardableResult func exclude() async -> Bool {
        let sender = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        typed = ""
        guard let predraft, !sender.isEmpty else { return true }
        if predraft.value.exclude(sender) {
            if await predraft.settle() { return true }
            entryRefused = (predraft.failure as? MailFailure)?.code == "invalid"
        } else {
            entryRefused = true
        }
        if typed.isEmpty { typed = sender }
        return false
    }

    /// Stores whatever is still open, including a sender that was typed but not added. False if
    /// something was refused, so that the person gets to see it.
    func finish() async -> Bool {
        let excluded = await exclude()
        let settled = await settle()
        return excluded && settled
    }

    private func settle() async -> Bool {
        var succeeded = await predraft?.settle() ?? true
        for style in styles ?? [] where await !style.settle() { succeeded = false }
        return succeeded
    }

    static func explain(_ error: Error, otherwise text: String = "Couldn’t save. Try again.") -> String {
        (error as? MailFailure)?.code == "denied" ? "AI is off for this account." : text
    }

    private func request(_ op: String) -> StyleRequest { StyleRequest(op: op, accountId: account.id) }

    private func setting(_ profile: StyleProfile) -> StoredSetting<StyleProfile> {
        StoredSetting(profile) { [engine, account] next in
            try await engine.extensionPerform(StyleRequest(op: "editStyle", accountId: account.id, profile: next), lane: .write)
        }
    }
}

/// Present as a sheet, like AISettings.
struct StyleSettings: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    @State private var loaded: StyleStore?

    private var isOn: Bool { model.enabledAI.contains(account.id) }
    // The new account renders before its loading task starts.
    private var store: StyleStore? {
        guard isOn, let loaded, loaded.account.id == account.id else { return nil }
        return loaded
    }

    var body: some View {
        SheetFrame("Writing style", done: close) {
            if !isOn {
                ContentUnavailableView("AI is off for this account", systemImage: "text.badge.xmark",
                                       description: Text(verbatim: account.email))
            } else if let store {
                StyleForm(store: store).id(ObjectIdentifier(store))
            } else {
                ProgressView()
            }
        }
        .disabled(store?.isClearing == true)
        .interactiveDismissDisabled(store?.isFinished == false)
        // Turning AI off erases the style, so read it again when AI comes back.
        .task(id: isOn ? account.id : nil) {
            guard !Task.isCancelled else { return }
            loaded = nil
            guard isOn, let engine = model.engine else { return }
            let store = StyleStore(engine: engine, account: account)
            loaded = store
            async let styles: Void = store.loadStyles()
            async let predraft: Void = store.loadPredraft()
            _ = await (styles, predraft)
        }
    }

    private func close() {
        guard let store else { dismiss(); return }
        Task {
            if await store.finish(), loaded === store, !store.isClearing { dismiss() }
        }
    }
}

private struct StyleForm: View {
    let store: StyleStore
    @State private var choosing = false
    @State private var clearing = false
    @State private var failure: String?

    var body: some View {
        Form {
            Section {
                LabeledContent("Account") { Text(verbatim: store.account.email).lineLimit(1).truncationMode(.middle) }
            }
            if let styles = store.styles {
                ForEach(styles) { StyleSection(setting: $0) }
            } else {
                Section("Greeting") { LoadingRow(failed: store.stylesFailed) { await store.loadStyles() } }
            }
            if store.styles != nil || store.stylesFailed {
                Section {
                    if store.styles != nil { Button("Choose sent messages…") { choosing = true } }
                    if store.canClear {
                        Button("Clear style…", role: .destructive) { clearing = true }
                    }
                    if let failure { Text(failure).foregroundStyle(.red) }
                }
            }
            if let predraft = store.predraft {
                PredraftSections(store: store, setting: predraft)
            } else {
                Section("Pre-drafts") { LoadingRow(failed: store.predraftFailed) { await store.loadPredraft() } }
            }
        }
        .formStyle(.grouped)
        .sheet(isPresented: $choosing) { ExamplePicker(store: store) }
        .mailPrompt("Clear the style for \(store.account.email)?", isPresented: $clearing, titleVisibility: .visible) {
            MailPromptAction("Clear style", role: .destructive) {
                failure = nil
                Task {
                    do { try await store.clear() }
                    catch {
                        if store.styles?.isEmpty == true {
                            failure = "No style remains. Couldn’t verify suggestion history."
                        } else {
                            failure = StyleStore.explain(error, otherwise: "Couldn’t clear the style. Try again.")
                        }
                    }
                }
            }
            MailPromptAction("Cancel", role: .cancel) {}
        } message: {
            Text("Erases saved greetings, example counts and pending suggestions. Sent mail stays intact.")
        }
    }
}

private struct StyleSection: View {
    @Bindable var setting: StoredSetting<StyleProfile>

    var body: some View {
        Section {
            Picker("Greeting", selection: $setting.value.greeting) {
                ForEach(StyleGreeting.allCases) { Text($0.title).tag($0) }
            }
            .accessibilityLabel("Greeting for \(setting.value.recipient ?? "everyone")")
            Toggle("Blank line after greeting", isOn: $setting.value.paragraphBreak)
                .accessibilityLabel("Blank line after greeting for \(setting.value.recipient ?? "everyone")")
                .disabled(setting.value.greeting == .none)
            LabeledContent("Examples", value: setting.value.counts)
            if let failure = setting.failure { Text(StyleStore.explain(failure)).foregroundStyle(.red) }
        } header: {
            Text(verbatim: setting.value.recipient ?? "Everyone").textCase(nil)
        }
    }
}

private struct PredraftSections: View {
    @Bindable var store: StyleStore
    @Bindable var setting: StoredSetting<PredraftSettings>

    var body: some View {
        Section("Pre-drafts") {
            Toggle("Prepare replies", isOn: $setting.value.enabled)
            if setting.value.enabled { Toggle("Pause", isOn: $setting.value.paused) }
            LabeledContent("Daily limit") {
                HStack {
                    Text(setting.value.dailyLimit, format: .number).monospacedDigit().accessibilityHidden(true)
                    Stepper("Daily limit", value: $setting.value.dailyLimit, in: 1...100).labelsHidden()
                        .accessibilityValue(Text(setting.value.dailyLimit, format: .number))
                }
            }
            if let failure = setting.failure, !store.entryRefused {
                Text(StyleStore.explain(failure)).foregroundStyle(.red)
            }
        }
        Section("Excluded senders") {
            ForEach(setting.value.excludedSenders, id: \.self) { sender in
                HStack {
                    Text(verbatim: sender).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    Button { setting.value.excludedSenders.removeAll { $0 == sender } } label: {
                        Image(systemName: "xmark").imageScale(.small).foregroundStyle(.secondary)
                            .frame(width: 20, height: 20, alignment: .trailing)
                            // As tall as the row, without making the row taller.
                            #if os(iOS)
                            .contentShape(Rectangle().inset(by: -12))
                            #else
                            .contentShape(Rectangle().inset(by: -8))
                            #endif
                    }
                    .buttonStyle(.plain).accessibilityLabel("Remove \(sender)").help("Remove")
                }
            }
            HStack {
                TextField("Address or domain", text: $store.entry, prompt: Text("Address or domain"))
                    .labelsHidden()
                    .autocorrectionDisabled()
                    #if os(iOS)
                    .textInputAutocapitalization(.never).keyboardType(.emailAddress)
                    #endif
                    .onSubmit { Task { await store.exclude() } }
                Button("Add") { Task { await store.exclude() } }
                    .buttonStyle(.borderless).disabled(store.entry.allSatisfy(\.isWhitespace))
            }
            if store.entryRefused { Text("Enter one address or domain.").foregroundStyle(.red) }
        }
    }
}

/// Chooses the messages to learn from. Nothing is learned until the person confirms.
private struct ExamplePicker: View {
    let store: StyleStore
    @Environment(\.dismiss) private var dismiss
    @State private var rows: [MailRow] = []
    @State private var more = false
    @State private var loading = true
    @State private var loadFailed = false
    @State private var open = Set<String>()
    @State private var threads: [String: [StyleExample]] = [:]
    @State private var selection = ExampleSelection()
    @State private var learning = false
    @State private var failure: String?

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .firstTextBaseline) {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Sent messages").font(.title3.bold()).accessibilityAddTraits(.isHeader)
                    Text(verbatim: store.account.email).font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Cancel") { dismiss() }.buttonStyle(.borderless).keyboardShortcut(.cancelAction)
            }.padding(17)
            Divider()
            messages.frame(maxWidth: .infinity, maxHeight: .infinity)
            Divider()
            confirmation.padding(17)
        }
        .disabled(learning)
        .interactiveDismissDisabled(learning)
        .task { await load() }
        #if os(macOS)
        .frame(minWidth: 460, idealWidth: 520, minHeight: 435, idealHeight: 580)
        #endif
    }

    @ViewBuilder private var messages: some View {
        if !rows.isEmpty {
            List {
                ForEach(rows) { row in
                    SentRow(row: row, isOpen: open.contains(row.threadId), hasExample: hasExample(row.threadId)) {
                        withAnimation { if open.remove(row.threadId) == nil { open.insert(row.threadId) } }
                    }
                    if open.contains(row.threadId) { examples(in: row.threadId) }
                }
                if loading || loadFailed {
                    LoadingRow(failed: loadFailed, retry: load)
                } else if more {
                    Button("More") { Task { await load() } }.buttonStyle(.borderless).padding(.leading, 28).padding(.vertical, 5)
                }
            }
            #if os(iOS)
            .listStyle(.plain)
            #endif
        } else if loading || loadFailed {
            LoadingRow(failed: loadFailed, retry: load).fixedSize()
        } else {
            ContentUnavailableView("No sent messages on this device", systemImage: "paperplane")
        }
    }

    @ViewBuilder private func examples(in threadId: String) -> some View {
        if let examples = threads[threadId] {
            if examples.isEmpty { Text("No usable text from this account.").foregroundStyle(.secondary) }
            ForEach(examples) { example in
                let isChosen = selection.contains(example)
                ExampleRow(example: example, isChosen: isChosen, isFull: selection.isFull) { selection.toggle(example) }
            }
        } else {
            ProgressView().controlSize(.small).task { await read(threadId) }
        }
    }

    private var confirmation: some View {
        VStack(alignment: .leading, spacing: 12) {
            ViewThatFits(in: .horizontal) {
                HStack { audienceMenu.fixedSize(); Spacer(minLength: 16); learnButton }
                VStack(alignment: .leading, spacing: 12) { audienceMenu; learnButton }
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            if let failure { Text(failure).foregroundStyle(.red) }
            if selection.isFull { Text("\(ExampleSelection.limit) messages at most.") }
            Text("The style saves only greeting types and spacing.").foregroundStyle(.secondary)
        }.font(.callout)
    }

    private var audienceMenu: some View {
        HStack(spacing: 8) {
            Text("For").fixedSize()
            Picker("For", selection: Binding(get: { selection.audience }, set: { selection.picked = $0 })) {
                Text("Everyone").tag(String?.none)
                if let only = selection.person { Text(verbatim: only).tag(String?.some(only)) }
            }
            .labelsHidden().lineLimit(1).truncationMode(.middle).disabled(selection.person == nil)
            // On iOS an open menu can otherwise still list the choices it started with.
            .id(selection.person)
        }
    }

    private var learnButton: some View {
        let count = selection.examples.count
        return Button(count == 0 ? "Use messages" : count == 1 ? "Use 1 message" : "Use \(count) messages", action: learn)
            .buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
            .keyboardShortcut(.defaultAction).disabled(count == 0)
    }

    private func hasExample(_ threadId: String) -> Bool { threads[threadId]?.contains(where: selection.contains) == true }

    private func load() async {
        loading = true
        loadFailed = false
        defer { loading = false }
        do {
            let page = try await store.sent(from: rows.count)
            let known = Set(rows.map(\.id))
            rows += page.rows.filter { !known.contains($0.id) }
            more = page.more
        } catch { loadFailed = !(error is CancellationError) }
    }

    private func read(_ threadId: String) async {
        do {
            threads[threadId] = try await store.examples(in: threadId)
        } catch {
            guard !(error is CancellationError) else { return }
            open.remove(threadId)
            failure = "Couldn’t open this conversation. Try again."
        }
    }

    private func learn() {
        learning = true
        failure = nil
        Task {
            defer { learning = false }
            do {
                try await store.learn(from: selection.examples, for: selection.audience)
                dismiss()
            } catch {
                let refused = ["unavailable", "wrongAccount"].contains((error as? MailFailure)?.code)
                failure = refused ? "Couldn’t use these messages. Choose others." : StyleStore.explain(error)
            }
        }
    }
}

private struct SentRow: View {
    let row: MailRow
    let isOpen: Bool
    let hasExample: Bool
    let toggle: () -> Void

    var body: some View {
        Button(action: toggle) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Image(systemName: isOpen ? "chevron.down" : "chevron.forward").imageScale(.small)
                    .foregroundStyle(.secondary).frame(width: 18)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(verbatim: row.subject.isEmpty ? "(No subject)" : row.subject).fontWeight(.medium).lineLimit(1)
                        Spacer(minLength: 12)
                        if hasExample { Image(systemName: "checkmark").foregroundStyle(ComposerStyle.accent) }
                        Text(row.date, format: .dateTime.year().month(.abbreviated).day())
                            .font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    // The newest message may be someone else's.
                    if row.folder == "sent" {
                        Text(verbatim: row.preview).font(.callout).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
            }.padding(.vertical, 5).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityValue(isOpen ? "Expanded" : "Collapsed")
    }
}

private struct ExampleRow: View {
    let example: StyleExample
    let isChosen: Bool
    let isFull: Bool
    let toggle: () -> Void
    @State private var showsAll = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button(action: toggle) {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    Image(systemName: isChosen ? "checkmark.circle.fill" : "circle")
                        .foregroundStyle(isChosen ? AnyShapeStyle(ComposerStyle.accent) : AnyShapeStyle(.secondary)).frame(width: 18)
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(alignment: .firstTextBaseline) {
                            Text(verbatim: example.to).lineLimit(1).truncationMode(.middle)
                            Spacer(minLength: 12)
                            Text(example.date, format: .dateTime.year().month(.abbreviated).day()).monospacedDigit()
                        }.font(.callout).foregroundStyle(.secondary)
                        Text(verbatim: showsAll ? example.text : example.opening).lineSpacing(3)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }.contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(isChosen ? .isSelected : [])
            .disabled(isFull && !isChosen)
            if example.opening != example.text {
                Button(showsAll ? "Show less" : "Show all") { showsAll.toggle() }
                    .buttonStyle(.borderless).font(.callout).padding(.leading, 28)
            }
        }.padding(.vertical, 5)
    }
}

private struct LoadingRow: View {
    let failed: Bool
    let retry: () async -> Void

    var body: some View {
        if failed {
            HStack(spacing: 16) {
                Text("Couldn’t load.")
                Button("Try again") { Task { await retry() } }.buttonStyle(.borderless)
            }
        } else {
            ProgressView().controlSize(.small)
        }
    }
}
