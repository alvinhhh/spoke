import SwiftUI

struct DraftSelection {
    typealias Key = MailDraftRow.Key
    var key: Key?

    // Keep the same draft through a sync reorder. If it left, keep the same place in the list.
    mutating func refresh(from old: [Key], to keys: [Key]) {
        guard let last = keys.indices.last else { key = nil; return }
        guard let key else { self.key = keys.first; return }
        if !keys.contains(key) { self.key = keys[min(old.firstIndex(of: key) ?? 0, last)] }
    }

    mutating func step(_ amount: Int, in keys: [Key]) {
        guard let key, let index = keys.firstIndex(of: key) else { self.key = keys.first; return }
        self.key = keys[min(max(index + amount, 0), keys.count - 1)]
    }
}

struct DraftList: View {
    @Environment(Workspace.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    @State private var deletion: (MailDraftRow.Key, Int64)?
    @State private var selection = DraftSelection()
    @State private var loadingMore = false
    @State private var opening = false
    #if os(macOS)
    @FocusState private var navigating: Bool
    #endif

    private var confirmDelete: MailDraftRow? {
        guard let (key, revision) = deletion, scenePhase != .background else { return nil }
        return model.drafts.first { $0.key == key && $0.revision == revision }
    }

    var body: some View {
        Group {
            if model.drafts.isEmpty {
                ContentUnavailableView("No drafts", systemImage: "doc")
            } else {
                rows
                    .confirmationDialog("Discard draft?", isPresented: Binding(
                        get: { confirmDelete != nil }, set: { if !$0 { deletion = nil } }
                    ), titleVisibility: .visible, presenting: confirmDelete) { draft in
                        Button("Discard", role: .destructive) { discard(draft) }
                    } message: { draft in
                        let account = model.accounts.first { $0.id == draft.accountId }
                        Text(verbatim: [account?.email, draft.to, draft.subject, draft.preview]
                            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "\n"))
                    }
            }
        }
        .background(MailColor.paper)
        .onChange(of: scenePhase) { if scenePhase == .background { deletion = nil } }
        .onChange(of: model.drafts.map(\.key), initial: true) { old, keys in
            selection.refresh(from: old, to: keys)
            if confirmDelete == nil { deletion = nil }
        }
        .task {
            do { try await model.loadSideLists() }
            catch { if !Task.isCancelled { model.show(error) } }
        }
    }

    private var rows: some View {
        ScrollViewReader { scroll in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(model.drafts, id: \.key) { draft in
                        row(draft).id(draft.key)
                    }
                    if model.moreDrafts {
                        Button("More drafts") { more() }
                            .disabled(loadingMore).padding(16)
                    }
                }
            }
            #if os(macOS)
            .focusable()
            .focusEffectDisabled()
            .focused($navigating)
            .onAppear { navigating = true }
            .onChange(of: selection.key) { _, key in
                if let key { scroll.scrollTo(key) }
            }
            .onKeyPress(phases: [.down, .repeat]) { event in
                guard navigating, confirmDelete == nil, model.sheet == .drafts, !opening,
                      event.modifiers.intersection([.command, .control, .option, .shift]).isEmpty,
                      let draft = model.drafts.first(where: { $0.key == selection.key }) else { return .ignored }
                switch event.key {
                case .upArrow, "k": selection.step(-1, in: model.drafts.map(\.key))
                case .downArrow, "j":
                    if draft.key == model.drafts.last?.key && model.moreDrafts { more(after: draft.key) }
                    else { selection.step(1, in: model.drafts.map(\.key)) }
                case .return:
                    if event.phase == .down { open(draft) }
                case .delete, "\u{7f}", .deleteForward:
                    if event.phase == .down { deletion = (draft.key, draft.revision) }
                default: return .ignored
                }
                return .handled
            }
            #endif
        }
    }

    private func row(_ draft: MailDraftRow) -> some View {
        let account = model.accounts.first { $0.id == draft.accountId }
        #if os(macOS)
        let selected = draft.key == selection.key
        #else
        let selected = false
        #endif
        return VStack(alignment: .leading, spacing: 4) {
            DraftLine(draft: draft, account: account, selected: selected,
                      open: { open(draft) }, discard: {
                          selection.key = draft.key
                          deletion = (draft.key, draft.revision)
                      })
            if let issues = model.delivery[draft.accountId] {
                if issues.earlier.contains(where: { $0.draftId == draft.id }) {
                    Label("An earlier version was sent. Check Sent before sending again.", systemImage: "exclamationmark.triangle")
                        .font(.callout).padding(.bottom, 8)
                }
                if let issue = issues.drafts.first(where: { $0.draftId == draft.id }) {
                    DraftProblem(draft: draft, issue: issue)
                }
            }
        }
        .padding(.leading, 18).padding(.trailing, 12)
        #if os(macOS)
        .background(selected ? MailColor.inboxSelection : Color.clear)
        .overlay(alignment: .leading) {
            if selected { Rectangle().fill(MailColor.ink).frame(width: 2) }
        }
        #endif
        .overlay(alignment: .bottom) {
            Rectangle().fill(MailColor.line).frame(height: 0.5).padding(.leading, 18)
        }
    }

    private func open(_ draft: MailDraftRow) {
        guard !opening else { return }
        selection.key = draft.key
        opening = true
        Task {
            defer { opening = false }
            do { try await model.present(draft) }
            catch { model.show(error) }
        }
    }

    private func more(after key: MailDraftRow.Key? = nil) {
        guard !loadingMore else { return }
        loadingMore = true
        Task {
            defer { loadingMore = false }
            do {
                try await model.nextDrafts()
                if let key, selection.key == key { selection.step(1, in: model.drafts.map(\.key)) }
            } catch { model.show(error) }
        }
    }

    private func discard(_ draft: MailDraftRow) {
        Task {
            do {
                try await model.engine?.perform(.init(op: "discard", accountId: draft.accountId,
                                                     draftId: draft.id, expectedRevision: draft.revision))
                try await model.loadSideLists()
            } catch { model.show(error) }
        }
    }
}

