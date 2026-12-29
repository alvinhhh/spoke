import Observation
import SwiftUI

/// Chooses the model endpoint of one mailbox. Connected mailboxes only get servers on this device.
///
/// Listing a server's models and saving an endpoint are both reviewed first, with the address in
/// its canonical form. A typed key belongs to that address and is dropped along with it.
@MainActor
@Observable
final class EndpointSetup {
    enum Purpose { case listModels, save }

    struct Review: Equatable {
        let purpose: Purpose
        let route: Endpoint.Route
        /// Leaving the key empty uses the one that is saved for exactly this endpoint.
        let hasKey: Bool
        var needsKey: Bool { !hasKey && !route.loopback }
    }

    let client: EndpointClient
    private(set) var saved: Endpoint.Saved?
    var selected: Endpoint.Route? { saved?.route }
    private(set) var isLoaded = false
    private(set) var provider = Endpoint.Provider.openai
    var address = "" {
        didSet { if address != oldValue { editedDestination() } }
    }
    var model = "" {
        didSet { if model != oldValue { invalidateReview() } }
    }
    private(set) var review: Review?
    var key = "" {
        didSet {
            guard key != oldValue else { return }
            if isBusy, review?.purpose == .listModels { stop() }
            models = []
            if notice?.isProblem == true { notice = nil }
        }
    }
    /// Never outlives the one operation it was given for.
    var consent = Endpoint.Consent()
    private(set) var isBusy = false
    private(set) var notice: Endpoint.Notice? {
        didSet { if notice == nil { modelListUnavailable = false } }
    }
    private(set) var modelListUnavailable = false
    private(set) var isDone = false

    private(set) var models: [String] = []
    /// The endpoint that `key` was typed for.
    @ObservationIgnored private var keyOwner: String?
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var turn = 0

    /// Starts with `provider`, unless an endpoint is in use already.
    init(client: EndpointClient, provider: Endpoint.Provider? = nil) {
        self.client = client
        let choices = client.providers
        self.provider = provider.flatMap { choices.contains($0) ? $0 : nil } ?? choices[0]
    }

    var canReview: Bool { !isBusy && (!provider.isCustom || !address.trimmed.isEmpty) }
    var canApprove: Bool {
        guard let review else { return false }
        return !isBusy && consent.isComplete && (!key.trimmed.isEmpty || !review.needsKey)
    }

    func load() {
        guard !isLoaded else { return }
        run(.settings) { [self] turn in
            let found = try await client.saved()
            guard turn == self.turn else { return }
            saved = found
            // One that can't be used is no start for its replacement.
            if let found, found.isUsable {
                let target = found.route.target
                (provider, model) = (target.provider, target.model)
                address = target.provider.isCustom ? target.baseUrl : ""
            }
            isLoaded = true
        }
    }

    func choose(_ new: Endpoint.Provider) {
        guard new != provider, client.providers.contains(new) else { return }
        editedDestination()
        (provider, address, model) = (new, "", "")
    }

    private func editedDestination() {
        invalidateReview()
        models = []
        key = ""
        keyOwner = nil
    }

    private func invalidateReview() {
        guard isLoaded else { return }
        if isBusy { stop() }
        review = nil
        consent = .init()
        notice = nil
    }

    /// Checks what was typed without contacting anyone, and shows where it leads.
    func startReview(_ purpose: Purpose) {
        guard canReview else { return }
        let target = target(model: purpose == .save ? model.trimmed : "")
        run(.inspect) { [self] turn in
            let route = try await client.inspect(target)
            guard turn == self.turn else { return }
            let hasKey = try await client.hasKey(for: route)
            guard turn == self.turn else { return }
            if route.id != keyOwner { key = "" }
            keyOwner = route.id
            consent = .init()
            review = Review(purpose: purpose, route: route, hasKey: hasKey)
        }
    }

    func leaveReview() {
        notice = nil
        stop()
        review = nil
    }

    /// Does what is on screen, once. It needs both approvals, and uses them up.
    func approve() {
        guard canApprove, let review else { return }
        let given = consent
        consent = .init()
        let typed = key.trimmed.isEmpty ? nil : key.trimmed
        switch review.purpose {
        case .listModels:
            models = []
            run(.models) { [self] turn in
                let found = try await client.models(at: review.route, key: typed, consent: given)
                guard turn == self.turn else { return }
                models = found
                self.review = nil
                if found.isEmpty { notice = .init(text: "No models listed. Enter a model ID.", isProblem: false) }
            }
        case .save:
            run(.settings) { [self] turn in
                try await client.setUp(review.route, key: typed, consent: given)
                guard turn == self.turn else { return }
                key = ""
                isDone = true
            }
        }
    }

