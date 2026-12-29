import SwiftUI

struct MailNotice: View {
    #if os(macOS)
    var belowList = false
    #else
    var inDrafts = false
    @ScaledMetric(relativeTo: .callout) private var noticeClearance = MobileInboxMetrics.composeClearance
    #endif
    @Environment(Workspace.self) private var model

    var body: some View {
        if let notice = model.notice, model.editor == nil {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 14) {
                    headline(notice)
                    actions(notice)
                }
                VStack(alignment: .leading, spacing: 2) {
                    headline(notice)
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 14) { actions(notice) }
                        VStack(alignment: .leading, spacing: 0) { actions(notice) }
                    }
                }
            }
            .foregroundStyle(MailColor.paper)
            .font(.body).padding(.horizontal, 14).padding(.vertical, 6)
            .frame(minHeight: 42)
            #if SPOKE_BENCHMARK
            .background { BenchmarkMarker(.notice(notice.id, model.rows.map(\.id))) }
            #endif
            .background(MailColor.ink, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
            .shadow(color: .black.opacity(0.17), radius: 12, y: 4)
            .padding(.horizontal)
            #if os(iOS)
            .padding(.bottom, inDrafts ? 8 : max(MobileInboxMetrics.composeClearance, noticeClearance))
            #else
            .padding(.top, belowList ? 6 : 0)
            .padding(.bottom, belowList ? 10 : 16)
            #endif
            .id(notice.id)
        }
    }

    private func headline(_ notice: Notice) -> some View {
        HStack(spacing: 10) {
            if notice.sendDeadline != nil, let receipt = notice.receipt, model.hasOtherSend(for: receipt) {
                Button { model.showOtherSend(for: receipt) } label: {
                    Image(systemName: "arrow.triangle.2.circlepath")
                        .font(.body.weight(.medium)).touchTarget()
                }
                .buttonStyle(.plain).accessibilityLabel("Show another send").help("Show another send")
            }
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(notice.message)
                        .fixedSize(horizontal: false, vertical: true)
                    if notice.sendDeadline != nil && !notice.scheduled {
                        // Keep the Undo button still when the countdown goes from 10 to 9.
                        TimelineView(.periodic(from: .now, by: 0.25)) { _ in
                            let seconds = notice.undoSeconds(at: .now)
                            ZStack(alignment: .trailing) {
                                Text("00s").hidden().accessibilityHidden(true)
                                if let seconds {
                                    Text(verbatim: "\(seconds)s")
                                        .accessibilityLabel("\(seconds) seconds left to undo")
                                }
                            }
                            .fixedSize().font(.callout.monospacedDigit())
                            .foregroundStyle(MailColor.paper.opacity(0.8))
                        }
                    }
                }
                if notice.sendDeadline != nil, let receipt = notice.receipt,
                   let subject = model.sendSubject(for: receipt) {
                    Text(verbatim: subject)
                        .font(.caption).foregroundStyle(MailColor.paper.opacity(0.8))
                        .lineLimit(1).truncationMode(.tail)
                        .frame(maxWidth: 240, alignment: .leading)
                }
            }
        }
    }

    @ViewBuilder private func actions(_ notice: Notice) -> some View {
        if notice.restored != nil {
            Button {
                guard model.notice?.id == notice.id else { return }
                #if os(macOS)
                if model.sheet == .drafts { model.sheet = nil }
                #endif
                model.showRestored(notice)
            } label: {
                Text("Show").fontWeight(.semibold).fixedSize().touchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("mail.showRestored")
            .accessibilityLabel("Show conversation in Inbox")
            .help("Show conversation in Inbox")
        }
        if notice.scheduled {
            Button {
                guard model.notice?.id == notice.id else { return }
                #if os(macOS)
                guard model.browsingMailboxes else { return }
                #else
                guard model.sheet == nil else { return }
                #endif
                model.sheet = .outbox
            } label: {
                Text("Outbox").underline().fixedSize().touchTarget()
            }
            .buttonStyle(.plain)
            #if os(macOS)
            .desktopIdentifier("send.outbox")
            #else
            .accessibilityIdentifier("send.outbox")
            #endif
            .help("View scheduled mail")
        }
        if let receipt = notice.receipt {
            let action = notice.scheduled ? "Cancel and edit" : (notice.sendDeadline == nil ? "Undo" : "Undo send")
            Button {
                model.undoNotice(notice)
            } label: {
                HStack(spacing: 6) {
                    Text(action).fontWeight(.semibold)
                    #if os(macOS)
                    if model.undoShortcutTargets(receipt) && InboxShortcuts.context(model) != nil && MailCommand.undo.available(in: model) {
                        Text("Z").font(.system(size: 10, weight: .medium))
                            .frame(width: 17, height: 17)
                            .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(MailColor.paper.opacity(0.35)))
                            .accessibilityHidden(true)
                    }
                    #endif
                }.fixedSize().touchTarget()
            }
            .buttonStyle(.plain)
            #if os(macOS)
            .desktopIdentifier(notice.sendDeadline == nil ? "mail.undo" : "send.undo")
            #else
            .accessibilityIdentifier(notice.sendDeadline == nil ? "mail.undo" : "send.undo")
            #endif
            .accessibilityHint(notice.sendDeadline == nil ? "" : "Cancel delivery and restore the draft")
            .help(notice.sendDeadline == nil ? "Undo" : "Cancel delivery and restore the draft")
        }
        if notice.sendDeadline == nil {
            Button { model.dismissNotice(notice) } label: {
                Image(systemName: "xmark").font(.caption.weight(.semibold))
                    .foregroundStyle(MailColor.paper.opacity(0.82)).touchTarget()
            }.buttonStyle(.plain).accessibilityLabel("Dismiss").help("Dismiss")
        }
    }
}

