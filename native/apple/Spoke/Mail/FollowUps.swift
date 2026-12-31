import SwiftUI

extension FollowUp {
    enum Action: String, Encodable, Sendable { case list, dismiss, reschedule, undo }
    struct Request: Encodable, Equatable, Sendable {
        let op = "followUp"
        let action: Action
        let accountId: String
        var threadId, draftId, revision: String?
        var due: Int64?
        var receipt: String?
    }
    struct Change: Decodable, Sendable {
        enum State: String, Decodable, Sendable { case active, answered, dismissed }
        let threadId: String
        let state: State
        var receipt: String? = nil
    }
    typealias Send = @MainActor (Request) async throws -> Change
    typealias List = @MainActor (Request) async throws -> [FollowUp]

    enum Delay: String, CaseIterable, Identifiable {
        case hour = "In one hour", tomorrow = "Tomorrow morning"
        var id: Self { self }

        func date(from now: Date, calendar: Calendar = .current) -> Date? {
            switch self {
            case .hour: now.addingTimeInterval(3600)
            case .tomorrow: calendar.date(byAdding: .day, value: 1, to: now).flatMap {
                calendar.date(bySettingHour: 9, minute: 0, second: 0, of: $0)
            }
            }
        }
    }

    func status(due: Bool) -> String {
        due ? "Due " + date.composerText : date.composerText + " if no reply"
    }

    /// Past days are due. Today has a group on each side of the current time.
    func section(at now: Date, calendar: Calendar) -> Date {
        let day = calendar.startOfDay(for: date)
        return !isDue(at: now) && calendar.isDate(date, inSameDayAs: now) ? day.addingTimeInterval(1) : day
    }

    /// The date margin on the Mac only has room for the short form.
    func dayName(at now: Date, short: Bool = false, locale: Locale = .autoupdatingCurrent,
                 calendar: Calendar = .current) -> String {
        let due = isDue(at: now)
        if calendar.isDate(date, inSameDayAs: now) { return due ? "Due today" : "Later today" }
        if let next = calendar.date(byAdding: .day, value: due ? -1 : 1, to: now), calendar.isDate(date, inSameDayAs: next) {
            return due ? (short ? "Yesterday" : "Due yesterday") : "Tomorrow"
        }
        let style = Date.FormatStyle(locale: locale, calendar: calendar, timeZone: calendar.timeZone)
        let sameYear = calendar.isDate(date, equalTo: now, toGranularity: .year)
        if short {
            return date.formatted(sameYear ? style.month(.abbreviated).day()
                                  : style.year(.twoDigits).month(.twoDigits).day(.twoDigits))
        }
        return (due ? "Due " : "") + date.formatted(sameYear ? style.weekday(.wide).month(.abbreviated).day()
                                                   : style.year().month(.abbreviated).day())
    }

    /// When a visible row next becomes due, or the day names change.
    static func nextChange(in rows: [MailRow], after now: Date, calendar: Calendar = .current) -> Date? {
        guard let first = rows.first else { return nil }
        if first.followUp == nil { return calendar.dateInterval(of: .day, for: now)?.end }
        return nextChange(for: rows.compactMap(\.followUp), after: now, calendar: calendar)
    }

    static func nextChange(for items: [FollowUp], after now: Date, calendar: Calendar = .current) -> Date? {
        guard !items.isEmpty else { return nil }
        let midnight = calendar.dateInterval(of: .day, for: now)?.end
        let due = items.map(\.date).filter { $0 > now }.min()
        return [midnight, due].compactMap { $0 }.min()
    }

    /// Returns the receipt for Undo. A reply about anything else must not offer one.
    @MainActor
    func change(in key: MailKey, to time: Date?, using send: Send) async throws -> String {
        let change = try await send(Request(
            action: time == nil ? .dismiss : .reschedule, accountId: key.accountId, threadId: key.threadId,
            draftId: draftId, revision: revision, due: time?.unixSeconds
        ))
        guard change.threadId == key.threadId, change.state == (time == nil ? .dismissed : .active),
              let receipt = change.receipt, !receipt.isEmpty else { throw MailFailure(code: "conflict") }
        return receipt
    }
}