    /// Stops waiting. Saving and disconnecting finish anyway.
    func stop() {
        if isBusy, review?.purpose == .listModels {
            notice = .init(text: "Stopped. The server may already have this request, and charges can still apply.", isProblem: false)
        }
        turn += 1
        task?.cancel()
        isBusy = false
        consent = .init()
    }

    func disconnect() {
        guard !isBusy else { return }
        run(.settings) { [self] turn in
            var failure: Error?
            do { try await client.disconnect() } catch { failure = error }
            let left = try await client.saved()
            guard turn == self.turn else { return }
            saved = left
            models = []
            key = ""
            if let failure { throw failure }
        }
    }

    /// The view is gone, and with it the typed key.
    func close() {
        stop()
        models = []
        key = ""
        keyOwner = nil
    }

    private func target(model: String) -> Endpoint.Target {
        Endpoint.Target(provider: provider, baseUrl: provider.isCustom ? address.trimmed : "", model: model)
    }

    private func run(_ operation: Endpoint.Operation, _ work: @escaping @MainActor (Int) async throws -> Void) {
        turn += 1
        let turn = turn
        isBusy = true
        notice = nil
        task = Task {
            do { try await work(turn) } catch {
                guard turn == self.turn else { return }
                report(error, during: operation)
            }
            if turn == self.turn { isBusy = false }
        }
    }

    private func report(_ error: Error, during operation: Endpoint.Operation) {
        if error as? Endpoint.Failure == .keyNotSaved {
            saved = nil
            review = nil
            models = []
        }
        if error as? Endpoint.Failure == .noKey, let review {
            self.review = Review(purpose: review.purpose, route: review.route, hasKey: false)
            notice = .init(text: "No saved key. Enter an API key.")
            return
        }
        switch (operation, (error as? MailFailure)?.code) {
        case (.inspect, "invalid") where client.isLocalOnly:
            notice = .init(text: provider.isCustom
                ? "Check the address and model ID. Use a server on this Mac, such as http://127.0.0.1:8080/v1. Omit credentials and query parameters."
                : "Check the model ID. Cloud models can’t be used.")
        case (.inspect, "invalid") where provider.isCustom:
            let fields = model.trimmed.isEmpty ? "Check the address." : "Check the address and model ID."
            notice = .init(text: fields + " Use HTTPS, or HTTP for a local server on this device. Omit credentials and query parameters.")
        case (.models, "offline") where review?.route.loopback == true:
            notice = .init(text: "Can’t reach the local server. Check that it’s running at the address above.")
        case (.models, "unauthorized"):
            notice = .init(text: "The server rejected the API key. Enter a different key.")
        case (.models, "invalid"), (.models, "unavailable"):
            modelListUnavailable = true
            notice = .init(text: "The server didn’t return a model list.")
        default:
            notice = .init(text: Endpoint.explain(error, during: operation))
        }
    }
}

struct EndpointSettings: View {
    private enum Field: Hashable { case address, model }

    @Environment(\.dismiss) private var dismiss
    @State private var setup: EndpointSetup
    @State private var isDisconnecting = false
    @FocusState private var focus: Field?

    init(client: EndpointClient, provider: Endpoint.Provider? = nil) {
        self.init(setup: EndpointSetup(client: client, provider: provider))
    }

    /// For tests, which look at each page.
    init(setup: EndpointSetup) { _setup = State(initialValue: setup) }

    var body: some View {
        SheetFrame(setup.client.isLocalOnly ? "Local model server" : "Model provider", done: { dismiss() }) {
            Form {
                if let review = setup.review {
                    approval(review)
                } else {
                    if setup.isLoaded { choice }
                    feedback
                }
                if setup.isBusy { busy }
            }
            .formStyle(.grouped)
        }
        .onAppear(perform: setup.load)
        .onDisappear(perform: setup.close)
        .onChange(of: setup.isDone) { if setup.isDone { dismiss() } }
        .onChange(of: setup.notice) { _, notice in
            if let notice { AccessibilityNotification.Announcement(notice.text).post() }
        }
        .mailPrompt("Disconnect this model?", isPresented: $isDisconnecting, titleVisibility: .visible) {
            MailPromptAction("Cancel", role: .cancel) {}
            MailPromptAction("Disconnect", role: .destructive, action: setup.disconnect)
        } message: {
            Text("This deletes its API key from this device and ends open requests. Requests that were already sent can still be charged.")
        }
    }

    @ViewBuilder private var feedback: some View {
        if let notice = setup.notice {
            Section {
                ComposerNotice(notice)
                if !setup.isLoaded {
                    Button("Try again", action: setup.load)
                } else if setup.modelListUnavailable {
                    Button("Enter model ID") {
                        setup.leaveReview()
                        focus = .model
                    }
                }
            }
        }
    }

    // MARK: Choosing

