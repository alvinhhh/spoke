import SwiftUI

struct DraftSelection {
    typealias Key = MailDraftRow.Key
    private(set) var key: Key?
    private var navigated = false

    mutating func select(_ id: Key) {
        navigated = true
        key = id
    }

    // Keep the same draft through a sync reorder. If it left, keep the same place in the list.
    mutating func refresh(from old: [Key], to keys: [Key], resuming target: Key? = nil) {
        // The first onChange receives the same array twice. A deeper page can arrive later.
        if !navigated, let target, keys.contains(target), key == nil || !old.contains(target) {
            key = target
        }
        guard let last = keys.indices.last else { key = nil; return }
        guard let key else { self.key = keys.first; return }
        if !keys.contains(key) { self.key = keys[min(old.firstIndex(of: key) ?? 0, last)] }
    }

    mutating func step(_ amount: Int, in keys: [Key]) {
        navigated = true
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
                    .mailPrompt("Discard draft?", isPresented: Binding(
                        get: { confirmDelete != nil }, set: { if !$0 { deletion = nil } }
                    ), titleVisibility: .visible, presenting: confirmDelete) { draft in
                        MailPromptAction("Cancel", role: .cancel) {}
                        MailPromptAction("Discard", role: .destructive) { discard(draft) }
                    } message: { draft in
                        let account = model.accounts.first { $0.id == draft.accountId }
                        Text(verbatim: [account?.email, draft.to, draft.subject, draft.preview]
                            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: "\n"))
                    }
            }
        }
        .background(MailColor.paper)
        #if os(iOS)
        .safeAreaInset(edge: .bottom) {
            if model.draftDiscardNotice { MailNotice(inDrafts: true) }
        }
        #endif
        .onChange(of: scenePhase) { if scenePhase == .background { deletion = nil } }
        .onChange(of: model.drafts.map(\.key), initial: true) { old, keys in
            selection.refresh(from: old, to: keys, resuming: model.draftLocation?.key)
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
                            .touchTarget().disabled(loadingMore).padding(16)
                    }
                }
            }
            #if os(iOS)
            .onChange(of: selection.key, initial: true) { _, key in
                if let key, key == model.draftLocation?.key { scroll.scrollTo(key) }
            }
            #else
            .focusable()
            .focusEffectDisabled()
            .focused($navigating)
            .onAppear { navigating = true }
            .onChange(of: model.showingCommands) { if !model.showingCommands { navigating = true } }
            .onChange(of: selection.key) { _, key in
                if let key { scroll.scrollTo(key) }
            }
            .onKeyPress(phases: [.down, .repeat]) { event in
                guard navigating, confirmDelete == nil, model.sheet == .drafts, !model.showingCommands, !opening,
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
                      select: { selection.select(draft.key) }, open: { open(draft) }, discard: {
                          selection.select(draft.key)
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
        .modifier(SplitInboxRowSurface(selected: selected))
        .overlay(alignment: .leading) {
            if selected && navigating {
                Capsule().fill(MailColor.focus).frame(width: 3).padding(.vertical, 11).allowsHitTesting(false)
            }
        }
        .padding(.horizontal, 8).padding(.vertical, 2)
        #else
        .overlay(alignment: .bottom) {
            Rectangle().fill(MailColor.line).frame(height: 0.5).padding(.leading, 18)
        }
        #endif
    }

    private func open(_ draft: MailDraftRow) {
        guard !opening else { return }
        selection.select(draft.key)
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
        guard !opening else { return }
        opening = true
        Task {
            defer { opening = false }
            do { try await model.discardListedDraft(draft) }
            catch { model.show(error) }
        }
    }
}

/// The saved replies of the open conversation, and the recipients of the one being opened.
struct ThreadDraftSheet: View {
    @Environment(Workspace.self) private var model

    var body: some View {
        let review = model.threadDraftReview
        SheetFrame(review == nil ? "Choose a draft" : "Check recipients", doneTitle: "Cancel",
                   done: { model.sheet = nil }) {
            if let review {
                ThreadDraftRecipients(review: review)
            } else if let list = model.threadDrafts {
                if !list.rows.isEmpty {
                    ThreadDraftList(list: list)
                } else if list.loading {
                    ProgressView()
                } else {
                    ContentUnavailableView("No drafts", systemImage: "doc")
                }
            }
        }
        .background(MailColor.paper)
    }
}

