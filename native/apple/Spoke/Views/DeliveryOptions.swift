import SwiftUI

struct DeliveryOptionsSheet: View {
    let engine: MailEngine
    let account: MailAccount
    var draft: String?
    var saved: (DeliveryTracking.Selection) -> Void = { _ in }
    @Environment(\.dismiss) private var dismiss
    @State private var original: DeliveryTracking.Selection?
    @State private var origin = ""
    @State private var receipt = false
    @State private var pixel = false
    @State private var problem: String?
    @State private var working = false
    @State private var confirm = false
    @State private var history = false
    @State private var activity = OpenActivitySession()

    private var site: String? {
        let value = origin.trimmingCharacters(in: .whitespacesAndNewlines)
        return value.isEmpty ? nil : value
    }
    private var serviceAddress: Binding<String> {
        Binding(get: { origin }, set: { value in
            let adding = site == nil
            origin = value
            if site == nil { pixel = false }
            else if adding { pixel = true }
        })
    }
    private var changed: Bool {
        guard let original else { return false }
        return (!account.sample && original.origin != site) || original.receipt != receipt || original.pixel != pixel
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Button(changed ? "Cancel" : "Done") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Text(draft == nil ? "Tracking and receipts" : "Delivery options")
                    .font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                Button("Save") {
                    if draft == nil && !account.sample { confirm = true } else { save() }
                }.keyboardShortcut(.defaultAction).disabled(!changed)
            }
            .padding(16)
            Divider()
            Form {
                Section {
                    Text(verbatim: account.email).mailAddressLayout().textSelection(.enabled)
                }
                if original != nil {
                    Section {
                        if account.sample {
                            Toggle("Show sample opens", isOn: $pixel)
                                .disabled(draft != nil && site == nil)
                                .accessibilityIdentifier("opens.sample.toggle")
                        } else {
                            if draft == nil {
                                TextField("Image service", text: serviceAddress, prompt: Text("Not configured").foregroundStyle(.secondary))
                                    .autocorrectionDisabled()
                                    #if os(iOS)
                                    .keyboardType(.URL).textInputAutocapitalization(.never)
                                    #endif
                            } else if let site {
                                Text(verbatim: site).foregroundStyle(.secondary).textSelection(.enabled)
                            }
                            Toggle(draft == nil ? "Track image loads by default" : "Track image loads", isOn: $pixel)
                                .disabled(site == nil)
                        }
                        if draft == nil {
                            OpenActivityEntry(session: activity, accountId: account.id).disabled(changed || working)
                        }
                    } footer: {
                        if account.sample {
                            Text("Sample image loads stay on this device.")
                        } else if site != nil {
                            Text("Mail apps and scanners can load images without anyone reading the message.")
                        } else {
                            Text(draft == nil ? "Add a compatible HTTPS image service to enable tracking."
                                 : "Add an image service in Settings to track loads.")
                        }
                    }
                    Section {
                        Toggle(draft == nil ? "Request read receipts by default" : "Request a read receipt", isOn: $receipt)
                    } footer: {
                        Text(account.sample ? "Sample mail doesn’t request receipts."
                             : "Recipients can decline. No image service is needed.")
                    }
                    if draft == nil && !account.sample {
                        Section {
                            Button("Image history…") { history = true }
                        } footer: { Text("Incoming remote images stay blocked.") }
                    }
                } else if problem == nil {
                    ProgressView("Loading options")
                }
                if let problem {
                    Section {
                        Text(problem).foregroundStyle(.secondary).accessibilityLabel("Error. " + problem)
                        if original == nil { Button("Try again") { Task { await load() } } }
                    }
                }
            }.formStyle(.grouped)
        }
        #if os(macOS)
        .frame(minWidth: 465, idealWidth: 495, minHeight: 405, idealHeight: 515)
        #endif
        .disabled(working)
        .interactiveDismissDisabled(working || changed)
        .task { await load() }
        .modifier(OpenActivityLookup(session: activity, accountId: account.id, opened: false, observing: draft == nil))
        .sheet(isPresented: $history) { ImageHistory(engine: engine, account: account) }
        .mailPrompt("Save delivery settings?", isPresented: $confirm, titleVisibility: .visible) {
            MailPromptAction("Cancel", role: .cancel) {}
            MailPromptAction("Save settings") { save() }
        } message: {
            if let site {
                Text("Tracked mail includes an image from \(site). The service can see request times and network addresses. Events expire after 14 days.")
            } else if original?.origin != nil {
                Text("New messages won’t be tracked. Previous image links can work for up to 14 days. Stop them in Image history.")
            } else {
                Text("These defaults apply to new messages from \(account.email).")
            }
        }
    }

    private func load() async {
        problem = nil
        do {
            let current = try await DeliveryTracking.status(engine, account: account, draft: draft)
            guard !Task.isCancelled else { return }
            original = current
            origin = current.origin ?? ""
            pixel = current.pixel
            receipt = current.receipt
        } catch {
            problem = "Couldn’t load delivery options."
        }
    }

    private func save() {
        guard !working, changed else { return }
        working = true
        problem = nil
        Task {
            defer { working = false }
            do {
                let selection = try await DeliveryTracking.save(engine, account: account, draft: draft,
                    origin: site, pixel: pixel, receipt: receipt, confirmed: draft == nil)
                if draft == nil { NotificationCenter.default.post(name: OpenActivity.changed, object: account.id) }
                saved(selection)
                dismiss()
            } catch let error as MailFailure where error.code == "invalid" && !account.sample {
                problem = "Use a public HTTPS address with no path, query or credentials."
            } catch {
                problem = account.sample ? "Couldn’t save delivery options. Try again."
                    : "Couldn’t save delivery options. Try again after sync finishes."
            }
        }
    }
}