/// Kept with the other undo entries, so Undo always takes back the latest action.
struct FollowUpEdit {
    /// The engine refuses a receipt after this long.
    static let lifetime = Duration.seconds(30)

    let key: MailKey
    let draftId, revision: String
    let send: FollowUp.Send
    var deadline: ContinuousClock.Instant? = nil

    @MainActor
    func undo(_ receipt: String) async throws -> FollowUp.Change.State {
        let change = try await send(.init(action: .undo, accountId: key.accountId, receipt: receipt))
        guard change.threadId == key.threadId, change.state != .dismissed else { throw MailFailure(code: "conflict") }
        return change.state
    }
}

/// What the reader knows about its open conversation. Another selection starts over.
struct ThreadFollowUps: Equatable {
    let key: MailKey
    /// Nil until the first list arrives.
    var items: [FollowUp]? = nil
    /// Drafts changed since that list was read. Their revisions are spent.
    var settling = Set<String>()
    var failed = false
}

/// One read of the list. A result that no longer matches the open conversation is dropped.
struct FollowUpVisit: Hashable {
    let store: ObjectIdentifier
    let key: MailKey
    let selection, refresh: UInt64
}

struct FollowUpTarget {
    let key: MailKey
    let followUp: FollowUp
}

extension MailRow {
    /// Follow-ups show who hasn't answered and when to ask again, not the user's own last message.
    var listName: String { followUp.map { $0.recipient ?? "Recipient unavailable" } ?? sender }
    var listDate: Date { followUp?.date ?? date }
}

extension InboxDateGroup {
    /// The earliest comes first. A row that moved between two pages joins the group
    /// above it, so no group appears twice.
    static func followUps(_ rows: [MailRow], calendar: Calendar, now: Date) -> [Self] {
        func section(_ row: MailRow) -> Date { row.followUp?.section(at: now, calendar: calendar) ?? .distantPast }
        var groups = [Self]()
        var start = rows.startIndex
        while start < rows.endIndex {
            let id = section(rows[start])
            var end = start + 1
            while end < rows.endIndex && section(rows[end]) <= id { end += 1 }
            groups.append(Self(day: id, rows: rows[start..<end]))
            start = end
        }
        return groups
    }
}

extension Workspace {
    /// Nil until the messages of the selection have arrived, so this never competes with opening them.
    var followUpVisit: FollowUpVisit? {
        guard let engine, let key = selection, accounts.contains(where: { $0.id == key.accountId }),
              let shown = messages.first, shown.accountId == key.accountId, shown.threadId == key.threadId
        else { return nil }
        return FollowUpVisit(store: ObjectIdentifier(engine), key: key, selection: selectionVersion,
                             refresh: followUpRefresh)
    }

    func loadFollowUps(_ visit: FollowUpVisit) async {
        guard let engine else { return }
        await loadFollowUps(visit) { try await engine.extensionCall($0) }
    }

    func loadFollowUps(_ visit: FollowUpVisit, using list: FollowUp.List) async {
        guard !Task.isCancelled, visit == followUpVisit else { return }
        let key = visit.key
        var next = ThreadFollowUps(key: key)
        do {
            let items = try await list(.init(action: .list, accountId: key.accountId, threadId: key.threadId))
            guard Set(items.map(\.draftId)).count == items.count else { throw MailFailure(code: "conflict") }
            next.items = items
        } catch {
            if error is CancellationError { return }
            // Keep what is on screen. The engine still refuses anything out of date.
            if let known = threadFollowUps, known.key == key { next = known }
            next.failed = true
        }
        guard !Task.isCancelled, visit == followUpVisit else { return }
        // An ordinary thread with no reminders already renders the empty list.
        // A row reminder, a pending edit or a failed lookup still needs reconciliation.
        if threadFollowUps == nil, selectedRow?.followUp == nil, !next.failed, next.items?.isEmpty == true { return }
        if threadFollowUps != next { threadFollowUps = next }
    }