struct RootView: View {
    @AppStorage("markReadOnOpen") private var markReadOnOpen = true
    @Environment(Workspace.self) private var model
    private var presentedScreen: Binding<Workspace.Screen?> {
        Binding(get: {
            model.presentedSheet
        }, set: { value in
            if value == nil && model.sheet == .firstServer { return }
            #if os(macOS)
            if value == nil && (model.sheet == .commands || model.sheet == .drafts) { return }
            #endif
            model.sheet = value
        })
    }
    private var editorSheet: Binding<EditorSession?> {
        Binding(get: {
            #if os(macOS)
            if model.editor?.replyThread != nil { return nil }
            #endif
            return model.editor
        }, set: { value in
            #if os(macOS)
            if model.editor?.replyThread != nil { return }
            #endif
            model.editor = value
        })
    }

    var body: some View {
        Group {
            if model.loading {
                ProgressView("Opening mail…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if model.sheet == .firstServer {
                ServerSetup(existing: nil)
            } else if model.accounts.isEmpty {
                ConnectionPane()
            } else {
                MailColumns()
            }
        }
        .onChange(of: markReadOnOpen, initial: true) { model.markReadOnOpen = markReadOnOpen }
        .tint(ComposerStyle.accent)
        .background(ComposerStyle.surface)
        .overlay(alignment: .bottom) {
            #if os(macOS)
            if model.accounts.isEmpty || model.loading || model.sheet == .firstServer { MailNotice() }
            #else
            MailNotice()
            #endif
        }
        #if os(macOS)
        .allowsHitTesting(!model.showingCommands)
        .accessibilityHidden(model.showingCommands)
        .overlay(alignment: .top) {
            if model.showingCommands {
                ZStack(alignment: .top) {
                    Color.black.opacity(0.08).ignoresSafeArea()
                        .onTapGesture { model.showingCommands = false }
                        .accessibilityHidden(true)
                    Palette().padding(.top, 82)
                        .accessibilityAddTraits(.isModal)
                }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
        }
        #endif
        .sheet(item: presentedScreen, onDismiss: { model.sheetDismissed() }) { screen in
            MailSheet(screen: screen)
                .environment(model)
                .tint(ComposerStyle.accent)
                .modifier(MailAlert(inSheet: true))
        }
        .sheet(item: editorSheet, onDismiss: {
            #if os(iOS)
            model.restoreDraftList()
            #endif
        }) { session in
            ComposeHost(session: session).environment(model)
                #if os(macOS)
                .background { ComposerQuitPolicy().allowsHitTesting(false) }
                #endif
        }
        .modifier(MailAlert())
    }
}

struct MailAlert: ViewModifier {
    @Environment(Workspace.self) var model
    var inSheet = false

    func body(content: Content) -> some View {
        let reviewVisible = Binding(get: {
            model.replyReview != nil && (model.presentedSheet != nil) == inSheet
        }, set: { if !$0 { model.replyReview = nil } })
        let issueVisible = Binding(get: {
            model.threadDraftIssue != nil && (model.presentedSheet != nil) == inSheet
        }, set: { if !$0 { model.threadDraftIssue = nil } })
        content.mailPrompt("Spoke", isPresented: Binding(get: { model.failure != nil && (model.presentedSheet != nil) == inSheet }, set: { if !$0 { model.failure = nil } })) {
            Button("OK", role: .cancel) { model.failure = nil }.keyboardShortcut(.defaultAction)
        } message: { Text(model.failure ?? "") }
        .mailPrompt(model.replyReview?.other == nil ? "Continue saved reply?" : "Start another reply?",
               isPresented: reviewVisible, presenting: model.replyReview) { review in
            let action = review.other.map { $0.inDrafts ? "Open Drafts" : "Open Outbox" } ?? "Continue draft"
            MailPromptAction("Cancel", role: .cancel) { model.replyReview = nil }
            MailPromptAction(action) { model.resolveReply(review, continueDraft: true) }
            MailPromptAction("New reply") { model.resolveReply(review, continueDraft: false) }
        } message: { review in
            Text(review.other?.explanation ?? "The saved reply has different recipients. Check To, Cc and Bcc before sending.")
        }
        .mailPrompt("Couldn’t open this draft", isPresented: issueVisible, presenting: model.threadDraftIssue) { issue in
            MailPromptAction("Cancel", role: .cancel) { model.threadDraftIssue = nil }
            MailPromptAction("Open Drafts") { model.resolveThreadDraft(issue, in: .drafts) }
            MailPromptAction("Open Outbox") { model.resolveThreadDraft(issue, in: .outbox) }
        } message: { _ in
            Text("The saved replies in this conversation changed, or one may already be on its way. Check Drafts and Outbox.")
        }
    }
}

enum HelpPages {
    static let privacy = URL(string: "https://github.com/alvinhhh/spoke/blob/main/docs/privacy.md")!
    static let support = URL(string: "https://github.com/alvinhhh/spoke/blob/main/docs/support.md")!
}

/// The browser sign-ins this build is configured for. Manual accounts are always available.
struct ConnectionRoutes: Equatable {
    let providers: [MailProvider]
    init(offers: (MailProvider) -> Bool) { providers = [.gmail, .graph].filter(offers) }
}

struct ConnectionPane: View {
    @Environment(Workspace.self) private var model
    @State private var connecting: MailProvider?
    @State private var problem: String?
    #if SPOKE_TEST_HOST
    var testRoutes: ConnectionRoutes?
    #endif

    private var routes: ConnectionRoutes {
        #if SPOKE_TEST_HOST
        if let testRoutes { return testRoutes }
        #endif
        // Inspect the bundle without constructing the credential store before unlock.
        return ConnectionRoutes { (try? AccountHost.registeredClient($0).isEmpty) == false }
    }

    var body: some View {
        GeometryReader { bounds in
            ScrollView {
                VStack(spacing: 30) {
                    if model.accounts.isEmpty {
                        SignInHeading()
                    }
                    if model.engine == nil && !MailRun.needsChoice {
                        recovery
                    } else if model.engine == nil && model.savedInbox {
                        option("Open inbox", icon: Image(systemName: "envelope")) {
                            Task { await model.openInbox() }
                        }.keyboardShortcut(.defaultAction)
                    } else {
                        providers.disabled(model.working)
                    }
                    if model.signingIn {
                        HStack(spacing: 12) {
                            ProgressView().controlSize(.small)
                            Button("Cancel sign-in") { model.access.cancelSignIn() }
                                .keyboardShortcut(model.accounts.isEmpty ? KeyboardShortcut.cancelAction : nil)
                                .buttonStyle(.plain)
                        }
                    } else if model.working {
                        ProgressView().controlSize(.small)
                    }
                }
                .multilineTextAlignment(.center)
                .modifier(SignInPresentation(viewport: bounds.size, firstAccount: model.accounts.isEmpty))
            }.scrollBounceBehavior(.basedOnSize)
        }
        .onChange(of: model.failure, initial: true) {
            if model.engine == nil, let failure = model.failure { problem = failure }
        }
        .onChange(of: model.signingIn) {
            if !model.signingIn { connecting = nil }
        }
    }

    private var providers: some View {
        let choices = routes.providers
        return VStack(spacing: 12) {
            ForEach(choices, id: \.self) { provider in
                option("Sign in with \(provider.title)",
                       icon: Image(provider == .gmail ? "GoogleSignIn" : "MicrosoftSignIn").renderingMode(.original),
                       pending: model.signingIn && connecting == provider) {
                    connect(provider)
                }.accessibilityIdentifier("sign-in-\(provider.rawValue)")
            }
            option(choices.isEmpty ? "Add email account" : "Other email account",
                   icon: Image(systemName: "envelope"), secondary: !choices.isEmpty) {
                connect(.imap)
            }.accessibilityIdentifier("other-account")
                .help("IMAP or POP3 with SMTP")
        }
    }

    private func connect(_ provider: MailProvider) {
        guard !model.working else { return }
        if model.engine != nil {
            connecting = provider
            model.signIn(provider)
        } else {
            Task { await model.openInbox(then: provider) }
        }
    }

    private var recovery: some View {
        VStack(spacing: 16) {
            Text(problem ?? "Couldn’t open the inbox.")
                .fixedSize(horizontal: false, vertical: true).lineSpacing(2)
            option("Try again", icon: Image(systemName: "arrow.clockwise")) {
                Task { await model.start(retry: true) }
            }.keyboardShortcut(.defaultAction)
        }
    }

    private func option(_ title: String, icon: Image, pending: Bool = false, secondary: Bool = false,
                        action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                icon.resizable().scaledToFit().frame(width: 20, height: 20)
                    .accessibilityHidden(true)
                Text(pending ? "Signing in…" : title).fontWeight(.medium)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity)
                if secondary {
                    Image(systemName: "chevron.right").font(.caption.weight(.medium))
                        .foregroundStyle(MailColor.secondary).frame(width: 20)
                        .accessibilityHidden(true)
                } else {
                    Color.clear.frame(width: 20, height: 1)
                }
            }
            #if os(macOS)
            .font(.system(size: 15))
            #else
            .font(.body)
            #endif
            .padding(.vertical, 10).padding(.horizontal, 14)
            .frame(maxWidth: .infinity, minHeight: 46)
            .contentShape(Rectangle())
        }.buttonStyle(SignInStyle(secondary: secondary))
    }
}