private struct DraftLine: View {
    let draft: MailDraftRow
    let account: MailAccount?
    let selected: Bool
    let open, discard: () -> Void
    #if os(macOS)
    @State private var hovering = false
    #endif
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let title = draft.subject.isEmpty ? "No subject" : draft.subject
        let recipient = draft.to.isEmpty ? (draft.copies ?? "No recipients") : draft.to
        let time = draft.editDate?.formatted(date: .abbreviated, time: .shortened)
        let description = [draft.to.isEmpty ? recipient : "To \(recipient)", draft.to.isEmpty ? nil : draft.copies,
                           account?.email, title, draft.hasAttachments ? "Has attachments" : nil,
                           draft.preview, time.map { "Edited \($0)" }].compactMap { $0 }.joined(separator: ", ")
        let detail = typeSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 3))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 6))
        return HStack(spacing: 9) {
            Button(action: open) {
                VStack(alignment: .leading, spacing: 3) {
                    detail {
                        Text(verbatim: recipient).font(.body.weight(.medium))
                            .lineLimit(1).truncationMode(.middle)
                        if !draft.to.isEmpty, let copies = draft.copies {
                            Text(copies).font(.caption).foregroundStyle(MailColor.secondary)
                        }
                        if !typeSize.isAccessibilitySize { Spacer(minLength: 0) }
                        if let date = draft.editDate {
                            Text(date.formatted(date: Calendar.current.isDateInToday(date) ? .omitted : .abbreviated,
                                                time: Calendar.current.isDateInToday(date) ? .shortened : .omitted))
                                .font(.caption.monospacedDigit()).foregroundStyle(MailColor.secondary).layoutPriority(1)
                        }
                    }.lineLimit(1)
                    detail {
                        Text(verbatim: title).lineLimit(typeSize.isAccessibilitySize ? 3 : 1)
                        if draft.hasAttachments { Image(systemName: "paperclip").font(.caption).foregroundStyle(MailColor.secondary) }
                        if !typeSize.isAccessibilitySize { Spacer(minLength: 0) }
                        if let account {
                            Text(account.shortName).font(.caption)
                                .foregroundStyle(MailColor.secondary).lineLimit(1).truncationMode(.middle)
                        }
                    }
                    if let preview = draft.preview, !preview.isEmpty {
                        Text(verbatim: preview).font(.callout).foregroundStyle(MailColor.muted)
                            .lineLimit(2).multilineTextAlignment(.leading)
                    }
                }
                .foregroundStyle(MailColor.ink)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 12).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text(verbatim: description))
            .accessibilityAddTraits(selected ? .isSelected : [])
            #if os(macOS)
            .accessibilityAction(named: "Discard draft") { discard() }
            #endif
            Button(action: discard) {
                Image(systemName: "trash").foregroundStyle(MailColor.secondary).frame(width: 28, height: 28).touchTarget()
            }
            .buttonStyle(.plain).help("Discard draft").accessibilityLabel("Discard draft").accessibilityValue(Text(verbatim: description))
            #if os(macOS)
            .opacity(selected || hovering ? 1 : 0)
            .allowsHitTesting(selected || hovering)
            .disabled(!selected && !hovering)
            .accessibilityHidden(!selected && !hovering)
            #endif
        }
        #if os(macOS)
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
        #endif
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