    /// The Follow-ups list already knows the earliest, so that one shows without waiting.
    func readerFollowUps(_ row: MailRow) -> [FollowUp] {
        if let known = threadFollowUps, known.key == row.id, let items = known.items { return items }
        return row.followUp.map { [$0] } ?? []
    }

    func canChangeFollowUp(_ followUp: FollowUp, in key: MailKey, inReader: Bool) -> Bool {
        guard engine != nil, !isChanging(followUp, in: key) else { return false }
        guard inReader, let known = threadFollowUps, known.key == key else { return true }
        return !known.settling.contains(followUp.draftId)
    }

    /// The first one on screen, in the open reader or on the selected row.
    var commandFollowUp: FollowUpTarget? {
        guard marked.isEmpty, !selecting, let row = selectedRow,
              let followUp = readerVisible ? readerFollowUps(row).first : row.followUp,
              canChangeFollowUp(followUp, in: row.id, inReader: readerVisible) else { return nil }
        return FollowUpTarget(key: row.id, followUp: followUp)
    }

    /// Without a time, the follow-up is done.
    func changeFollowUp(_ target: FollowUpTarget, to time: Date? = nil) {
        guard let engine else { return }
        changeFollowUp(target.followUp, in: target.key, to: time) { try await engine.extensionCall($0, lane: .write) }
    }

    func chooseFollowUpTime(_ target: FollowUpTarget) {
        guard engine != nil, !isChanging(target.followUp, in: target.key) else { return }
        followUpTarget = target
        sheet = .followUp
    }
}

extension View {
    /// Refresh the day headings at midnight and move upcoming follow-ups when due.
    func followUpClock(_ rows: [MailRow], now: Binding<Date>) -> some View {
        followUpClock(next: FollowUp.nextChange(in: rows, after: now.wrappedValue), now: now)
    }

    fileprivate func followUpClock(next: Date?, now: Binding<Date>) -> some View {
        task(id: next) {
            guard let next else { return }
            do { try await Task.sleep(for: .seconds(max(0, next.timeIntervalSinceNow))) }
            catch { return }
            now.wrappedValue = max(Date(), next)
        }
    }
}

/// Kept apart from the reading pane, so a list that arrives doesn't rebuild the messages.
struct ReaderFollowUps: View {
    @Environment(Workspace.self) private var model
    let row: MailRow
    @State private var now = Date()
    @State private var expanded: MailKey?