/// Measure the actual controls first. Resizing the window or showing the keyboard
/// moves just the illustration, without replacing the focused fields.
struct SignInPresentation: ViewModifier {
    let viewport: CGSize
    let firstAccount: Bool
    var width: CGFloat = 328
    var verticalPadding: CGFloat = 24
    @Environment(\.dynamicTypeSize) private var typeSize

    func body(content: Content) -> some View {
        let illustrate = firstAccount && !typeSize.isAccessibilitySize
        Layout(viewport: viewport, width: typeSize.isAccessibilitySize ? max(420, width) : width,
               verticalPadding: verticalPadding, illustrate: illustrate) {
            if illustrate {
                Image("WelcomeLetter").resizable().scaledToFit()
                    .accessibilityHidden(true).allowsHitTesting(false)
            }
            content
        }
    }

    struct Arrangement: Equatable {
        let letter: CGRect
        let form: CGRect
        let size: CGSize

        init(viewport: CGSize, controls: CGSize, verticalPadding: CGFloat, illustrate: Bool) {
            let height = max(viewport.height, controls.height + 2 * verticalPadding)
            size = CGSize(width: viewport.width, height: height)
            let gap = min(80, max(44, viewport.width * 0.065))
            let wide = min(400, viewport.width * 0.37, viewport.height - 80, viewport.width - controls.width - gap - 64)
            let above = min(240, viewport.width * 0.56, viewport.height * 0.36,
                            viewport.height - controls.height - 2 * verticalPadding - 24)
            if illustrate && wide >= 268 && height == viewport.height {
                let left = (viewport.width - wide - controls.width - gap) / 2
                letter = CGRect(x: left, y: (height - wide) / 2, width: wide, height: wide)
                form = CGRect(origin: CGPoint(x: left + wide + gap, y: (height - controls.height) / 2), size: controls)
            } else {
                let side = illustrate && above >= 128 ? above : 0
                let step = side > 0 ? side + 24 : 0
                let top = (height - step - controls.height) / 2
                letter = CGRect(x: (viewport.width - side) / 2, y: top, width: side, height: side)
                form = CGRect(origin: CGPoint(x: (viewport.width - controls.width) / 2, y: top + step), size: controls)
            }
        }
    }

