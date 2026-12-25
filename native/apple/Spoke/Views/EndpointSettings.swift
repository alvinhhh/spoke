import Observation
import SwiftUI

/// Chooses the model endpoint of one sample mailbox.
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
    private(set) var selected: Endpoint.Route?
    private(set) var isLoaded = false
    private(set) var provider = Endpoint.Provider.openai
    var address = ""
    var model = ""
    private(set) var review: Review?
    var key = ""
    /// Never outlives the one operation it was given for.
    var consent = Endpoint.Consent()
    private(set) var isBusy = false
    private(set) var notice: Endpoint.Notice?
    private(set) var isDone = false

    private var listing: (target: Endpoint.Target, models: [String])?
    /// The endpoint that `key` was typed for.
    @ObservationIgnored private var keyOwner: String?
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var turn = 0

    init(client: EndpointClient) { self.client = client }

    /// Only those of the server on screen.
    var models: [String] { listing.flatMap { $0.target == target(model: "") ? $0.models : nil } ?? [] }
    var canReview: Bool { !isBusy && (!provider.isCustom || !address.trimmed.isEmpty) }
    var canApprove: Bool {
        guard let review else { return false }
        return !isBusy && consent.isComplete && (!key.trimmed.isEmpty || !review.needsKey)
    }

    func load() {
        guard !isLoaded else { return }
        run(.settings) { [self] turn in
            let route = try await client.current()
            guard turn == self.turn else { return }
            selected = route
            isLoaded = true
            guard let target = route?.target else { return }
            (provider, model) = (target.provider, target.model)
            address = target.provider.isCustom ? target.baseUrl : ""
        }
    }

    func choose(_ new: Endpoint.Provider) {
        guard new != provider else { return }
        (provider, address, model, notice) = (new, "", "", nil)
    }

    /// Checks what was typed without contacting anyone, and shows where it leads.
    func startReview(_ purpose: Purpose) {
        guard canReview else { return }
        let target = target(model: purpose == .save ? model.trimmed : "")
        run(.inspect) { [self] turn in
            let route = try await client.inspect(target)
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
            let listed = target(model: "")
            run(.models) { [self] turn in
                let found = try await client.models(at: review.route, key: typed, consent: given)
                guard turn == self.turn else { return }
                listing = (listed, found)
                self.review = nil
                if found.isEmpty { notice = .init(text: "This server lists no models. Enter the model ID instead.") }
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
            let route = try await client.current()
            guard turn == self.turn else { return }
            selected = route
            key = ""
            if let failure { throw failure }
        }
    }

    /// The view is gone, and with it the typed key.
    func close() {
        stop()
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
                if turn == self.turn { notice = .init(text: Endpoint.explain(error, during: operation)) }
            }
            if turn == self.turn { isBusy = false }
        }
    }
}

struct EndpointSettings: View {
    @Environment(\.dismiss) private var dismiss
    @State private var setup: EndpointSetup
    @State private var isDisconnecting = false

    init(client: EndpointClient) { self.init(setup: EndpointSetup(client: client)) }

    /// For tests, which look at each page.
    init(setup: EndpointSetup) { _setup = State(initialValue: setup) }

    var body: some View {
        SheetFrame("AI endpoint", done: { dismiss() }) {
            Form {
                if let review = setup.review {
                    approval(review)
                } else if setup.isLoaded {
                    choice
                }
                if let notice = setup.notice {
                    Section {
                        ComposerNotice(notice)
                        if !setup.isLoaded { Button("Try again", action: setup.load) }
                    }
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
        .confirmationDialog("Disconnect this endpoint?", isPresented: $isDisconnecting, titleVisibility: .visible) {
            Button("Disconnect", role: .destructive, action: setup.disconnect)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This deletes its API key from this device and ends open requests. Requests that were already sent can still be charged.")
        }
    }

    // MARK: Choosing

    @ViewBuilder private var choice: some View {
        @Bindable var setup = setup
        if let route = setup.selected {
            Section("In use") {
                EndpointSummary(account: setup.client.account, route: route)
                Button("Disconnect…", role: .destructive) { isDisconnecting = true }.disabled(setup.isBusy)
            }
        }
        Section {
            Picker("Provider", selection: Binding(get: { setup.provider }, set: setup.choose)) {
                ForEach(Endpoint.Provider.allCases) { Text($0.title).tag($0) }
            }
            if setup.provider.isCustom {
                TextField("Address", text: $setup.address, prompt: Text(verbatim: "https://example.com/v1")).plainInput(isAddress: true)
            }
            TextField("Model ID", text: $setup.model).plainInput()
            if !setup.models.isEmpty {
                Picker("Choose from list", selection: $setup.model) {
                    if !setup.models.contains(setup.model) { Text("None").tag(setup.model) }
                    ForEach(setup.models, id: \.self) { Text(verbatim: $0).tag($0) }
                }
            }
            Button("Get model list…") { setup.startReview(.listModels) }.disabled(!setup.canReview)
            Button("Continue") { setup.startReview(.save) }
                .disabled(!setup.canReview || setup.model.trimmed.isEmpty)
        } header: {
            Text(setup.selected == nil ? "New endpoint" : "Change endpoint")
        } footer: {
            Text("For the sample mailbox \(setup.client.account.email) only. \(EndpointSummary.caution)")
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
            Text(lists ? "Get model list" : "Save endpoint")
        } footer: {
            Text(lists
                 ? "Asks this server for its models once. No mail or draft is included. A model on the list can still refuse your requests."
                 : "Saving contacts nobody. You review and approve every request separately.")
        }
        Section {
            SecureField("API key", text: $setup.key).plainInput()
        } footer: {
            Text((review.hasKey ? "Leave empty to use the saved key. " : review.route.loopback ? "Optional for a server on this device. " : "")
                 + "Saved keys stay in this device’s Keychain, for this mailbox and address only.")
        }
        .disabled(setup.isBusy)
        Section {
            EndpointApproval(consent: $setup.consent).disabled(setup.isBusy)
            // No shortcut, so that nobody approves by pressing Return.
            Button(lists ? "Request model list" : "Save endpoint", action: setup.approve).disabled(!setup.canApprove)
            Button("Back", action: setup.leaveReview).disabled(setup.isBusy && !lists)
        }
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