private struct ThreadDraftList: View {
    @Environment(Workspace.self) private var model
    let list: Workspace.ThreadDrafts
    @State private var selection = DraftSelection()
    #if os(macOS)
    @FocusState private var navigating: Bool
    @FocusState private var focusedDraft: MailDraftRow.Key?
    #endif

    var body: some View {
        let keys = list.rows.map(\.key)
        let subject = list.rows.first?.subject
        let shared = subject != nil && !list.more && list.rows.allSatisfy { $0.subject == subject }
        let account = model.accounts.first { $0.id == list.key.accountId }
        ScrollViewReader { scroll in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    VStack(alignment: .leading, spacing: 5) {
                        if let subject, shared {
                            Text(verbatim: subject.isEmpty ? "No subject" : subject)
                                .font(.headline).foregroundStyle(MailColor.ink).lineLimit(3)
                        }
                        if let account {
                            Text(verbatim: account.sample ? "\(account.shortName) · \(account.email)" : account.email)
                                .mailAddressLayout().font(.subheadline).foregroundStyle(MailColor.secondary)
                                .accessibilityLabel(Text("Mailbox \(account.email)"))
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 18).padding(.vertical, 14)
                    Divider()
                    ForEach(list.rows, id: \.key) { row($0, sharedSubject: shared).id($0.key) }
                    if list.more {
                        Button("More drafts") { more() }
                            .touchTarget().disabled(list.loading || model.working).padding(16)
                    }
                }
            }
            .onChange(of: keys, initial: true) { old, keys in selection.refresh(from: old, to: keys) }
            #if os(macOS)
            .onChange(of: focusedDraft) { _, key in
                if let key { selection.select(key) }
            }
            .focusable()
            .focusEffectDisabled()
            .focused($navigating)
            .onAppear { navigating = true }
            .onChange(of: selection.key) { _, key in
                if let key { scroll.scrollTo(key) }
            }
            .onKeyPress(phases: [.down, .repeat]) { event in
                guard navigating, !model.working, model.threadDraftIssue == nil,
                      event.modifiers.intersection([.command, .control, .option, .shift]).isEmpty,
                      let draft = list.rows.first(where: { $0.key == selection.key }) else { return .ignored }
                switch event.key {
                case .upArrow, "k": selection.step(-1, in: keys)
                case .downArrow, "j":
                    if draft.key == keys.last && list.more { more(after: draft.key) }
                    else { selection.step(1, in: keys) }
                case .return:
                    if event.phase == .down { model.chooseThreadDraft(draft) }
                default: return .ignored
                }
                return .handled
            }
            #endif
        }
    }

    private func row(_ draft: MailDraftRow, sharedSubject: Bool) -> some View {
        #if os(macOS)
        let selected = draft.key == selection.key
        #endif
        return Button {
            selection.select(draft.key)
            model.chooseThreadDraft(draft)
        } label: {
            SavedReplyChoice(draft: draft, sharedSubject: sharedSubject)
        }
        #if os(macOS)
        .buttonStyle(SplitInboxRowPress())
        .focusEffectDisabled()
        .focused($focusedDraft, equals: draft.key)
        #else
        .buttonStyle(RowPress())
        #endif
        .disabled(model.working)
        .padding(.horizontal, 18)
        #if os(macOS)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .modifier(SplitInboxRowSurface(selected: selected))
        .overlay {
            RoundedRectangle(cornerRadius: 9)
                .strokeBorder((selected && navigating) || focusedDraft == draft.key ? MailColor.focus : .clear, lineWidth: 1)
                .allowsHitTesting(false)
        }
        .padding(.horizontal, 8).padding(.vertical, 2)
        #else
        .overlay(alignment: .bottom) {
            Rectangle().fill(MailColor.line).frame(height: 0.5).padding(.leading, 18)
        }
        #endif
    }

    private func more(after key: MailDraftRow.Key? = nil) {
        Task {
            await model.loadThreadDrafts(next: true)
            if let key, selection.key == key, let rows = model.threadDrafts?.rows {
                selection.step(1, in: rows.map(\.key))
            }
        }
    }
}

