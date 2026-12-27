import SwiftUI

struct RootView: View {
    #if os(iOS)
    @ScaledMetric(relativeTo: .callout) private var noticeClearance = MobileInboxMetrics.composeClearance
    #endif
    @Environment(Workspace.self) private var model
    private var presentedScreen: Binding<Workspace.Screen?> {
        Binding(get: {
            model.presentedSheet
        }, set: { value in
            #if os(macOS)
            if value == nil && model.sheet == .commands { return }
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
            } else if model.accounts.isEmpty {
                ConnectionPane()
            } else {
                MailColumns()
            }
        }
        .tint(ComposerStyle.accent)
        .background(ComposerStyle.surface)
        .overlay(alignment: .bottom) {
            if let notice = model.notice, model.editor == nil {
                HStack(spacing: 16) {
                    Text(notice.message)
                    if let receipt = notice.receipt {
                        Button { model.undoLast(receipt) } label: { Text("Undo").bold().touchTarget() }.buttonStyle(.plain)
                    }
                    Button { model.notice = nil } label: { Image(systemName: "xmark").touchTarget() }
                        .buttonStyle(.plain).accessibilityLabel("Dismiss")
                }
                .font(.callout).padding(.horizontal, 16).padding(.vertical, 12)
                #if SPOKE_BENCHMARK
                .background { BenchmarkMarker(.notice(notice.id, model.rows.map(\.id))) }
                #endif
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 13))
                .overlay(RoundedRectangle(cornerRadius: 13).stroke(.secondary.opacity(0.18)))
                .shadow(color: .black.opacity(0.10), radius: 10, y: 2)
                .padding(.horizontal)
                #if os(iOS)
                .padding(.bottom, max(MobileInboxMetrics.composeClearance, noticeClearance))
                #else
                .padding(.bottom, 16)
                #endif
                .id(notice.id)
            }
        }
        #if os(macOS)
        .allowsHitTesting(model.sheet != .commands)
        .accessibilityHidden(model.sheet == .commands)
        .overlay(alignment: .top) {
            if model.sheet == .commands {
                ZStack(alignment: .top) {
                    Color.black.opacity(0.08).ignoresSafeArea()
                        .onTapGesture { model.sheet = nil }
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
        .sheet(item: editorSheet) { session in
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
        content.alert("Spoke", isPresented: Binding(get: { model.failure != nil }, set: { if !$0 { model.failure = nil } })) {
            Button("OK") { model.failure = nil }
        } message: { Text(model.failure ?? "") }
        .alert(model.replyReview?.other == nil ? "Continue saved reply?" : "Start another reply?",
               isPresented: reviewVisible, presenting: model.replyReview) { review in
            let action = review.other.map { $0.inDrafts ? "Open Drafts" : "Open Outbox" } ?? "Continue draft"
            Button(action) { model.resolveReply(review, continueDraft: true) }
            Button("New reply") { model.resolveReply(review, continueDraft: false) }
            Button("Cancel", role: .cancel) { model.replyReview = nil }
        } message: { review in
            Text(review.other?.explanation ?? "The saved reply has different recipients. Check To, Cc and Bcc before sending.")
        }
        .alert("Couldn’t open this draft", isPresented: issueVisible, presenting: model.threadDraftIssue) { issue in
            Button("Open Drafts") { model.resolveThreadDraft(issue, in: .drafts) }
            Button("Open Outbox") { model.resolveThreadDraft(issue, in: .outbox) }
            Button("Cancel", role: .cancel) { model.threadDraftIssue = nil }
        } message: { _ in
            Text("The saved replies in this conversation changed, or one may already be on its way. Check Drafts and Outbox.")
        }
    }
}

enum HelpPages {
    static let privacy = URL(string: "https://github.com/alvinhhh/spoke/blob/main/docs/privacy.md")!
    static let support = URL(string: "https://github.com/alvinhhh/spoke/blob/main/docs/support.md")!
}

struct ConnectionPane: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        GeometryReader { bounds in
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    if model.accounts.isEmpty {
                        HStack(spacing: 12) {
                            Emblem().frame(width: 44, height: 44).accessibilityHidden(true)
                            Text("Spoke").font(.largeTitle.weight(.semibold))
                        }
                    }
                    if model.engine != nil {
                        if !MailRun.sample {
                            Text("Spoke reads, organizes and sends mail, and keeps a copy on this device.")
                                .fixedSize(horizontal: false, vertical: true).lineSpacing(2)
                            providers.disabled(model.working)
                        }
                        if model.accounts.isEmpty {
                            Button("Try sample inbox") {
                                model.working = true
                                Task {
                                    defer { model.working = false }
                                    do { try await model.installSample() }
                                    catch { model.show(error) }
                                }
                            }.buttonStyle(.borderless).touchTarget().accessibilityIdentifier("sample").disabled(model.working)
                        }
                    } else if MailRun.needsChoice {
                        VStack(alignment: .leading, spacing: 12) {
                            Button("Try sample inbox") { Task { await model.chooseStore(sample: true) } }
                                .buttonStyle(.borderedProminent).keyboardShortcut(.defaultAction)
                            Text("Sample mail resets when you quit.").font(.callout).foregroundStyle(.secondary)
                        }
                        VStack(alignment: .leading, spacing: 12) {
                            Button("Open saved mail") { Task { await model.chooseStore(sample: false) } }
                            Text("This development build may ask for Keychain access to open or connect accounts.")
                                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    } else {
                        Button("Try again") { Task { await model.start(retry: true) } }.buttonStyle(.borderedProminent)
                    }
                    if model.working {
                        HStack {
                            ProgressView().controlSize(.small)
                            if model.signingIn { Button("Cancel sign-in") { model.access.cancelSignIn() } }
                        }
                    }
                    HStack(spacing: 24) {
                        Link("Privacy", destination: HelpPages.privacy).touchTarget()
                        Link("Support", destination: HelpPages.support).touchTarget()
                    }.font(.callout)
                }
                .frame(maxWidth: 350, alignment: .leading)
                .padding(28)
                .frame(maxWidth: .infinity, minHeight: bounds.size.height)
            }.scrollBounceBehavior(.basedOnSize)
        }
    }

    @ViewBuilder private var providers: some View {
        let google = model.access.offersSignIn(.gmail)
        let microsoft = model.access.offersSignIn(.graph)
        VStack(alignment: .leading, spacing: 0) {
            if google {
                provider("Connect Google", id: .gmail)
                Divider()
            }
            if microsoft {
                provider("Connect Microsoft", id: .graph)
                Divider()
            }
            provider("Add IMAP or POP3 account", id: .imap)
                .accessibilityIdentifier("other-account")
        }
        .overlay(alignment: .top) { Divider() }
        .overlay(alignment: .bottom) { Divider() }
        if !google && !microsoft {
            Text("Google and Microsoft sign-in are unavailable in this build.")
                .font(.callout).foregroundStyle(MailColor.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func provider(_ label: String, id: MailProvider) -> some View {
        Button { model.signIn(id) } label: {
            HStack(spacing: 16) {
                Text(label).fontWeight(.medium).multilineTextAlignment(.leading)
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").imageScale(.small).foregroundStyle(MailColor.secondary)
            }
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, minHeight: 48)
            .contentShape(Rectangle())
        }.buttonStyle(.plain)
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
        let replying = model.editor?.replyThread != nil
        DesktopMail()
            .modifier(InboxCountSource())
            .disabled(replying)
            .allowsHitTesting(!replying)
            .accessibilityHidden(replying)
            .overlay {
                if let session = model.editor, let thread = session.replyThread {
                    ConversationReply(session: session, thread: thread)
                        .id(session.id)
                }
            }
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
                                            Text(verbatim: a.shortName)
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
                    ForEach([MailView.inbox, .starred, .snoozed, .reminders]) { item in location(item) }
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
            VStack(spacing: 4) {
                if model.isSample {
                    Label("Sample inbox", systemImage: "tray.2").font(.caption).foregroundStyle(MailColor.muted)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 10)
                }
                nav("Settings", icon: "gearshape") { model.sheet = .options }
            }.padding(12)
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