    private struct Layout: SwiftUI.Layout {
        let viewport: CGSize
        let width: CGFloat
        let verticalPadding: CGFloat
        let illustrate: Bool

        private func arrangement(_ form: LayoutSubview) -> Arrangement {
            let proposed = min(width, max(0, viewport.width - 48))
            let measured = form.sizeThatFits(.init(width: proposed, height: nil))
            return Arrangement(viewport: viewport, controls: measured, verticalPadding: verticalPadding, illustrate: illustrate)
        }

        func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
            guard let form = subviews.last else { return viewport }
            return arrangement(form).size
        }

        func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
            guard let form = subviews.last else { return }
            let layout = arrangement(form)
            func place(_ view: LayoutSubview, in rect: CGRect) {
                view.place(at: CGPoint(x: bounds.minX + rect.midX, y: bounds.minY + rect.midY),
                           anchor: .center, proposal: .init(rect.size))
            }
            if illustrate { place(subviews[0], in: layout.letter) }
            place(form, in: layout.form)
        }
    }
}

struct SignInHeading: View {
    var body: some View {
        Text("Spoke").font(.largeTitle.bold()).tracking(-0.7).accessibilityAddTraits(.isHeader)
    }
}

struct SignInStyle: ButtonStyle {
    var primary = false
    var secondary = false
    @Environment(\.isEnabled) private var enabled
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovering = false

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 11, style: .continuous)
        let active = hovering && enabled
        let surface = primary ? (enabled ? MailColor.ink : MailColor.field)
            : configuration.isPressed ? MailColor.inboxPressed : active ? MailColor.inboxHover
            : secondary ? MailColor.sidebar : MailColor.raised
        configuration.label
            .foregroundStyle(!enabled ? MailColor.secondary : primary ? MailColor.paper : MailColor.ink)
            .background(surface, in: shape)
            .overlay {
                if (!primary && !secondary) || contrast == .increased || (secondary && active) {
                    shape.strokeBorder(MailColor.secondary.opacity(contrast == .increased ? 0.85 : active ? 0.6 : 0.33))
                }
                if primary && enabled {
                    shape.fill(MailColor.paper.opacity(configuration.isPressed ? 0.18 : active ? 0.09 : 0))
                }
            }
            .onHover { hovering = $0 }
    }
}