/// Conversation choices share the mailbox and often the subject. Put those
/// above the choices so the words and copied addresses distinguish each reply.
private struct SavedReplyChoice: View {
    let draft: MailDraftRow
    let sharedSubject: Bool
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            if !sharedSubject {
                Text(verbatim: draft.subject.isEmpty ? "No subject" : draft.subject)
                    .font(.headline).lineLimit(2)
            }
            let layout = typeSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 5))
                : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 6))
            layout {
                address("To", draft.to.isEmpty ? "No recipients" : draft.to)
                if !typeSize.isAccessibilitySize { Spacer(minLength: 0) }
                HStack(spacing: 6) {
                    if draft.hasAttachments { Image(systemName: "paperclip").accessibilityLabel("Has attachments") }
                    if let date = draft.editDate { DraftEditTime(date: date) }
                }
                .font(.caption.monospacedDigit()).foregroundStyle(MailColor.secondary)
                .layoutPriority(1)
            }
            if let cc = draft.ccPreview { address("Cc", cc) }
            else if draft.hasCc == true { Text("Includes Cc").font(.subheadline) }
            if let bcc = draft.bccPreview { address("Bcc", bcc) }
            else if draft.hasBcc == true { Text("Includes Bcc").font(.subheadline) }
            if let preview = draft.preview, !preview.isEmpty {
                Text(verbatim: preview).font(.body).lineLimit(typeSize.isAccessibilitySize ? 4 : 3)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .multilineTextAlignment(.leading)
        .foregroundStyle(MailColor.ink)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 15)
        .contentShape(Rectangle())
    }

    private func address(_ label: String, _ value: String) -> some View {
        let layout = typeSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 1))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 6))
        return layout {
            Text(label).foregroundStyle(MailColor.secondary).fixedSize()
            Text(verbatim: value).mailAddressLayout()
                .lineLimit(typeSize.isAccessibilitySize ? 4 : 2).truncationMode(.middle)
                .fixedSize(horizontal: false, vertical: true)
        }
        .font(.subheadline)
        .accessibilityElement(children: .combine)
    }
}

private struct DraftEditTime: View {
    let date: Date

    var body: some View {
        let today = Calendar.current.isDateInToday(date)
        let thisYear = Calendar.current.isDate(date, equalTo: Date(), toGranularity: .year)
        let time = date.formatted(date: .omitted, time: .shortened)
        let day = thisYear ? date.formatted(.dateTime.month(.abbreviated).day()) : date.formatted(date: .numeric, time: .omitted)
        Text(verbatim: today ? time : "\(day), \(time)")
            .accessibilityLabel(Text("Edited \(date.formatted(date: .abbreviated, time: .shortened))"))
    }
}

private struct ThreadDraftRecipients: View {
    @Environment(Workspace.self) private var model
    let review: Workspace.ThreadDraftReview
    @AccessibilityFocusState private var focused: Bool

    var body: some View {
        let draft = review.draft
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Group {
                        if let context = review.context {
                            field("From", context.sender)
                        } else if let account = model.accounts.first(where: { $0.id == draft.accountId }) {
                            field("Mailbox", account.email)
                        }
                    }
                    .accessibilityFocused($focused)
                    field("To", draft.to.isEmpty ? "No recipients" : draft.to)
                    if !draft.cc.isEmpty { field("Cc", draft.cc) }
                    if !draft.bcc.isEmpty { field("Bcc", draft.bcc) }
                    if review.context?.parentVerified == false {
                        Text("Couldn’t compare these addresses with the latest message.")
                            .foregroundStyle(MailColor.secondary)
                    } else if review.recipientsChanged {
                        Text("The saved recipients differ from a new reply.")
                            .foregroundStyle(MailColor.secondary)
                    }
                    Divider()
                    VStack(alignment: .leading, spacing: 6) {
                        Text(verbatim: draft.subject.isEmpty ? "No subject" : draft.subject).font(.headline)
                        if let context = review.context, !context.preview.isEmpty {
                            Text(verbatim: context.preview).lineLimit(3)
                        }
                        if let date = review.edited {
                            DraftEditTime(date: date).font(.caption).foregroundStyle(MailColor.secondary)
                        }
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(18)
            }
            Divider()
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 16) { back; Spacer(minLength: 0); proceed }
                VStack(alignment: .leading, spacing: 8) { proceed; back }
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .disabled(model.working)
            .padding(17)
        }
        .foregroundStyle(MailColor.ink)
        .onAppear { focused = true }
    }

    private func field(_ label: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label).font(.caption).foregroundStyle(MailColor.secondary)
            Text(verbatim: value).mailAddressLayout().textSelection(.enabled)
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private var back: some View {
        if model.threadDrafts?.hasChoice == true {
            Button("Other drafts") { model.returnToThreadDrafts() }
                .buttonStyle(.borderless).touchTarget()
        }
    }

    private var proceed: some View {
        Button("Edit draft") {
            #if os(macOS)
            // Return also picks a row. Holding it must not accept recipients nobody has read.
            if let event = NSApp.currentEvent, event.type == .keyDown, event.isARepeat { return }
            #endif
            model.continueThreadDraft(review)
        }
        .buttonStyle(DeliveryButtonStyle()).keyboardShortcut(.defaultAction).touchTarget()
        .accessibilityIdentifier("threadDraft.continue")
    }
}