    var body: some View {
        let items = model.readerFollowUps(row)
        let known = model.threadFollowUps.flatMap { $0.key == row.id ? $0 : nil }
        let visit = model.followUpVisit
        let open = expanded == row.id
        // The row's count holds the place of the others until the list is here.
        let others = max(0, (known?.items?.count ?? items.first?.count ?? 0) - 1)
        // An empty stack still runs its task. An empty group would not.
        VStack(alignment: .leading, spacing: 12) {
            if let first = items.first { controls(first, shortcuts: true) }
            if others > 0 {
                Button { expanded = open ? nil : row.id } label: {
                    HStack(spacing: 8) {
                        Image(systemName: open ? "chevron.down" : "chevron.right")
                            .font(.caption.weight(.medium)).accessibilityHidden(true)
                        Text(others == 1 ? "1 more follow-up" : "\(others) more follow-ups")
                            .font(.callout.weight(.medium))
                    }
                    .foregroundStyle(MailColor.secondary).touchTarget().contentShape(Rectangle())
                }
                .buttonStyle(.plain).disabled(known?.items == nil)
                .accessibilityValue(open ? "Expanded" : "Collapsed")
                .accessibilityIdentifier("followUp.more")
                if open { ForEach(items.dropFirst(), id: \.draftId) { controls($0, shortcuts: false) } }
            }
            if known?.failed == true {
                HStack(spacing: 12) {
                    Text("Couldn’t load follow-ups.").foregroundStyle(MailColor.secondary)
                    Button("Try again") { model.refreshFollowUps() }
                        .accessibilityIdentifier("followUp.retry")
                }.font(.callout)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, items.isEmpty && known?.failed != true ? 0 : 12)
        .task(id: visit) {
            guard let visit, visit.key == row.id else { return }
            await model.loadFollowUps(visit)
            if !Task.isCancelled, !model.readerFollowUps(row).isEmpty { now = Date() }
        }
        .followUpClock(next: FollowUp.nextChange(for: items, after: now), now: $now)
    }

    private func controls(_ item: FollowUp, shortcuts: Bool) -> some View {
        FollowUpControls(target: .init(key: row.id, followUp: item), now: now, shortcuts: shortcuts)
    }
}

struct FollowUpControls: View {
    @Environment(Workspace.self) private var model
    let target: FollowUpTarget
    let now: Date
    /// The commands act on the first one only.
    let shortcuts: Bool
    private var followUp: FollowUp { target.followUp }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 16) {
                summary.fixedSize()
                Spacer(minLength: 0)
                actions
            }
            VStack(alignment: .leading, spacing: 4) {
                summary.fixedSize(horizontal: false, vertical: true)
                actions
            }
        }
    }

    private var summary: some View {
        let due = followUp.isDue(at: now)
        return VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: followUp.recipient.map { "Waiting for " + $0 } ?? "Waiting for a reply")
                .mailAddressLayout()
                .font(.callout).foregroundStyle(MailColor.read)
            Text(verbatim: followUp.status(due: due))
                .font(.callout.weight(due ? .medium : .regular))
                .foregroundStyle(due ? MailColor.ink : MailColor.secondary)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("followUp.status")
    }

    private var actions: some View {
        let enabled = model.canChangeFollowUp(followUp, in: target.key, inReader: true)
        let name = [followUp.recipient, followUp.date.composerText].compactMap { $0 }.joined(separator: ", ")
        return WrappingLayout(spacing: 12) {
            Button { model.changeFollowUp(target) } label: { face("Stop reminder", "bell.slash") }
                #if os(macOS)
                .buttonStyle(QuietButton()).help(shortcuts ? "Stop reminder  D" : "Stop reminder")
                #else
                .buttonStyle(.plain)
                #endif
                .accessibilityLabel("Stop reminder, " + name).accessibilityIdentifier("followUp.done")
            Menu {
                ForEach(FollowUp.Delay.allCases) { delay in
                    Button(delay.rawValue) {
                        if let time = delay.date(from: Date()) { model.changeFollowUp(target, to: time) }
                    }
                }
                Divider()
                Button("Choose time…") { model.chooseFollowUpTime(target) }
            } label: { face("Later", "clock") }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                #if os(macOS)
                .help(shortcuts ? "Later  T" : "Later")
                #endif
                .accessibilityLabel("Follow up later, " + name).accessibilityIdentifier("followUp.later")
        }
        .foregroundStyle(ComposerStyle.accent)
        .disabled(!enabled).opacity(enabled ? 1 : 0.45)
    }

    private func face(_ title: String, _ icon: String) -> some View {
        Label(title, systemImage: icon).labelStyle(.titleAndIcon)
            #if os(macOS)
            .font(.system(size: 13, weight: .medium)).padding(.horizontal, 7).frame(height: 28)
            #else
            .font(.body.weight(.medium))
            #endif
            .touchTarget()
    }
}

/// The follow-up is fixed when the sheet opens. If it changes meanwhile, the engine refuses the old revision.
struct FollowUpTime: View {
    @Environment(Workspace.self) private var model

    var body: some View {
        if let target = model.followUpTarget {
            let now = Date()
            TimeSheet(
                title: "Follow up later",
                explanation: (target.followUp.recipient.map { "Waiting for \($0). " } ?? "") + "Shown on this device only. A reply cancels it once this device has synced.",
                options: FollowUp.Delay.allCases.compactMap { delay in
                    delay.date(from: now).map { TimeOption(title: delay.rawValue, date: $0) }
                },
                earliest: now.addingTimeInterval(60),
                current: nil,
                removeTitle: ""
            ) { time in
                if let time { model.changeFollowUp(target, to: time) }
            }
        }
    }
}