struct Emblem: View {
    var body: some View {
        Image("Emblem").renderingMode(.original).resizable().aspectRatio(contentMode: .fit)
    }
}

#if os(iOS)
/// Side columns take space only while the list and reader stay comfortable.
/// Their widths follow the text size, so large text gives the space back to mail.
struct TabletColumns: Equatable {
    private static let listShare: CGFloat = 0.42
    let showsSidebar, contactFits: Bool
    let list: CGFloat

    init(width: CGFloat, sidebar: CGFloat, contact: CGFloat, wantsContact: Bool) {
        func fits(_ room: CGFloat) -> Bool { room * (1 - Self.listShare) >= 440 }
        showsSidebar = fits(width - sidebar)
        let room = showsSidebar ? width - sidebar : width
        contactFits = showsSidebar && fits(room - contact)
        list = min(390, (contactFits && wantsContact ? room - contact : room) * Self.listShare)
    }
}
#endif

struct MailColumns: View {
    @Environment(Workspace.self) var model
    #if os(iOS)
    @Environment(\.horizontalSizeClass) var size
    @State private var splitEntry: MailKey?
    @State private var returnToInbox = false
    @State private var splitRequest: UInt64 = 0
    @AppStorage("showContactSidebar") private var showsContact = true
    @ScaledMetric(relativeTo: .body) private var sidebarWidth: CGFloat = 232
    @ScaledMetric(relativeTo: .body) private var contactWidth: CGFloat = 288
    #endif
    var body: some View {
        #if os(macOS)
        DesktopMail().modifier(InboxCountSource())
        #else
        GeometryReader { g in
            let split = size == .regular && g.size.width >= 780
            let sidebar = max(232, sidebarWidth), contact = max(288, contactWidth)
            let columns = TabletColumns(width: g.size.width, sidebar: sidebar, contact: contact, wantsContact: showsContact)
            HStack(spacing: 0) {
                if split && columns.showsSidebar {
                    Sidebar().modifier(InboxCountSource()).frame(width: sidebar)
                        .ignoresSafeArea(.keyboard)
                        .accessibilityElement(children: .contain).accessibilityLabel("Mailboxes")
                    Divider()
                }
                MailStack(model: model, split: split, reading: !split && model.mobileThread)
                    .frame(width: split ? columns.list : nil)
                    .ignoresSafeArea()
                if split {
                    Divider()
                    ReadingPane().id(model.selection)
                        .environment(\.contactPane, columns.contactFits ? $showsContact : nil)
                    if columns.contactFits && showsContact {
                        Divider()
                        MobileContact(close: { showsContact = false }).frame(width: contact)
                            .ignoresSafeArea(.keyboard)
                    }
                }
            }
            .onChange(of: split, initial: true) { previous, split in
                model.showsSplitReader = split
                guard previous != split || split else { return }
                if split {
                    splitRequest = model.readerRequest
                    returnToInbox = !model.mobileThread
                    splitEntry = model.selection
                    model.mobileThread = false
                } else {
                    let stayedInInbox = returnToInbox && model.selection == splitEntry && model.readerRequest == splitRequest
                    model.mobileThread = !stayedInInbox && model.selectedRow != nil
                }
            }
        }
        .background { TabletShortcuts() }
        #endif
    }
}