private struct DraftCcButton: View {
    @Environment(Workspace.self) private var model
    @Environment(\.scenePhase) private var phase
    let row: MailDraftRow
    let context: String
    let select: () -> Void
    @State private var showing = false
    @State private var addresses: String?
    @State private var failed = false

    var body: some View {
        Button {
            select()
            addresses = nil
            failed = false
            showing = true
        } label: {
            Text("Cc").font(.callout.weight(.medium))
                .frame(minWidth: 28, minHeight: 28).touchTarget()
        }
        .buttonStyle(.borderless)
        .accessibilityLabel("Show Cc")
        .accessibilityValue(Text(verbatim: context))
        .help("Show Cc")
        .popover(isPresented: $showing) {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Text("Cc").font(.headline)
                    Spacer()
                    Button("Close") { showing = false }.keyboardShortcut(.cancelAction)
                }
                Text(verbatim: context).font(.caption).foregroundStyle(MailColor.secondary)
                    .lineLimit(3).mailAddressLayout()
                if failed {
                    Text("Couldn’t load Cc. Refresh Drafts and try again.")
                } else if let addresses, phase == .active {
                    ScrollView {
                        Text(verbatim: addresses).mailAddressLayout().textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .scrollBounceBehavior(.basedOnSize)
                    .frame(maxHeight: 280)
                    .fixedSize(horizontal: false, vertical: true)
                } else {
                    ProgressView()
                }
            }
            .padding()
            #if os(macOS)
            .frame(width: 340)
            #else
            .presentationDetents([.medium, .large])
            #endif
            .task {
                do {
                    let loaded = try await model.draftCc(row)
                    guard !Task.isCancelled, showing else { return }
                    if let loaded { addresses = loaded } else { showing = false }
                } catch {
                    guard !Task.isCancelled, showing else { return }
                    failed = true
                }
            }
        }
        .onChange(of: showing) { if !showing { addresses = nil } }
        .onChange(of: phase) { if phase != .active { dismiss() } }
        .onChange(of: row) { dismiss() }
        .onChange(of: model.accountId) { dismiss() }
        .onChange(of: model.sheet) { dismiss() }
        .onDisappear { dismiss() }
    }

    private func dismiss() {
        showing = false
        addresses = nil
    }
}


private struct DraftLine: View {
    let draft: MailDraftRow
    let account: MailAccount?
    let selected: Bool
    let select, open, discard: () -> Void
    #if os(macOS)
    @State private var hovering = false
    @FocusState private var focusedAction: Action?