private struct ImageHistory: View {
    let engine: MailEngine
    let account: MailAccount
    @Environment(\.dismiss) private var dismiss
    @State private var items: [DeliveryTracking.Event]?
    @State private var nextOffset: Int?
    @State private var loadingPage = false
    @State private var problem: String?
    @State private var pending: String?
    @State private var stopping: DeliveryTracking.Event?

    var body: some View {
        SheetFrame("Image history", done: { dismiss() }) {
            Form {
                Section {
                    if let problem {
                        Text(problem).foregroundStyle(.secondary)
                        if items == nil { Button("Try again") { Task { await load() } } }
                    }
                    if let items {
                        if items.isEmpty { Text("No tracked messages in the last 14 days.").foregroundStyle(.secondary) }
                        ForEach(items) { item in event(item) }
                        if let nextOffset {
                            Button(loadingPage ? "Loading…" : "Load more") { Task { await load(nextOffset) } }
                                .disabled(loadingPage || pending != nil)
                        }
                    } else if problem == nil { ProgressView("Loading history") }
                } header: { Text(verbatim: account.email).mailAddressLayout() }
                footer: { Text("Checks run when requested. A load doesn’t confirm who read a message.") }
            }.formStyle(.grouped)
        }
        .task { await load() }
        .mailPrompt("Stop tracking this image?", isPresented: Binding(
            get: { stopping != nil }, set: { if !$0 { stopping = nil } }
        ), titleVisibility: .visible, presenting: stopping) { item in
            MailPromptAction("Cancel", role: .cancel) {}
            MailPromptAction("Stop tracking", role: .destructive) { update(item, revoke: true) }
        } message: { item in Text("This asks \(item.origin) to delete the recorded load and ignore future requests.") }
    }

    private func event(_ item: DeliveryTracking.Event) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: item.subject.isEmpty ? "(No subject)" : item.subject).fontWeight(.medium)
            Text(verbatim: item.origin).font(.callout).foregroundStyle(.secondary)
            Text(Date(timeIntervalSince1970: TimeInterval(item.createdAt)), format: .dateTime.month().day().hour().minute())
                .font(.caption).foregroundStyle(.secondary)
            Text(item.label)
            if let first = item.firstLoadAt {
                Text(Date(timeIntervalSince1970: TimeInterval(first)), format: .dateTime.month().day().hour().minute())
            }
            if item.state != .revoked {
                HStack {
                    if item.state == .active || item.state == .missing {
                        Button("Check now") { update(item, revoke: false) }
                    }
                    if pending == item.id { ProgressView().controlSize(.small) }
                    Spacer()
                    Button(item.state == .removing ? "Retry deletion" : "Stop tracking", role: .destructive) { stopping = item }
                }.buttonStyle(.borderless).disabled(pending != nil || loadingPage)
            }
        }
    }

    private func load(_ offset: Int = 0) async {
        guard !loadingPage else { return }
        loadingPage = true
        defer { loadingPage = false }
        do {
            let page = try await DeliveryTracking.events(engine, account: account, offset: offset)
            try Task.checkCancellation()
            var result = offset == 0 ? [] : items ?? []
            var seen = Set(result.map(\.id))
            result.append(contentsOf: page.filter { seen.insert($0.id).inserted })
            items = result
            nextOffset = page.count == 100 ? offset + page.count : nil
            problem = nil
        } catch { problem = "Couldn’t load image history." }
    }

    private func update(_ item: DeliveryTracking.Event, revoke: Bool) {
        guard pending == nil else { return }
        pending = item.id
        problem = nil
        Task {
            defer { pending = nil }
            do {
                let result = try await DeliveryTracking.update(item, engine: engine, account: account, revoke: revoke)
                NotificationCenter.default.post(name: OpenActivity.changed, object: account.id)
                if let index = items?.firstIndex(where: { $0.id == result.id }) { items?[index] = result }
            } catch {
                if revoke, let index = items?.firstIndex(where: { $0.id == item.id }) {
                    let offset = index / 100 * 100
                    if let page = try? await DeliveryTracking.events(engine, account: account, offset: offset),
                       let current = page.first(where: { $0.id == item.id }) { items?[index] = current }
                }
                problem = revoke ? "Deletion is unconfirmed. The image may stay active until expiry."
                                 : "Couldn’t check the service. Showing the previous result."
            }
        }
    }
}
