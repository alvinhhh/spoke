import SwiftUI

struct DeliveryOptionsSheet: View {
    let engine: MailEngine
    let account: MailAccount
    var draft: String?
    /// The Mac settings page stays on the selected mailbox until edits are saved or cancelled.
    var navigationLocked: Binding<Bool>?
    var saved: (DeliveryTracking.Selection) -> Void = { _ in }
    @Environment(\.dismiss) private var dismiss
    @State private var preferences = DeliveryTracking.Preferences()
    @State private var problem: String?
    @State private var working = false
    @State private var confirm = false
    @State private var history = false
    @State private var activity = OpenActivitySession()
    @FocusState private var editingService: Bool

    private var embedded: Bool { navigationLocked != nil }
    private var editing: Bool { working || preferences.changed }

    var body: some View {
        layout
            .disabled(working)
            .interactiveDismissDisabled(editing)
            .task { await load() }
            .onChange(of: editing, initial: true) { _, editing in navigationLocked?.wrappedValue = editing }
            .modifier(OpenActivityLookup(session: activity, accountId: account.id, opened: false, observing: draft == nil))
            .sheet(isPresented: $history) { ImageHistory(engine: engine, account: account) }
            .mailPrompt("Save delivery settings?", isPresented: $confirm, titleVisibility: .visible) {
                MailPromptAction("Cancel", role: .cancel) {}
                MailPromptAction("Save settings") { save() }
            } message: {
                Text(verbatim: preferences.confirmation(for: account.email))
            }
    }