    private enum Action: Hashable {
        case open, more
    }
    #endif
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let title = draft.subject.isEmpty ? "No subject" : draft.subject
        let hasTo = !draft.to.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let recipient = hasTo ? "To \(draft.to)" : draft.copies.map { "\($0) only" } ?? "No recipients"
        let copies = hasTo && draft.hasBcc == true ? "Includes Bcc" : nil
        let time = draft.editDate?.formatted(date: .abbreviated, time: .shortened)
        let mailbox = account.map { $0.sample ? "From \($0.shortName) · \($0.email)" : "From \($0.email)" }
        let spokenCopies = hasTo ? draft.copies.map { "Includes " + $0 } : nil
        let description = [recipient, spokenCopies,
                           mailbox, title, draft.hasAttachments ? "Has attachments" : nil,
                           draft.preview, time.map { "Edited \($0)" }].compactMap { $0 }.joined(separator: ", ")
        let detail = typeSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 3))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 6))
        return HStack(spacing: 9) {
            Button(action: open) {
                VStack(alignment: .leading, spacing: 3) {
                    detail {
                        Text(verbatim: recipient).font(.body.weight(.medium))
                            .mailAddressLayout()
                            .lineLimit(typeSize.isAccessibilitySize ? 3 : 1).truncationMode(.middle)
                            .fixedSize(horizontal: false, vertical: true)
                        if !typeSize.isAccessibilitySize { Spacer(minLength: 0) }
                        if let date = draft.editDate {
                            DraftEditTime(date: date)
                                .font(.caption.monospacedDigit()).foregroundStyle(MailColor.secondary).layoutPriority(1)
                        }
                    }
                    if let copies {
                        Text(verbatim: copies).font(.caption).foregroundStyle(MailColor.secondary)
                            .mailAddressLayout()
                            .lineLimit(typeSize.isAccessibilitySize ? 3 : 1).truncationMode(.middle)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    let subject = HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(verbatim: title).lineLimit(typeSize.isAccessibilitySize ? 3 : 1)
                        if draft.hasAttachments { Image(systemName: "paperclip").font(.caption).foregroundStyle(MailColor.secondary) }
                    }
                    if let mailbox {
                        let sender = Text(verbatim: mailbox).font(.caption)
                            .mailAddressLayout().foregroundStyle(MailColor.secondary)
                        ViewThatFits(in: .horizontal) {
                            if !typeSize.isAccessibilitySize {
                                HStack(alignment: .firstTextBaseline, spacing: 6) {
                                    subject
                                    Spacer(minLength: 0)
                                    sender.fixedSize()
                                }
                            }
                            VStack(alignment: .leading, spacing: 3) {
                                subject
                                sender.lineLimit(3).truncationMode(.middle).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    } else {
                        subject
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
            #if os(macOS)
            .buttonStyle(SplitInboxRowPress())
            .focusEffectDisabled()
            .focused($focusedAction, equals: .open)
            .overlay {
                RoundedRectangle(cornerRadius: 6)
                    .strokeBorder(focusedAction == .open ? MailColor.focus : .clear, lineWidth: 1)
                    .allowsHitTesting(false)
            }
            #else
            .buttonStyle(RowPress())
            #endif
            .touchTarget()
            .accessibilityLabel(Text(verbatim: description))
            .accessibilityAddTraits(selected ? .isSelected : [])
            #if os(macOS)
            .accessibilityAction(named: "Discard draft") { discard() }
            .contextMenu { rowActions }
            #endif
            if draft.hasCc == true {
                let context = [mailbox, recipient, title, time.map { "Edited \($0)" }]
                    .compactMap { $0 }.joined(separator: " · ")
                DraftCcButton(row: draft, context: context, select: select)
            }
            #if os(macOS)
            Menu { rowActions } label: {
                Image(systemName: "ellipsis").foregroundStyle(MailColor.secondary).frame(width: 28, height: 28)
            }
            .menuStyle(.button).menuIndicator(.hidden).buttonStyle(QuietButton())
            .help("Draft actions").accessibilityLabel("Draft actions").accessibilityValue(Text(verbatim: description))
            .focusEffectDisabled()
            .focused($focusedAction, equals: .more)
            .overlay {
                RoundedRectangle(cornerRadius: 6)
                    .strokeBorder(focusedAction == .more ? MailColor.focus : .clear, lineWidth: 1)
                    .allowsHitTesting(false)
            }
            .opacity(hovering || focusedAction != nil ? 1 : 0)
            .allowsHitTesting(hovering || focusedAction != nil)
            .accessibilityHidden(!hovering && focusedAction == nil)
            #else
            Button(action: discard) {
                Image(systemName: "trash").foregroundStyle(MailColor.secondary).frame(width: 28, height: 28).touchTarget()
            }
            .buttonStyle(.plain).accessibilityLabel("Discard draft").accessibilityValue(Text(verbatim: description))
            #endif
        }
        #if os(macOS)
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
        .onChange(of: focusedAction) { _, action in
            if action != nil { select() }
        }
        #endif
    }

    #if os(macOS)
    @ViewBuilder private var rowActions: some View {
        Button("Open draft", systemImage: "doc.text", action: open)
        Divider()
        Button("Discard draft…", systemImage: "trash", role: .destructive, action: discard)
    }
    #endif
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
                .mailPrompt("Discard local changes?", isPresented: $confirming, titleVisibility: .visible) {
                    MailPromptAction("Cancel", role: .cancel) {}
                    MailPromptAction("Discard local copy", role: .destructive) { update("discard") }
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
                model.refresh(intent: .automatic)
            } catch { model.show(error) }
        }
    }
}