    @ViewBuilder private var choice: some View {
        @Bindable var setup = setup
        if let saved = setup.saved {
            let route = saved.route
            Section(saved.isUsable ? "In use" : "Can’t be used") {
                VStack(alignment: .leading, spacing: 4) {
                    if !saved.isUsable || route.target.provider != setup.provider {
                        Text(route.target.provider.title)
                    }
                    Text(verbatim: route.target.model).fontWeight(.medium)
                    Text(verbatim: route.target.baseUrl).font(.callout.monospaced())
                    Text(!saved.isUsable ? Endpoint.unusable : route.loopback ? EndpointSummary.localWarning : "Requests leave this device.")
                        .font(.callout).foregroundStyle(MailColor.secondary)
                }
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
                .accessibilityElement(children: .combine)
                Button("Disconnect…", role: .destructive) { isDisconnecting = true }.disabled(setup.isBusy)
            }
        }
        Section {
            Picker("Provider", selection: Binding(get: { setup.provider }, set: setup.choose)) {
                ForEach(setup.client.providers) { Text($0.title).tag($0) }
            }
            if setup.provider.isCustom {
                TextField("Base URL", text: $setup.address, prompt: Text(verbatim: setup.client.isLocalOnly ? "http://127.0.0.1:8080/v1" : "https://example.com/v1"))
                    .plainInput(isAddress: true)
                    .focused($focus, equals: .address)
            }
            TextField("Model ID", text: $setup.model).plainInput()
                .focused($focus, equals: .model)
            if !setup.models.isEmpty {
                Picker("Choose from list", selection: $setup.model) {
                    if !setup.models.contains(setup.model) { Text("None").tag(setup.model) }
                    ForEach(setup.models, id: \.self) { Text(verbatim: $0).tag($0) }
                }
            }
            Button("Get model list…") { setup.startReview(.listModels) }.disabled(!setup.canReview)
            Button("Review and save…") { setup.startReview(.save) }
                .disabled(!setup.canReview || setup.model.trimmed.isEmpty)
        } header: {
            Text(setup.selected == nil ? "Set up" : "Change")
        } footer: {
            let account = setup.client.account
            Text(verbatim: "For \(account.sample ? "the sample mailbox " : "")\(account.email) only. " + EndpointSummary.caution(for: account))
                .mailAddressLayout()
        }
        .disabled(setup.isBusy)
    }

    // MARK: Approving

    @ViewBuilder private func approval(_ review: EndpointSetup.Review) -> some View {
        @Bindable var setup = setup
        let lists = review.purpose == .listModels
        Section {
            EndpointSummary(account: setup.client.account, route: review.route)
        } header: {
            Text(lists ? "Model list request" : "Destination")
        } footer: {
            Text(lists
                 ? "Requests the model list once. No mail or drafts are sent. Listed models may still restrict access."
                 : "Saving sends no request. Each request needs separate approval.")
        }
        Section {
            SecureField("API key", text: $setup.key).plainInput()
        } footer: {
            Text(keyDetails(review))
        }
        .disabled(setup.isBusy)
        feedback
        Section {
            EndpointApproval(consent: $setup.consent, isLocalOnly: setup.client.isLocalOnly).disabled(setup.isBusy)
            // No shortcut, so that nobody approves by pressing Return.
            Button(lists ? "Request model list" : "Save", action: setup.approve).disabled(!setup.canApprove)
            Button(setup.provider.isCustom && lists ? "Edit address" : "Back") {
                setup.leaveReview()
                if setup.provider.isCustom && lists { focus = .address }
            }
            .disabled(setup.isBusy)
        }
    }

    private func keyDetails(_ review: EndpointSetup.Review) -> String {
        if review.hasKey {
            return review.purpose == .listModels
                ? "Leave blank to use the saved key. A new key is sent once without replacing it."
                : "Leave blank to keep the saved key. A new key replaces it in this device’s Keychain."
        }
        let requirement = review.needsKey ? "Required. " : "Optional for this local server. "
        if review.purpose == .listModels {
            return requirement + "Listing models sends the key without saving it."
        }
        let storage = "Keys are saved in this device’s Keychain for this mailbox and address."
        if let selected = setup.selected, selected.id != review.route.id {
            return requirement + storage + " Saving removes any previous key for \(selected.target.baseUrl) from Keychain."
        }
        return requirement + storage
    }

    private var busy: some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            if setup.review?.purpose == .listModels {
                Text("Waiting for the server…")
                Spacer()
                Button("Stop", action: setup.stop)
            }
        }
    }
}

private extension View {
    /// For text that no keyboard should correct.
    func plainInput(isAddress: Bool = false) -> some View {
        #if os(iOS)
        autocorrectionDisabled().textInputAutocapitalization(.never).keyboardType(isAddress ? .URL : .asciiCapable)
        #else
        autocorrectionDisabled()
        #endif
    }
}

private extension String {
    var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
}
