import SwiftUI

struct RootView: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        @Bindable var model = model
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
            if let notice = model.notice {
                HStack(spacing: 16) {
                    Text(notice.message)
                    if let receipt = notice.receipt {
                        Button("Undo") { model.undoLast(receipt) }.bold().buttonStyle(.plain)
                    }
                    Button { model.notice = nil } label: { Image(systemName: "xmark").touchTarget() }
                        .buttonStyle(.plain).accessibilityLabel("Dismiss")
                }
                .font(.callout).padding(.horizontal, 16).padding(.vertical, 12)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 13))
                .overlay(RoundedRectangle(cornerRadius: 13).stroke(.secondary.opacity(0.18)))
                .shadow(color: .black.opacity(0.10), radius: 10, y: 2)
                .padding(.horizontal).padding(.bottom, 16).id(notice.id)
            }
        }
        .sheet(item: $model.sheet, onDismiss: {
            if let action = model.afterSheet { model.afterSheet = nil; action.run(in: model) }
            if let pending = model.pendingEditor { model.pendingEditor = nil; model.editor = pending }
        }) { screen in
            MailSheet(screen: screen)
                .environment(model)
                .tint(ComposerStyle.accent)
                .modifier(MailAlert())
        }
        .sheet(item: $model.editor) { session in
            ComposeHost(session: session).environment(model)
        }
        .modifier(MailAlert())
    }
}

struct MailAlert: ViewModifier {
    @Environment(Workspace.self) var model
    func body(content: Content) -> some View {
        content.alert("Spoke", isPresented: Binding(get: { model.failure != nil }, set: { if !$0 { model.failure = nil } })) {
            Button("OK") { model.failure = nil }
        } message: { Text(model.failure ?? "") }
    }
}

struct ConnectionPane: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        VStack(spacing: 26) {
            Spacer()
            VStack(spacing: 14) {
                Emblem().frame(width: 66, height: 66).accessibilityHidden(true)
                Text("Spoke").font(.system(size: 32, weight: .semibold, design: .rounded))
                Text("Allow Spoke to read, organize and send mail for the account you choose.")
                    .multilineTextAlignment(.center).foregroundStyle(.secondary).lineSpacing(3)
            }.frame(maxWidth: 310)
            if model.engine != nil {
                VStack(spacing: 12) {
                    provider("Connect Google", symbol: "envelope", id: .gmail)
                    provider("Connect Microsoft", symbol: "square.grid.2x2", id: .graph)
                    if model.accounts.isEmpty {
                        Button("Try sample inbox") {
                            model.working = true
                            Task {
                                defer { model.working = false }
                                do { try await model.installSample() }
                                catch { model.show(error) }
                            }
                        }.buttonStyle(.borderless).padding(.top, 12).accessibilityIdentifier("sample")
                    }
                }.frame(maxWidth: 320).disabled(model.working)
            } else {
                Button("Try again") { Task { await model.start() } }.buttonStyle(.borderedProminent)
            }
            if model.working { ProgressView() }
            Spacer()
        }.padding(28).frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func provider(_ label: String, symbol: String, id: MailProvider) -> some View {
        Button { model.signIn(id) } label: {
            Label(label, systemImage: symbol).fontWeight(.medium)
                .frame(maxWidth: .infinity, minHeight: 46)
                .background(ComposerStyle.quietSurface, in: RoundedRectangle(cornerRadius: 12))
                .overlay(RoundedRectangle(cornerRadius: 12).stroke(.secondary.opacity(0.22)))
                .contentShape(Rectangle())
        }.buttonStyle(.plain)
    }
}

struct Emblem: View {
    var body: some View {
        Canvas { context, size in
            let s = min(size.width, size.height) / 64
            context.scaleBy(x: s, y: s)
            let hub = Path(roundedRect: CGRect(x: 0, y: 0, width: 64, height: 64), cornerRadius: 16)
            context.fill(hub, with: .linearGradient(.init(colors: [Color(red: 0.04, green: 0.53, blue: 0.52), Color(red: 0, green: 0.31, blue: 0.36)]), startPoint: .zero, endPoint: CGPoint(x: 64, y: 64)))
            var paper = Path()
            paper.move(to: CGPoint(x: 13, y: 22))
            paper.addLine(to: CGPoint(x: 32, y: 36))
            paper.addLine(to: CGPoint(x: 51, y: 22))
            paper.addLine(to: CGPoint(x: 51, y: 42))
            paper.addQuadCurve(to: CGPoint(x: 46, y: 47), control: CGPoint(x: 51, y: 47))
            paper.addLine(to: CGPoint(x: 18, y: 47))
            paper.addQuadCurve(to: CGPoint(x: 13, y: 42), control: CGPoint(x: 13, y: 47))
            paper.closeSubpath()
            context.fill(paper, with: .color(.white))
            var fold = Path()
            fold.move(to: CGPoint(x: 15, y: 17))
            fold.addLine(to: CGPoint(x: 49, y: 17))
            fold.addLine(to: CGPoint(x: 32, y: 30))
            fold.closeSubpath()
            context.fill(fold, with: .color(Color(red: 0.70, green: 0.98, blue: 0.87)))
        }
    }
}