extension MailAccount {
    var color: Color { provider == .graph ? MailColor.work : MailColor.personal }
}

struct AccountMark: View {
    let account: MailAccount
    var body: some View {
        HStack(spacing: 6) {
            Circle().fill(account.color).frame(width: 7, height: 7)
            Text(account.shortName).lineLimit(1).truncationMode(.middle)
        }.accessibilityElement(children: .combine).accessibilityLabel(account.email)
    }
}

struct Sidebar: View {
    @Environment(Workspace.self) var model
    @Environment(\.inboxCounts) private var counts
    @Environment(\.dismiss) var dismiss
    @AppStorage("showGroups") var groups = false
    @AppStorage("showBoxes") var boxes = true
    var isModal = false
    var includesAccounts = true
    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 3) {
                    if includesAccounts {
                        DisclosureGroup(isExpanded: $boxes) {
                            nav("All accounts", icon: "square.stack", selected: model.accountId == nil) {
                                choose(.inbox, nil)
                            }
                            ForEach(model.accounts) { a in
                                line(selected: model.accountId == a.id, action: { choose(.inbox, a.id) }) {
                                    HStack(spacing: 9) {
                                        Circle().fill(a.color).frame(width: 7, height: 7).frame(width: 18)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(verbatim: model.mailboxName(a))
                                            if !a.email.isEmpty && a.shortName != a.email {
                                                Text(verbatim: a.email).font(.footnote).foregroundStyle(MailColor.muted)
                                            }
                                        }.lineLimit(2).truncationMode(.middle).multilineTextAlignment(.leading)
                                        Spacer(minLength: 1)
                                    }
                                    .padding(.vertical, 5)
                                    .accessibilityElement(children: .combine)
                                }
                            }
                        } label: { header("Accounts") }
                        .padding(.bottom, 8)
                    }
                    header("Mail").padding(.bottom, 4)
                    ForEach([MailView.inbox, .unreadInbox, .starred, .snoozed, .reminders]) { item in location(item) }
                    nav("Drafts", icon: "doc", count: model.drafts.count) { model.sheet = .drafts }
                    nav("Outbox", icon: "tray.and.arrow.up", count: model.outbox.count) { model.sheet = .outbox }
                    ForEach([MailView.sent, .archive, .trash, .all]) { item in location(item) }
                    DisclosureGroup(isExpanded: $groups) {
                        ForEach([MailView.important, .needsReply, .waiting, .newsletters]) { item in location(item) }
                    } label: { header("Groups") }
                    .padding(.top, 10)
                    if !model.savedSearches.isEmpty {
                        header("Saved searches").padding(.top, 10)
                        ForEach(model.savedSearches.keys.sorted(), id: \.self) { name in
                            nav(name, icon: "bookmark") { choose(.all, model.accountId, model.savedSearches[name] ?? "") }
                        }
                    }
                }.padding(.horizontal, 12).padding(.vertical, 14)
            }
            Divider()
            nav("Settings", icon: "gearshape") { model.sheet = .options }.padding(12)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MailColor.sidebar)
    }

    private func header(_ title: String) -> some View {
        Text(title).font(.caption.weight(.semibold)).foregroundStyle(MailColor.muted).padding(.horizontal, 9)
    }
    private func choose(_ view: MailView, _ account: String?, _ query: String = "") {
        model.navigate(view, account: account, search: query)
        if isModal { dismiss() }
    }
    private func location(_ view: MailView) -> some View {
        nav(view.title, icon: view.icon, selected: model.folder == view && model.query.isEmpty,
            unread: counts?.label(in: view)) { choose(view, model.accountId) }
    }
    private func nav(_ text: String, icon: String, selected: Bool = false, count: Int = 0, unread: String? = nil, action: @escaping () -> Void) -> some View {
        line(selected: selected, action: {
            #if os(macOS)
            if isModal { dismiss() }
            #endif
            action()
        }) {
            HStack(spacing: 9) {
                Image(systemName: icon).frame(width: 18).foregroundStyle(selected ? ComposerStyle.accent : MailColor.muted)
                Text(text).lineLimit(1)
                Spacer(minLength: 1)
                if let unread {
                    Text(unread).font(.caption.monospacedDigit()).foregroundStyle(MailColor.muted)
                        .accessibilityLabel("\(unread) unread")
                } else if count > 0 {
                    Text(String(count)).font(.caption.monospacedDigit()).foregroundStyle(MailColor.muted)
                }
            }
        }
    }
    private func line<Content: View>(selected: Bool, action: @escaping () -> Void, @ViewBuilder label: () -> Content) -> some View {
        Button(action: action) {
            label().font(.body.weight(selected ? .semibold : .regular))
                .padding(.horizontal, 9)
                #if os(macOS)
                .frame(minHeight: 27)
                #else
                .frame(minHeight: 44)
                #endif
                .contentShape(Rectangle())
                .background(selected ? MailColor.selected : .clear, in: RoundedRectangle(cornerRadius: 7))
        }.buttonStyle(RowPress()).accessibilityAddTraits(selected ? .isSelected : [])
    }
}