    @ViewBuilder private var layout: some View {
        #if os(macOS)
        VStack(spacing: 0) {
            if !embedded {
                HStack {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(draft == nil ? "Tracking and receipts" : "Delivery options")
                            .font(.title3.bold()).accessibilityAddTraits(.isHeader)
                        Text(verbatim: account.email).mailAddressLayout().foregroundStyle(MailColor.secondary)
                            .lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                    }
                    Spacer(minLength: 8)
                    if !editing { cancel.buttonStyle(ComposerToolStyle()) }
                }.padding(.horizontal, 24).padding(.vertical, 16)
                ComposerRule()
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if preferences.original != nil {
                        VStack(alignment: .leading, spacing: 6) {
                            receiptToggle
                            caption(receiptNote)
                        }
                        ComposerRule()
                        VStack(alignment: .leading, spacing: 8) {
                            imageToggle
                            if draft == nil && !account.sample {
                                HStack(spacing: 10) {
                                    Text("Image service").foregroundStyle(MailColor.secondary)
                                    serviceField.textFieldStyle(.plain).focused($editingService)
                                        .padding(.horizontal, 10).frame(minHeight: 30)
                                        .background(MailColor.sidebar, in: RoundedRectangle(cornerRadius: 6))
                                        .overlay {
                                            RoundedRectangle(cornerRadius: 6)
                                                .strokeBorder(editingService ? MailColor.focus : MailColor.muted.opacity(0.25))
                                                .allowsHitTesting(false)
                                        }
                                }
                            } else if let site = preferences.site, !account.sample {
                                Text(verbatim: site).textSelection(.enabled).foregroundStyle(MailColor.secondary)
                            }
                            caption(imageNote)
                        }
                        if draft == nil {
                            VStack(alignment: .leading, spacing: 2) {
                                historyLinks
                            }.buttonStyle(SettingsRowStyle()).disabled(editing)
                            if !account.sample { caption("For one message, choose More → Delivery options in the composer.") }
                        }
                    } else if problem == nil {
                        ProgressView("Loading options").controlSize(.small)
                    }
                    errorView
                }
                .toggleStyle(.switch).controlSize(.small).tint(MailColor.accent)
                .frame(maxWidth: 480, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 24).padding(.vertical, 20)
            }
            if editing {
                ComposerRule()
                HStack(spacing: 12) {
                    if working { ProgressView().controlSize(.small) }
                    Spacer()
                    cancel.buttonStyle(ComposerToolStyle())
                    saveButton.buttonStyle(DeliveryButtonStyle())
                }.padding(.horizontal, 24).padding(.vertical, 12)
            }
        }
        .background(MailColor.paper)
        .frame(minWidth: embedded ? nil : 440, idealWidth: embedded ? nil : 480,
               minHeight: embedded ? nil : 305, idealHeight: embedded ? nil : draft == nil ? 430 : 335)
        #else
        VStack(spacing: 0) {
            HStack {
                cancel
                Spacer()
                Text(draft == nil ? "Tracking and receipts" : "Delivery options")
                    .font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                saveButton
            }.padding(16)
            Divider()
            Form {
                Section { Text(verbatim: account.email).mailAddressLayout().textSelection(.enabled) }
                if preferences.original != nil {
                    Section { receiptToggle } footer: { Text(receiptNote) }
                    Section {
                        if !account.sample {
                            if draft == nil {
                                serviceField.keyboardType(.URL).textInputAutocapitalization(.never)
                            } else if let site = preferences.site {
                                Text(verbatim: site).foregroundStyle(.secondary).textSelection(.enabled)
                            }
                        }
                        imageToggle
                    } footer: { Text(imageNote) }
                    if draft == nil { Section { historyLinks.disabled(editing) } }
                } else if problem == nil {
                    ProgressView("Loading options")
                }
                errorView
            }.formStyle(.grouped)
        }
        #endif
    }

    private var cancel: some View {
        Button(editing ? "Cancel" : "Done") {
            if embedded {
                preferences = .init(preferences.original)
                problem = nil
            } else {
                dismiss()
            }
        }.keyboardShortcut(.cancelAction)
    }

    private var saveButton: some View {
        Button("Save") {
            if draft == nil && !account.sample { confirm = true } else { save() }
        }.keyboardShortcut(.defaultAction).disabled(!preferences.changed)
    }

    private var receiptToggle: some View {
        Toggle(isOn: $preferences.receipt) {
            Text(draft == nil ? "Request read receipts by default" : "Request a read receipt")
                .frame(maxWidth: .infinity, alignment: .leading)
        }.accessibilityIdentifier("delivery.receipt")
    }

    private var imageToggle: some View {
        Toggle(isOn: $preferences.pixel) {
            Text(draft == nil ? "Track image loads by default" : "Track image loads")
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .disabled(preferences.site == nil && (!account.sample || draft != nil))
        .accessibilityIdentifier(account.sample ? "opens.sample.toggle" : "delivery.images")
    }

    private var serviceField: some View {
        TextField("Image service", text: $preferences.address, prompt: Text("https://"))
            .autocorrectionDisabled().accessibilityIdentifier("delivery.service")
    }

    @ViewBuilder private var historyLinks: some View {
        OpenActivityEntry(session: activity, accountId: account.id)
        if !account.sample {
            Button("Image history…", systemImage: "clock.arrow.circlepath") { history = true }
        }
    }

    private var receiptNote: String {
        account.sample ? "Sample mail doesn’t request receipts." : "Recipients can decline. No image service is needed."
    }

    private var imageNote: String {
        if account.sample { return "Sample image loads stay on this device." }
        if preferences.site != nil { return "Mail apps and scanners can load images without anyone reading the message." }
        return draft == nil ? "Use an HTTPS image service you trust. Spoke doesn’t host one."
            : "Add an image service in Settings to track loads."
    }

    private func caption(_ value: String) -> some View {
        Text(value).font(.callout).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private var errorView: some View {
        if let problem {
            Text(problem).foregroundStyle(MailColor.danger).accessibilityLabel("Error. " + problem)
            if preferences.original == nil { Button("Try again") { Task { await load() } } }
        }
    }

    private func load() async {
        problem = nil
        do {
            let current = try await DeliveryTracking.status(engine, account: account, draft: draft)
            guard !Task.isCancelled else { return }
            preferences = .init(current)
        } catch {
            if !Task.isCancelled { problem = "Couldn’t load delivery options." }
        }
    }

    private func save() {
        guard !working, preferences.changed, preferences.original?.accountId == account.id else { return }
        working = true
        problem = nil
        let choice = preferences
        Task {
            defer { working = false }
            do {
                let selection = try await DeliveryTracking.save(engine, account: account, draft: draft,
                    origin: choice.site, pixel: choice.pixel, receipt: choice.receipt, confirmed: draft == nil)
                if draft == nil { NotificationCenter.default.post(name: OpenActivity.changed, object: account.id) }
                saved(selection)
                if embedded { preferences = .init(selection) } else { dismiss() }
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