struct MailColumns: View {
    @Environment(Workspace.self) var model
    #if os(iOS)
    @Environment(\.horizontalSizeClass) var size
    #endif
    var body: some View {
        @Bindable var model = model
        #if os(macOS)
        HSplitView {
            Sidebar().frame(minWidth: 168, idealWidth: 195, maxWidth: 232)
            MailList().frame(minWidth: 280, idealWidth: 364, maxWidth: 422)
            ReadingPane().frame(minWidth: 400, idealWidth: 696, maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(KeyMonitor(model: model))
        #else
        NavigationStack {
            GeometryReader { g in
                if size == .regular && g.size.width >= 780 {
                    HStack(spacing: 0) {
                        MailList().frame(width: min(390, g.size.width * 0.42))
                        Divider()
                        ReadingPane()
                    }
                } else {
                    MailList()
                }
            }
            .navigationDestination(isPresented: $model.mobileThread) { ReadingPane() }
        }
        #endif
    }
}

extension MailAccount {
    var color: Color { provider == .graph ? ComposerStyle.accent : MailColor.personal }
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
    @Environment(\.dismiss) var dismiss
    @AppStorage("showGroups") var groups = true
    @AppStorage("showBoxes") var boxes = true
    var isModal = false
    var body: some View {
        VStack(spacing: 0) {
            #if os(macOS)
            HStack(spacing: 9) {
                Emblem().frame(width: 26, height: 26)
                Text("Spoke").font(.system(size: 19, weight: .semibold, design: .rounded))
                Spacer()
            }.padding(.horizontal, 18).padding(.top, 18)
            Button { model.compose() } label: {
                HStack {
                    Label("Compose", systemImage: "square.and.pencil")
                    Spacer()
                    Text("C").font(.caption.monospaced()).opacity(0.85)
                }
                .padding(.horizontal, 12).frame(height: 35)
                .foregroundStyle(.white).background(ComposerStyle.accentFill, in: RoundedRectangle(cornerRadius: 8))
                .contentShape(Rectangle())
            }.buttonStyle(.plain).padding(.horizontal, 12).padding(.top, 19).accessibilityIdentifier("compose")
            #endif
            ScrollView {
                VStack(alignment: .leading, spacing: 3) {
                    DisclosureGroup(isExpanded: $boxes) {
                        nav("All accounts", icon: "square.stack", selected: model.accountId == nil) {
                            choose(.inbox, nil)
                        }
                        ForEach(model.accounts) { a in
                            line(selected: model.accountId == a.id, action: { choose(.inbox, a.id) }) {
                                HStack { AccountMark(account: a); Spacer() }
                            }
                        }
                    } label: { header("Accounts") }
                    .padding(.bottom, 8)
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
                    Label("Sample inbox", systemImage: "tray.2").font(.caption).foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(.leading, 10)
                }
                nav("Settings", icon: "gearshape") { model.sheet = .options }
            }.padding(12)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MailColor.sidebar)
    }

    private func header(_ title: String) -> some View {
        Text(title).font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 9)
    }
    private func choose(_ view: MailView, _ account: String?, _ query: String = "") {
        model.navigate(view, account: account, search: query)
        if isModal { dismiss() }
    }
    private func location(_ view: MailView) -> some View {
        nav(view.title, icon: view.icon, selected: model.folder == view && model.query.isEmpty) { choose(view, model.accountId) }
    }
    private func nav(_ text: String, icon: String, selected: Bool = false, count: Int = 0, action: @escaping () -> Void) -> some View {
        line(selected: selected, action: action) {
            HStack(spacing: 9) {
                Image(systemName: icon).frame(width: 18).foregroundStyle(selected ? ComposerStyle.accent : .secondary)
                Text(text).lineLimit(1)
                Spacer(minLength: 1)
                if count > 0 { Text(String(count)).font(.caption.monospacedDigit()).foregroundStyle(.secondary) }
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
