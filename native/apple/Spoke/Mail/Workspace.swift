import SwiftUI
import Observation

struct Notice: Identifiable {
    let id = UUID()
    var message: String
    var receipt: String?
    var sendDeadline: ContinuousClock.Instant?
    var sendDuration: Duration = .seconds(10)
    var scheduled = false
    var restored: MailWindow.Anchor?

    func undoSeconds(at now: ContinuousClock.Instant) -> Int? {
        // For scheduled mail this deadline only dismisses the notice. Cancellation stays in Outbox.
        guard !scheduled, let sendDeadline, sendDeadline > now else { return nil }
        let remaining = min(sendDuration, now.duration(to: sendDeadline))
        return Int((remaining / .seconds(1)).rounded(.up))
    }
}

@MainActor @Observable
final class Workspace {
    private let demoPreferences: UserDefaults?
    var isDemo: Bool { demoPreferences != nil }
    var preferences: UserDefaults { demoPreferences ?? .standard }

    init(demoPreferences: UserDefaults? = nil) {
        self.demoPreferences = demoPreferences
    }

    enum Screen: String, Identifiable {
        case folders, commands, options, accounts, autoLabels, related, drafts, threadDrafts, outbox, chooseFrom, snooze, followUp, label, saved, ai, connect, firstServer, servers
        var id: String { rawValue }
        #if os(macOS)
        case shortcuts
        #endif
        var isSettings: Bool {
            #if os(macOS)
            if self == .shortcuts { return true }
            #endif
            return self == .options || self == .accounts
        }
    }
    var readerImageChanges: [String: UInt64] = [:]
    private(set) var imageVisit: MailKey?
    private(set) var readerVisitID: UInt64 = 0
    private var openedPictures: [String: String] = [:]
    private var openedForFormatting: [String: String] = [:]
    @ObservationIgnored private var awaitingPictures: ImageScope?
    @ObservationIgnored private var failedOpen: ImageScope?

    struct ImageScope: Equatable {
        let key: MailKey
        let visit: UInt64
        let settings: UInt64
    }

    func imageScope(for key: MailKey) -> ImageScope {
        .init(key: key, visit: readerVisitID, settings: readerImageChanges[key.accountId] ?? 0)
    }

    var readerImagesVisible: Bool { sheet == nil && readerUnobstructed }

    private var readerUnobstructed: Bool {
        guard readerVisible, threadFailure == nil else { return false }
        #if os(macOS)
        if let editor { return readerEditor === editor && !editor.expandedReply && editor.reading == nil }
        #else
        if editor != nil { return false }
        #endif
        return true
    }

    func openedImages(in message: MailMessage) -> Bool {
        guard !message.isUnsent, let version = message.pictures?.version,
              let key = imageVisit, key == MailKey(accountId: message.accountId, threadId: message.threadId) else { return false }
        if openedPictures[message.id] == version { return true }
        guard let loaded = messageAttempts[message.id]?.pictures, loaded.scope == imageScope(for: key) else { return false }
        return loaded.receipt.matches(message)
    }

    func remoteImageSettingsChanged(for accountId: String) {
        let previous = selection.map { imageScope(for: $0) }
        readerImageChanges[accountId, default: 0] &+= 1
        guard let previous, previous.key.accountId == accountId, imageVisit == previous.key,
              threadFailure == nil else { return }

        // Settings can cover the reader. Keep only finished receipts for bodies
        // already in this visit. One-time loads still expire with the old scope.
        let scope = imageScope(for: previous.key)
        for message in messages where !message.isUnsent && loadingMessage?.messageId != message.id {
            guard let loaded = messageAttempts[message.id]?.pictures, loaded.scope == previous,
                  loaded.receipt.matches(message) else { continue }
            messageAttempts[message.id]?.pictures = (scope, loaded.receipt)
        }
    }

    func allowVisibleImages(in scope: ImageScope, message: MailMessage? = nil) {
        guard readerImagesVisible, selection == scope.key,
              scope == imageScope(for: scope.key) else { return }
        if let message {
            guard !message.isUnsent, message.accountId == scope.key.accountId, message.threadId == scope.key.threadId,
                  let version = message.pictures?.version,
                  messages.contains(where: { $0.id == message.id && $0.pictures?.version == version }) else { return }
            imageVisit = scope.key
            openedPictures[message.id] = version
            return
        }
        pendingAdvance = nil
        imageVisit = scope.key
        // A background refresh can insert older mail or replace an existing
        // body. Only the images present at the time of the open are eligible.
        awaitingPictures = messages.isEmpty ? scope : nil
        var versions: [String: String] = [:]
        var formatting: [String: String] = [:]
        for item in messages where !item.isUnsent && item.accountId == scope.key.accountId && item.threadId == scope.key.threadId {
            if let layout = item.pictures { versions[item.id] = layout.version }
            if item.canLoadFormatting || item.formatSender != nil, let version = item.contentVersion {
                formatting[item.id] = version
            }
        }
        if versions != openedPictures { openedPictures = versions }
        if formatting != openedForFormatting { openedForFormatting = formatting }
    }
    var engine: MailEngine? {
        didSet {
            if engine !== oldValue {
                invalidateSavedSearches()
                lastChecks.removeAll()
                mailboxCoverage.removeAll()
                savedProviderPauses.removeAll()
                timedRateLimits.removeAll()
                offlineAccounts.removeAll()
                activePulls.removeAll()
                visibleRefreshes.removeAll()
                readerImageChanges.removeAll()
                resetReadVisit()
                if oldValue != nil {
                    pendingReminderTap = nil
                    alerts = nil
                }
                resetOnlineSearch()
                invalidateDraftVisit()
                cancelInboxRefresh()
                observedChanges = 0
                nextDeliveryCheck = .distantPast
                failedDeliveryPulls.removeAll()
                syncRecovery = SyncRecovery()
                discardGeneration &+= 1
                clearDiscardNotice()
                forgetDiscards { _ in true }
                forgetFollowUps()
                forgetSends { _ in true }
                sendOutcomes.removeAll()
            }
        }
    }
    /// Lives and ends with the engine.
    private(set) var pairing: PairingCenter?
    private(set) var alerts: ReminderAlerts?
    var accounts: [MailAccount] = [] {
        didSet {
            syncRecovery.keep(accounts)
            if accounts.count != oldValue.count || !oldValue.allSatisfy({ isCurrent($0) }) { invalidateSavedSearches() }
            if let account = searchOrigin?.account, !isCurrent(account) { forgetSearchOrigin() }
            if accounts != oldValue, searchOrigin?.account == nil, searchOrigin != nil {
                searchOrigin?.badges = .empty
                searchOrigin?.moreDrafts = false
            }
            if !settingsGroup.isEmpty, accounts != oldValue {
                settingsGroup = settingsGroup.compactMap { previous in
                    guard isCurrent(previous) else { return nil }
                    return accounts.first { $0.id == previous.id }
                }
                if !settingsGroup.contains(where: { $0.id == syncSettingsAccount }) { syncSettingsAccount = nil }
            }
            if accounts != oldValue, !onlinePages.isEmpty {
                remoteTask?.cancel()
                onlineRequest = nil
                let eligible = onlineAccounts
                onlinePages = onlinePages.filter { eligible.contains($0.key) }
                for account in eligible where onlinePages[account] == nil { onlinePages[account] = OnlinePage() }
            }
            if let id = selection?.accountId,
               accounts.first(where: { $0.id == id }) != oldValue.first(where: { $0.id == id }) {
                invalidateDraftVisit()
                cancelMessageLoad()
                threadFollowUps = nil
                refreshFollowUps()
            }
            if let session = editor, oldValue.contains(session.account), !accounts.contains(session.account) {
                discardGeneration &+= 1
            }
            if accounts != oldValue {
                for previous in oldValue where !accounts.contains(where: {
                    $0.id == previous.id && $0.provider == previous.provider &&
                    $0.email == previous.email && $0.sample == previous.sample
                }) {
                    lastChecks.removeValue(forKey: previous.id)
                    mailboxCoverage.removeValue(forKey: previous.id)
                    savedProviderPauses.removeValue(forKey: previous.id)
                    offlineAccounts.remove(previous.id)
                    activePulls.removeValue(forKey: previous.id)
                    visibleRefreshes.removeValue(forKey: previous.id)
                    syncIssues.removeValue(forKey: previous.id)
                    timedRateLimits.remove(previous.id)
                    pendingInboxChecks.removeValue(forKey: previous.id)
                }
                #if os(macOS)
                queryBeforeSuggestion = nil
                #endif
                forgetSends { !accounts.contains($0.account) }
                sendOutcomes.removeAll { !accounts.contains($0.account) }
            }
            if let account = discardNotice?.account, !accounts.contains(account) { clearDiscardNotice() }
            forgetDiscards { entry in
                guard let saved = entry.discard else { return false }
                return !accounts.contains(saved.account)
            }
        }
    }
    var accountId: String? {
        didSet {
            guard accountId != oldValue else { return }
            invalidateSavedSearches(keepFolder: true)
            if sheet == .outbox { outboxLoad = .loading }
            resetOnlineSearch()
            invalidateDraftVisit()
            discardGeneration &+= 1
            clearDiscardNotice()
            forgetDiscards { !$0.discardRequested }
            // A send stays cancelable, but only where its account is on screen.
            if let shown = undoEntries.first(where: { $0.send != nil && $0.id == notice?.receipt }),
               !shown.applies(to: accountId) { clearNotice() }
            offerSendNotice()
        }
    }
    var folder: MailView = .inbox {
        didSet { if folder != oldValue { resetOnlineSearch() } }
    }
    #if SPOKE_BENCHMARK
    var benchmarkVictim: MailKey?
    #endif
    var rows: [MailRow] = [] {
        didSet {
            updateSelectedRow()
            #if os(iOS)
            updateInboxPosition(previous: oldValue)
            #endif
        }
    }
    var query = "" {
        didSet { if query != oldValue { resetOnlineSearch() } }
    }
    private(set) var canTryRelated = false
    private(set) var shorterQuery: String?
    var more = false
    var incomplete = false
    var offline = false
    private(set) var offlineAccounts = Set<String>()

    func applyCoverage(_ page: MailPage) {
        incomplete = page.incomplete
        offline = page.offline
        offlineAccounts = page.offlineAccounts ?? []
    }
    var loading = true
    private enum PageRead { case foreground, inPlace }
    private var pageRead: PageRead?
    var fetching: Bool {
        get { pageRead != nil }
        set { pageRead = newValue ? .foreground : nil }
    }
    var showsPageProgress: Bool { pageRead == .foreground }
    var working = false
    var signingIn = false
    var connected = false
    @ObservationIgnored private(set) var selectionVersion: UInt64 = 0
    var selection: MailKey? {
        didSet {
            guard selection != oldValue else { return }
            resetReadVisit()
            invalidateDraftVisit()
            selectionVersion &+= 1
            #if os(macOS)
            releaseReaderFrame()
            #endif
            if waitingMessages != nil { waitingMessages = nil }
            pendingRead = nil
            refreshAfterRead = nil
            updateSelectedRow()
            if threadFollowUps != nil { threadFollowUps = nil }
            threadFailure = nil
            if replyReview != nil { replyReview = nil }
            if pendingMode != .new && sheet == .chooseFrom { sheet = nil }
        }
    }
    var marked = Set<MailKey>()
    // A replacement can retain both the message ID and the sender's display name.
    // Invalidate contact actions immediately. Resolve addresses only after lookup.
    private var correspondentVersion: UInt64 = 0
    var messages: [MailMessage] = [] {
        didSet {
            if !ContactVisit.sameCorrespondents(oldValue, messages) { correspondentVersion &+= 1 }
        }
    }
    private(set) var threadFailure: String?
    private(set) var loadingMessage: MessageLoad?
    private var messageAttempts: [String: MessageAttempt] = [:]
    var editor: EditorSession? {
        didSet {
            guard editor !== oldValue else { return }
            draftLocation = nil
            invalidateDraftVisit()
            if editor == nil { offerSendNotice() }
        }
    }
    struct PendingEditor {
        let session: EditorSession
        let selectionAtStart: UInt64?
        var source: ComposeSource? = nil
        var draftVisit: UInt64? = nil
    }
    private(set) var pendingEditor: PendingEditor?
    var pendingMode = ComposeMode.new
    private var senderSource: ComposeSource?
    private(set) var senderChoices: [MailAccount: [String]] = [:]
    struct ReplyReview {
        let engine: MailEngine
        let key: MailKey
        let source: ComposeSource
        let selectionVersion: UInt64
        let mode: ComposeMode
        let sender: String?
        let draft: ComposeDraft
        let other: OtherReply?
    }
    var replyReview: ReplyReview?
    /// The saved replies of one conversation, shown only while its sheet is open.
    struct ThreadDrafts {
        let key: MailKey
        fileprivate let visit: UInt64
        fileprivate(set) var rows: [MailDraftRow]
        fileprivate(set) var more: Bool
        fileprivate(set) var loading = false
        var hasChoice: Bool { rows.count > 1 || more }
    }
    private(set) var threadDrafts: ThreadDrafts?
    struct ThreadDraftReview {
        let draft: ComposeDraft
        let context: SavedReplyContext?
        let recipientsChanged: Bool
        var edited: Date? { row.editDate }
        fileprivate let visit: UInt64
        fileprivate let row: MailDraftRow
        fileprivate let requireSingle: Bool
    }
    private(set) var threadDraftReview: ThreadDraftReview?
    /// A draft that changed or is waiting on delivery. Drafts and Outbox can settle it.
    struct ThreadDraftIssue {
        fileprivate let account: MailAccount
        fileprivate let visit: UInt64
    }
    var threadDraftIssue: ThreadDraftIssue?
    @ObservationIgnored private var draftVisit: UInt64 = 0
    @ObservationIgnored private var threadDraftLoad: UInt64 = 0

    private func invalidateDraftVisit() {
        draftVisit &+= 1
        if threadDraftReview != nil { threadDraftReview = nil }
        if threadDraftIssue != nil { threadDraftIssue = nil }
        guard threadDrafts != nil else { return }
        threadDrafts = nil
        // The conversation behind the sheet is gone. Never leave its drafts on screen.
        if sheet == .threadDrafts { sheet = nil }
    }
    private enum ReplyChoice { case check, resume(ComposeDraft), fresh }
    var syncIssues = [String: String]()
    // Remember which failures came with a deadline. The recovery timer can
    // expire before the next pull replaces the last failure message.
    private var timedRateLimits = Set<String>()

    var mailFailures = [String: MailStatus]()
    private var lastChecks = [String: MailStatus.Check]()
    private var mailboxCoverage = [String: MailStatus.Coverage]()
    // A provider can pause reads even when the mailbox is complete.
    private var savedProviderPauses = [String: Date]()
    // The refresh queue also includes mailboxes waiting for an available slot.
    private var activePulls = [String: RefreshTarget]()

    struct HistoryProgress: Equatable {
        enum State { case pending, refreshing, paused, stalled }
        let state: State
        let stalled: Bool
        let hasListing: Bool
        let folderListPaused: Bool
        let retryAt: Date?
        let resumeAt: Date?
        let heldUntil: Date?
        var retryTime: String? { retryAt?.formatted(date: .omitted, time: .shortened) }
        let messages: Int?
        let rechecked: Int?
        let gmailTotal: Int?

        init?(coverage: MailStatus.Coverage, blocked: Bool, refreshing: Bool, at now: Date,
              providerPause: Date? = nil) {
            guard coverage.historyPending || coverage.stalled else { return nil }
            // A listing can wait independently of the rest of the mailbox.
            let retry = coverage.historyRetryAfter.flatMap { seconds -> Date? in
                guard seconds > 0, TimeInterval(seconds) <= now.timeIntervalSince1970 + 86400 else { return nil }
                return Date(timeIntervalSince1970: TimeInterval(seconds))
            }
            stalled = retry.map { $0 > now } ?? coverage.stalled
            retryAt = stalled ? retry : nil
            hasListing = coverage.historyPending
            folderListPaused = coverage.folderListPaused && retry != nil
            messages = coverage.messages
            rechecked = hasListing ? coverage.rechecked : nil
            gmailTotal = coverage.gmailTotal
            let hold = max(providerPause ?? .distantPast,
                           Date(timeIntervalSince1970: TimeInterval(coverage.retryAfter ?? 0)))
            heldUntil = !blocked && !coverage.offline && hold > now && hold <= .distantFuture ? hold : nil
            if blocked || coverage.offline || hold > now {
                state = .paused
            } else if stalled && !coverage.historyPending {
                state = .stalled
            } else {
                state = refreshing ? .refreshing : .pending
            }
            // A folder walk can expire while the Inbox is already up to date.
            if folderListPaused && !hasListing && retryAt == nil { return nil }
            // Local pacing applies to the next listing page only. A provider
            // hold or a failed folder has its own, more important explanation.
            if state == .pending, !stalled, let seconds = coverage.historyResumeAt,
               seconds > 0, TimeInterval(seconds) > now.timeIntervalSince1970,
               TimeInterval(seconds) <= now.timeIntervalSince1970 + 60 {
                resumeAt = Date(timeIntervalSince1970: TimeInterval(seconds))
            } else {
                resumeAt = nil
            }
        }

        var count: String? {
            guard state != .stalled, let count = rechecked ?? messages else { return nil }
            let unit = count == 1 ? "message" : "messages"
            let action = rechecked == nil ? "on device" : "checked"
            let detail = "\(count.formatted()) \(unit) \(action)"
            guard let gmailTotal, gmailTotal > count else { return detail }
            return "\(detail) · \(gmailTotal.formatted()) in Gmail"
        }

        var title: String {
            if let resumeAt {
                let time = resumeAt.formatted(date: .omitted, time: .standard)
                return rechecked == nil ? "Older mail resumes after \(time)" : "Mail recheck resumes after \(time)"
            }
            return switch state {
            case .pending: rechecked == nil ? "Older mail pending" : "Mail recheck pending"
            case .refreshing: rechecked == nil ? "Refreshing mailbox" : "Rechecking mail"
            case .paused: rechecked == nil ? "Older mail paused" : "Mail recheck paused"
            case .stalled: folderNote
            }
        }

        var folderNote: String {
            guard let retryTime else { return "Some folders couldn’t update" }
            if folderListPaused { return "Folder list paused until \(retryTime)" }
            return state == .stalled ? "Older mail paused until \(retryTime)" : "Some folders paused until \(retryTime)"
        }

        // A short wait between pages shouldn't change the inbox caption.
        // Settings still reports whether a request is running right now.
        var inboxTitle: String {
            switch state {
            case .pending, .refreshing: rechecked == nil ? "Older mail" : "Mail recheck"
            case .paused, .stalled: title
            }
        }

        var folderIssue: String? {
            stalled && retryAt == nil && state != .paused ? folderNote : nil
        }

        // Settings shows the warning separately, beside the recovery action.
        var progressNote: String? {
            if state == .paused && folderListPaused && !hasListing { return nil }
            if state == .stalled && folderIssue != nil { return nil }
            let summary = [title, count].compactMap { $0 }.joined(separator: " · ")
            guard retryAt != nil, state != .stalled, state != .paused else { return summary }
            return "\(summary) · \(folderNote)"
        }

        var note: String {
            [progressNote, folderIssue].compactMap { $0 }.joined(separator: " · ")
        }
    }

    func historyProgress(_ account: MailAccount, at now: Date = .now) -> HistoryProgress? {
        guard let coverage = mailboxCoverage[account.id], isCurrent(account) else { return nil }
        // A sending error alone doesn't stop incoming mail.
        let issue = accountSyncStatus(account, at: now)?.attentionMessage
        let blocked = issue.map { $0 != coverage.outgoingIssue } ?? false
        return HistoryProgress(coverage: coverage, blocked: blocked || offlineAccounts.contains(account.id)
            || addressChanges[account.id]?.matches(account, at: now) == true,
            refreshing: activePulls[account.id] == RefreshTarget(account), at: now,
            providerPause: syncRecovery.providerPause(account, at: now))
    }

    func coverageNote(_ account: MailAccount) -> String? {
        coverageSummary(account, at: .now)?.note
    }

    func coverageSummary(_ account: MailAccount, at now: Date) -> (note: String?, folderIssue: String?, retryAt: Date?)? {
        if let progress = historyProgress(account, at: now) {
            return (progress.progressNote, progress.folderIssue,
                    progress.state == .paused ? progress.heldUntil : progress.retryAt ?? progress.resumeAt)
        }
        guard mailboxCoverage[account.id] != nil, isCurrent(account) else { return nil }
        return ("Some mail may be missing on this device.", nil, nil)
    }

    private typealias HistoryItem = (account: MailAccount, progress: HistoryProgress)

    private func historyItems(at now: Date) -> [HistoryItem] {
        guard incomplete, !offline, query.isEmpty else { return [] }
        return accounts.compactMap { account in
            guard accountId == nil || accountId == account.id, let progress = historyProgress(account, at: now) else { return nil }
            return (account, progress)
        }
    }

    struct HistoryNotice: Equatable {
        let title: String
        let name: String?
        let needsAttention: Bool
        let accounts: [MailAccount]
        let retryAt: Date?

        var destination: String? { needsAttention || accounts.count == 1 ? accounts.first?.id : nil }
    }

    // Counts can change between a press and its release. Only the mailbox
    // selection and the warning itself determine where the button goes.
    struct HistoryRow: Identifiable {
        enum Kind { case warning, progress }
        let notice: HistoryNotice
        let count: String?
        let detail: String
        let refreshAt: Date?
        var id: Kind { notice.needsAttention || notice.retryAt != nil ? .warning : .progress }
    }

    var historyNotice: HistoryNotice? { historyNotice(at: .now) }

    func historyNotice(at now: Date) -> HistoryNotice? {
        historyRows(at: now).first?.notice
    }

    func historyRows(at now: Date) -> [HistoryRow] {
        historyDisplay(at: now).rows
    }

    func historyDisplay(at now: Date) -> (rows: [HistoryRow], refreshAt: Date?) {
        let items = historyItems(at: now)
        let visible = items.filter { $0.progress.state != .paused }
        let stalled = visible.filter { $0.progress.stalled }
        let issues = stalled.filter { $0.progress.folderIssue != nil }
        // One folder can be waiting while another in the same mailbox is
        // still making progress. Only a wholly stalled mailbox drops out.
        let active = visible.filter { $0.progress.state != .stalled }
        // Even a pause hidden behind a more important warning can end and
        // change which mailboxes the progress button opens.
        let next = stalled.compactMap { $0.progress.retryAt }.min()
        let warnings = issues.isEmpty ? stalled : issues
        let sameAccounts = !warnings.isEmpty && warnings.map(\.account) == active.map(\.account)
        // When both rows would open the same accounts, keep the count on the
        // warning itself so there is only one control and one spoken label.
        let rows = [historyRow(warnings, warning: true, showCount: sameAccounts, nextChange: next),
                    sameAccounts ? nil : historyRow(active)].compactMap { $0 }
        // A mailbox can rejoin the list before the next pull, even when
        // there are currently no buttons to carry the timer.
        let deadlines = items.compactMap { $0.progress.heldUntil } + rows.compactMap(\.refreshAt)
        return (rows, deadlines.min())
    }

    private func historyRow(_ targets: [HistoryItem],
                            warning: Bool = false, showCount: Bool = true,
                            nextChange: Date? = nil) -> HistoryRow? {
        guard let first = targets.first else { return nil }
        let count = targets.count
        let needsAttention = warning && first.progress.folderIssue != nil
        let title: String
        if needsAttention {
            title = count == 1 ? first.progress.folderNote : "Folder sync issues in \(count) accounts"
        } else if warning {
            title = count == 1 ? first.progress.folderNote : "Folders paused in \(count) accounts"
        } else if count == 1 {
            title = first.progress.inboxTitle
        } else if targets.allSatisfy({ $0.progress.rechecked != nil }) {
            title = "Mail recheck in \(count) accounts"
        } else if targets.allSatisfy({ $0.progress.rechecked == nil }) {
            title = "Older mail in \(count) accounts"
        } else {
            title = "Mail history in \(count) accounts"
        }
        let name = count == 1 && accountId == nil && accounts.count > 1 ? first.account.shortName : nil
        let notice = HistoryNotice(title: title, name: name, needsAttention: needsAttention,
                                   accounts: targets.map(\.account),
                                   retryAt: warning ? targets.compactMap { $0.progress.retryAt }.min() : nil)
        let detail = targets.map { "\($0.account.shortName) · \($0.progress.note)" }.joined(separator: "\n")
        let fallback = warning && showCount ? (count == 1 ? first.progress.title : "Mail history pending") : nil
        return HistoryRow(notice: notice, count: showCount ? historyCount(targets) ?? fallback : nil, detail: detail,
                          refreshAt: nextChange ?? targets.compactMap { $0.progress.resumeAt }.min())
    }

    private func historyCount(_ items: [HistoryItem]) -> String? {
        // A recheck adds no messages to the cache by itself. Keep the full
        // device count stable when one listing switches to verification.
        func total(_ counts: [Int?], _ unit: String) -> String? {
            guard !counts.isEmpty else { return nil }
            var sum = 0
            for count in counts {
                guard let count, count <= Int.max - sum else { return nil }
                sum += count
            }
            return "\(sum.formatted()) \(unit)"
        }
        let active = items.filter { $0.progress.hasListing }
        let checking = active.filter { $0.progress.rechecked != nil }
        let checked = total(checking.map(\.progress.rechecked), "checked")
        let stored = checking.count == active.count ? nil : total(active.map(\.progress.messages), "on device")
        // A total must cover the same mailboxes and kind of work as the count.
        let comparable = checking.isEmpty || checking.count == active.count
        let differs = active.contains { $0.progress.gmailTotal != ($0.progress.rechecked ?? $0.progress.messages) }
        let gmail = comparable && differs ? total(active.map(\.progress.gmailTotal), "in Gmail") : nil
        let parts = [checked, stored, gmail].compactMap { $0 }
        guard !parts.isEmpty else { return nil }
        let detail = parts.joined(separator: " · ")
        let covered = stored == nil ? checking : active
        if covered.count == items.count { return detail }
        let scope = covered.count == 1 ? covered[0].account.shortName : "\(covered.count) accounts"
        return "\(scope) · \(detail)"
    }

    func openHistorySettings(_ notice: HistoryNotice, at now: Date = .now) {
        guard sheet == nil, historyRows(at: now).contains(where: { $0.notice == notice }) else { return }
        settingsGroup = notice.accounts
        syncSettingsAccount = notice.destination
        sheet = .accounts
    }

    // Keep the group the user opened together while individual imports
    // finish. The mailbox switcher and the inbox keep their usual order.
    private(set) var settingsGroup = [MailAccount]()

    private func inSettingsGroup(_ account: MailAccount?) -> Bool {
        guard let account, isCurrent(account) else { return false }
        return settingsGroup.contains { $0.id == account.id }
    }

    var accountsInSettings: [MailAccount] {
        guard !settingsGroup.isEmpty else { return accounts }
        let first = Set(settingsGroup.map(\.id))
        return settingsGroup + accounts.filter { !first.contains($0.id) }
    }

    func lastSyncNote(_ account: MailAccount, at now: Date = .now) -> String? {
        guard !account.sample, isCurrent(account) else { return nil }
        return lastChecks[account.id]?.note(at: now)
    }

    func noteLastCheck(_ status: MailStatus, for account: MailAccount, at now: Date = .now) {
        guard isCurrent(account), !account.sample else { return }
        let pause = status.retryAfter.map { Date(timeIntervalSince1970: TimeInterval($0)) }
            .flatMap { $0 > now && $0 <= .distantFuture ? $0 : nil }
        if savedProviderPauses[account.id] != pause { savedProviderPauses[account.id] = pause }
        // A mailbox may have coverage information before its first Inbox check.
        let coverage = MailStatus.Coverage(status, provider: account.provider)
        if mailboxCoverage[account.id] != coverage { mailboxCoverage[account.id] = coverage }
        guard let check = status.lastSync(for: account, at: now) else { return }
        if let old = lastChecks[account.id], old.inbox && old.date <= now {
            // A slow or incomplete status read must not replace an Inbox check
            // with an earlier one or the time for downloading old mail.
            guard check.inbox, check.date >= old.date else { return }
        }
        lastChecks[account.id] = check
    }

    func accountChoiceStatus(_ account: MailAccount?, at now: Date = .now) -> AccountChoiceStatus {
        guard let account, !account.sample, isCurrent(account) else { return AccountChoiceStatus() }
        let sync = accountSyncStatus(account, at: now)
        let issue = AccountAttention.summary(for: account, offer: addressChanges[account.id],
                                             issue: sync?.attentionMessage, status: nil, now: now)
        return AccountChoiceStatus(check: lastChecks[account.id], issue: issue, pause: sync?.pauseLabel,
                                   checking: checkingInbox(account), at: now)
    }

    var addressChanges = [String: AddressChange]()

    struct SyncIssue: Equatable {
        let account: MailAccount
        let message: String
        var pause: Date?
        var isProviderPause: Bool { message == MailFailure(code: "rateLimited").errorDescription }
        var attentionMessage: String? { isProviderPause && pause != nil ? nil : message }
        var symbol: String {
            if message == MailFailure(code: "offline").errorDescription { return "wifi.slash" }
            return isProviderPause ? "clock" : "exclamationmark.triangle"
        }
        var pauseLabel: String? {
            guard let pause else { return nil }
            let today = Calendar.current.isDateInToday(pause)
            return "Refresh paused until \(pause.formatted(date: today ? .omitted : .abbreviated, time: .shortened))"
        }
        var displayMessage: String { isProviderPause ? pauseLabel ?? message : message }
    }

    func accountSyncStatus(_ account: MailAccount, at now: Date) -> SyncIssue? {
        guard let message = syncIssues[account.id] else { return nil }
        let issue = SyncIssue(account: account, message: message, pause: nil)
        guard issue.isProviderPause, timedRateLimits.contains(account.id) else { return issue }
        if offlineAccounts.contains(account.id) || mailboxCoverage[account.id]?.offline == true,
           let offline = MailFailure(code: "offline").errorDescription {
            return SyncIssue(account: account, message: offline, pause: nil)
        }
        guard let until = syncRecovery.providerPause(account, at: now), until > now else { return nil }
        return SyncIssue(account: account, message: message, pause: until)
    }

    var visibleSyncIssues: [SyncIssue] { syncIssuesInScope(at: .now) }

    func syncIssuesInScope(at now: Date) -> [SyncIssue] {
        var blocked = [SyncIssue]()
        var changes = [SyncIssue]()
        var pauses = [SyncIssue]()
        for account in accounts where accountId == nil || accountId == account.id {
            let sync = accountSyncStatus(account, at: now)
            let issue = sync?.attentionMessage ?? (offlineAccounts.contains(account.id)
                ? MailFailure(code: "offline").errorDescription : nil)
            let offer = addressChanges[account.id]
            guard let message = AccountAttention.summary(for: account, offer: offer, issue: issue,
                                                          status: mailFailures[account.id], now: now) ?? sync?.message else { continue }
            let warning = SyncIssue(account: account, message: message, pause: syncRecovery.providerPause(account, at: now))
            // A failed change in another mailbox must not hide a stopped inbox.
            if issue != nil || offer?.matches(account, at: now) == true {
                blocked.append(warning)
            } else if warning.attentionMessage == nil {
                pauses.append(warning)
            } else {
                changes.append(warning)
            }
        }
        return blocked + changes + pauses
    }

    var visibleSyncIssue: SyncIssue? { visibleSyncIssues.first }

    enum InboxRecovery: String {
        case retry = "Retry"
        case checking = "Checking…"
        case signIn = "Sign in"
        case settings = "Accounts"

        func label(for account: MailAccount) -> String {
            switch self {
            case .retry: "Retry checking \(account.email)"
            case .checking: "Checking \(account.email)"
            case .signIn: account.reconnectLabel
            case .settings: "Account settings for \(account.shortName)"
            }
        }
    }

    func inboxRecovery(for issue: SyncIssue) -> InboxRecovery {
        let account = issue.account
        guard connected, !isDemo, sheet == nil, !account.sample, isCurrent(account) else { return .settings }
        if canRenewInbox(account) { return .signIn }
        guard issue.message == MailFailure(code: "offline").errorDescription else { return .settings }
        if checkingInbox(account) { return .checking }
        return canRefresh(account) && !signingIn ? .retry : .settings
    }

    func recoverInbox(_ issue: SyncIssue, with action: InboxRecovery, pull: MailPull? = nil) {
        // The retry deadline can pass while the button is pressed. Only act
        // on the same mailbox, problem and recovery action.
        let visible = visibleSyncIssues
        guard sheet == nil, visible.count == 1, let current = visible.first,
              current.account == issue.account, current.message == issue.message,
              inboxRecovery(for: current) == action else { return }
        switch action {
        case .retry: refresh(only: [issue.account.id], pull: pull)
        case .signIn: renewInbox(issue.account)
        case .settings: openSyncSettings(issue)
        case .checking: break
        }
    }

    private(set) var syncSettingsAccount: String?

    func openSyncSettings(_ issue: SyncIssue) {
        guard sheet == nil, visibleSyncIssues.contains(where: { $0.account == issue.account }) else { return }
        settingsGroup = [issue.account]
        syncSettingsAccount = issue.account.id
        sheet = .accounts
    }

    var syncing = false
    private var visibleRefreshes = [String: RefreshTarget]()
    var showsRefreshProgress: Bool {
        !visibleRefreshes.isEmpty && accounts.contains {
            !$0.sample && (accountId == nil || accountId == $0.id) && visibleRefreshes[$0.id] == RefreshTarget($0)
        }
    }
    private var refreshingMailboxes = Set<String>()
    private struct RefreshTarget: Equatable {
        let email: String
        let provider: MailProvider

        init(_ account: MailAccount) {
            email = account.email
            provider = account.provider
        }
    }
    private var requestedMailboxes = [String: RefreshTarget]()
    // A page already in flight can't include a new request. Keep it until
    // this login starts its next page, even if a timer also queues that page.
    @ObservationIgnored private var pendingInboxChecks = [String: RefreshTarget]()

    private func takeInboxChecks() -> RefreshIntent {
        defer { pendingInboxChecks.removeAll() }
        return .inboxes(Set(accounts.compactMap { account in
            pendingInboxChecks[account.id] == RefreshTarget(account) ? account.id : nil
        }))
    }

    func checkingInbox(_ account: MailAccount) -> Bool {
        !account.sample && isCurrent(account) &&
            (refreshingMailboxes.contains(account.id) || requestedMailboxes[account.id] == RefreshTarget(account))
    }

    func canRefresh(_ account: MailAccount) -> Bool {
        !account.sample && !removingAccount && !changingAddress && isCurrent(account) &&
            !checkingInbox(account) && !pausedByProvider().contains(account.id)
    }

    private func takeMailboxRequests() -> Set<String> {
        guard !requestedMailboxes.isEmpty else { return [] }
        let requests = requestedMailboxes
        requestedMailboxes.removeAll()
        return Set(accounts.compactMap { account in
            requests[account.id] == RefreshTarget(account) && canRefresh(account) ? account.id : nil
        })
    }

    var ticking = false
    enum ProviderSearch { case idle, searching, partial, interrupted }
    private struct OnlinePage {
        enum Next { case retry, more, done }
        var next = Next.retry
        var limited = false
        var incomplete = false
    }
    private var onlinePages = [MailAccount: OnlinePage]()
    private enum OnlineStart { case none, afterLocalResults, onRequest }
    private var onlineStart = OnlineStart.none
    @ObservationIgnored var readProviderPage: ProviderPage?
    enum SearchControl: Hashable { case search, more, retry }
    private struct OnlineRequest {
        let controls: [SearchControl]
        let active: SearchControl?
    }
    private var onlineRequest: OnlineRequest?
    private var searchingOnline: Bool { onlineRequest != nil }
    var onlineControls: [SearchControl] {
        // Preserve the same controls through all per-account state changes.
        if let onlineRequest { return onlineRequest.controls }
        if onlineStart == .onRequest && !query.isEmpty && !onlineAccounts.isEmpty { return [.search] }
        var result = [SearchControl]()
        if hasMoreOnline { result.append(.more) }
        if providerSearch == .interrupted { result.append(.retry) }
        return result
    }
    var activeOnlineControl: SearchControl? { onlineRequest?.active }
    private var onlineAccounts: [MailAccount] {
        accounts.filter { !$0.sample && !$0.provider.isStandard && (accountId == nil || accountId == $0.id) }
    }
    var hasMoreOnline: Bool { onlinePages.values.contains { $0.next == .more } }
    var onlineSearchLimited: Bool { onlinePages.values.contains { $0.limited } }
    var providerSearch: ProviderSearch {
        if searchingOnline { return .searching }
        if onlinePages.values.contains(where: { $0.next == .retry }) { return .interrupted }
        // The list can clear a provisional hit after a manual body download
        // or sync. A provider limit, in contrast, survives that refresh.
        if hasMoreOnline || onlineSearchLimited || (incomplete && onlinePages.values.contains(where: { $0.incomplete })) {
            return .partial
        }
        return .idle
    }
    var remoteLimited: Bool { providerSearch == .partial || providerSearch == .interrupted }
    var searchCoverageIncomplete: Bool { incomplete || offline || providerSearch != .idle }
    var emptyListTitle: String {
        if query.isEmpty && folder == .unreadInbox {
            return incomplete || offline ? "No unread mail here on this device" : "No unread mail in Inbox"
        }
        if query.isEmpty { return "No conversations" }
        // The narrow search field can hide the word a shorter suggestion drops.
        if shorterQuery != nil, onlinePages.isEmpty,
           let phrase = MailSearchFlags(query).removingFlags, phrase.count <= 64 {
            return "No matches for “\(phrase)” on this device"
        }
        if onlinePages.isEmpty { return "No matches on this device" }
        return searchCoverageIncomplete ? "No matches on this device" : "No matches"
    }
    private(set) var snoozeRequest: SnoozeRequest?
    var snoozeKeys: [MailKey] { snoozeRequest?.keys ?? [] }
    var followUpTarget: FollowUpTarget?
    var threadFollowUps: ThreadFollowUps?
    /// Asks an open reader to read its follow-ups again.
    private(set) var followUpRefresh: UInt64 = 0
    private(set) var contactRefresh: UInt64 = 0
    var selecting = false
    var drafts: [MailDraftRow] = []
    var moreDrafts = false
    var delivery: [String: DeliveryIssues] = [:]
    @ObservationIgnored private var sideGeneration = 0
    @ObservationIgnored private var draftLoadGeneration: Int?
    private static let maxDraftOffset = 10_000
    #if os(iOS)
    let refreshSchedule = MailRefreshSchedule()
    #endif
    private(set) var queuedReplyKeys = Set<MailKey>()
    var outbox: [MailQueue] = [] {
        didSet {
            refreshSendNotices()
            // Index once per outbox change, including sends still in the undo window.
            queuedReplyKeys = Set(outbox.compactMap { item -> MailKey? in
                guard item.state == "queued", let thread = item.threadId,
                      !thread.allSatisfy(\.isWhitespace),
                      !item.accountId.allSatisfy(\.isWhitespace) else { return nil }
                return MailKey(accountId: item.accountId, threadId: thread)
            })
        }
    }
    var notice: Notice? {
        didSet {
            guard notice == nil, let oldValue else { return }
            // Dismissing a send keeps ⌘Z, but its button must not come back.
            if let index = undoEntries.firstIndex(where: { $0.send != nil && $0.id == oldValue.receipt }) {
                undoEntries[index].send?.dismissed = true
            }
            offerSendNotice()
        }
    }
    var failure: String?
    // Visiting Drafts or Outbox from a reply should preserve the unified inbox.
    private(set) var replyListAccount: String?

    struct DraftLocation {
        let key: MailDraftRow.Key
        let account: String?
        let loaded: Int
        let scope: UInt64
    }
    private(set) var draftLocation: DraftLocation?
    enum OutboxLoad: Equatable { case loading, loaded, failed }
    private(set) var outboxLoad: OutboxLoad = .loading
    private(set) var outboxThread: MailKey?
    private var requestedTimeTicket: String?
    var visibleOutbox: [MailQueue] {
        guard let outboxThread else { return outbox }
        return outbox.filter { $0.belongs(to: outboxThread) }
    }
    private var listAccount: String? { replyListAccount ?? accountId }
    @ObservationIgnored private var sheetGeneration: UInt64 = 0
    var relatedThread: ContactThread?
    private(set) var relatedRefresh: UInt64 = 0
    var sheet: Screen? {
        didSet {
            guard oldValue != sheet else { return }
            invalidateDraftVisit()
            sheetGeneration &+= 1
            if sheet == .outbox {
                outboxLoad = .loading
                sideGeneration &+= 1
            }
            if sheet != .drafts { draftLocation = nil }
            let reconnecting = oldValue == .accounts && sheet == .servers && inSettingsGroup(serverAccount)
            if sheet != .accounts && !reconnecting {
                syncSettingsAccount = nil
                settingsGroup = []
            }
            if sheet == nil { offerSendNotice() }
            if oldValue == .related { relatedThread = nil }
            if oldValue == .label { filing = nil }
            if oldValue == .snooze { snoozeRequest = nil }
            if oldValue == .chooseFrom {
                senderChoices.removeAll()
                senderSource = nil
            }
            guard oldValue == .drafts || oldValue == .outbox else { return }
            sideGeneration &+= 1
            if oldValue == .drafts {
                #if os(macOS)
                draftCommands = false
                #endif
                clearExcerpts()
            }
            if oldValue == .outbox {
                outboxThread = nil
                requestedTimeTicket = nil
            }
            if replyListAccount != nil {
                replyListAccount = nil
                Task { try? await loadSideLists() }
            }
        }
    }
    private var draftListActive = true
    private var showingExcerpts: Bool { sheet == .drafts && draftListActive }

    private func clearExcerpts() {
        drafts = drafts.map { item in
            var metadata = item
            metadata.clearPreviews()
            return metadata
        }
    }

    func draftListVisibility(active: Bool) {
        guard active != draftListActive else { return }
        draftListActive = active
        if threadDrafts != nil {
            threadDraftLoad &+= 1
            threadDrafts?.loading = false
            if active {
                Task { await loadThreadDrafts() }
            } else if let rows = threadDrafts?.rows {
                threadDrafts?.rows = rows.map { var row = $0; row.clearPreviews(); return row }
            }
        }
        guard sheet == .drafts else { return }
        sideGeneration &+= 1
        if active {
            Task { try? await loadSideLists() }
        } else {
            clearExcerpts()
        }
    }

    // First sign-in stays in the window, including while loadAccounts publishes
    // the new account and is still loading its status and folders.
    var presentedSheet: Screen? {
        if sheet == .firstServer { return nil }
        if isDemo && (sheet == .connect || sheet == .servers) { return nil }
        #if os(macOS)
        if sheet == .commands || sheet == .drafts { return nil }
        #endif
        return sheet
    }
    private var deferredCommand: PaletteEntry?
    var afterSheet: MailCommand? {
        get { deferredCommand?.command }
        set { deferredCommand = newValue.map { PaletteEntry($0, in: self) } }
    }
    @ObservationIgnored private(set) var readerRequest: UInt64 = 0 {
        didSet { invalidateDraftVisit() }
    }
    var mobileThread = false {
        didSet {
            // Resizing moves the reader beside the list without leaving the conversation.
            if mobileThread != oldValue && sheet != .threadDrafts { invalidateDraftVisit() }
            if oldValue && !mobileThread { endReadVisitIfHidden() }
            cancelReaderDelay()
        }
    }
    var readerPresented = false {
        didSet {
            #if os(macOS)
            if !readerPresented { releaseReaderFrame() }
            #endif
            if readerPresented != oldValue { invalidateDraftVisit() }
            if !readerPresented && !showsSplitReader { revealLatest() }
            if oldValue && !readerPresented { endReadVisitIfHidden() }
        }
    }
    #if os(macOS)
    var contactLayout: ContactVisibility.Layout = .standard
    var narrowReplyContact = false
    #endif
    var showsSplitReader = false {
        didSet {
            if showsSplitReader != oldValue && sheet != .threadDrafts { invalidateDraftVisit() }
            if oldValue && !showsSplitReader { endReadVisitIfHidden() }
        }
    }
    var readerVisible: Bool { mobileThread || readerPresented || showsSplitReader }
    private var waitingMessages: [MailMessage]?
    var hasNewMessage: Bool { waitingMessages != nil }

    func revealLatest() {
        guard let latest = waitingMessages else { return }
        waitingMessages = nil
        messages = latest
        summary = nil
        prepareReplies()
    }

    // Escape may arrive before the first frame of a compact reader.
    var openingMobileReader: Bool { mobileThread || readerDelay != nil }

    // A completed back gesture releases the command target. A cancelled
    // gesture and a change of size class both keep the live selection.
    func leaveReader() {
        mobileThread = false
        threadTask?.cancel()
        messageGeneration += 1
        selection = nil
        messages = []
        summary = nil
    }

    #if os(iOS)
    func selectConversation(_ key: MailKey, besideList: Bool) {
        if besideList { readerRequest &+= 1 }
        open(key, showMobile: !besideList)
        if selection == key { requestReadVisit() }
    }
    #endif
    var enabledAI = Set<String>() {
        didSet {
            if let id = selection?.accountId, oldValue.contains(id), !enabledAI.contains(id) {
                summary = nil
            }
        }
    }
    var deviceMailboxes = Set<String>()
    var preparingMailboxes = Set<String>()
    var preparedReplies: [MailKey: MailProposal] = [:]
    @ObservationIgnored var preparationTask: Task<Void, Never>?
    var summary: MailProposal? {
        didSet {
            if summary == nil { cancelSummary() }
            if sourceID != nil { sourceID = nil }
        }
    }
    private var summaryTask: Task<Void, Never>?
    var summaryLoading: Bool { summaryTask != nil }
    var serverAccount: MailAccount?
    var setupAccount: String?
    var labelContext: LabelContext?
    @ObservationIgnored var writeSavedSearch: @MainActor (MailEngine, MailRequest) async throws -> Void = {
        try await $0.perform($1)
    }
    @ObservationIgnored var readSavedSearches: @MainActor (MailEngine, MailRequest) async throws -> [SavedSearch] = {
        try await $0.call($1)
    }

    private struct SearchList {
        let account: String?
        let rows: [SavedSearch]
        var needsRefresh = false
    }
    private var savedList: SearchList?
    var savedSearches: [SavedSearch] { savedList?.account == folderAccountId ? savedList?.rows ?? [] : [] }
    var savedSearchNeedsRefresh: Bool { savedList?.account == folderAccountId && savedList?.needsRefresh == true }
    private(set) var savedSearchRevision: UInt64 = 0
    @ObservationIgnored private var savedRead: UInt64 = 0

    private func invalidateSavedSearches(keepFolder: Bool = false) {
        // A temporary filter changes where Save writes, not the folders or
        // bookmarks from which the user started searching.
        if !keepFolder || savedList?.account != folderAccountId { savedList = nil }
        savedRead &+= 1
        savedSearchRevision &+= 1
    }
    var sourceID: String?
    var searchFocus = false
    var editingSearch = false

    func trySuggestedSearch(_ suggestion: String) {
        let original = query
        guard suggestion != original else { return }
        search(suggestion)
        #if os(macOS)
        queryBeforeSuggestion = original
        #endif
    }

    #if os(macOS)
    private var queryBeforeSuggestion: String?
    var searchEscapeTitle: String { queryBeforeSuggestion == nil ? "Close search" : "Back to previous search" }

    func escapeSearch() {
        if let original = queryBeforeSuggestion {
            search(original)
            searchFocus = true
        } else {
            closeSearch()
            searchFocus = false
        }
    }

    /// Leave one layer at a time. In split view the reader is always visible.
    func escapeInbox() -> Bool {
        if sheet == .drafts {
            if showingCommands { showingCommands = false } else { sheet = nil }
            return true
        }
        if selecting || !marked.isEmpty {
            clearMarks()
        } else if readerPresented && !showsSplitReader {
            readerPresented = false
        } else if !query.isEmpty || filteringSearch {
            escapeSearch()
        } else if folder == .unreadInbox {
            navigate(.inbox, account: accountId)
        } else {
            return false
        }
        return true
    }
    #endif
    private(set) var selectedRow: MailRow?

    // A new page should not invalidate the reader when only other
    // conversations changed.
    private func updateSelectedRow() {
        let next = selection.flatMap { key in
            rows.first { $0.id == key } ?? (readerVisible && readInFilter?.row.id == key ? readInFilter?.row : nil)
        }
        // A draft that was sent or discarded elsewhere is reported by the next open.
        if selectedRow?.hasDraft == true && next == nil { invalidateDraftVisit() }
        if selectedRow != next { selectedRow = next }
    }

    // A nil selection includes every mailbox. With a single connection we can still
    // name it, without narrowing the selection when a second account is added.
    func displayedAccount(_ id: String?) -> MailAccount? {
        if let id { return accounts.first { $0.id == id } }
        return accounts.count == 1 ? accounts.first : nil
    }

    var mailboxHeading: String {
        displayedAccount(accountId).map(mailboxName) ?? "All accounts"
    }

    var selectedAccount: MailAccount? { accounts.first { $0.id == accountId } }
    var currentAccount: MailAccount? { accounts.first { $0.id == selection?.accountId } ?? selectedAccount }
    var isSample: Bool { !accounts.isEmpty && accounts.allSatisfy(\.sample) }
    /// Sample mail can predate the first connected account. Don't offer a simulated
    /// sender from All accounts once there is a mailbox that can deliver mail.
    var newMessageAccounts: [MailAccount] {
        if let accountId { return accounts.filter { $0.id == accountId } }
        let connected = accounts.filter { !$0.sample }
        return connected.isEmpty ? accounts : connected
    }

    func mailboxName(_ account: MailAccount) -> String {
        account.sample && !isSample ? account.sampleLabel : account.shortName
    }
    var activeKeys: [MailKey] {
        if selecting || !marked.isEmpty { return Array(marked) }
        return selection.map { [$0] } ?? []
    }

    // A single engine mutation has one Undo receipt and accepts at most 500 threads.
    private static let selectionLimit = 500

    func clearMarks() {
        marked.removeAll()
        selecting = false
    }

    func toggleMark(_ key: MailKey) {
        if marked.remove(key) != nil { return }
        guard !departing.contains(key), rows.contains(where: { $0.id == key }) else { return }
        guard marked.count < Self.selectionLimit else {
            announce("Select up to 500 conversations at a time.")
            return
        }
        marked.insert(key)
    }

    func markRange(through key: MailKey) {
        guard let start = rows.firstIndex(where: { $0.id == selection }),
              let end = rows.firstIndex(where: { $0.id == key }) else { return }
        let keys = rows[min(start, end)...max(start, end)].lazy.map(\.id)
        let next = marked.union(keys).subtracting(departing)
        guard next.count <= Self.selectionLimit else {
            announce("Select up to 500 conversations at a time.")
            return
        }
        marked = next
    }

    var selectLoadedTitle: String {
        let count = navigableRows.count
        if count > Self.selectionLimit { return "Select first 500" }
        if more || incomplete || hasMoreOnline { return "Select all loaded" }
        return "Select all"
    }

    var canSelectLoaded: Bool {
        !working && editor == nil && pendingEditor == nil && !navigableRows.isEmpty &&
            (showsSplitReader || (!readerPresented && !mobileThread))
    }

    func selectLoaded() {
        guard canSelectLoaded else { return }
        let keys = Set(navigableRows.prefix(Self.selectionLimit).map(\.id))
        guard marked.isSubset(of: keys) else {
            announce("Clear the selection before choosing the first 500.")
            return
        }
        selecting = true
        marked = keys
    }
    var searchScope: String { selectedAccount.map(mailboxName) ?? "All accounts" }
    var heading: String { query.isEmpty ? folder.title : "Search" }
    private struct UndoEntry {
        let token = UUID()
        var id: String?
        var accounts: Set<String>
        var anchor: MailKey?
        var discard: DiscardedDraft? = nil
        var discardRequested = false
        var followUp: FollowUpEdit? = nil
        var archive: (group: UUID, text: String)?
        var readFromUnread: MailWindow.Anchor?
        var send: QueuedSend? = nil
        func applies(to scope: String?) -> Bool {
            guard let scope else { return true }
            return accounts == [scope]
        }
    }
    private var undoEntries = [UndoEntry]()
    @ObservationIgnored private var archiveNumber = 0
    @ObservationIgnored private var sendNumber = 0
    @ObservationIgnored private var sendRecovery: UUID?
    @ObservationIgnored private(set) var pendingOutboxEdits = 0
    @ObservationIgnored private(set) var outboxFailures: UInt64 = 0
    /// Cancellations that finished without reopening the message, until each is shown.
    @ObservationIgnored private var sendOutcomes = [(account: MailAccount, canceled: Bool)]()
    @ObservationIgnored private var sendOffer: Task<Void, Never>?
    var undo: [String] { undoEntries.filter { $0.applies(to: accountId) }.compactMap(\.id) }
    // The token stays with a queued edit when its receipt arrives.
    var undoToken: UUID? {
        guard let entry = nextUndo(nil), canRequestUndo(entry) else { return nil }
        return entry.token
    }
    var canUndo: Bool { undoToken != nil }
    // After the notice closes, offer the same move only while it is still the
    // next undo in this mailbox. A different edit must never inherit its button.
    var lastDoneMove: (receipt: String, description: String)? {
        guard notice == nil, let entry = nextUndo(nil), let archive = entry.archive,
              let receipt = entry.id, canRequestUndo(entry) else { return nil }
        return (receipt, archive.text)
    }
    var draftDiscardNotice: Bool {
        guard let notice, let discardNotice, notice.id == discardNotice.id else { return false }
        return listAccount == nil || listAccount == discardNotice.account.id
    }

    // A Drafts shortcut cannot act on an unseen inbox edit.
    var draftUndoReceipt: String? {
        guard sheet == .drafts, let receipt = notice?.receipt, let entry = nextUndo(nil),
              entry.id == receipt, entry.applies(to: listAccount), canRequestUndo(entry) else { return nil }
        return receipt
    }

    func undoNotice(_ shown: Notice) {
        guard notice?.id == shown.id, let receipt = shown.receipt else { return }
        #if os(macOS)
        if sheet == .drafts && shown.sendDeadline != nil { sheet = nil }
        #endif
        undoLast(receipt)
    }

    func undoShortcutTargets(_ receipt: String) -> Bool {
        guard let entry = nextUndo(nil), entry.id == receipt else { return false }
        return canRequestUndo(entry)
    }
    private var undoing = Set<UUID>()
    @ObservationIgnored private var editTask: Task<Void, Never>?
    var hasPendingEdits: Bool { editTask != nil }
    @ObservationIgnored private(set) var editFailures: UInt64 = 0
    // The list remains a real store snapshot. Skip departing rows until the next snapshot omits them.
    private var departing = Set<MailKey>()
    private var navigableRows: [MailRow] { departing.isEmpty ? rows : rows.filter { !departing.contains($0.id) } }
    @ObservationIgnored private var needsReload = false
    @ObservationIgnored private(set) var pendingInboxRefresh: Task<Void, Never>?
    @ObservationIgnored private var localSearchRead: LocalSearchRead?
    @ObservationIgnored private var pendingEnd: MailKey?
    private var pendingRead: MailKey?
    @ObservationIgnored var markReadOnOpen = true
    @ObservationIgnored private var readVisitGeneration: Int?
    @ObservationIgnored private var readInFilter: (row: MailRow, index: Int)?
    @ObservationIgnored private var refreshAfterRead: MailKey?
    @ObservationIgnored private var scopeGeneration: UInt64 = 0 {
        didSet {
            resetReadVisit()
            draftLocation = nil
            if let notice, notice.restored != nil { dismissNotice(notice) }
            invalidateDraftVisit()
            closeFollowUpTime()
        }
    }
    // No origin means a normal mailbox switch. A nil account inside an origin
    // represents the combined inbox, including its original scroll position.
    private struct SearchOrigin {
        let account: MailAccount?
        let folder: MailView
        let dueOnly: Bool
        var badges: FolderBadges
        var moreDrafts: Bool
    }
    private var searchOrigin: SearchOrigin?
    var filteringSearch: Bool { searchOrigin != nil }

    // Folder buttons and their badges belong to the account outside search.
    // A nil account in the saved location means All accounts.
    var folderAccountId: String? {
        if let origin = searchOrigin { return origin.account?.id }
        return accountId
    }

    var folderBadges: FolderBadges {
        if let origin = searchOrigin, folderAccountId != listAccount { return origin.badges }
        return FolderBadges(drafts: drafts.count, outbox: outbox.count,
                            blocked: outbox.contains { $0.state == "failed" || $0.state == "uncertain" })
    }

    var folderHasMoreDrafts: Bool {
        if let origin = searchOrigin, folderAccountId != listAccount { return origin.moreDrafts }
        return moreDrafts
    }

    @ObservationIgnored private var previousSearchFocus: MailRow?
    @ObservationIgnored private var previousPageSize = 0
    var showingInbox: Bool { folder == .inbox && query.isEmpty && !filteringSearch }
    // Keep the next row too. Filing the visible conversation or receiving a
    // reply in it while searching should not send the reader back to the top.
    @ObservationIgnored private var inboxAnchors: [MailWindow.Anchor] = []

    private func returnKey(_ original: MailKey?) -> MailKey? {
        guard showingInbox, !inboxAnchors.isEmpty else { return original }
        return inboxAnchors.first { anchor in
            rows.contains { $0.id == anchor.id && $0.at == anchor.at }
        }?.id ?? rows.first { $0.at < inboxAnchors[0].at }?.id ?? rows.last?.id
    }

    #if os(macOS)
    // The list can be several screens away from the open conversation.
    // A search with no results destroys its scroll view.
    struct InboxPlace {
        let key: MailKey
        let offset: CGFloat
        let arrivals: InboxArrivals
        var atTop = false
    }
    @ObservationIgnored var inboxPlace: InboxPlace?
    @ObservationIgnored private var inboxBeforeSearch: InboxPlace?

    func takeInboxPlace() -> InboxPlace? {
        guard showingInbox, !rows.isEmpty, let place = inboxBeforeSearch else { return nil }
        inboxBeforeSearch = nil
        defer { inboxAnchors.removeAll() }
        // The last New mail jump can leave the selection pages below the top.
        if place.atTop { return .init(key: rows[0].id, offset: 0, arrivals: InboxArrivals(), atTop: true) }
        guard let key = returnKey(place.key) else { return nil }
        return key == place.key ? place : InboxPlace(key: key, offset: 0, arrivals: place.arrivals)
    }
    #elseif os(iOS)
    @ObservationIgnored private var previousReading: MailRow?
    @ObservationIgnored var firstVisible: MailKey?
    @ObservationIgnored private(set) var visibleOffset: CGFloat = 0
    @ObservationIgnored private var previousOffset: CGFloat = 0
    @ObservationIgnored private(set) var restoreOffset: CGFloat = 0
    // Clearing a request during layout must not trigger another scroll.
    // A tap in the same frame can request a different row, or the same row again.
    private(set) var inboxScrollRequest: UInt64 = 0
    @ObservationIgnored var restoreScroll: MailKey? {
        didSet { if restoreScroll != nil { inboxScrollRequest &+= 1 } }
    }
    private var arrivals = InboxArrivals()

    var newMailAbove: Bool { showingInbox && arrivals.pending && !rows.isEmpty }

    func trackVisibleRow(_ key: MailKey, offset: CGFloat, index: Int? = nil) {
        guard restoreScroll == nil else { return }
        firstVisible = key
        visibleOffset = offset
        guard showingInbox, arrivals.trackingPosition, let index = index ?? rows.firstIndex(where: { $0.id == key }),
              rows.indices.contains(index), rows[index].id == key, arrivals.reachedAny(index) else { return }
        arrivals.reached(index)
    }

    func showNewMail(visibleRows: Int = 1) {
        guard newMailAbove else { return }
        restoreOffset = 0
        restoreScroll = arrivals.target(visibleRows: visibleRows)?.key
    }

    func revealingArrival(_ key: MailKey) -> Bool {
        newMailAbove && restoreOffset == 0 && arrivals.contains(key)
    }

    private func updateInboxPosition(previous: [MailRow]) {
        guard showingInbox else { return }
        // Search clears its results before the original Inbox finishes loading.
        let returning = previousPageSize > 0
        if returning && rows.isEmpty { return }
        let visible = returning ? returnKey(previousSearchFocus?.id) : firstVisible
        // A reply can promote the row we were reading. Only the previous
        // list tells us whether we were already at the top before a refresh.
        let atTop = visible == nil || (!returning && visible == previous.first?.id)
        let moved = arrivals.update(accountId: accountId, rows: rows, atTop: atTop)
        guard arrivals.trackingPosition || !moved.isEmpty, let visible,
              let index = rows.firstIndex(where: { $0.id == visible }) else { return }
        if moved.contains(visible) {
            // A reply moved this conversation. Hold its old neighbour instead.
            guard !returning, let old = previous.firstIndex(where: { $0.id == visible }) else { return }
            let survivors = Set(rows.lazy.map(\.id)).subtracting(moved)
            let neighbor = previous.dropFirst(old + 1).first { survivors.contains($0.id) }
                ?? previous.prefix(old).reversed().first { survivors.contains($0.id) }
            restoreOffset = 0
            restoreScroll = neighbor?.id
        } else {
            if !arrivals.keys.contains(visible) { arrivals.reached(index) }
            guard !returning, !moved.isEmpty, rows.prefix(index).contains(where: { moved.contains($0.id) }) else { return }
            restoreOffset = visibleOffset
            restoreScroll = visible
        }
    }
    #endif
    @ObservationIgnored private(set) lazy var access: AccountAccess = {
        guard isDemo else { return AccountAccess() }
        return AccountAccess(host: AccountHost(vault: .unavailable), allowsSignIn: false)
    }()
    @ObservationIgnored private var loadTask: Task<Void, Never>?
    @ObservationIgnored private var threadTask: Task<Void, Never>?
    @ObservationIgnored private var readerDelay: Task<Void, Never>?
    @ObservationIgnored private var delayedImageVisit: ImageScope?
    @ObservationIgnored private var syncTask: Task<Void, Never>?
    @ObservationIgnored private var refreshEvents: AsyncStream<RefreshEvent>.Continuation?
    @ObservationIgnored private var pendingRefresh: RefreshTrigger?
    @ObservationIgnored private var remoteTask: Task<Void, Never>?
    // A cancelled read can still be draining its account's queue. It must
    // finish before an account change, but needn't block the next reader.
    @ObservationIgnored private var messageTasks: [UInt64: Task<Void, Never>] = [:]
    @ObservationIgnored private var messageRequest: UInt64 = 0
    @ObservationIgnored private var noticeTask: Task<Void, Never>?
    @ObservationIgnored private var sequence = 0
    @ObservationIgnored private var messageGeneration = 0
    // Only the change feed can acknowledge updates to the open conversation.
    // A newer list snapshot alone does not refresh its body.
    @ObservationIgnored private var observedChanges: UInt64 = 0
    private(set) var countsVersion: UInt64 = 0
    @ObservationIgnored private(set) var localCountsVersion: UInt64?

    // A local edit can finish while the change feed is paused. Keep its cursor
    // intact so a subsequent poll still refreshes other views of the thread.
    private func refreshCountsAfterEdit() {
        countsVersion &+= 1
        localCountsVersion = countsVersion
    }
    @ObservationIgnored private var lastTimeRefresh = Date.distantPast
    @ObservationIgnored private var nextDeliveryCheck = Date.distantPast
    @ObservationIgnored private var failedDeliveryPulls: [String: Date] = [:]
    @ObservationIgnored private var syncRecovery = SyncRecovery()
    @ObservationIgnored private var initializing = false
    private var removingAccount = false
    @ObservationIgnored private var changingAddress = false

    @ObservationIgnored private var alertSync = AlertSync()
    @ObservationIgnored private var pullingForAlerts = false
    @ObservationIgnored private var refreshNext = false
    /// The inbox isn't in front. An alert can request a fresh reply check.
    @ObservationIgnored var syncsForAlerts = false

    @ObservationIgnored private var retryRequired = false

    private(set) var savedInbox = false

    private nonisolated static func mailDirectory(create: Bool) throws -> URL {
        let base = try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                               appropriateFor: nil, create: create)
        return base.appendingPathComponent(Bundle.main.bundleIdentifier ?? "org.spoke.mail", isDirectory: true)
            .appendingPathComponent(MailRun.cacheFolder, isDirectory: true)
    }

    // The local Mac build defers Keychain access until the first explicit action.
    // Keep the form mounted while it opens so the typed address stays in the view.
    private(set) var openingForSetup = false

    func openInbox(fromSetup: Bool = false) async {
        guard !initializing, MailRun.openSaved() else { return }
        openingForSetup = fromSetup
        defer { openingForSetup = false }
        await start()
    }

    func start(background: Bool = false, retry: Bool = false) async {
        guard !isDemo, !MailRun.testHost, !initializing && engine == nil else { return }
        if MailRun.needsChoice {
            guard !background, loading else { return }
            initializing = true
            savedInbox = await Task.detached(priority: .userInitiated) {
                guard let path = try? Self.mailDirectory(create: false) else { return false }
                return FileManager.default.fileExists(atPath: path.appendingPathComponent("accounts.db").path)
            }.value
            initializing = false
            loading = false
            return
        }
        guard MailRun.usesCredentials else { loading = false; return }
        // Dismissing an unlock alert can reactivate the window. Only an
        // explicit retry may start another foreground attempt after failure.
        guard !retryRequired || retry else { return }
        retryRequired = false
        initializing = true
        loading = true
        defer { loading = false; initializing = false }
        do {
            let instance = try await Task.detached(priority: .userInitiated) {
                let path = try Self.mailDirectory(create: true)
                let existing = FileManager.default.fileExists(atPath: path.appendingPathComponent("accounts.db").path)
                let key = try KeyVault.rootKey(createIfMissing: !existing)
                let engine = try await MailEngine.open(directory: path, key: key)
                var values = URLResourceValues()
                values.isExcludedFromBackup = true
                var directory = path
                try directory.setResourceValues(values)
                return engine
            }.value
            engine = instance
            pairing = PairingCenter(engine: instance, allowsSetup: PairingCenter.supportsSetup)
            alerts = ReminderAlerts.Store.current.map {
                ReminderAlerts(engine: instance, center: SystemAlertCenter.shared, store: $0) { [weak self] due, shown in
                    self?.freshen(due: due, shown: shown) ?? []
                }
            }
            try await loadAccounts(atLaunch: !retry)
            failure = nil
            if accounts.isEmpty {
                alerts?.checkEmptyStore()
            } else {
                reload()
                if !background { refresh() }
            }
            // An inaccessible old token must not block offline access.
            if MailRun.usesCredentials { Task { try? await access.reconcile(engine: instance) } }
        } catch {
            await engine?.shutdown()
            engine = nil
            pairing = nil
            alerts = nil
            guard !background else { return }
            retryRequired = true
            failure = (error as? MailFailure)?.code == "storage"
                ? "Couldn’t unlock the mail cache. Unlock this device and try again."
                : "Couldn’t open the inbox. Try again. Existing mail and drafts have been left in place."
        }
    }

    typealias OverviewRead = @MainActor (MailEngine, MailRequest) async throws -> MailboxOverview

    func loadAccounts(atLaunch: Bool = false, readOverview: OverviewRead = { try await $0.call($1) }) async throws {
        guard let engine else { return }
        let values: [MailAccount] = try await engine.call(.init(op: "accounts"))
        if isDemo && (values.isEmpty || !values.allSatisfy(\.sample)) { throw MailFailure(code: "wrongAccount") }
        accounts = values.sorted { $0.id == "work" && $1.id != "work" }
        connected = !accounts.isEmpty
        if !accounts.contains(where: { $0.id == accountId }) { accountId = nil }
        var failures = [String: MailStatus]()
        var changes = [String: AddressChange]()
        var consent = Set<String>()
        var devices = Set<String>()
        var optedIn = Set<String>()
        for a in values {
            let status: MailStatus = try await engine.call(.init(op: "status", accountId: a.id))
            guard self.engine === engine else { return }
            noteLastCheck(status, for: a)
            if status.failed > 0 { failures[a.id] = status }
            if let offer = status.addressChange, offer.matches(a) { changes[a.id] = offer }
            if let issue = status.outgoingError {
                timedRateLimits.remove(a.id)
                syncIssues[a.id] = MailFailure(code: issue).errorDescription
            }
            if status.deviceModel == true { devices.insert(a.id) }
            if status.localAI {
                consent.insert(a.id)
                if (try? await preparation(for: a.id).active) == true { optedIn.insert(a.id) }
            }
        }
        guard self.engine === engine else { return }
        addressChanges = changes
        mailFailures = failures
        enabledAI = consent
        deviceMailboxes = devices
        preparationTask?.cancel()
        preparingMailboxes = optedIn
        preparedReplies.removeAll()
        try await loadSideLists(atLaunch: atLaunch, readOverview: readOverview)
    }

    #if SPOKE_TEST_HOST
    func installSample() async throws {
        guard let engine, accounts.isEmpty else { return }
        let _: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        try await loadAccounts()
        reload()
    }

    func useTestAccountHost(_ host: AccountHost) {
        access = AccountAccess(host: host)
    }
    #endif

    private var canChangeAccount: Bool {
        connected && !working && editor == nil && failure == nil
            && !removingAccount && !changingAddress && !signingIn && !loading
    }

    func canRenewInbox(_ account: MailAccount) -> Bool {
        guard !isDemo, sheet == nil, canChangeAccount, !account.provider.isStandard,
              canRefresh(account), accountChoiceStatus(account).needsSignIn else { return false }
        return access.offersSignIn(account.provider)
    }

    func renewInbox(_ account: MailAccount) {
        guard canRenewInbox(account) else { return }
        signIn(account.provider, existing: account, keepInbox: true)
    }

    func signIn(_ provider: MailProvider, existing: MailAccount? = nil, loginHint: String? = nil,
                keepInbox: Bool = false) {
        guard !isDemo, let engine, !working else { return }
        if provider.isStandard {
            serverAccount = existing
            sheet = existing == nil && accounts.isEmpty ? .firstServer : .servers
            return
        }
        let stayInInbox = keepInbox || inSettingsGroup(existing)
        working = true
        signingIn = true
        Task {
            defer { working = false; signingIn = false }
            do {
                let account = try await access.connect(provider, engine: engine, existing: existing, loginHint: loginHint)
                guard self.engine === engine else { return }
                try await loadAccounts()
                guard self.engine === engine else { return }
                try finishSignIn(account, existing: existing, keepInbox: stayInInbox)
            } catch let error as MailFailure where error.code == "addressChanged" {
                do {
                    try await loadAccounts()
                    sheet = .options
                    if addressChanges.isEmpty { show(error) }
                } catch { show(error) }
            } catch let error as MailFailure {
                failure = error.signInDescription
            } catch { show(error, fallback: "Sign-in failed. Try again.") }
        }
    }

    // Removal and address changes can fail (for example, if a draft was
    // saved in the meantime). Keep the search and its retry action in that case.
    func stopAccountWork() async {
        onlineRequest = nil
        let running = [remoteTask, syncTask].compactMap { $0 } + messageTasks.values
        for task in running { task.cancel() }
        for task in running { await task.value }
    }

    func confirmAddress(_ offer: AddressChange) async throws {
        guard let engine, !working, !removingAccount, !changingAddress, editor == nil, pendingEditor == nil,
              let account = accounts.first(where: { $0.id == offer.accountId }),
              offer.matches(account), addressChanges[account.id] == offer else { throw MailFailure(code: "conflict") }
        working = true
        changingAddress = true
        defer { working = false; changingAddress = false }
        await stopAccountWork()
        guard await waitForEdits() else { throw MailFailure(code: "conflict") }
        do {
            let status: MailStatus = try await engine.call(.init(op: "status", accountId: account.id))
            guard status.addressChange == offer, offer.matches(account), accounts.contains(account),
                  editor == nil, pendingEditor == nil else { throw MailFailure(code: "conflict") }
            let updated: MailAccount = try await engine.call(offer.request, lane: .write)
            guard updated.id == account.id, updated.provider == account.provider, !updated.sample,
                  updated.email == offer.newAddress else { throw MailFailure(code: "wrongAccount") }
        } catch {
            try? await loadAccounts()
            throw error
        }
        try await loadAccounts()
        try await loadSideLists()
        syncIssues[account.id] = "Sign in again to resume syncing."
        navigate(.inbox, account: account.id)
    }

    func remove(_ account: MailAccount, discard: Bool) async throws {
        guard !isDemo else { throw MailFailure(code: "unavailable") }
        guard let engine else { return }
        guard !removingAccount, !changingAddress else { throw MailFailure(code: "conflict") }
        removingAccount = true
        alerts?.beginRemoval(of: account.id)
        defer {
            removingAccount = false
            Task { [alerts] in await alerts?.endRemoval(of: account.id) }
        }
        await stopAccountWork()
        guard await waitForEdits() else { throw MailFailure(code: "conflict") }
        var cleanupFailure: MailFailure?
        do { try await access.remove(account, discard: discard, engine: engine) }
        catch let error as MailFailure where error.code == "cleanup" { cleanupFailure = error }
        undoEntries.removeAll { $0.accounts.contains(account.id) }
        syncIssues.removeValue(forKey: account.id)
        timedRateLimits.remove(account.id)
        lastChecks.removeValue(forKey: account.id)
        mailboxCoverage.removeValue(forKey: account.id)
        mailFailures.removeValue(forKey: account.id)
        previousSearchFocus = nil
        clearNotice()
        try await loadAccounts()
        navigate(.inbox, account: nil)
        if accounts.isEmpty { sheet = nil }
        if let cleanupFailure { throw cleanupFailure }
    }

    #if os(macOS)
    // Drafts uses the main window, so the command palette can close without
    // throwing away its selection, account scope, or loaded pages.
    private var draftCommands = false
    var showingCommands: Bool {
        get { sheet == .commands || draftCommands }
        set {
            if sheet == .drafts { draftCommands = newValue }
            else if newValue { sheet = .commands }
            else if sheet == .commands { sheet = nil }
        }
    }
    var browsingMailboxes: Bool { sheet == nil || (sheet == .drafts && !draftCommands) }
    private var activeDraftOrigin: DraftLocation? {
        guard let origin = editor?.draftOrigin, origin.scope == scopeGeneration else { return nil }
        return origin
    }

    var inDrafts: Bool { sheet == .drafts || activeDraftOrigin != nil }
    var sidebarAccountId: String? { activeDraftOrigin?.account ?? (sheet == .drafts ? listAccount : folderAccountId) }

    var canChooseAccount: Bool { canChangeAccount && browsingMailboxes }

    func chooseAccount(_ id: String?) {
        guard canChooseAccount, id != sidebarAccountId || filteringSearch,
              id == nil || accounts.contains(where: { $0.id == id }) else { return }
        if sheet == .drafts {
            replyListAccount = nil
            drafts = []
            moreDrafts = false
        }
        // Keep the folder. A search submitted in one account must not be
        // repeated against a new provider as a side effect of switching.
        navigate(folder, account: id)
    }
    #endif

    private var pendingReminderTap: ReminderTap?
    @ObservationIgnored private var receivedReminderIDs = Set<String>()
    #if os(macOS)
    @ObservationIgnored var showReminderWindow: (() -> Void)?
    #endif

    func receiveReminderTap(_ tap: ReminderTap) {
        if let store = ReminderAlerts.Store.current, store != tap.store { return }
        guard tap.expires > .now,
              receivedReminderIDs.insert(tap.store.prefix + tap.id).inserted else { return }
        pendingReminderTap = tap
        #if os(macOS)
        // A closed window has no foreground view task. Reopen it only after validation.
        if showReminderWindow != nil, let store = ReminderAlerts.Store.current, let alerts,
           !NSApp.windows.contains(where: { $0.canBecomeMain && $0.isVisible && !$0.isMiniaturized }) {
            Task { await openReminderTap(tap, store: store, alerts: alerts) }
        }
        #endif
        Task { [weak self] in
            try? await Task.sleep(until: tap.expires, clock: .continuous)
            if self?.pendingReminderTap == tap { self?.pendingReminderTap = nil }
        }
    }

    // SwiftUI cancels the lookup if a modal opens or the scene leaves the foreground.
    // On return the same unexpired tap requires another fresh lookup.
    var readyReminderTap: ReminderTap? {
        guard let tap = pendingReminderTap, tap.expires > .now,
              !loading, !initializing, connected, !working, !signingIn, !removingAccount, !changingAddress,
              editor == nil, pendingEditor == nil, sheet == nil, afterSheet == nil, failure == nil,
              replyReview == nil, threadDraftIssue == nil, !searchFocus, !editingSearch, query.isEmpty,
              !selecting, marked.isEmpty else { return nil }
        return tap
    }

    // Previews, link review and file panels can present outside Workspace.sheet.
    private static func presentingPanel() -> Bool {
        #if os(macOS)
        return NSApp.modalWindow != nil || NSApp.windows.contains { $0.isVisible && $0.attachedSheet != nil }
        #else
        return UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .contains { $0.keyWindow?.rootViewController?.presentedViewController != nil }
        #endif
    }

    func openReminderTap(_ tap: ReminderTap, store: ReminderAlerts.Store, alerts: ReminderAlerts,
                         presenting: @MainActor () -> Bool = Workspace.presentingPanel) async {
        guard !Task.isCancelled, readyReminderTap == tap, let session = engine else { return }
        guard tap.store == store else { pendingReminderTap = nil; return }
        let scope = scopeGeneration, mailboxes = accounts
        let saved = await waitForEdits()
        guard !Task.isCancelled, readyReminderTap == tap else { return }
        guard saved else { pendingReminderTap = nil; return }

        // A panel may still be dismissing when the app becomes active. Never
        // consume a tap behind it or use a lookup from before the dismissal.
        while !Task.isCancelled, readyReminderTap == tap {
            guard engine === session, accounts == mailboxes, scopeGeneration == scope,
                  !hasPendingEdits else { pendingReminderTap = nil; return }
            if presenting() {
                try? await Task.sleep(for: .milliseconds(150))
                continue
            }
            let target = await alerts.mailbox(for: tap, accounts: mailboxes)
            guard !Task.isCancelled, readyReminderTap == tap else { return }
            guard let target, engine === session, accounts == mailboxes, scopeGeneration == scope,
                  !hasPendingEdits else { pendingReminderTap = nil; return }
            if presenting() { continue }
            pendingReminderTap = nil
            navigate(.reminders, account: target, dueOnly: true)
            #if os(macOS)
            showReminderWindow?()
            #endif
            return
        }
    }

    private(set) var dueOnly = false

    var canChooseSearchAccount: Bool {
        canChangeAccount && sheet == nil && (editingSearch || filteringSearch || !query.isEmpty)
    }

    // The picker inside search keeps the words but starts with local mail.
    // Switching mailboxes must never forward the old query to another provider.
    func chooseSearchAccount(_ id: String?) {
        guard canChooseSearchAccount, id != accountId,
              id == nil || accounts.contains(where: { $0.id == id }) else { return }
        rememberSearchOrigin()
        replaceSearch(query, account: id)
    }

    private func rememberSearchOrigin() {
        if !filteringSearch {
            if query.isEmpty { rememberSearchPosition() }
            searchOrigin = SearchOrigin(account: selectedAccount, folder: folder, dueOnly: dueOnly,
                                        badges: folderBadges, moreDrafts: moreDrafts)
        } else if folderAccountId == listAccount {
            let latest = folderBadges
            searchOrigin?.badges = latest
            searchOrigin?.moreDrafts = moreDrafts
        }
    }

    private func forgetSearchOrigin() {
        searchOrigin = nil
        previousSearchFocus = nil
        previousPageSize = 0
        inboxAnchors.removeAll()
        #if os(macOS)
        inboxPlace = nil
        inboxBeforeSearch = nil
        #elseif os(iOS)
        previousReading = nil
        #endif
    }

    private func selectMailbox(_ id: String?) {
        guard accountId != id else { return }
        clearNotice()
        drafts = []
        moreDrafts = false
        outbox = []
        delivery = [:]
        accountId = id
    }

    // The folder bar and its keyboard shortcuts leave the search, without
    // turning a temporary search filter into a permanent account switch.
    func openFolder(_ view: MailView) {
        if let origin = searchOrigin {
            if view == origin.folder && !origin.dueOnly { closeSearch() }
            else { navigate(view, account: origin.account?.id) }
        } else if view == folder && !dueOnly && !query.isEmpty {
            closeSearch()
        } else {
            navigate(view, account: accountId)
        }
    }

    func openMailboxSheet(_ destination: Screen) {
        if filteringSearch { closeSearch() }
        sheet = destination
    }

    var savedSearchScope: String {
        accounts.first { $0.id == folderAccountId }.map(mailboxName) ?? "All accounts"
    }

    func savedSearchTitle(_ search: SavedSearch) -> String {
        guard folderAccountId == nil, let id = search.accountId, accounts.count > 1,
              let owner = accounts.first(where: { $0.id == id }) else { return search.name }
        return "\(search.name) · \(mailboxName(owner))"
    }

    func openSavedSearch(_ search: SavedSearch) {
        guard canChangeAccount, !savedSearchNeedsRefresh, savedSearches.contains(where: { $0 === search }),
              !search.query.isEmpty else { return }
        if sheet == .saved { sheet = nil }
        rememberSearchOrigin()
        folder = .all
        dueOnly = false
        resetOnlineSearch()
        replaceSearch(search.query, account: search.accountId)
    }

    func navigate(_ view: MailView, account: String?, search: String = "", dueOnly: Bool = false,
                  reveal: MailWindow.Anchor? = nil) {
        self.dueOnly = dueOnly
        scopeGeneration &+= 1
        pendingEnd = nil
        departing.removeAll()
        if replyListAccount != nil { sheet = nil; replyListAccount = nil }
        preparationTask?.cancel()
        preparedReplies.removeAll()
        forgetSearchOrigin()
        #if os(iOS)
        firstVisible = nil
        restoreScroll = nil
        #endif
        folder = view
        selectMailbox(account)
        query = search
        resetOnlineSearch()
        selecting = false
        selection = nil
        marked.removeAll()
        rows = []
        messages = []
        mobileThread = false
        readerPresented = false
        summary = nil
        threadTask?.cancel()
        reload(searchChange: !search.isEmpty, reveal: reveal)
        Task { try? await loadSideLists() }
    }

    @ObservationIgnored private var activityNavigation: UInt64 = 0

    func canOpenActivity(_ row: OpenActivity.Row, in scope: OpenActivity.Scope) -> Bool {
        guard let thread = row.threadId, !thread.isEmpty,
              openActivityScope(accountId: scope.accountId, revision: scope.revision) == scope,
              scope.accountId == nil || scope.accountId == row.accountId,
              let account = accounts.first(where: { $0.id == row.accountId }), account.sample == row.sample,
              !departing.contains(.init(accountId: row.accountId, threadId: thread)) else { return false }
        return connected && !loading && !initializing && !working && !signingIn &&
            !removingAccount && !changingAddress && editor == nil && pendingEditor == nil &&
            replyReview == nil && threadDrafts == nil && threadDraftReview == nil && threadDraftIssue == nil &&
            afterSheet == nil && failure == nil && (sheet == nil || sheet?.isSettings == true) &&
            !selecting && marked.isEmpty
    }

    func requestOpenActivity(_ row: OpenActivity.Row, in scope: OpenActivity.Scope) {
        guard canOpenActivity(row, in: scope) else { return }
        Task { await openActivity(row, in: scope) }
    }

    /// Resolve the cached conversation and its real list page before changing
    /// navigation. A concurrent selection, account change or draft cancels it.
    func openActivity(
        _ row: OpenActivity.Row, in scope: OpenActivity.Scope,
        read: (@MainActor (MailKey) async throws -> [MailMessage])? = nil,
        list: (@MainActor (MailWindow) async throws -> MailPage)? = nil,
        presenting: @MainActor () -> Bool = Workspace.presentingPanel
    ) async {
        guard canOpenActivity(row, in: scope), let engine, let thread = row.threadId else { return }
        activityNavigation &+= 1
        let attempt = activityNavigation
        let key = MailKey(accountId: row.accountId, threadId: thread)
        let navigation = scopeGeneration, selection = selectionVersion
        func current() -> Bool {
            !Task.isCancelled && activityNavigation == attempt &&
                scopeGeneration == navigation && selectionVersion == selection &&
                self.engine === engine && canOpenActivity(row, in: scope)
        }
        guard await waitForEdits(), current() else { return }
        do {
            let messages: [MailMessage]
            if let read { messages = try await read(key) }
            else { messages = try await engine.call(.init(op: "thread", accountId: key.accountId, threadId: key.threadId)) }
            guard current(), messages.allSatisfy({ $0.accountId == key.accountId && $0.threadId == key.threadId }) else { return }
            guard let latest = messages.last(where: { $0.folder != "drafts" }) else {
                announce("This conversation is no longer available on this device.")
                return
            }
            let anchor = MailWindow.Anchor(id: key, at: messages.filter { $0.folder != "drafts" }.map(\.at).max() ?? latest.at)
            let view: MailView = latest.folder == "trash" ? .trash : latest.folder == "snoozed" ? .snoozed : .all
            let window = MailWindow(accountId: key.accountId, view: view, query: "", visible: 60, adding: nil, reveal: anchor)
            let page: MailPage
            if let list { page = try await list(window) }
            else { page = try await window.load { try await engine.call($0) } }
            guard current(), !hasPendingEdits, page.rows.allSatisfy({ $0.accountId == key.accountId }) else { return }
            guard page.rows.contains(where: { $0.id == key }) else {
                announce("This conversation is no longer available on this device.")
                return
            }
            if sheet?.isSettings == true { sheet = nil }
            let deadline = ContinuousClock.now.advanced(by: .seconds(3))
            while presenting() {
                guard current(), ContinuousClock.now < deadline else { return }
                try await Task.sleep(for: .milliseconds(50))
            }
            guard current(), !hasPendingEdits else { return }
            navigate(view, account: key.accountId)
            // navigate starts an ordinary page read. Adopt the resolved store
            // snapshot atomically, then keep its next refresh on the usual path.
            loadTask?.cancel()
            sequence += 1
            localSearchRead = nil
            needsReload = false
            rows = page.rows
            more = page.more
            applyCoverage(page)
            fetching = false
            #if os(iOS)
            selectConversation(key, besideList: showsSplitReader)
            #else
            open(key)
            #endif
        } catch {
            if current() { announce("Couldn’t open this conversation.") }
        }
    }

    private func rememberSearchPosition() {
        previousPageSize = rows.count
        #if os(iOS)
        previousReading = showsSplitReader ? selectedRow : nil
        // Returning to the top should show the latest mail, even if the old first row moved.
        previousOffset = visibleOffset
        previousSearchFocus = folder == .inbox && firstVisible == rows.first?.id ? nil
            : firstVisible.flatMap { key in rows.first { $0.id == key } }
        let visible = previousSearchFocus?.id
        #else
        previousSearchFocus = selectedRow
        inboxBeforeSearch = showingInbox ? inboxPlace : nil
        let visible = inboxBeforeSearch.flatMap { $0.atTop ? nil : $0.key }
        #endif
        inboxAnchors.removeAll()
        if showingInbox, let visible, let index = rows.firstIndex(where: { $0.id == visible }) {
            inboxAnchors = rows[index...].prefix(2).map { .init(id: $0.id, at: $0.at) }
        }
    }

    func search(_ input: String) {
        guard query != input else { return }
        if query.isEmpty && !filteringSearch { rememberSearchPosition() }
        replaceSearch(input, account: accountId)
    }

    // Deleting the last character may just mean the user is retyping.
    // Only closing search should restore the original mailbox.
    func closeSearch() {
        guard let origin = searchOrigin else { search(""); return }
        searchOrigin = nil
        folder = origin.folder
        dueOnly = origin.dueOnly
        replaceSearch("", account: origin.account?.id)
    }

    private func replaceSearch(_ input: String, account: String?) {
        scopeGeneration &+= 1
        pendingEnd = nil
        if !departing.isEmpty { departing.removeAll() }
        #if os(iOS)
        firstVisible = nil
        restoreScroll = nil
        #endif
        readerPresented = false
        mobileThread = false
        preparationTask?.cancel()
        if accountId != account {
            preparedReplies.removeAll()
            selectMailbox(account)
            Task { try? await loadSideLists() }
        }
        query = input
        if filteringSearch && !input.isEmpty { onlineStart = .onRequest }
        summary = nil
        threadTask?.cancel()
        if selecting || !marked.isEmpty { clearMarks() }
        selection = nil
        if !messages.isEmpty { messages = [] }
        if !rows.isEmpty { rows = [] }
        let anchor = input.isEmpty && !filteringSearch ? previousSearchFocus?.id : nil
        reload(searchChange: true, focus: anchor)
    }

    // The last row can appear while a sync refresh is in progress.
    // Load the next page if that row is still last when it finishes.
    func reachedEnd(_ key: MailKey) {
        guard more, key == rows.last?.id else { return }
        if fetching { pendingEnd = key }
        else { loadMore() }
    }

    func loadMore(_ count: Int = 60) {
        guard more, !fetching, count > 0 else { return }
        reload(adding: count)
    }

    func reload(searchChange: Bool = false, adding: Int? = nil, preferred: Int? = nil, focus: MailKey? = nil,
                reveal: MailWindow.Anchor? = nil, readerEdit: UUID? = nil, keepingPage: Bool = false) {
        if adding == nil { cancelInboxRefresh() }
        loadTask?.cancel()
        sequence += 1
        needsReload = false
        localSearchRead = nil
        guard let engine, !accounts.isEmpty else { rows = []; fetching = false; return }
        let expected = sequence
        let focusVersion = selectionVersion
        let returning = query.isEmpty && !filteringSearch && previousPageSize > 0 && adding == nil
        var retain = selectedRow ?? (returning ? previousSearchFocus : nil)
        // Online hits can sort ahead of the entire visible window, including
        // marked rows and the scroll anchor. Keep its oldest hit in range.
        if !onlinePages.isEmpty, let last = rows.last { retain = last }
        let initialMarks = marked
        let markedRows = initialMarks.isEmpty || adding != nil ? [] : rows.filter { initialMarks.contains($0.id) }
        #if os(iOS)
        if returning, showsSplitReader, selection == nil, let reading = previousReading,
           reading.at < (retain?.at ?? .max) {
            retain = reading
        }
        #endif
        let bottom = returning ? inboxAnchors.last : nil
        let anchor = bottom.flatMap { $0.at < (retain?.at ?? .max) ? $0 : nil }
        let request = MailWindow(accountId: accountId, view: folder, query: query,
                                 visible: returning ? max(previousPageSize, rows.count) : rows.count,
                                 adding: adding, retaining: retain, marked: markedRows, dueOnly: dueOnly,
                                 reveal: reveal ?? anchor)
        let deadline: ContinuousClock.Instant? = searchChange && !query.isEmpty ? .now.advanced(by: .milliseconds(15)) : nil
        // A refresh can replace the debounced read. Keep the provider request
        // with the query until the first usable local result arrives.
        if searchChange && onlineStart != .onRequest {
            onlineStart = !query.isEmpty && !isSample ? .afterLocalResults : .none
        }
        // A snapshot taken after a background page is still a real read for
        // pagination. Leave the visible list or empty mailbox in place.
        pageRead = keepingPage ? .inPlace : .foreground
        let finish: @MainActor @Sendable (Result<MailPage, Error>) -> Void = { [weak self] response in
            guard let self else { return }
            var applied = false
            defer {
                if expected == sequence {
                    // Keep the list busy across consecutive reads. Only the
                    // last snapshot can decide whether to load another page.
                    let refreshSearch = localSearchRead?.needsReload == true
                    localSearchRead = nil
                    if needsReload || refreshSearch {
                        reload(keepingPage: keepingPage || applied)
                    } else {
                        fetching = false
                        if let end = pendingEnd {
                            pendingEnd = nil
                            reachedEnd(end)
                        }
                    }
                }
            }
            do {
                guard !Task.isCancelled && expected == sequence else { return }
                let page = try response.get()
                if adding == nil, page.more, selectionVersion != focusVersion,
                   let selectedRow, !page.rows.contains(where: { $0.id == selectedRow.id }) {
                    // A tap during refresh changed the row to preserve.
                    needsReload = true
                    return
                }
                if adding == nil, page.more, !marked.isSubset(of: initialMarks),
                   !marked.isSubset(of: page.rows.lazy.map(\.id)) {
                    // A selection made while the snapshot was loading needs a wider window.
                    needsReload = true
                    return
                }
                if adding != nil {
                    let seen = Set(rows.map(\.id))
                    let fresh = page.rows.filter { !seen.contains($0.id) }
                    if !fresh.isEmpty { rows.append(contentsOf: fresh) }
                } else if rows != page.rows {
                    rows = page.rows
                }
                more = page.more
                applyCoverage(page)
                applied = true
                canTryRelated = page.canTryRelated == true
                shorterQuery = rows.isEmpty && !page.more ? page.shorterQuery : nil
                if !departing.isEmpty {
                    let remaining = departing.intersection(rows.lazy.map(\.id))
                    if remaining.count != departing.count { departing = remaining }
                }
                if !marked.isEmpty {
                    let remaining = marked.intersection(rows.lazy.map(\.id))
                    if remaining.count != marked.count { marked = remaining }
                }
                let reading = readerEdit != nil && readerFiling?.token == readerEdit && showsSplitReader
                    && readerImagesVisible && selectionVersion == focusVersion ? readerFiling : nil
                // Both rows and selection update selectedRow synchronously.
                if selection != nil && selectedRow == nil {
                    threadTask?.cancel()
                    selection = nil
                    messages = []
                    summary = nil
                    mobileThread = false
                    readerPresented = false
                }
                if returning {
                    #if os(iOS)
                    if selectionVersion == focusVersion, let key = returnKey(previousSearchFocus?.id),
                       key != rows.first?.id, rows.contains(where: { $0.id == key }) {
                        restoreOffset = key == previousSearchFocus?.id ? previousOffset : 0
                        restoreScroll = key
                    }
                    if showsSplitReader, selectionVersion == focusVersion, selection == nil,
                       let key = previousReading?.id, rows.contains(where: { $0.id == key }) {
                        open(key)
                    }
                    previousReading = nil
                    inboxAnchors.removeAll()
                    #else
                    if rows.isEmpty || selectionVersion != focusVersion {
                        inboxBeforeSearch = nil
                        inboxAnchors.removeAll()
                    }
                    #endif
                    previousSearchFocus = nil
                    previousPageSize = 0
                }
                if let key = reveal?.id, selectionVersion == focusVersion {
                    guard rows.contains(where: { $0.id == key }) else {
                        if notice == nil { announce("This conversation is no longer in Inbox.") }
                        return
                    }
                    #if os(iOS)
                    selectConversation(key, besideList: showsSplitReader)
                    #else
                    open(key)
                    if selection == key, readerVisible { requestReadVisit() }
                    #endif
                    return
                }
                if let reading, let focus, focus == reading.source.key, rows.contains(where: { $0.id == focus }) {
                    open(focus)
                    restoreReader(reading, reopening: true)
                    readerFiling = nil
                } else if let reading, focus == nil, selection == nil, undoing.contains(reading.token) {
                    // The filing page beat Undo. Retain the return visit across
                    // the empty selection without starting a neighbor read.
                    readerFiling = reading
                } else if let reading, focus == nil, selection == nil, let preferred, let next = reading.next,
                          !rows.isEmpty, rows[min(preferred, rows.count - 1)].actionTarget == next.row,
                          imageScope(for: next.row.key).settings == next.settings {
                    // Outside optimistic Done, only the same neighbor at the
                    // vacated position can continue the reader after a reload.
                    open(next.row.key)
                    if selection == next.row.key {
                        readerFiling = reading
                        pendingAdvance = (messageGeneration, next, true)
                    }
                } else {
                    #if os(macOS)
                    if let focus, selectionVersion == focusVersion, rows.contains(where: { $0.id == focus }) {
                        open(focus)
                    } else if selection == nil, sendRecovery == nil {
                        // Selecting the first row during Undo would cancel the draft's reopen.
                        // The cancellation refreshes the page again when it finishes.
                        let candidates = navigableRows
                        if !candidates.isEmpty { open(candidates[min(preferred ?? 0, candidates.count - 1)].id) }
                    }
                    #endif
                }
                if onlineStart == .afterLocalResults {
                    onlineStart = .none
                    if onlinePages.isEmpty { remoteSearch() }
                }
                prepareReplies()
            } catch { if expected == sequence { show(error) } }
        }
        localSearchRead = deadline.map { _ in LocalSearchRead() }
        loadTask = engine.read(request, after: deadline, search: localSearchRead, completion: finish)
    }

    func open(_ key: MailKey, showMobile: Bool = false) {
        guard let engine, let generation = beginThreadRead(key, showMobile: showMobile) else { return }
        let request = MailRequest(op: "thread", accountId: key.accountId, threadId: key.threadId)
        threadTask = engine.read(request) { [weak self] response in
            self?.finishThreadRead(response, for: key, generation: generation)
        }
    }

    func retryThread(_ key: MailKey) {
        guard selection == key, threadFailure != nil else { return }
        let visit = failedOpen
        open(key)
        // Retry only the explicit open that failed. A passive highlight or
        // an automatic reread must not grant access to newly arrived images.
        if pendingRead == key, visit == imageScope(for: key) {
            requestReadVisit()
        }
    }

    // A refresh can replace a read before or after navigation. Only the most
    // recent read for the current selection may finish presenting the thread.
    func beginThreadRead(_ key: MailKey, showMobile: Bool) -> Int? {
        guard !departing.contains(key),
              rows.contains(where: { $0.id == key }) || (readerVisible && readInFilter?.row.id == key)
        else { return nil }
        if showMobile { readerRequest &+= 1 }
        let requested = showMobile || (readerDelay != nil && selection == key)
        let previousVisit = delayedImageVisit
        cancelReaderDelay()
        threadTask?.cancel()
        messageGeneration += 1
        let generation = messageGeneration
        preparationTask?.cancel()
        if selection != key {
            if !messages.isEmpty { messages = [] }
            summary = nil
            selection = key
        }
        pendingRead = key
        refreshAfterRead = nil
        if threadFailure != nil { threadFailure = nil }
        if requested && !mobileThread {
            // Preserve the original selection and policy revision across a refresh
            // while the compact reader is still waiting for its first frame.
            delayedImageVisit = showMobile ? imageScope(for: key) : previousVisit
            if messages.isEmpty {
                // A cached read normally finishes within a frame. Coalesce
                // that result with navigation so there is no empty reader
                // to lay out first. Slow reads still show a loading state.
                readerDelay = Task { [weak self] in
                    try? await Task.sleep(for: .milliseconds(14))
                    guard !Task.isCancelled, let self, generation == messageGeneration,
                          selection == key, selectedRow != nil else { return }
                    presentMobileReader()
                }
            } else {
                presentMobileReader()
            }
        }
        return generation
    }

    func finishThreadRead(_ response: Result<[MailMessage], Error>, for key: MailKey, generation: Int) {
        guard !Task.isCancelled, generation == messageGeneration, key == selection else { return }
        #if SPOKE_BENCHMARK
        let started = BenchmarkTiming.now
        defer { InboxBenchmark.shared.applied(key, from: started) }
        #endif
        pendingRead = nil
        #if os(macOS)
        releaseReaderFrame()
        #endif
        defer {
            finishImageAdvance()
            if threadFailure == nil { failedOpen = nil }
            if let scope = awaitingPictures, scope.key == key {
                awaitingPictures = nil
                if threadFailure == nil, !messages.isEmpty {
                    allowVisibleImages(in: scope)
                } else if messages.isEmpty {
                    failedOpen = scope
                }
            }
            if refreshAfterRead == key {
                refreshAfterRead = nil
                open(key)
            }
        }
        if readerDelay != nil { presentMobileReader() }
        switch response {
        case .failure:
            threadFailure = messages.isEmpty ? "Couldn’t open this conversation." : "Couldn’t refresh. Showing the last saved copy."
        case .success(let result):
            guard !result.isEmpty else {
                threadFailure = messages.isEmpty ? "This conversation is no longer available on this device." : "No messages found. Showing the last saved copy."
                return
            }
            guard result.allSatisfy({ $0.accountId == key.accountId && $0.threadId == key.threadId }) else {
                threadFailure = "The messages didn’t match this conversation."
                return
            }
            // Do not swap the paragraph under someone's finger when a reply
            // arrives. A removal or replacement still takes effect immediately.
            if readerVisible,
               let old = messages.last(where: { $0.folder != "drafts" }),
               let new = result.last(where: { $0.folder != "drafts" }),
               old.id != new.id,
               let lastRead = result.lastIndex(where: { $0.id == old.id }),
               result[lastRead].folder != "drafts",
               result[lastRead...].contains(where: { $0.id == new.id && $0.folder != "drafts" }) {
                let previous = result[...lastRead]
                if !messages.elementsEqual(previous) { messages = Array(previous) }
                waitingMessages = result
                markViewedMessages()
                summary = nil
                if preparedReplies[key] != nil { preparedReplies[key] = nil }
                return
            }
            if waitingMessages != nil { waitingMessages = nil }
            if messages != result {
                if summary != nil || summaryLoading {
                    let previous = messages.lazy.filter { !$0.isUnsent }
                    let next = result.lazy.filter { !$0.isUnsent }
                    if !previous.elementsEqual(next) { summary = nil }
                }
                if preparedReplies[key] != nil { preparedReplies[key] = nil }
                messages = result
            }
            markViewedMessages()
            prepareReplies()
        }
    }

    func messageLoad(for message: MailMessage) -> MessageLoad? {
        guard message.labels.contains("spoke:body-unavailable") || message.needsImageRefresh || message.canLoadFormatting,
              engine != nil, editor == nil, pendingEditor == nil,
              let account = currentAccount, accountId == nil || accountId == account.id,
              let target = MessageLoad(message, account: account), selectedRow?.id == target.key else { return nil }
        return target
    }

    // A conversation can have several visible receipts. Keep a failure on
    // the body that produced it, even while the next receipt is loading.
    private struct MessageAttempt {
        enum Retry: Equatable { case afterSync(RefreshTarget, since: Date), ready }
        var retry: Retry?
        let contentVersion: String?
        let revision: String?
        let issue: String?
        var pictures: (scope: ImageScope, receipt: MessageLoad.PictureReceipt)?

        init(_ target: MessageLoad, error: Error? = nil) {
            contentVersion = target.contentVersion
            // Flag changes can invalidate a queued request. A real provider
            // failure still needs a manual retry for the same content.
            let conflict = (error as? MailFailure)?.code == "conflict"
            let sameContent = (target.automaticFormatting || target.manualLayoutRefresh) && contentVersion != nil
            revision = sameContent && !conflict ? nil : target.revision
            issue = error.map(MessageLoad.failure)
        }
    }

    private func messageAttempt(for target: MessageLoad) -> MessageAttempt? {
        guard selection == target.key, let attempt = messageAttempts[target.messageId],
              attempt.contentVersion == target.contentVersion,
              attempt.revision == nil || attempt.revision == target.revision else { return nil }
        return attempt
    }

    func messageLoadIssue(for target: MessageLoad) -> String? {
        guard let attempt = messageAttempt(for: target), attempt.retry != .ready else { return nil }
        return attempt.issue
    }

    func formattingAction(for target: MessageLoad) -> String {
        if loadingMessage == target { return "Loading original…" }
        if target.manualLayoutRefresh, messageAttempt(for: target) != nil { return "Retry formatting" }
        return target.hasSavedLayout ? "Refresh formatting" : "Check for formatted email"
    }

    enum FormattingDelay: Equatable {
        case offline, providerRetry
    }

    private func formattingCandidate(_ target: MessageLoad) -> MailMessage? {
        guard target.automaticFormatting, target.formattingIssue == nil,
              !removingAccount, !changingAddress,
              loadingMessage == nil, readerImagesVisible, selection == target.key, imageVisit == target.key,
              let version = target.contentVersion, openedForFormatting[target.messageId] == version,
              let mail = messages.first(where: { $0.id == target.messageId }),
              messageLoad(for: mail) == target else { return nil }
        if let attempt = messageAttempt(for: target), attempt.retry != .ready { return nil }
        return mail
    }

    func formattingResumeDate(for target: MessageLoad, at now: Date = .now) -> Date? {
        // The scheduler itself isn't observable. Its provider holds are
        // published alongside the mailbox issue, even during a send error.
        access(keyPath: \.syncIssues)
        let deadline = max(syncRecovery.providerPause(target.account, at: now) ?? .distantPast,
                           savedProviderPauses[target.account.id] ?? .distantPast)
        return deadline > now ? deadline : nil
    }

    func formattingDelay(for target: MessageLoad, at now: Date = .now) -> FormattingDelay? {
        guard !target.hasSavedLayout, let mail = formattingCandidate(target), !mail.body.isEmpty else { return nil }
        if offline || offlineAccounts.contains(target.account.id) {
            // The saved offline bit can also mean the sign-in has expired.
            guard !accountChoiceStatus(target.account, at: now).needsSignIn,
                  addressChanges[target.account.id]?.matches(target.account, at: now) != true else { return nil }
            return .offline
        }
        return formattingResumeDate(for: target, at: now) == nil ? nil : .providerRetry
    }

    func canRefreshFormatting(_ target: MessageLoad) -> Bool {
        !offline && !offlineAccounts.contains(target.account.id) && formattingCandidate(target) != nil &&
            formattingResumeDate(for: target) == nil && !pausedByProvider().contains(target.account.id)
    }

    func refreshFormattingIfNeeded(_ target: MessageLoad) {
        guard canRefreshFormatting(target) else { return }
        loadMessage(target, automatic: true)
    }

    func showSenderFormatting(_ record: MailMessage, in scope: ImageScope) async {
        guard selection == scope.key, scope == imageScope(for: scope.key), readerImagesVisible,
              let version = record.contentVersion else { return }
        open(scope.key)
        await threadTask?.value
        guard !Task.isCancelled, selection == scope.key, scope == imageScope(for: scope.key),
              readerImagesVisible, threadFailure == nil,
              let updated = messages.first(where: { $0.id == record.id && $0.contentVersion == version }),
              let target = messageLoad(for: updated), target.loadForSender else { return }
        loadMessage(target)
    }

    private func cancelMessageLoad() {
        messageTasks[messageRequest]?.cancel()
        messageRequest &+= 1
        if loadingMessage != nil { loadingMessage = nil }
        if !messageAttempts.isEmpty { messageAttempts.removeAll() }
    }

    func loadMessage(_ target: MessageLoad, automatic: Bool = false) {
        guard let engine else { return }
        loadMessage(target, automatic: automatic) { current in
            try await self.access.loadMessage(target, engine: engine, isCurrent: current)
        }
    }

    @discardableResult
    func loadMessage(_ target: MessageLoad, automatic: Bool = false,
                     using fetch: @escaping @MainActor (_ isCurrent: @MainActor () -> Bool) async throws -> ProviderResult)
        -> Task<Void, Never>? {
        guard let engine, loadingMessage == nil, !removingAccount, !changingAddress else { return nil }
        messageRequest &+= 1
        let request = messageRequest
        let scope = imageScope(for: target.key)
        @MainActor func sameVisit() -> Bool {
            !Task.isCancelled && self.engine === engine && messageRequest == request && selection == target.key
                && !departing.contains(target.key)
        }
        @MainActor func current() -> Bool {
            guard sameVisit(), let record = messages.first(where: { $0.id == target.messageId }) else { return false }
            return messageLoad(for: record) == target
        }
        guard current() else { return nil }
        // A receipt opened just before a disconnect can be the first request
        // to discover it. Allow one more automatic attempt after a good sync.
        let resumeOnSync = automatic && target.automaticFormatting && messageAttempt(for: target)?.retry != .ready
        // A read flag can change the revision while authorization is pending.
        // Retain the tap for this body without replaying the obsolete request.
        messageAttempts[target.messageId] = target.manualLayoutRefresh ? MessageAttempt(target) : nil
        loadingMessage = target
        // Join the selected account's network queue after its current page.
        // Keep this request separate from a refresh spanning many mailboxes.
        let task = Task {
            defer {
                messageTasks[request] = nil
                if messageRequest == request { loadingMessage = nil }
            }
            guard current() else { return }
            do {
                let result = try await fetch(current)
                guard sameVisit() else { return }
                // The watch can deliver the formatted body before this result,
                // or a failed local read can delay it until the user retries.
                var attempt = MessageAttempt(target)
                if imageVisit == target.key, scope == imageScope(for: target.key),
                   let receipt = target.pictureReceipt(result) {
                    attempt.pictures = (scope, receipt)
                }
                if target.refreshFormatting || attempt.pictures != nil { messageAttempts[target.messageId] = attempt }
                // A reply may now cover the reader. Update the local copy
                // without interrupting the editor or requesting more mail.
                guard let record = messages.first(where: { $0.id == target.messageId }),
                      MessageLoad(record, account: target.account) == target else { return }
                if editor == nil && pendingEditor == nil { refreshVisiblePage() }
                open(target.key)
                await threadTask?.value
            } catch {
                guard current(), !(error is CancellationError) else { return }
                var attempt = MessageAttempt(target, error: error)
                if resumeOnSync, let failure = error as? MailFailure,
                   failure.code == "offline" || failure.code == "rateLimited" {
                    attempt.retry = .afterSync(RefreshTarget(target.account), since: .now)
                }
                messageAttempts[target.messageId] = attempt
                if target.refreshFormatting, let failure = error as? MailFailure,
                   failure.code == "unavailable" || failure.code == "conflict" {
                    // Pick up a newer revision or the provider's persistent reason.
                    open(target.key)
                }
            }
        }
        messageTasks[request] = task
        return task
    }

    #if os(macOS)
    // Keyboard routing and the contact panel follow the new selection immediately.
    // Give a local read one frame to arrive before laying out an empty conversation.
    private var readerFrame: Task<Void, Never>?
    var drawsReader: Bool { readerPresented && readerFrame == nil }

    private func releaseReaderFrame() {
        guard let readerFrame else { return }
        readerFrame.cancel()
        self.readerFrame = nil
    }
    #endif

    // Selection also drives prefetch, sync and list navigation. A read belongs
    // to one explicit visit and only to the revisions actually opened.
    private func requestReadVisit() {
        guard let row = selectedRow else { return }
        // A keyboard open can come after the highlighted row failed to prefetch.
        guard threadFailure == nil else {
            if readerVisible && sheet == nil && editor == nil { failedOpen = imageScope(for: row.id) }
            return
        }
        // A highlighted row can be a prefetch. Only explicit opens count,
        // including when the user leaves messages unread.
        allowVisibleImages(in: imageScope(for: row.id))
        guard markReadOnOpen else { return }
        readVisitGeneration = messageGeneration
        if pendingRead == nil { markViewedMessages() }
    }

    private func markViewedMessages() {
        guard readVisitGeneration == messageGeneration else { return }
        readVisitGeneration = nil
        #if os(macOS)
        guard sheet != .drafts else { return }
        #endif
        guard markReadOnOpen, readerVisible, let engine, var row = selectedRow, row.unread,
              !removingAccount, !changingAddress, marked.isEmpty, !selecting,
              editor == nil, pendingEditor == nil, threadFailure == nil else { return }
        let key = row.id
        let viewed = messages.compactMap { message -> ViewedMessage? in
            guard message.unread, message.accountId == key.accountId, message.threadId == key.threadId,
                  message.folder != "drafts", !message.labels.contains("spoke:body-unavailable") else { return nil }
            return ViewedMessage(id: message.id, revision: message.revision)
        }
        guard !viewed.isEmpty else { return }

        // Keep reading even when the row no longer matches Unread. The list
        // reflects the new count and the next J/K starts at the vacated row.
        let filtered = query.isEmpty ? folder == .unreadInbox : MailSearchFlags(query).contains(.unread)
        let complete = !hasNewMessage && row.count <= messages.count &&
            !messages.contains { $0.unread && $0.labels.contains("spoke:body-unavailable") }
        if complete, let index = rows.firstIndex(where: { $0.id == key }) {
            // Esc followed by U must mark unread even before the write finishes.
            row.unread = false
            if filtered { readInFilter = (row, index) }
            if rows[index].unread { rows[index].unread = false }
        }
        let request = MailRequest(op: "markViewedRead", accountId: key.accountId,
                                  threadId: key.threadId, messages: viewed)
        let scope = scopeGeneration
        let previous = editTask
        editTask = Task { [weak self] in
            await previous?.value
            guard let self, self.engine === engine else { return }
            let receipt: MailReceipt? = try? await engine.call(request, lane: .write)
            guard self.engine === engine else { return }
            let changed = receipt?.changed == 1
            if changed { self.refreshCountsAfterEdit() }
            // Refresh only a filter whose membership can change or an
            // incomplete prediction. Sync reconciles subsequent changes.
            if scope == self.scopeGeneration && (filtered || !complete || !changed) {
                self.refreshVisiblePage()
            }
        }
    }

    private func resetReadVisit() {
        cancelSummary()
        cancelMessageLoad()
        readerVisitID &+= 1
        imageVisit = nil
        readerFiling = nil
        pendingAdvance = nil
        awaitingPictures = nil
        failedOpen = nil
        if !openedPictures.isEmpty { openedPictures.removeAll() }
        if !openedForFormatting.isEmpty { openedForFormatting.removeAll() }
        readVisitGeneration = nil
        readInFilter = nil
    }

    private func endReadVisitIfHidden() {
        guard !readerVisible else { return }
        let anchor = readInFilter
        resetReadVisit()
        guard let anchor, anchor.row.id == selection,
              !rows.contains(where: { $0.id == anchor.row.id }) else { return }
        selection = nil
        messages = []
        summary = nil
        #if os(macOS)
        let remaining = navigableRows
        if !remaining.isEmpty { open(remaining[min(anchor.index, remaining.count - 1)].id) }
        #endif
    }

    func readSelection() {
        guard selectedRow != nil else { return }
        #if os(macOS)
        if !readerPresented, !showsSplitReader, pendingRead == selection, messages.isEmpty {
            readerFrame = Task { [weak self] in
                do { try await Task.sleep(for: .milliseconds(14)) }
                catch { return }
                guard !Task.isCancelled else { return }
                self?.readerFrame = nil
            }
        }
        readerPresented = true
        #else
        presentMobileReader()
        #endif
        requestReadVisit()
    }

    private func cancelReaderDelay() {
        readerDelay?.cancel()
        readerDelay = nil
        delayedImageVisit = nil
    }

    private func presentMobileReader() {
        let opening = delayedImageVisit
        // Show cached text immediately. Leave the system back gesture and
        // its interactive transition on the navigation stack.
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) { mobileThread = true }
        if let opening { allowVisibleImages(in: opening) }
    }

    func step(_ delta: Int) {
        let rows = navigableRows
        guard !rows.isEmpty else { return }
        let index = rows.firstIndex { $0.id == selection } ?? ((readInFilter?.index ?? 0) - (delta > 0 ? 1 : 0))
        let target = min(rows.count - 1, max(0, index + delta))
        #if os(iOS)
        selectConversation(rows[target].id, besideList: showsSplitReader)
        #else
        open(rows[target].id)
        if readerVisible { requestReadVisit() }
        #endif
        if more && target > rows.count - 5 && !fetching { loadMore() }
    }

    // Match the mail that was visible when a menu opened. Reading or starring a
    // message elsewhere should not invalidate an unrelated filing action.
    struct ActionSelection: Equatable {
        fileprivate let scope: UInt64
        fileprivate let targets: Set<MailRow.ActionTarget>
    }

    func actionSelection(for keys: [MailKey]) -> ActionSelection? {
        guard let first = keys.first else { return nil }
        if keys.count == 1 {
            guard let row = currentRow(for: first) else { return nil }
            return ActionSelection(scope: scopeGeneration, targets: [row.actionTarget])
        }
        let wanted = Set(keys)
        let targets = Set(rows.lazy.filter { wanted.contains($0.id) }.map(\.actionTarget))
        guard targets.count == wanted.count else { return nil }
        return ActionSelection(scope: scopeGeneration, targets: targets)
    }

    // A reader menu belongs to its conversation even with other rows marked.
    // Commands from the list belong to the selection that opened the sheet.
    private struct Filing {
        let keys: [MailKey]
        let readerVisit: UInt64?
        let selection: ActionSelection
    }
    private var filing: Filing?

    func presentFiling(for reader: MailKey? = nil) {
        guard !working, reader == nil || reader == selection else { return }
        let keys = reader.map { [$0] } ?? activeKeys
        guard let snapshot = actionSelection(for: keys) else { return }
        filing = Filing(keys: keys, readerVisit: reader == nil ? nil : readerVisitID, selection: snapshot)
        sheet = .label
    }

    var filingKeys: [MailKey] {
        guard let filing, sheet == .label, filing.selection == actionSelection(for: filing.keys) else { return [] }
        if let visit = filing.readerVisit {
            guard visit == readerVisitID, selectedRow?.id == filing.keys.first else { return [] }
        } else {
            guard Set(filing.keys) == Set(activeKeys) else { return [] }
        }
        return filing.keys
    }

    func file(_ action: MailAction, label: String) {
        let keys = filingKeys
        guard !working, !keys.isEmpty else { return }
        change(.init(op: "mutate", keys: keys, action: action), label: label,
               advance: marked.isEmpty && !selecting && action.kind == "archive",
               fromReader: filing?.readerVisit != nil)
    }

    func perform(_ action: MailAction, label: String, on keys: [MailKey]? = nil) {
        change(.init(op: "mutate", keys: keys ?? activeKeys, action: action), label: label,
               advance: keys == nil && marked.isEmpty && !selecting && action.kind == "archive",
               fromReader: keys == nil)
    }

    var canFileConversations: Bool {
        !hasNewMessage && editor == nil && pendingEditor == nil && replyReview == nil
    }

    func canMarkDone(_ keys: [MailKey]) -> Bool {
        canFileConversations && areInInbox(keys)
    }

    func currentRow(for key: MailKey) -> MailRow? {
        // A read message can remain open after it leaves the unread list.
        if let selectedRow, selectedRow.id == key { return selectedRow }
        return rows.first { $0.id == key }
    }

    func areInInbox(_ keys: [MailKey]) -> Bool {
        guard let first = keys.first else { return false }
        if keys.count == 1 { return currentRow(for: first)?.isInInbox == true }
        var remaining = Set(keys)
        for row in rows {
            guard remaining.remove(row.id) != nil else { continue }
            if !row.isInInbox { return false }
            if remaining.isEmpty { return true }
        }
        return false
    }

    struct SnoozeRequest {
        let id = UUID()
        fileprivate let keys: [MailKey]
        fileprivate let selection: ActionSelection
        fileprivate let readerVisit: UInt64?
    }

    func presentSnooze(_ keys: [MailKey], fromReader: Bool = false) {
        guard sheet != .snooze, let snapshot = actionSelection(for: keys) else { return }
        snoozeRequest = SnoozeRequest(keys: keys, selection: snapshot, readerVisit: fromReader ? readerVisitID : nil)
        sheet = .snooze
    }

    // A second tap from a dismissed picker must never submit the next request.
    func confirmSnooze(_ request: SnoozeRequest?, until date: Date) {
        guard let request, sheet == .snooze, snoozeRequest?.id == request.id else { return }
        sheet = nil
        guard request.selection == actionSelection(for: request.keys) else { return }
        if let visit = request.readerVisit {
            guard readerVisible, visit == readerVisitID, selectedRow?.id == request.keys.first else { return }
        }
        snooze(to: date, keys: request.keys, fromReader: request.readerVisit != nil)
    }

    func snooze(to date: Date, keys: [MailKey]? = nil, fromReader: Bool = false) {
        let until = Int64(date.timeIntervalSince1970)
        let label = until == 0 ? "Snooze removed" : "Snoozed until \(date.formatted(.dateTime.month(.abbreviated).day().hour().minute()))"
        change(.init(op: "snooze", keys: keys ?? activeKeys, until: until), label: label,
               fromReader: fromReader || keys == nil)
    }

    // Only the current split visit can return to the thread it filed. Keep
    // version identifiers, never message bodies or a blanket permission for Undo.
    private typealias ReaderTarget = (row: MailRow.ActionTarget, settings: UInt64)
    private struct ReaderFiling {
        enum Visit {
            case skipped
            case loading(MailRow.ActionTarget)
            case opened(pictures: [String: String], formatting: [String: String], attempts: [String: MessageAttempt])
        }
        let token: UUID
        let source: ImageScope
        var visit: Visit
        let next: ReaderTarget?
    }
    @ObservationIgnored private var readerFiling: ReaderFiling?
    @ObservationIgnored private var pendingAdvance: (generation: Int, target: ReaderTarget, confirmed: Bool)?

    private func filingVisit(in scope: ImageScope) -> ReaderFiling.Visit {
        guard imageVisit == scope.key else { return .skipped }
        if awaitingPictures == scope, pendingRead == scope.key, messages.isEmpty, let row = selectedRow {
            return .loading(row.actionTarget)
        }
        var pictures = openedPictures
        // Undo can restore a finished load, never a receipt still in flight.
        for message in messages where openedImages(in: message) {
            pictures[message.id] = message.pictures?.version
        }
        return .opened(pictures: pictures, formatting: openedForFormatting, attempts: messageAttempts)
    }

    private func restoreReader(_ edit: ReaderFiling, reopening: Bool = false) {
        guard showsSplitReader, readerImagesVisible, selection == edit.source.key,
              imageScope(for: edit.source.key).settings == edit.source.settings else { return }
        switch edit.visit {
        case .skipped:
            return
        case .loading(let row):
            // Only the first matching body of the reopened conversation can
            // complete an explicit open interrupted before any body arrived.
            guard reopening, pendingRead == row.key, messages.isEmpty, selectedRow?.actionTarget == row else { return }
            pendingAdvance = (messageGeneration, (row, edit.source.settings), true)
        case .opened(let pictures, let formatting, let attempts):
            imageVisit = edit.source.key
            openedPictures = pictures
            openedForFormatting = formatting
            messageAttempts = attempts
        }
    }

    private var advancingReader: Bool {
        guard pendingAdvance?.generation == messageGeneration, let next = pendingAdvance?.target,
              selectedRow?.actionTarget == next.row,
              imageScope(for: next.row.key).settings == next.settings else { return false }
        return true
    }

    // The list counts delivered messages. The reader can also contain a
    // saved reply, including one newer than the last delivered message.
    func matchesReaderSummary(_ row: MailRow) -> Bool {
        let delivered = messages.lazy.filter { !$0.isUnsent }
        return delivered.count == row.count && delivered.last?.at == row.at
    }

    // Either the body or the receipt can arrive first. A second Done may
    // continue the intent in between, but cannot authorize the skipped body.
    private func finishImageAdvance() {
        guard pendingAdvance?.confirmed == true, pendingRead == nil else { return }
        defer { pendingAdvance = nil }
        guard advancingReader, showsSplitReader, let row = selectedRow, !hasNewMessage,
              matchesReaderSummary(row) else { return }
        allowVisibleImages(in: imageScope(for: row.id))
    }

    private func change(_ request: MailRequest, label: String, advance: Bool = false, fromReader: Bool = false) {
        guard let engine, !removingAccount, !changingAddress, let keys = request.keys, !keys.isEmpty else { return }
        if request.action?.kind == "read", let selection, keys.contains(selection) { readVisitGeneration = nil }
        let markingDone = request.action?.kind == "archive"
        if markingDone && !canFileConversations {
            // A swipe can finish while a different conversation opens for reply.
            // Never let it file the conversation being read, composed or reviewed.
            guard !advance, pendingEditor == nil, replyReview == nil,
                  !keys.contains(where: { $0 == selection }),
                  !keys.contains(where: { $0.accountId == editor?.account.id && $0.threadId == editor?.replyThread })
            else { return }
        }
        // The row may have disappeared between the press and its action. Reserve
        // its place in the Undo order, but never send a stale Done to the store.
        let stale = markingDone && !areInInbox(keys)
        let index = rows.firstIndex { $0.id == selection }
        let anchor = selection.flatMap { keys.contains($0) ? $0 : nil }
        let scope = scopeGeneration
        let unified = accountId == nil
        let wasReading = readerPresented
        let filteredRead = markingDone && folder == .unreadInbox && query.isEmpty && keys.count == 1
            ? readInFilter?.row : nil
        var entry = UndoEntry(id: nil, accounts: Set(keys.map(\.accountId)), anchor: anchor)
        let filingAction = ["archive", "trash", "move"].contains(request.action?.kind ?? "") || request.op == "snooze"
        let next = index.flatMap { index in
            rows[(index + 1)...].first { !departing.contains($0.id) }
                ?? rows[..<index].last { !departing.contains($0.id) }
        }
        var reading: ReaderFiling?
        if filingAction, fromReader, !stale, keys.count == 1, marked.isEmpty, !selecting,
           showsSplitReader, readerUnobstructed, sheet == nil || sheet == .label,
           let anchor, imageVisit == anchor || advancingReader {
            let source = imageScope(for: anchor)
            reading = ReaderFiling(token: entry.token, source: source, visit: filingVisit(in: source),
                                   next: next.map { ($0.actionTarget, imageScope(for: $0.id).settings) })
        }
        // Capture rapid reader actions first. Even a list swipe can retire
        // the selected preview before the previous receipt or body arrives.
        if filingAction, !stale, anchor != nil { pendingAdvance = nil }
        var advanced: MailKey?
        #if os(macOS)
        if advance, !stale, folder == .inbox || folder == .unreadInbox, query.isEmpty, let anchor, index != nil {
            guard departing.insert(anchor).inserted else { return }
            advanced = anchor
            readerPresented = false
            if let next {
                open(next.id)
                if let reading, let target = reading.next, selection == next.id {
                    readerFiling = reading
                    pendingAdvance = (messageGeneration, target, false)
                }
            } else {
                threadTask?.cancel()
                selection = nil
                messages = []
                summary = nil
                readerFiling = reading
            }
        }
        #endif
        let version = selectionVersion
        if let row = filteredRead, row.id == anchor {
            entry.readFromUnread = MailWindow.Anchor(id: row.id, at: row.at)
        }
        undoEntries.append(entry)
        let previous = editTask
        editTask = Task {
            await previous?.value
            defer {
                // A rejected or unchanged edit consumes only its own queued Undo.
                if let pending = undoEntries.firstIndex(where: { $0.token == entry.token && $0.id == nil }) {
                    undoEntries.remove(at: pending)
                    if scope == scopeGeneration, let advanced {
                        departing.remove(advanced)
                        if selectionVersion == version, rows.contains(where: { $0.id == advanced }) {
                            let returning = readerFiling
                            open(advanced)
                            readerPresented = wasReading
                            if let returning, returning.token == entry.token { restoreReader(returning, reopening: true) }
                        }
                    }
                }
            }
            guard !stale, engine === self.engine, undoEntries.contains(where: { $0.token == entry.token }) else { return }
            do {
                let receipt: MailReceipt = try await engine.call(request, lane: .write)
                guard receipt.changed > 0, engine === self.engine, entry.accounts.isSubset(of: accounts.map(\.id)),
                      let pending = undoEntries.firstIndex(where: { $0.token == entry.token }) else { return }
                undoEntries[pending].id = receipt.receipt
                // A second device may have already filed part of the selection.
                // Offer Undo only in the mailboxes that actually changed.
                let affected = receipt.changedKeys ?? keys
                let affectedAccounts = Set(affected.map(\.accountId))
                if receipt.changedKeys != nil {
                    undoEntries[pending].accounts = affectedAccounts
                    if let anchor, !affected.contains(anchor) { undoEntries[pending].anchor = nil }
                }
                trimUndoHistory()
                refreshCountsAfterEdit()
                if scopeGeneration == scope {
                    if let advanced, affected.contains(advanced), readerFiling?.token == entry.token {
                        pendingAdvance?.confirmed = true
                        finishImageAdvance()
                    }
                    if !marked.isDisjoint(with: keys) {
                        marked.subtract(keys)
                        if marked.isEmpty { selecting = false }
                    }
                    if let selected = selection, keys.contains(selected), filingAction {
                        let continuing = reading?.source == imageScope(for: selected) && affected.contains(selected)
                        // A non-optimistic edit may have waited for the original
                        // body. Preserve its actual versions once available.
                        if continuing, let edit = reading, case .loading = edit.visit, awaitingPictures == nil {
                            reading?.visit = filingVisit(in: edit.source)
                        }
                        resetReadVisit()
                        updateSelectedRow()
                        mobileThread = false
                        readerPresented = false
                        if continuing, let reading, showsSplitReader, readerImagesVisible {
                            restoreReader(reading)
                            readerFiling = reading
                        }
                    }
                    reload(preferred: index, readerEdit: entry.token)
                    if let k = selection, keys.contains(k), readerPresented || mobileThread { open(k) }
                } else {
                    refreshVisiblePage()
                    if !markingDone { return }
                }
                let returningToInbox = request.action?.kind == "move" && request.action?.folder == "inbox"
                if markingDone || returningToInbox {
                    let source = unified && affectedAccounts.count == 1 ? affectedAccounts.first : nil
                    let message = Self.moveNotice(to: markingDone ? .archive : .inbox, changed: receipt.changed,
                                                  account: source, in: accounts)
                    if markingDone {
                        recordArchive(message, receipt: receipt.receipt, visible: scopeGeneration == scope)
                    } else { announce(message, receipt: receipt.receipt) }
                } else {
                    announce(label + (receipt.changed > 1 ? " · \(receipt.changed) threads" : ""), receipt: receipt.receipt)
                }
            } catch {
                if engine === self.engine {
                    editFailures &+= 1
                    if scope == scopeGeneration { show(error) }
                }
            }
        }
    }

    private func trimUndoHistory() {
        let completed = undoEntries.filter { $0.id != nil && !$0.discardRequested && !undoing.contains($0.token) }
        if completed.count > 50, let oldest = completed.first {
            if notice?.receipt == oldest.id { notice = nil }
            undoEntries.removeAll { $0.token == oldest.token }
        }
    }

    @ObservationIgnored private(set) var discardGeneration: UInt64 = 0

    @ObservationIgnored private var discardNotice: (id: UUID, account: MailAccount)?

    private func clearDiscardNotice() {
        if let discardNotice, notice?.id == discardNotice.id { notice = nil }
        discardNotice = nil
    }

    private func announceDiscard(_ text: String, account: MailAccount, receipt: String? = nil) {
        announce(text, receipt: receipt)
        if let notice { discardNotice = (notice.id, account) }
    }

    func canDiscard(_ session: EditorSession, generation: UInt64) -> Bool {
        guard generation == discardGeneration, !removingAccount, !changingAddress,
              accountId == nil || accountId == session.account.id, let engine else { return false }
        return engine === session.engine && accounts.contains(session.account)
    }

    private func forgetDiscards(where shouldForget: (UndoEntry) -> Bool) {
        let removed = undoEntries.filter { $0.discard != nil && shouldForget($0) }
        guard !removed.isEmpty else { return }
        if removed.contains(where: { $0.id == notice?.receipt }) { clearDiscardNotice() }
        undoEntries.removeAll { entry in removed.contains { $0.token == entry.token } }
    }

    private func nextUndo(_ id: String?) -> UndoEntry? {
        let last = undoEntries.last {
            $0.applies(to: accountId) && !undoing.contains($0.token) && (id == nil || $0.id == id)
        }
        // Cycling send receipts must move the keyboard shortcut with the visible button.
        if id == nil, last?.send != nil, let receipt = notice?.receipt, notice?.sendDeadline != nil,
           let shown = undoEntries.last(where: {
               $0.id == receipt && $0.send != nil && $0.applies(to: accountId) && !undoing.contains($0.token)
           }) { return shown }
        return last
    }

    // Bound attachment memory to the latest unused discard and two requested
    // recoveries. Only a settled retry can give up its slot to another request.
    private static let recoveryLimit = 2

    private func canRequestUndo(_ entry: UndoEntry) -> Bool {
        // On wake the menu may ask before the task that removes the receipt runs.
        if let send = entry.send { return send.deadline > .now }
        return entry.discard == nil || entry.discardRequested ||
            undoEntries.filter { $0.discardRequested && undoing.contains($0.token) }.count < Self.recoveryLimit
    }

    func recordDiscard(_ saved: DiscardedDraft, engine: MailEngine, generation: UInt64) {
        guard generation == discardGeneration, engine === self.engine, accounts.contains(saved.account),
              accountId == nil || accountId == saved.account.id else { return }
        forgetDiscards { !$0.discardRequested }
        let receipt = "discard-" + saved.recoveryId
        undoEntries.append(UndoEntry(id: receipt, accounts: [saved.account.id], anchor: nil, discard: saved))
        trimUndoHistory()
        announceDiscard("Draft discarded", account: saved.account, receipt: receipt)
    }

    private func restoreDiscard(_ saved: DiscardedDraft, token: UUID, engine: MailEngine,
                                using recover: @MainActor (MailRequest) async throws -> ComposeDraft) async throws {
        func current() -> Bool {
            engine === self.engine && accounts.contains(saved.account)
                && undoEntries.contains { $0.token == token }
        }
        guard current() else { return }
        let copy = try await recover(saved.request)
        guard current() else { return }
        guard saved.accepts(copy) else { throw MailFailure(code: "conflict") }
        let sender: String = try await engine.call(.init(op: "identity", accountId: saved.account.id, draft: copy))
        guard current() else { return }
        guard sender.utf8.elementsEqual(saved.sender.utf8) else { throw MailFailure(code: "wrongAccount") }

        var message = copy.threadId == nil && saved.draft.threadId != nil
            ? "Restored to Drafts as a new message." : "Restored to Drafts."
        switch (saved.draft.sendAt, saved.draft.remindAt) {
        case (.some, .some): message += " Send time and reminder cleared."
        case (.some, nil): message += " Send time cleared."
        case (nil, .some): message += " Reminder cleared."
        case (nil, nil): break
        }
        // The store applies delivery choices in the first recovery transaction.
        // Read only, since a retry may return a copy the user has already edited.
        var matched = false
        if let choice = saved.delivery,
           let restored = try? await DeliveryTracking.status(engine, account: saved.account, draft: copy.id) {
            matched = restored.pixel == choice.pixel && restored.receipt == choice.receipt
                && (!restored.pixel || restored.origin == choice.origin)
        }
        guard current() else { return }
        if !matched { message += " Check image tracking and read receipt settings." }
        forgetDiscards { $0.token == token }
        guard accountId == nil || accountId == saved.account.id else { return }
        if notice?.receipt == nil { announceDiscard(message, account: saved.account) }
        try? await loadSideLists()
    }

    func recordCleanup(_ receipt: MailReceipt, account: String) {
        guard receipt.changed > 0, accounts.contains(where: { $0.id == account }) else { return }
        refreshCountsAfterEdit()
        let anchor = selection?.accountId == account ? selection : nil
        undoEntries.append(UndoEntry(id: receipt.receipt, accounts: [account], anchor: anchor))
        trimUndoHistory()
        let visible = accountId == nil || accountId == account
        let noun = receipt.changed == 1 ? "conversation" : "conversations"
        recordArchive("Moved \(receipt.changed) \(noun) to Done", receipt: receipt.receipt, visible: visible)
        guard visible else { return }
        marked.removeAll()
        refreshVisiblePage()
    }

    // Use only the account menu's position or a fixed label. The notice can
    // outlive the row, and the undo history must not retain mail or addresses.
    static func moveNotice(to folder: MailView, changed: Int, account id: String?, in accounts: [MailAccount]) -> String {
        let action = changed == 1 ? "Moved to \(folder.title)" : "Moved \(changed) conversations to \(folder.title)"
        guard accounts.count > 1, let id, let index = accounts.firstIndex(where: { $0.id == id }) else { return action }
        let account = accounts[index]
        let label: String
        if account.sample {
            label = account.shortName
        } else if !account.provider.isStandard && accounts.filter({ $0.provider == account.provider }).count == 1 {
            label = account.provider.title
        } else {
            label = "Account \(index + 1)"
        }
        return action + " · " + label
    }

    // Only group consecutive archives while their Undo is visible. Keep labels
    // with the receipts so restoring a prior offer never reuses a newer number.
    private func recordArchive(_ text: String, receipt: String, visible: Bool) {
        guard let index = undoEntries.lastIndex(where: { $0.id == receipt }) else { return }
        // Keep a late receipt available in its original inbox without taking
        // over a notice in the mailbox the user switched to.
        guard visible else {
            undoEntries[index].archive = (UUID(), text)
            return
        }
        let group = notice?.receipt.flatMap { nextUndo($0)?.archive?.group }
        archiveNumber = group == nil ? 1 : archiveNumber + 1
        let label = archiveNumber == 1 ? text : "\(text) · #\(archiveNumber)"
        undoEntries[index].archive = (group ?? UUID(), label)
        announce(label, receipt: receipt)
    }

    private func finishUndoNotice(_ entry: UndoEntry, receipt: String, inScope: Bool) {
        guard notice?.receipt == receipt else { return }
        guard let group = entry.archive?.group,
              let earlier = undoEntries.last(where: {
                  $0.archive?.group == group && $0.applies(to: accountId) && !undoing.contains($0.token)
              }), let label = earlier.archive?.text, let id = earlier.id else {
            // Opening the thread made it read. Undo puts it in Inbox, outside the current filter.
            if inScope, folder == .unreadInbox, query.isEmpty, let restored = entry.readFromUnread,
               entry.anchor == restored.id, entry.applies(to: accountId) {
                announce("Back in Inbox", restored: restored)
            } else { notice = nil }
            return
        }
        announce(label, receipt: id)
    }

    /// True until the list shows the result, so a second press can't send the same revision again.
    func isChanging(_ followUp: FollowUp, in key: MailKey) -> Bool {
        undoEntries.contains {
            guard let edit = $0.followUp, edit.key == key else { return false }
            return edit.revision == followUp.revision || undoing.contains($0.token)
        }
    }

    func refreshFollowUps() {
        followUpRefresh &+= 1
        contactRefresh &+= 1
    }

    /// The list on screen is out of date for this draft. Its controls wait for the next one.
    private func settleFollowUp(_ draftId: String, in key: MailKey, done: Bool = false) {
        guard selection == key else { return }
        var known = threadFollowUps ?? ThreadFollowUps(key: key)
        known.settling.insert(draftId)
        if done { known.items?.removeAll { $0.draftId == draftId } }
        threadFollowUps = known
        refreshFollowUps()
    }

    private func closeFollowUpTime() {
        guard followUpTarget != nil else { return }
        followUpTarget = nil
        if sheet == .followUp { sheet = nil }
    }

    /// Receipts only work in the store that gave them out.
    private func forgetFollowUps() {
        let edits = undoEntries.filter { $0.followUp != nil }
        undoEntries.removeAll { $0.followUp != nil }
        if let receipt = notice?.receipt, edits.contains(where: { $0.id == receipt }) { notice = nil }
        closeFollowUpTime()
        threadFollowUps = nil
        refreshFollowUps()
    }

    /// Shares the edit queue, so an immediate Undo waits for the receipt it needs.
    func changeFollowUp(_ followUp: FollowUp, in key: MailKey, to time: Date?, using send: @escaping FollowUp.Send) {
        guard let engine, !removingAccount, !changingAddress, accounts.contains(where: { $0.id == key.accountId }),
              !isChanging(followUp, in: key) else { return }
        let index = rows.firstIndex { $0.id == key }
        let scope = scopeGeneration
        let entry = UndoEntry(id: nil, accounts: [key.accountId], anchor: selection == key ? key : nil,
                              followUp: FollowUpEdit(key: key, draftId: followUp.draftId,
                                                     revision: followUp.revision, send: send))
        undoEntries.append(entry)
        let previous = editTask
        editTask = Task {
            await previous?.value
            defer { undoEntries.removeAll { $0.token == entry.token && $0.id == nil } }
            @MainActor func current() -> Bool {
                engine === self.engine && accounts.contains { $0.id == key.accountId }
                    && undoEntries.contains { $0.token == entry.token }
            }
            guard current() else { return }
            let deadline = ContinuousClock.now.advanced(by: FollowUpEdit.lifetime)
            do {
                let receipt = try await followUp.change(in: key, to: time, using: send)
                guard current() else { return }
                // The engine keeps one receipt for each draft, so an earlier one no longer works.
                let replaced = undoEntries.filter {
                    $0.token != entry.token && $0.id != nil && !undoing.contains($0.token)
                        && $0.followUp?.key == key && $0.followUp?.draftId == followUp.draftId
                }
                undoEntries.removeAll { old in replaced.contains { $0.token == old.token } }
                if let shown = notice?.receipt, replaced.contains(where: { $0.id == shown }) { notice = nil }
                guard let pending = undoEntries.firstIndex(where: { $0.token == entry.token }) else { return }
                undoEntries[pending].id = receipt
                undoEntries[pending].followUp?.deadline = deadline
                settleFollowUp(followUp.draftId, in: key, done: time == nil)
                trimUndoHistory()
                expireFollowUp(entry.token, receipt: receipt, at: deadline)
                checkAlerts()
                guard scope == scopeGeneration else { refreshVisiblePage(); return }
                reload(preferred: index)
                announce(time.map { "Reminder moved to " + $0.composerText } ?? "Reminder stopped",
                         receipt: receipt, for: FollowUpEdit.lifetime)
            } catch {
                guard engine === self.engine else { return }
                editFailures &+= 1
                settleFollowUp(followUp.draftId, in: key)
                if (error as? MailFailure)?.code == "conflict" {
                    checkAlerts()
                    refreshVisiblePage()
                }
                if scope == scopeGeneration { show(error) }
            }
        }
    }

    private func expireFollowUp(_ token: UUID, receipt: String, at deadline: ContinuousClock.Instant) {
        Task { [weak self] in
            try? await Task.sleep(until: deadline, clock: .continuous)
            guard let self, !undoing.contains(token) else { return }
            undoEntries.removeAll { $0.token == token }
            if notice?.receipt == receipt { notice = nil }
        }
    }

    func undoLast(_ id: String? = nil) {
        guard let engine else { return }
        undoLast(id) { try await engine.call($0, lane: .write) }
    }

    func undoLast(_ id: String?, recovering recover: @escaping @MainActor (MailRequest) async throws -> ComposeDraft) {
        guard let engine, !removingAccount, !changingAddress, let entry = nextUndo(id) else { return }
        let token = entry.token
        if let send = entry.send {
            cancelSend(send, entry: entry, engine: engine, using: recover)
            return
        }
        let retry = entry.discardRequested
        if let saved = entry.discard, !retry {
            guard canRequestUndo(entry) else {
                announceDiscard("Drafts are still being restored. Try Undo again.", account: saved.account, receipt: entry.id)
                return
            }
            let requested = undoEntries.filter(\.discardRequested)
            if requested.count >= Self.recoveryLimit, let oldest = requested.first(where: { !undoing.contains($0.token) }) {
                forgetDiscards { $0.token == oldest.token }
            }
            guard let index = undoEntries.firstIndex(where: { $0.token == token }) else { return }
            undoEntries[index].discardRequested = true
        }
        undoing.insert(token)
        if readerFiling?.token == token { pendingAdvance = nil }
        let scope = scopeGeneration
        let version = selectionVersion
        let previous = editTask
        editTask = Task {
            await previous?.value
            defer { undoing.remove(token) }
            guard engine === self.engine,
                  let entry = undoEntries.first(where: { $0.token == token }), let receipt = entry.id else { return }
            if let key = entry.followUp?.key, !accounts.contains(where: { $0.id == key.accountId }) { return }
            do {
                if let saved = entry.discard {
                    try await restoreDiscard(saved, token: token, engine: engine, using: recover)
                    return
                }
                var answered = false
                if let edit = entry.followUp { answered = try await edit.undo(receipt) == .answered }
                else { try await engine.perform(.init(op: "undo", receipt: receipt)) }
                guard engine === self.engine else { return }
                undoEntries.removeAll { $0.token == entry.token }
                if entry.followUp == nil { refreshCountsAfterEdit() }
                finishUndoNotice(entry, receipt: receipt, inScope: scope == scopeGeneration)
                if let edit = entry.followUp {
                    settleFollowUp(edit.draftId, in: edit.key)
                    checkAlerts()
                }
                if scope == scopeGeneration {
                    if answered { announce("A reply arrived. No follow-up is needed.") }
                    if let anchor = entry.anchor { departing.remove(anchor) }
                    let stillReading = readerFiling?.token == token
                    reload(focus: version == selectionVersion || stillReading ? entry.anchor : nil, readerEdit: token)
                } else { refreshVisiblePage() }
            } catch {
                if engine === self.engine, undoEntries.contains(where: { $0.token == token }) {
                    editFailures &+= 1
                    // An unavailable receipt is spent. A conflict can clear
                    // when a later edit to the same thread is undone.
                    if entry.archive != nil, (error as? MailFailure)?.code == "unavailable" {
                        undoEntries.removeAll { $0.token == token }
                        if notice?.receipt == receipt { notice = nil }
                        if scope == scopeGeneration {
                            if let anchor = entry.anchor { departing.remove(anchor) }
                            failure = "This move to Done can no longer be undone."
                        }
                        refreshCountsAfterEdit()
                        if entry.applies(to: accountId) { refreshVisiblePage() }
                        return
                    }
                    if let edit = entry.followUp, let deadline = edit.deadline {
                        let refused = (error as? MailFailure)?.code == "conflict"
                        if refused || deadline <= .now {
                            undoEntries.removeAll { $0.token == token }
                            if notice?.receipt == receipt { notice = nil }
                            settleFollowUp(edit.draftId, in: edit.key)
                            checkAlerts()
                            refreshVisiblePage()
                        }
                        if scope == scopeGeneration {
                            if refused { failure = "This follow-up changed or the time to undo has passed." }
                            else { show(error) }
                        }
                        return
                    }
                    if let saved = entry.discard {
                        if let visible = notice?.receipt, visible != receipt {
                            // Keep the newer Undo button attached to its own action.
                            if failure == nil { failure = "Couldn’t confirm an earlier recovery. Check Drafts in the original account." }
                            return
                        }
                        guard entry.applies(to: accountId) else {
                            announceDiscard("Couldn’t confirm recovery. Switch back to retry Undo.", account: saved.account)
                            return
                        }
                        let code = (error as? MailFailure)?.code
                        let message = code == "senderUnavailable" || code == "wrongAccount"
                            ? "Couldn’t verify the original sender. Check the account and Drafts."
                            : "Couldn’t confirm recovery. Check Drafts or retry Undo."
                        announceDiscard(message, account: saved.account, receipt: receipt)
                    } else if scope == scopeGeneration { show(error) }
                }
            }
        }
    }

    @discardableResult
    func waitForEdits() async -> Bool {
        let before = editFailures
        // The actor can accept another key while awaiting the current receipt.
        while let pending = editTask {
            await pending.value
            if pending == editTask { editTask = nil }
        }
        return before == editFailures
    }

    private func cancelInboxRefresh() {
        pendingInboxRefresh?.cancel()
        pendingInboxRefresh = nil
    }

    // Older pages usually leave the inbox unchanged. An unseen thread can
    // still sort to the top, so keep the first deadline even during a long
    // import. Edits and changes to visible rows bypass this delay.
    func refreshInbox(after delta: MailChange) {
        if !delta.reset, delta.draftMarkersOnly != true, !delta.keys.isEmpty,
           folder == .inbox, query.isEmpty, more, !rows.isEmpty, !fetching {
            let changed = Set(delta.keys)
            if !rows.contains(where: { changed.contains($0.id) }),
               selection.map({ !changed.contains($0) }) ?? true {
                guard pendingInboxRefresh == nil else { return }
                pendingInboxRefresh = Task { [weak self] in
                    do { try await Task.sleep(for: .milliseconds(450)) }
                    catch { return }
                    guard let self, !Task.isCancelled else { return }
                    self.pendingInboxRefresh = nil
                    self.refreshVisiblePage()
                }
                return
            }
        }
        refreshVisiblePage()
    }

    // A sync page must not cancel a user's active search, archive or undo.
    private func refreshVisiblePage() {
        if let localSearchRead { localSearchRead.invalidate() }
        else if fetching { needsReload = true }
        else { reload(keepingPage: !loading) }
    }

    func dismissNotice(_ shown: Notice) {
        guard notice?.id == shown.id else { return }
        noticeTask?.cancel()
        notice = nil
    }

    func showRestored(_ shown: Notice) {
        guard notice?.id == shown.id, let anchor = shown.restored, folder == .unreadInbox, query.isEmpty,
              accountId == nil || accountId == anchor.id.accountId, accounts.contains(where: { $0.id == anchor.id.accountId }),
              !removingAccount, !changingAddress, editor == nil, sheet == nil else { return }
        dismissNotice(shown)
        navigate(.inbox, account: accountId, reveal: anchor)
    }

    func announce(_ text: String, receipt: String? = nil, for time: Duration = .seconds(6),
                  restored: MailWindow.Anchor? = nil) {
        noticeTask?.cancel()
        noticeTask = nil
        let send = receipt.flatMap { id in undoEntries.last(where: { $0.id == id })?.send }
        notice = Notice(message: text, receipt: receipt, sendDeadline: send?.deadline,
                        sendDuration: send?.duration ?? .seconds(10), scheduled: send?.scheduled == true, restored: restored)
        #if os(iOS)
        if UIAccessibility.isVoiceOverRunning {
            UIAccessibility.post(notification: .announcement, argument: receipt == nil ? text : text + ". Undo available.")
            if receipt != nil { return }
        }
        #endif
        // The queued send expires its receipt and notice together at the original deadline.
        guard send == nil else { return }
        noticeTask = Task {
            try? await Task.sleep(for: time)
            if !Task.isCancelled { notice = nil }
        }
    }

    func show(_ error: Error, fallback: String = "Couldn’t complete the action. Try again.") {
        if error is CancellationError { return }
        if let e = error as? NativeIdentityError, case .cancelled = e { return }
        failure = (error as? MailFailure)?.errorDescription ?? fallback
    }
}

extension Workspace {
    typealias BadgeRead = @MainActor (MailEngine, MailRequest) async throws -> FolderBadges
    typealias DraftPageRead = @MainActor (MailEngine, MailRequest) async throws -> DraftPage

    func loadSideLists(readPage: DraftPageRead = { try await $0.call($1) }) async throws {
        try await loadSideLists(atLaunch: false, readOverview: { try await $0.call($1) }, readPage: readPage)
    }

    func refreshOutbox() async {
        guard sheet == .outbox, !Task.isCancelled else { return }
        outboxLoad = .loading
        try? await loadSideLists()
    }

    func loadSideLists(
        atLaunch: Bool, readOverview: OverviewRead,
        readBadges: BadgeRead = { try await $0.call($1) },
        readPage: DraftPageRead = { try await $0.call($1) }
    ) async throws {
        guard let engine else {
            if sheet == .outbox { outboxLoad = .failed }
            return
        }
        let scope = accountId
        let mailbox = listAccount
        let previews = showingExcerpts
        let owners = accounts
        let all = owners.map(\.id)
        sideGeneration += 1
        let generation = sideGeneration
        draftLoadGeneration = generation
        var applied = false
        defer {
            if draftLoadGeneration == generation { draftLoadGeneration = nil }
            // Only the latest snapshot can establish that a queue is empty.
            if sheet == .outbox, generation == sideGeneration {
                outboxLoad = applied ? .loaded : .failed
            }
        }
        func current() -> Bool {
            engine === self.engine && scope == accountId && mailbox == listAccount && previews == showingExcerpts
                && accounts == owners && generation == sideGeneration
        }

        // The overview and draftRows both default to 100 and accept at most 200.
        let target = previews ? max(100, drafts.count, draftLocation?.loaded ?? 0) : 100
        let savedAccount = folderAccountId
        let searchRead = savedRead
        let request = MailRequest(
            op: "mailboxOverview", accountId: mailbox, limit: min(target, 200), includePreview: previews,
            includeSavedSearches: mailbox == savedAccount
        )
        let overview: MailboxOverview
        do {
            overview = try await readOverview(engine, request)
        } catch let error as MailFailure where atLaunch && error.code == "storage" {
            // A temporary SQLite read failure also reports storage. Repeat only
            // this snapshot, before startup can schedule a delivery refresh.
            try Task.checkCancellation()
            guard current() else { throw error }
            overview = try await readOverview(engine, request)
        }
        guard current() else { return }
        try overview.validate(scope: mailbox, accounts: all, previews: previews)
        var rows = overview.drafts.rows
        var more = overview.drafts.more
        // Keep the previous window intact until every page has arrived.
        while previews && more && rows.count < target {
            let page = try await readPage(engine, .init(
                op: "draftRows", accountId: mailbox, limit: min(target - rows.count, 200),
                offset: rows.count, includePreview: true
            ))
            guard current() else { return }
            guard page.rows.allSatisfy({ overview.delivery[$0.accountId] != nil }) else {
                throw MailFailure(code: "wrongAccount")
            }
            guard !page.rows.isEmpty || !page.more else { throw MailFailure(code: "conflict") }
            rows.append(contentsOf: page.rows)
            more = page.more
        }
        guard Set(rows.map(\.key)).count == rows.count else { throw MailFailure(code: "conflict") }
        if sheet == .outbox { try Task.checkCancellation() }
        if rows != drafts { drafts = rows }
        let canLoadMore = more && rows.count <= Self.maxDraftOffset
        if moreDrafts != canLoadMore { moreDrafts = canLoadMore }
        if delivery != overview.delivery { delivery = overview.delivery }
        let queued = overview.outbox.sorted { $0.due < $1.due }
        if queued != outbox { outbox = queued }
        if mailbox == savedAccount, folderAccountId == savedAccount, searchRead == savedRead,
           let choices = overview.savedSearches {
            applySavedSearches(choices, account: savedAccount)
        }
        applied = true

        // Folder links stay in the original mailbox. Refresh their badges
        // without fetching another mailbox's drafts or delivery details.
        let owner = folderAccountId
        if searchOrigin != nil, owner != mailbox,
           let badges = try? await readBadges(engine, .init(op: "folderBadges", accountId: owner)),
           current(), !Task.isCancelled, searchOrigin != nil, folderAccountId == owner,
           searchOrigin?.badges != badges || searchOrigin?.moreDrafts == true {
            searchOrigin?.badges = badges
            searchOrigin?.moreDrafts = false
        }
        if mailbox != savedAccount, folderAccountId == savedAccount, current(), !Task.isCancelled, searchRead == savedRead,
           savedList == nil || savedList?.account != savedAccount || savedSearchNeedsRefresh {
            await reloadSavedSearches()
        }
    }

    func nextDrafts() async throws {
        guard let engine, showingExcerpts, moreDrafts, draftLoadGeneration != sideGeneration else { return }
        let generation = sideGeneration
        draftLoadGeneration = generation
        defer { if draftLoadGeneration == generation { draftLoadGeneration = nil } }
        let offset = drafts.count
        let mailbox = listAccount
        let all = accounts.map(\.id)
        let page: DraftPage = try await engine.call(.init(op: "draftRows", accountId: mailbox, offset: offset, includePreview: true))
        guard engine === self.engine, showingExcerpts, mailbox == listAccount,
              accounts.map(\.id) == all, generation == sideGeneration, offset == drafts.count else { return }
        guard page.rows.allSatisfy({ all.contains($0.accountId) && (mailbox == nil || mailbox == $0.accountId) }) else {
            throw MailFailure(code: "wrongAccount")
        }
        var existing = Set(drafts.map(\.key))
        drafts.append(contentsOf: page.rows.filter { existing.insert($0.key).inserted })
        moreDrafts = page.more && drafts.count > offset && drafts.count <= Self.maxDraftOffset
    }

    func present(_ row: MailDraftRow) async throws {
        guard let draft = try await listedDraft(row) else { return }
        let origin = DraftLocation(key: row.key, account: replyListAccount, loaded: drafts.count, scope: scopeGeneration)
        try await present(draft, origin: origin)
    }

    func draftCc(_ row: MailDraftRow) async throws -> String? {
        guard let engine, row.hasCc == true else { return nil }
        let scope = scopeGeneration
        let visit = sheetGeneration
        func current() -> Bool {
            !Task.isCancelled && engine === self.engine && showingExcerpts
                && scope == scopeGeneration && visit == sheetGeneration
                && (listAccount == nil || listAccount == row.accountId)
                && !removingAccount && !changingAddress && editor == nil && pendingEditor == nil
                && accounts.contains { $0.id == row.accountId } && drafts.contains(row)
        }
        guard current() else { return nil }
        struct Copies: Decodable, Sendable {
            let accountId, draftId, ccPreview: String
            let revision: Int64
        }
        let response: Copies = try await engine.call(.init(op: "draftCc", accountId: row.accountId,
            draftId: row.id, expectedRevision: row.revision))
        guard current() else { return nil }
        guard response.accountId == row.accountId, response.draftId == row.id else {
            throw MailFailure(code: "wrongAccount")
        }
        guard response.revision == row.revision else { throw MailFailure(code: "conflict") }
        let cc = response.ccPreview
        let count = cc.unicodeScalars.count
        guard !cc.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              count <= 500 || (count == 501 && cc.hasSuffix("…")) else {
            throw MailFailure(code: "invalid")
        }
        return cc
    }


    private func listedDraft(_ row: MailDraftRow) async throws -> ComposeDraft? {
        guard let engine, sheet == .drafts, listAccount == nil || listAccount == row.accountId else { return nil }
        let scope = scopeGeneration
        let visit = sheetGeneration
        let draft: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: row.accountId, draftId: row.id))
        guard engine === self.engine, scope == scopeGeneration, visit == sheetGeneration, sheet == .drafts,
              listAccount == nil || listAccount == row.accountId else { return nil }
        guard row.id == draft.id, row.accountId == draft.accountId else { throw MailFailure(code: "wrongAccount") }
        guard row.revision == draft.revision else {
            try await loadSideLists()
            throw MailFailure(code: "conflict")
        }
        return draft
    }

    func discardListedDraft(_ row: MailDraftRow) async throws {
        guard let engine, let account = accounts.first(where: { $0.id == row.accountId }) else { return }
        let generation = discardGeneration
        let visit = sheetGeneration
        let scope = scopeGeneration
        func current() -> Bool {
            generation == discardGeneration && engine === self.engine && accounts.contains(account)
                && sheet == .drafts && visit == sheetGeneration && scope == scopeGeneration
                && (listAccount == nil || listAccount == row.accountId) && editor == nil && pendingEditor == nil
                && !removingAccount && !changingAddress && draftListActive
        }
        guard current(), drafts.contains(where: { $0.key == row.key && $0.revision == row.revision }),
              let draft = try await listedDraft(row), current() else { return }
        let sender: String = try await engine.call(.init(op: "identity", accountId: row.accountId, draft: draft))
        guard current() else { return }
        let delivery = try? await DeliveryTracking.status(engine, account: account, draft: row.id)
        guard current() else { return }
        let request = MailRequest(op: "discard", accountId: row.accountId, draftId: row.id, expectedRevision: row.revision)
        try await DiscardedDraft.remove(request, while: current) { try await engine.perform($0) }
        // Record Undo before refreshing. A failed refresh must not cost the saved copy.
        recordDiscard(DiscardedDraft(account: account, sender: sender, draft: draft, delivery: delivery),
                      engine: engine, generation: generation)
        if current() { try await loadSideLists() }
    }

    /// Returns whether this poll requested a refresh of the visible page.
    @discardableResult
    func applyChanges() async throws -> Bool {
        guard let engine else { return false }
        let cursor = observedChanges
        let delta: MailChange = try await engine.call(.init(op: "changes", since: cursor))
        guard engine === self.engine, cursor == observedChanges, delta.version != cursor else { return false }
        observedChanges = delta.version
        if delta.reset || (delta.draftMarkersOnly != true && !delta.keys.isEmpty) { countsVersion &+= 1 }
        // A reply reopened from Drafts can belong to a different thread than the selection.
        editor?.observeReplyChanges(delta)
        if let thread = relatedThread, let visit = thread.visit,
           delta.affectsMessages(in: MailKey(accountId: visit.key.accountId, threadId: thread.id)) {
            relatedRefresh &+= 1
        }
        if delta.reset || accountId == nil || delta.keys.contains(where: { $0.accountId == accountId }) {
            refreshInbox(after: delta)
            if let key = selection, delta.affectsMessages(in: key) {
                refreshFollowUps()
                // A page that arrived during the first read still counts.
                // Coalesce updates without repeatedly cancelling an open.
                if pendingRead == key { refreshAfterRead = key }
                else { open(key) }
            } else if let key = selection, delta.draftMarkersOnly != true,
                      delta.keys.contains(where: { $0.accountId == key.accountId }) {
                // Contact history spans threads. Reader reminders belong only to the open one.
                contactRefresh &+= 1
            }
            return true
        }
        return false
    }

    var nextMailTick: Duration {
        // The selected account's Outbox may be empty while a different
        // mailbox is about to send. Avoid fast polling hours in advance.
        let untilSend = nextDeliveryCheck.timeIntervalSinceNow
        if editor?.inOutbox == true || (connected && !isSample && (0...5).contains(untilSend))
            || outbox.contains(where: {
                $0.state == "queued" && !$0.waitingForSignIn && (0...5).contains($0.date.timeIntervalSinceNow)
            }) {
            return .seconds(1)
        }
        return .seconds(5)
    }

    #if os(macOS)
    func backgroundMailTick() async {
        await deliverQueuedMail()
        checkForMail(background: true)
        if syncTask == nil { checkAlerts() }
    }
    #endif

    func tick(allowRefresh: Bool = true) async {
        guard let engine, !ticking else { return }
        guard !accounts.isEmpty else {
            if allowRefresh, !initializing, !removingAccount { alerts?.checkEmptyStore() }
            return
        }
        ticking = true
        defer { ticking = false }
        do {
            let sampleDue = isSample && outbox.contains { $0.state == "queued" && $0.date <= Date() }
            try await engine.perform(.init(op: "tick"))
            let requestedPage = try await applyChanges()
            if sampleDue || editor?.inOutbox == true {
                try await loadSideLists()
                await editor?.reconcile(outbox)
            }
            if allowRefresh && (sampleDue || Date().timeIntervalSince(lastTimeRefresh) > 60) && syncTask == nil {
                lastTimeRefresh = Date()
                if !requestedPage, folder == .reminders || folder == .snoozed || folder == .inbox || folder == .unreadInbox {
                    refreshVisiblePage()
                }
            }
        } catch { show(error) }
        // A running refresh may bring the reply that settles a follow-up. It checks when it ends.
        if allowRefresh && syncTask == nil { await deliverQueuedMail(background: false) }
        if allowRefresh { checkForMail(background: false) }
        if allowRefresh && syncTask == nil { checkAlerts() }
    }

    /// Doesn't wait, so a slow notification service can't hold up mail.
    func checkAlerts() {
        guard let alerts else { return }
        Task { await alerts.reconcile() }
    }

    /// Returns the mailboxes whose alert waits for a sync. In front, that is the next refresh.
    func freshen(due: Set<String>, shown: Set<String>) -> Set<String> {
        let connected = accounts.filter { !$0.sample }
        let ids = Set(connected.map(\.id))
        let plan = alertSync.plan(due: due.intersection(ids), shown: shown.intersection(ids))
        let targets = connected.filter { plan.pull.contains($0.id) }
        if syncsForAlerts, !targets.isEmpty, syncTask == nil, !removingAccount, !changingAddress, let engine {
            pullForAlerts(targets, engine: engine)
        }
        return plan.hold
    }

    /// Only clears an outdated sync notice. The next tick in front applies what came in.
    private func pullForAlerts(_ targets: [MailAccount], engine: MailEngine) {
        pullingForAlerts = true
        syncTask = Task {
            for account in targets {
                if Task.isCancelled { break }
                guard accounts.contains(where: { $0.id == account.id }) else { continue }
                do {
                    alerts?.beginChecking(account.id)
                    defer { alerts?.endChecking(account.id) }
                    try await AlertSync.attempt(account, engine: engine) { [self] in
                        let data = try await access.checkReplies(account, engine: engine)
                        let status = syncRecovery.isWaiting(account.id) ? await syncStatus(account, engine: engine) : nil
                        guard !Task.isCancelled else { return }
                        repliesChecked(account, data, status: status)
                    }
                    alertSync.finished(account.id)
                } catch {
                    if Task.isCancelled { break }
                    let code = (error as? MailFailure)?.code
                    alertSync.finished(account.id, failure: code)
                    let status = code == "rateLimited" ? await syncStatus(account, engine: engine) : nil
                    if Task.isCancelled { break }
                    repliesCheckFailed(account, error, status: status)
                    if code == "unauthorized" || status?.outgoingError == "smtpLogin" {
                        await refreshQueuedSignIn(account, engine: engine, required: true)
                    }
                }
                alerts?.betweenMailboxes(account.id, in: targets)
            }
            syncTask = nil
            pullingForAlerts = false
            defer { trimRefreshProgress() }
            let requested = takeMailboxRequests()
            let intent = takeInboxChecks()
            let all = refreshNext
            refreshNext = false
            guard self.engine === engine else { return }
            if all {
                refresh(except: pausedByProvider(), intent: intent)
            } else if !requested.isEmpty {
                refresh(only: requested, intent: intent)
            } else { checkAlerts() }
        }
    }

    private func syncStatus(_ account: MailAccount, engine: MailEngine) async -> MailStatus? {
        do {
            let status: MailStatus = try await engine.call(.init(op: "status", accountId: account.id))
            return status
        } catch { return nil }
    }

    private func isCurrent(_ account: MailAccount) -> Bool {
        accounts.contains {
            $0.id == account.id && $0.email == account.email && $0.provider == account.provider && $0.sample == account.sample
        }
    }

    private func finishHistory(_ account: MailAccount, after page: ProviderResult) {
        // A completed mailbox must not rejoin the combined count while the
        // list and status reads catch up. A quiet or deferred page can still
        // have older mail, so wait for explicit confirmation.
        if page.incomplete == false, page.partial != true, page.resumeAt == nil, mailboxCoverage[account.id] != nil {
            mailboxCoverage.removeValue(forKey: account.id)
        }
    }

    func syncSucceeded(_ account: MailAccount, _ data: ProviderResult, started: Date = .now, now: Date = .now) {
        guard isCurrent(account) else { return }
        finishHistory(account, after: data)
        // The list can wait for another batch of changes. Don't keep showing
        // a disconnected warning or suppress pictures until that snapshot.
        offlineAccounts.remove(account.id)
        timedRateLimits.remove(account.id)
        syncIssues[account.id] = data.outgoingError.flatMap { MailFailure(code: $0).errorDescription }
        syncRecovery.succeeded(account, more: data.more, resumeAt: data.resumeAt, at: now,
                               advancing: Self.importAdvanced(data))
        // An older check or a deferred Gmail page cannot confirm that reads have resumed.
        if data.partial != true, data.resumeAt == nil, selection?.accountId == account.id {
            for (id, attempt) in messageAttempts {
                guard case .afterSync(let owner, let since) = attempt.retry,
                      owner == RefreshTarget(account), started >= since else { continue }
                // The reader still checks visibility, permission and the exact
                // opened version before it starts a new request.
                messageAttempts[id]?.retry = .ready
            }
        }
    }

    func syncFailed(_ account: MailAccount, _ error: Error, status: MailStatus? = nil, now: Date = .now,
                    inboxFirst: Bool = false) {
        guard isCurrent(account) else { return }
        let failure = error as? MailFailure
        // The limit ends by itself. A problem with sending may need the user, so it stays visible.
        if let status {
            noteLastCheck(status, for: account, at: now)
            if status.failed > 0 { mailFailures[account.id] = status }
            if let offer = status.addressChange, offer.matches(account, at: now) { addressChanges[account.id] = offer }
        }
        let outgoing = failure?.code == "rateLimited" ? status?.outgoingError : nil
        syncIssues[account.id] = outgoing.flatMap { MailFailure(code: $0).errorDescription }
            ?? failure?.errorDescription ?? "Couldn’t refresh this account. Try again."
        syncRecovery.failed(account, code: failure?.code, retryAfter: status?.retryAfter, at: now, inboxFirst: inboxFirst)
        if failure?.code == "rateLimited", outgoing == nil,
           syncRecovery.providerPause(account, at: now) != nil {
            timedRateLimits.insert(account.id)
        } else {
            timedRateLimits.remove(account.id)
        }
    }

    func repliesCheckFailed(_ account: MailAccount, _ error: Error, status: MailStatus?, now: Date = .now) {
        guard isCurrent(account) else { return }
        let code = (error as? MailFailure)?.code
        if code == "rateLimited" {
            // This hold also disables Inbox refresh. Show the same explanation
            // as a foreground check, keeping any separate outgoing error.
            syncFailed(account, error, status: status, now: now)
        } else {
            syncRecovery.failed(account, code: code, retryAfter: status?.retryAfter, at: now)
        }
    }

    /// An alert's check also shows that a provider limit is over.
    func repliesChecked(_ account: MailAccount, _ data: ProviderResult, status: MailStatus?, now: Date = .now) {
        guard isCurrent(account) else { return }
        if syncRecovery.isWaiting(account.id) {
            // Without the status, the scheduled refresh settles the notice instead.
            guard let status else { return }
            noteLastCheck(status, for: account, at: now)
            timedRateLimits.remove(account.id)
            syncIssues[account.id] = status.outgoingError.flatMap { MailFailure(code: $0).errorDescription }
        } else {
            finishHistory(account, after: data)
        }
        syncRecovery.repliesChecked(account, resumeAt: data.resumeAt, at: now)
    }

    func pausedByProvider(at now: Date = .now) -> Set<String> { syncRecovery.paused(at: now) }

    func dueForRecovery(at now: Date) -> Set<String> {
        guard syncTask == nil, !removingAccount, !changingAddress else { return [] }
        return syncRecovery.takeDue(at: now)
    }

    struct CatchUpClock {
        var instant: () -> ContinuousClock.Instant = { .now }
        var date: () -> Date = { .now }
    }

    func checkForMail(background: Bool, returning: Bool = false, now: Date = .now,
                      clock: CatchUpClock = .init(), pull: MailPull? = nil) {
        guard connected, !initializing, !removingAccount, !changingAddress else { return }
        if returning { syncRecovery.connectionReturned() }
        if returning && pullingForAlerts {
            refresh(except: pausedByProvider(at: now), intent: .automatic)
            return
        }
        if syncTask != nil {
            if !pullingForAlerts { enqueue(.tick(now, background: background, returning: returning, clock: clock)) }
            return
        }
        var due = syncRecovery.due(accounts, at: now, background: background, returning: returning)
        due.formUnion(dueForRecovery(at: now))
        guard !due.isEmpty else { return }
        let intent: RefreshIntent = background || returning ? .automatic : .timer(clock)
        refresh(background: background, only: due, intent: intent, pull: pull)
    }

    func updateAfterSync(_ account: MailAccount, now: Date = .now) async throws {
        guard let engine else { return }
        let status: MailStatus = try await engine.call(.init(op: "status", accountId: account.id))
        guard self.engine === engine, isCurrent(account) else { return }
        noteLastCheck(status, for: account, at: now)
        failedDeliveryPulls[account.id] = nil
        // A successful pull can send one message. Use the remaining eligible
        // schedule only after that pass, so a failed login never accelerates retries.
        if let at = status.nextSendAt {
            let date = Date(timeIntervalSince1970: TimeInterval(at))
            nextDeliveryCheck = min(nextDeliveryCheck, date > now ? date : now.addingTimeInterval(5))
        }
        mailFailures[account.id] = status.failed > 0 ? status : nil
        addressChanges[account.id] = status.addressChange.flatMap { $0.matches(account) ? $0 : nil }
    }

    // Another account may be draining its queue every five seconds. Only hold
    // back messages that were already due when this account's pull began.
    func deliveryPullFailed(_ id: String, started: Date) {
        failedDeliveryPulls[id] = started
    }

    func resolveChanges(_ account: MailAccount, dismissMissing: Bool) async throws {
        guard let engine else { return }
        try await engine.perform(.init(op: dismissMissing ? "dismissLostEdits" : "retry", accountId: account.id))
        try await updateAfterSync(account)
        if !dismissMissing, self.engine === engine, isCurrent(account) {
            refresh(intent: .inboxes([account.id]))
        }
    }

    /// Used before quitting or suspending. A refresh can already own the timer
    /// and the visible Outbox can belong to a different account.
    func nextQueuedSend() async -> Date? {
        let live = Set(accounts.lazy.filter { !$0.sample }.map(\.id))
        guard let engine, !live.isEmpty else { return nil }
        let schedule: [String: Int64]? = try? await engine.call(.init(op: "deliverySchedule"))
        guard engine === self.engine, !Task.isCancelled else { return nil }
        guard let schedule else {
            return outbox.lazy.filter { live.contains($0.accountId) && $0.state == "queued" && !$0.waitingForSignIn }
                .map(\.date).min()
        }
        return schedule.compactMap { live.contains($0.key) ? Date(unixSeconds: $0.value) : nil }.min()
    }

    // The visible Outbox belongs to the selected mailbox. A message queued
    // before switching mailboxes still has to go out when Undo expires.
    func dueForDelivery(at now: Date, duringRefresh: Bool = false) async throws -> Set<String> {
        guard let engine, duringRefresh || syncTask == nil, !removingAccount, !changingAddress else { return [] }
        let interval = nextDeliveryCheck.timeIntervalSince(now)
        guard interval <= 0 || interval > 60 else { return [] }
        // Bound retries on failure. A new send can bring the deadline forward
        // while this read is in flight. Never move it back in that case.
        nextDeliveryCheck = now.addingTimeInterval(60)
        let schedule: [String: Int64] = try await engine.call(.init(op: "deliverySchedule"))
        guard engine === self.engine, !Task.isCancelled else { return [] }
        guard duringRefresh || syncTask == nil, !removingAccount, !changingAddress else {
            nextDeliveryCheck = .distantPast
            return []
        }
        failedDeliveryPulls = failedDeliveryPulls.filter { _, start in
            start <= now && now.timeIntervalSince(start) < 60
        }
        var due = Set<String>()
        for (account, at) in schedule {
            var date = Date(timeIntervalSince1970: TimeInterval(at))
            if let attempt = failedDeliveryPulls[account], date <= attempt {
                date = attempt.addingTimeInterval(60)
            }
            if date <= now { due.insert(account) }
            else { nextDeliveryCheck = min(nextDeliveryCheck, date) }
        }
        return due
    }

    func deliverQueuedMail(background: Bool = true) async {
        guard connected, !isSample, let due = try? await dueForDelivery(at: .now), !due.isEmpty else { return }
        refresh(background: background, only: due, intent: .automatic)
    }

    // A mailbox can finish reading or pause for quota before its send is due.
    // Check the outbox between pages, while this refresh owns the sync slot.
    func refreshBatch(_ pending: [MailAccount], active: [MailAccount], at now: Date) async -> [MailAccount] {
        guard let due = try? await dueForDelivery(at: now, duringRefresh: true), !due.isEmpty else { return pending }
        return active.filter { due.contains($0.id) } + pending.filter { !due.contains($0.id) }
    }

    // A second mailbox may spend the whole Undo window importing older mail.
    // Read the actual queue before moving on. A refusal alone cannot say
    // which tickets are still waiting or which have already left the device.
    private func refreshQueuedSignIn(_ account: MailAccount, engine: MailEngine, required: Bool) async {
        guard !Task.isCancelled, account.provider.isStandard, isCurrent(account), self.engine === engine,
              outbox.contains(where: {
                  $0.accountId == account.id && $0.state == "queued" && $0.waitingForSignIn != required
              }) else { return }
        try? await loadSideLists()
    }

    func finishSignIn(_ account: MailAccount, existing: MailAccount?, keepInbox: Bool = false) throws {
        if let existing {
            guard existing.id == account.id, existing.provider == account.provider,
                  isCurrent(account), !account.sample else { throw MailFailure(code: "wrongAccount") }
        }
        if account.provider.isStandard { syncIssues.removeValue(forKey: account.id) }
        if existing != nil && (keepInbox || inSettingsGroup(existing)) {
            // The server form temporarily replaces Accounts. Return to the same
            // warning group without changing the inbox, its search or its selection.
            if sheet == .servers && inSettingsGroup(existing) {
                syncSettingsAccount = account.id
                sheet = .accounts
            }
            refresh(only: [account.id], intent: .inboxes([account.id]))
        } else {
            sheet = nil
            navigate(.inbox, account: account.id)
            refresh(intent: existing == nil ? .automatic : .inboxes([account.id]))
        }
    }

    enum RefreshIntent {
        case manual, automatic
        case timer(CatchUpClock)
        case inboxes(Set<String>)
    }

    private static func importAdvanced(_ page: ProviderResult) -> Bool {
        // "more" can also mean pending writes or a routine folder rotation.
        let progress = page.changed > 0 || (page.checked ?? 0) > 0 || page.historyReady == true
        return page.more && page.incomplete == true && progress && page.resumeAt == nil
            && page.limited != true && page.outgoingError == nil
    }

    private static let concurrentPulls = 4

    private var canContinueImport: Bool {
        // A check queued behind its own active pull cannot start any
        // sooner by making other mailboxes wait.
        guard !syncsForAlerts, !removingAccount, !changingAddress, !signingIn, !working,
              pendingRefresh == nil, requestedMailboxes.isEmpty,
              pendingInboxChecks.allSatisfy({ activePulls[$0.key] == $0.value }) else { return false }
        #if os(iOS)
        return UIApplication.shared.applicationState == .active
        #else
        return true
        #endif
    }

    enum PageMode: Equatable, Sendable {
        case background, foreground, inboxFirst, backgroundInboxFirst

        var usesBackgroundBudget: Bool { self == .background || self == .backgroundInboxFirst }
        var checksInboxFirst: Bool { self == .inboxFirst || self == .backgroundInboxFirst }
    }
    typealias MailPull = @MainActor (AccountAccess, MailAccount, PageMode, MailEngine) async throws -> ProviderResult

    // Keep only explicit checks still running or queued. History can put a
    // mailbox back in refreshingMailboxes without starting the spinner again.
    private func trimRefreshProgress() {
        guard !visibleRefreshes.isEmpty else { return }
        visibleRefreshes = visibleRefreshes.filter { id, target in
            if refreshingMailboxes.contains(id) || requestedMailboxes[id] == target { return true }
            if case .request(let paused) = pendingRefresh { return !paused.contains(id) }
            return false
        }
    }

    func refresh(
        background: Bool = false, only requested: Set<String>? = nil, except excluded: Set<String> = [],
        intent: RefreshIntent = .manual, pull: MailPull? = nil
    ) {
        guard let engine, !removingAccount, !changingAddress else { return }
        if syncTask != nil && background { return }
        let paused = excluded.union(pausedByProvider())
        // Keep held accounts in the delivery schedule in case the hold expires mid-import.
        let active = accounts.filter { !$0.sample && (requested?.contains($0.id) ?? true) }
        var initial = active.filter { !paused.contains($0.id) }
        guard !initial.isEmpty else { return }
        if !background {
            // A page started before sign-in can't check the new credentials.
            // Repeated taps on Gmail's Refresh can still share the current read.
            for account in initial {
                let needsNewPage: Bool
                switch intent {
                case .automatic, .timer: continue
                case .manual: needsNewPage = account.provider == .graph
                case .inboxes(let ids):
                    guard ids.contains(account.id) else { continue }
                    needsNewPage = true
                }
                visibleRefreshes[account.id] = RefreshTarget(account)
                if needsNewPage { pendingInboxChecks[account.id] = RefreshTarget(account) }
            }
        }
        if syncTask != nil {
            if requested != nil {
                // Interrupt an alert check without turning a single-account
                // refresh into a send and receive pass for every mailbox.
                let idle = initial.filter { canRefresh($0) }
                guard !idle.isEmpty else { return }
                let wake = requestedMailboxes.isEmpty && pendingRefresh == nil
                for account in idle { requestedMailboxes[account.id] = RefreshTarget(account) }
                if pullingForAlerts { syncTask?.cancel() }
                else if wake { refreshEvents?.yield(.check) }
            } else if pullingForAlerts {
                refreshNext = true
                syncTask?.cancel()
            } else {
                enqueue(.request(paused))
            }
            return
        }
        if let selected = initial.firstIndex(where: { $0.id == accountId }), selected > 0 {
            initial.insert(initial.remove(at: selected), at: 0)
        }
        let pull: MailPull = pull ?? { [self] access, account, mode, engine in
            try await access.sync(account, background: mode.usesBackgroundBudget, inboxFirst: mode.checksInboxFirst,
                                  engine: engine) {
                self.engine === engine && self.isCurrent(account) && !Task.isCancelled
            }
        }
        syncing = true
        refreshingMailboxes = Set(initial.map(\.id))
        syncTask = Task {
            defer {
                syncTask = nil
                syncing = false
                refreshingMailboxes.removeAll()
                let requested = takeMailboxRequests()
                let intent = takeInboxChecks()
                let last = pendingRefresh
                pendingRefresh = nil
                // A reconnect or explicit refresh may arrive while the final
                // page is being applied, after its event reader has closed.
                if !Task.isCancelled, self.engine === engine {
                    switch last {
                    case .request(let paused):
                        refresh(except: paused.subtracting(requested), intent: intent, pull: pull)
                    case .tick(let now, let inactive, true, _):
                        var due = syncRecovery.due(accounts, at: now, background: inactive, returning: true)
                        due.formUnion(dueForRecovery(at: now))
                        due.formUnion(requested)
                        if !due.isEmpty { refresh(background: inactive && requested.isEmpty, only: due, intent: intent, pull: pull) }
                    case .tick, nil:
                        if !requested.isEmpty { refresh(only: requested, intent: intent, pull: pull) }
                    }
                }
                trimRefreshProgress()
            }
            if case .timer(let clock) = intent, !background {
                _ = await refreshPages(initial, engine: engine, background: false, clock: clock, pull: pull)
            } else {
                var todo = initial
                // Core already batches background reads. A targeted refresh
                // (including an Outbox wake) gets one pass.
                let singlePass = background || requested != nil
                for _ in 0..<(singlePass ? 1 : 12) {
                    if Task.isCancelled { return }
                    if !singlePass { todo = await refreshBatch(todo, active: active, at: .now) }
                    todo = await refreshPages(todo, engine: engine, background: background,
                                              repeatBatch: !singlePass, pull: pull)
                    guard !Task.isCancelled, self.engine === engine else { return }
                    guard !todo.isEmpty else { break }
                    try? await Task.sleep(for: .milliseconds(350))
                }
                // A long import has more to fetch, but its alerts have waited enough.
                for account in todo { alertSync.finished(account.id) }
            }
            guard !Task.isCancelled, self.engine === engine else { return }
            try? await loadSideLists()
            await editor?.reconcile(outbox)
            if !background || syncsForAlerts { checkAlerts() }
        }
    }

    private enum RefreshTrigger {
        case tick(Date, background: Bool, returning: Bool, clock: CatchUpClock)
        case request(Set<String>)
    }

    // Keep one pending trigger across page boundaries. A periodic tick must
    // never replace a user request or an event that brought us back online.
    private func enqueue(_ trigger: RefreshTrigger) {
        switch (pendingRefresh, trigger) {
        case (.request?, .tick), (.tick(_, _, true, _)?, .tick(_, _, false, _)): return
        case (nil, _): refreshEvents?.yield(.check)
        default: break
        }
        pendingRefresh = trigger
    }

    private enum RefreshEvent: Sendable {
        case check
        case advance
        case page(MailAccount, PageMode, Date, Result<ProviderResult, Error>)
    }

    // Network waits can overlap. Apply completed pages one at a time so the inbox,
    // delivery queue and reminder checks see the same order of changes.
    private func refreshPages(
        _ batch: [MailAccount], engine: MailEngine, background: Bool, repeatBatch: Bool = false,
        clock: CatchUpClock? = nil, pull: @escaping MailPull
    ) async -> [MailAccount] {
        let (events, sink) = AsyncStream<RefreshEvent>.makeStream()
        refreshEvents = sink
        refreshingMailboxes = Set(batch.map(\.id))
        if pendingRefresh != nil || !requestedMailboxes.isEmpty { sink.yield(.check) }
        defer { refreshEvents = nil; refreshingMailboxes.removeAll(); activePulls.removeAll(); sink.finish() }
        return await withDiscardingTaskGroup { group in
            var waiting = batch
            var running = Set<String>()
            var reconnected = Set<String>()
            var dueWhileRunning = Set<String>()
            // A manual Inbox refresh can rejoin the launch import. A timer
            // check of an idle mailbox takes over its remaining work.
            var importing = repeatBatch ? Set(batch.map(\.id)) : []
            var nextRound = Set<String>()
            var useBackgroundBudget = background
            var clock = clock
            var deadline = clock?.instant().advanced(by: .seconds(2))
            var participants = clock == nil ? [] : batch
            var more = Set<String>()
            var pages = [String: Int]()
            var advanceQueued = false
            var interrupted = false
            defer { for id in running { alerts?.endChecking(id) } }
            var next = events.makeAsyncIterator()
            while !Task.isCancelled, self.engine === engine {
                while running.count < Self.concurrentPulls, !waiting.isEmpty {
                    let account = waiting.removeFirst()
                    guard isCurrent(account), !running.contains(account.id) else { continue }
                    let requested = pendingInboxChecks.removeValue(forKey: account.id) == RefreshTarget(account)
                    guard !pausedByProvider().contains(account.id) else {
                        refreshingMailboxes.remove(account.id)
                        continue
                    }
                    let mode: PageMode
                    if requested {
                        interrupted = true
                        mode = account.provider == .graph ? .inboxFirst : .foreground
                    } else if syncRecovery.retryInbox(account) {
                        mode = useBackgroundBudget ? .backgroundInboxFirst : .inboxFirst
                    } else {
                        mode = useBackgroundBudget ? .background : .foreground
                    }
                    running.insert(account.id)
                    if clock != nil { pages[account.id, default: 0] += 1 }
                    activePulls[account.id] = RefreshTarget(account)
                    alerts?.beginChecking(account.id)
                    group.addTask { [access] in
                        let started = Date.now
                        do {
                            try Task.checkCancellation()
                            let data = try await pull(access, account, mode, engine)
                            sink.yield(.page(account, mode, started, .success(data)))
                        } catch { sink.yield(.page(account, mode, started, .failure(error))) }
                    }
                }
                trimRefreshProgress()
                if interrupted, !more.isEmpty {
                    for id in more { alertSync.finished(id) }
                    more.removeAll()
                    checkAlerts()
                }
                // Give every due mailbox a first turn. Queue behind results
                // already here, without waiting for a slow mailbox to finish.
                if clock != nil, !interrupted, !advanceQueued, waiting.isEmpty, !more.isEmpty,
                   running.count < Self.concurrentPulls {
                    advanceQueued = true
                    sink.yield(.advance)
                }
                guard advanceQueued || !running.isEmpty || pendingRefresh != nil || !requestedMailboxes.isEmpty,
                      let event = await next.next() else { break }
                if case .advance = event {
                    advanceQueued = false
                    guard waiting.isEmpty, !more.isEmpty else { continue }
                    guard !interrupted, let clock, let deadline, canContinueImport,
                          clock.instant() < deadline else { interrupted = true; continue }
                    let now = clock.date()
                    guard var due = try? await dueForDelivery(at: now, duringRefresh: true),
                          !Task.isCancelled, self.engine === engine else { interrupted = true; continue }
                    // Even a mailbox outside the initial batch can have
                    // a newly due send or Inbox check. Give it one pass.
                    dueWhileRunning.formUnion(due.intersection(running))
                    due.subtract(running)
                    let idle = accounts.filter { !$0.sample && !running.contains($0.id) }
                    if due.isEmpty {
                        due = syncRecovery.due(idle, at: now, background: false, returning: false)
                        due.formUnion(syncRecovery.takeDue(at: now).subtracting(running))
                    }
                    if !due.isEmpty {
                        waiting = idle.filter { due.contains($0.id) }
                        interrupted = true
                    } else {
                        guard canContinueImport, clock.instant() < deadline else { interrupted = true; continue }
                        // Admit only pages that can start immediately. If
                        // there are fewer slots than accounts, rotate turns.
                        let ready = participants.filter { more.contains($0.id) }
                            .sorted { pages[$0.id, default: 0] < pages[$1.id, default: 0] }
                        waiting = Array(ready.prefix(Self.concurrentPulls - running.count))
                        more.subtract(waiting.map(\.id))
                    }
                    refreshingMailboxes.formUnion(waiting.map(\.id))
                    continue
                }
                // A slow page or password prompt mustn't mask the next check of
                // an account that already finished, including a newly due send.
                guard case .page(let account, let mode, let started, let result) = event else {
                    interrupted = true
                    let trigger = pendingRefresh
                    pendingRefresh = nil
                    let requested = takeMailboxRequests()
                    guard !removingAccount, !changingAddress else { continue }
                    var due = Set<String>()
                    var sends = Set<String>()
                    // A pull already running keeps its budget. Queued pages
                    // follow the latest foreground or background transition.
                    useBackgroundBudget = false
                    switch trigger {
                    case .tick(let now, let inactive, let returning, _):
                        // A background timer can arrive just as the user
                        // returns. Keep a foreground check responsive.
                        useBackgroundBudget = inactive && requested.isEmpty && (background || syncsForAlerts)
                        if returning { reconnected.formUnion(running) }
                        let idle = accounts.filter { !running.contains($0.id) }
                        due = syncRecovery.due(idle, at: now, background: inactive, returning: returning)
                        due.formUnion(syncRecovery.takeDue(at: now))
                        sends = (try? await dueForDelivery(at: now, duringRefresh: true)) ?? []
                        dueWhileRunning.formUnion(sends.intersection(running))
                        sends.subtract(running)
                    case .request(let paused):
                        due = Set(accounts.map(\.id)).subtracting(paused)
                        reconnected.formUnion(running.intersection(due))
                    case nil: break
                    }
                    due.formUnion(requested)
                    let idle = accounts.filter { !$0.sample && !running.contains($0.id) }
                    let queued = Set(waiting.map(\.id))
                    waiting.removeAll { sends.contains($0.id) }
                    waiting.insert(contentsOf: idle.filter { sends.contains($0.id) }, at: 0)
                    waiting += idle.filter { due.contains($0.id) && !queued.contains($0.id) && !sends.contains($0.id) }
                    if case .tick = trigger {
                        for account in waiting where !queued.contains(account.id) {
                            importing.remove(account.id)
                        }
                    }
                    // A slow connection can span several ticks. Only a new
                    // foreground timer interval can renew the idle accounts'
                    // allowance. Requests, reconnects and sends stay single-pass.
                    if case .tick(_, false, false, let timer) = trigger,
                       deadline.map({ timer.instant() >= $0 }) ?? true, requested.isEmpty, sends.isEmpty,
                       queued.isEmpty, !waiting.isEmpty, canContinueImport {
                        for id in more { alertSync.finished(id) }
                        more.removeAll()
                        participants = waiting
                        pages.removeAll()
                        clock = timer
                        deadline = timer.instant().advanced(by: .seconds(2))
                        interrupted = false
                    }
                    refreshingMailboxes.formUnion(waiting.map(\.id))
                    continue
                }
                running.remove(account.id)
                activePulls.removeValue(forKey: account.id)
                let retryOffline = reconnected.remove(account.id) != nil
                let sendCameDue = dueWhileRunning.remove(account.id) != nil
                defer {
                    if pendingInboxChecks[account.id] == RefreshTarget(account), isCurrent(account),
                       !waiting.contains(where: { $0.id == account.id }) {
                        waiting.append(account)
                    }
                    if !waiting.contains(where: { $0.id == account.id }) { refreshingMailboxes.remove(account.id) }
                    alerts?.endChecking(account.id)
                }
                guard !Task.isCancelled, self.engine === engine, isCurrent(account) else { continue }
                nextRound.remove(account.id)
                do {
                    let data = try result.get()
                    if importing.contains(account.id), !mode.usesBackgroundBudget, data.more {
                        nextRound.insert(account.id)
                    } else if !interrupted, let clock, let deadline, clock.instant() < deadline,
                              pages[account.id, default: 0] < 3, Self.importAdvanced(data),
                              participants.contains(where: { $0.id == account.id }) {
                        more.insert(account.id)
                    } else { more.remove(account.id); alertSync.finished(account.id) }
                    syncSucceeded(account, data, started: started)
                    await refreshQueuedSignIn(account, engine: engine, required: data.outgoingError == "smtpLogin")
                    let requestedPage = try await applyChanges()
                    if !requestedPage && (!data.more || data.changed == 0) { refreshVisiblePage() }
                    try await updateAfterSync(account)
                } catch {
                    guard !Task.isCancelled else { continue }
                    more.remove(account.id)
                    nextRound.remove(account.id)
                    let code = (error as? MailFailure)?.code
                    // Wake can start on the old route just before Wi-Fi returns. Give
                    // that mailbox one fresh attempt without repeating a submission.
                    if retryOffline, code == "offline", !pausedByProvider().contains(account.id) {
                        if mode == .inboxFirst {
                            pendingInboxChecks[account.id] = RefreshTarget(account)
                        }
                        waiting.append(account)
                        continue
                    }
                    deliveryPullFailed(account.id, started: started)
                    // The tick advanced the timer, but this pull can only have
                    // tried messages already due when it started.
                    if sendCameDue { nextDeliveryCheck = .distantPast }
                    alertSync.finished(account.id, failure: code)
                    let status = code == "rateLimited" ? await syncStatus(account, engine: engine) : nil
                    guard !Task.isCancelled else { continue }
                    syncFailed(account, error, status: status, inboxFirst: mode.checksInboxFirst)
                    if code == "unauthorized" || status?.outgoingError == "smtpLogin" {
                        await refreshQueuedSignIn(account, engine: engine, required: true)
                    }
                    refreshVisiblePage()
                }
                if !more.contains(account.id), !nextRound.contains(account.id),
                   !waiting.isEmpty || !running.isEmpty || !more.isEmpty || !nextRound.isEmpty {
                    checkAlerts()
                }
            }
            for id in more { alertSync.finished(id) }
            return batch.filter { nextRound.contains($0.id) }
        }
    }

    private func resetOnlineSearch() {
        #if os(macOS)
        queryBeforeSuggestion = nil
        #endif
        onlineStart = .none
        canTryRelated = false
        shorterQuery = nil
        remoteTask?.cancel()
        if !onlinePages.isEmpty { onlinePages.removeAll() }
        if onlineRequest != nil { onlineRequest = nil }
    }

    typealias ProviderPage = @MainActor (MailAccount, MailEngine, MailRequest) async throws -> ProviderResult

    private func loadProviderPage(_ account: MailAccount, _ engine: MailEngine, _ request: MailRequest) async throws -> ProviderResult {
        var request = request
        request.token = try await access.access(account, engine: engine)
        for attempt in 0..<5 {
            // Renewal can finish after cancellation or a mailbox reconnect.
            try Task.checkCancellation()
            guard accounts.contains(account) else { throw MailFailure(code: "wrongAccount") }
            do { return try await engine.call(request, lane: .sync) }
            catch let error as MailFailure where error.code == "conflict" && attempt < 4 {
                try await Task.sleep(for: .milliseconds(500))
            }
        }
        throw MailFailure(code: "conflict")
    }

    func remoteSearch(more: Bool = false) {
        remoteSearch(more: more, readPage: readProviderPage ?? loadProviderPage)
    }

    func remoteSearch(
        more: Bool = false,
        readPage: @escaping ProviderPage
    ) {
        guard !searchingOnline, !query.isEmpty else { return }
        let eligible = onlineAccounts
        let controls = onlineControls
        if onlinePages.isEmpty && !more {
            for account in eligible { onlinePages[account] = OnlinePage() }
        }
        let step: OnlinePage.Next = more ? .more : .retry
        let targets = eligible.filter { onlinePages[$0]?.next == step }
        guard !targets.isEmpty, let engine, !removingAccount, !changingAddress else { return }
        let filter = query
        let scope = scopeGeneration
        onlineStart = .none
        onlineRequest = OnlineRequest(controls: controls, active: more ? .more : controls.first { $0 != .more })
        remoteTask = Task {
            if !more {
                do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
            }
            @MainActor func active() -> Bool {
                !Task.isCancelled && scope == scopeGeneration && filter == query && self.engine === engine
            }
            for account in targets {
                guard active(), var page = onlinePages[account] else { return }
                // Cancellation leaves only the unfinished account retryable.
                onlinePages[account]?.next = .retry
                do {
                    let request = MailRequest(op: "remoteSearch", accountId: account.id, query: filter)
                    let result = try await readPage(account, engine, request)
                    guard active() else { return }
                    page.next = result.more ? .more : .done
                    page.limited = page.limited || result.limited == true
                    page.incomplete = result.incomplete == true
                    if page.incomplete { incomplete = true }
                    onlinePages[account] = page
                    // An empty final page can still change coverage and offline state.
                    refreshVisiblePage()
                } catch {
                    guard active() else { return }
                    if (error as? MailFailure)?.code == "unauthorized" { access.invalidate(account.id) }
                }
            }
            if active() { onlineRequest = nil }
        }
    }

    struct RemovedSearch {
        enum Result { case removed, partial, unknown }
        let search: SavedSearch
        fileprivate let revision: UInt64
        var result: Result = .removed
    }

    func saveSearch(name: String, filter: String, revision: UInt64) async throws {
        guard revision == savedSearchRevision else { throw MailFailure(code: "wrongAccount") }
        let ids = accounts.map(\.id).filter { accountId == nil || $0 == accountId }
        guard !ids.isEmpty else { throw MailFailure(code: "wrongAccount") }
        try await editSavedSearch(name: name, filter: filter, ids: ids, remove: false)
    }

    func removeSavedSearch(_ search: SavedSearch) async throws -> RemovedSearch {
        guard !savedSearchNeedsRefresh, savedSearches.contains(where: { $0 === search }) else {
            throw MailFailure(code: "conflict")
        }
        var undo = RemovedSearch(search: search, revision: savedSearchRevision)
        do {
            try await editSavedSearch(name: search.name, filter: search.query, ids: search.accountIds, remove: true)
        } catch let failure as MailFailure where failure.code == "storage" {
            guard undo.revision == savedSearchRevision else { throw failure }
            if savedSearchNeedsRefresh {
                undo.result = .unknown
            } else {
                // Removing a shared search can succeed in just one database.
                // Undo skips unchanged copies and refuses to replace a newer query.
                let remaining = Set(savedSearches.filter {
                    $0.name == search.name && $0.query == search.query
                }.flatMap(\.accountIds)).intersection(search.accountIds)
                guard remaining.count < search.accountIds.count else { throw failure }
                if !remaining.isEmpty { undo.result = .partial }
            }
        }
        return undo
    }

    func restoreSavedSearch(_ undo: RemovedSearch) async throws {
        guard undo.revision == savedSearchRevision else { throw MailFailure(code: "wrongAccount") }
        let row = undo.search
        try await editSavedSearch(name: row.name, filter: row.query, ids: row.accountIds, remove: false)
    }

    private func applySavedSearches(_ rows: [SavedSearch], account: String?) {
        if savedList == nil || savedList?.account != account || savedSearchNeedsRefresh || savedSearches != rows {
            savedList = SearchList(account: account, rows: rows)
        }
    }

    func reloadSavedSearches() async {
        guard let engine else { return }
        let owner = folderAccountId
        savedRead &+= 1
        let ticket = savedRead
        func current() -> Bool { engine === self.engine && ticket == savedRead && owner == folderAccountId }
        do {
            let rows = try await readSavedSearches(engine, .init(op: "savedSearches", accountId: owner))
            guard current() else { return }
            try SavedSearch.validate(rows, allowed: Set(owner.map { [$0] } ?? accounts.map(\.id)))
            applySavedSearches(rows, account: owner)
        } catch {
            guard current() else { return }
            savedList = SearchList(account: owner, rows: savedSearches, needsRefresh: true)
        }
    }

    private func editSavedSearch(name: String, filter: String, ids: [String], remove: Bool) async throws {
        guard let engine, !savedSearchNeedsRefresh else { throw MailFailure(code: "storage") }
        savedRead &+= 1
        do {
            try await writeSavedSearch(engine, .init(op: "editSavedSearch", query: filter, name: name,
                                                     accountIds: ids, remove: remove))
        } catch {
            if self.engine === engine { await reloadSavedSearches() }
            throw error
        }
        if self.engine === engine { await reloadSavedSearches() }
    }

    func classify(_ category: String?, key: MailKey) {
        guard let engine else { return }
        Task {
            do {
                try await engine.perform(.init(op: "classify", accountId: key.accountId, threadId: key.threadId, category: category))
                reload()
            } catch { show(error) }
        }
    }

    func setLocal(_ enabled: Bool, for id: String) async throws {
        guard let engine else { throw MailFailure(code: "storage") }
        try await engine.perform(.init(op: "setLocalAI", accountId: id, enabled: enabled))
        if enabled { enabledAI.insert(id) }
        else { enabledAI.remove(id); forgetPrepared(for: id) }
    }

    private func cancelSummary() {
        guard let task = summaryTask else { return }
        task.cancel()
        summaryTask = nil
    }

    func summarize() {
        guard let engine, let key = selection, !hasNewMessage, !messages.isEmpty else { return }
        if !enabledAI.contains(key.accountId) { setupAccount = key.accountId; sheet = .ai; return }
        guard !summaryLoading else { return }
        #if os(macOS)
        readSelection()
        #endif
        let visit = readerVisitID
        let visible = messages.compactMap { message -> ViewedMessage? in
            guard !message.isUnsent else { return nil }
            return ViewedMessage(id: message.id, revision: message.revision,
                                 bodyMissing: message.labels.contains("spoke:body-unavailable"),
                                 contentVersion: message.contentVersion)
        }
        summaryTask = Task { [weak self] in
            guard !Task.isCancelled, let self else { return }
            // A cancelled request may finish after another visit has started.
            defer { if !Task.isCancelled { self.summaryTask = nil } }
            do {
                let result: MailProposal = try await engine.call(.init(op: "summary", accountId: key.accountId,
                                                                      threadId: key.threadId, messages: visible))
                guard !Task.isCancelled, visit == readerVisitID, key == selection else { return }
                guard result.matchesReader(key, messages: messages) else {
                    announce("The conversation changed. Refresh to summarize it.")
                    return
                }
                summary = result
            } catch {
                guard !Task.isCancelled, visit == readerVisitID, key == selection else { return }
                if (error as? MailFailure)?.code == "conflict" {
                    announce("The conversation changed. Refresh to summarize it.")
                } else { show(error) }
            }
        }
    }

    private func senders(for account: MailAccount, engine: MailEngine, draftId: String? = nil) async throws -> MailSenderOptions {
        if account.provider == .gmail && !account.sample {
            let options: MailSenderOptions = try await engine.call(.init(op: "senderOptions", accountId: account.id, draftId: draftId))
            return try options.checked(for: account, saved: draftId != nil)
        }
        return MailSenderOptions(accountId: account.id, email: account.email,
                                 addresses: [account.email] + (account.sample ? account.aliases : []), previousSender: nil)
    }

    var composeSource: ComposeSource? {
        guard !hasNewMessage, let key = selection,
              let message = messages.last(where: { $0.folder != "drafts" }),
              message.accountId == key.accountId, message.threadId == key.threadId else { return nil }
        return ComposeSource(id: message.id, version: message.composeVersion)
    }

    private func replyTargetChanged() {
        if sheet == .chooseFrom { sheet = nil }
        // A refresh already offers Read new message. Keep any Undo or Show
        // action in place while it is still usable.
        if notice?.receipt == nil, notice?.restored == nil {
            announce(MailFailure(code: "replyTargetChanged").localizedDescription)
        }
    }

    func chooseAddress(_ mode: ComposeMode) {
        guard let engine, replyReview == nil, threadDrafts == nil, threadDraftIssue == nil,
              editor == nil, pendingEditor == nil, !working else { return }
        let key = mode == .new ? nil : selection
        let visit = sheetGeneration
        let scope = scopeGeneration
        let version = selectionVersion
        let source = mode == .new ? nil : composeSource
        let list = mode == .new ? newMessageAccounts : accounts.filter { $0.id == key?.accountId }
        guard !list.isEmpty, mode == .new || source != nil else { return }
        working = true
        Task {
            defer { working = false }
            do {
                var options: [MailAccount: [String]] = [:]
                for account in list {
                    options[account] = try await senders(for: account, engine: engine).addresses
                }
                guard self.engine === engine, editor == nil, pendingEditor == nil,
                      visit == sheetGeneration, scope == scopeGeneration,
                      mode == .new ? list == newMessageAccounts : list.allSatisfy({ accounts.contains($0) }),
                      key == nil || (key == selection && version == selectionVersion && source == composeSource) else { return }
                pendingMode = mode
                senderSource = source
                senderChoices = options
                sheet = .chooseFrom
            } catch { show(error) }
        }
    }

    func compose(_ mode: ComposeMode = .new, from chosen: MailAccount? = nil, address: String? = nil) {
        guard replyReview == nil, threadDrafts == nil, threadDraftIssue == nil else { return }
        let source = sheet == .chooseFrom ? senderSource ?? composeSource : composeSource
        openComposer(mode, from: chosen, address: address, choice: .check, source: mode == .new ? nil : source)
    }

    private func scopeReplyList(to account: MailAccount) {
        guard accountId == nil else { return }
        replyListAccount = account.id
        drafts.removeAll { $0.accountId != account.id }
        moreDrafts = false
        outbox.removeAll { $0.accountId != account.id }
    }

    func showReplyOutbox(_ key: MailKey, changing item: MailQueue? = nil) {
        guard sheet == nil, editor == nil, pendingEditor == nil, selection == key,
              accountId == nil || accountId == key.accountId, !removingAccount, !changingAddress,
              let account = accounts.first(where: { $0.id == key.accountId }),
              outbox.contains(where: { $0.state == "queued" && $0.belongs(to: key) }) else { return }
        if let item {
            guard !item.ticket.isEmpty, pendingReplies(to: key) == [item] else { return }
        }
        scopeReplyList(to: account)
        outboxThread = key
        requestedTimeTicket = item?.ticket
        sheet = .outbox
    }

    func takeTimeChange() -> MailQueue? {
        defer { requestedTimeTicket = nil }
        guard sheet == .outbox, let key = outboxThread, let ticket = requestedTimeTicket else { return nil }
        let replies = pendingReplies(to: key)
        guard replies.count == 1, let reply = replies.first, reply.ticket == ticket else { return nil }
        return reply
    }

    func pendingReplies(to key: MailKey) -> [MailQueue] {
        outbox.filter { item in
            guard item.state == "queued", item.belongs(to: key) else { return false }
            // The undo banner already covers an immediate send during its grace period.
            return !undoEntries.contains { $0.send?.ticket == item.ticket && $0.send?.scheduled == false }
        }
    }

    func canOpenThreadDraft(_ key: MailKey) -> Bool {
        selectedRow?.hasDraft == true && sheet == nil && readyForThreadDraft(key)
    }

    private func contactSource(for key: MailKey) -> (MailEngine, MailRow, MailAccount)? {
        guard !hasNewMessage, let engine, let row = selectedRow, row.id == key, !departing.contains(key),
              accountId == nil || accountId == key.accountId,
              let account = currentAccount, account.id == key.accountId,
              !removingAccount, !changingAddress else { return nil }
        return (engine, row, account)
    }

    func isOpeningContact(_ key: MailKey) -> Bool {
        readerVisible && pendingRead == key && threadFailure == nil && contactSource(for: key) != nil
    }

    // The reader keeps the previous messages on screen during a refresh.
    // Keep their sidebar in place too, without authorizing any actions.
    func contactDisplayVisit(for key: MailKey) -> ContactVisit? {
        if let visit = contactVisit(for: key) { return visit }
        guard editor == nil, readerVisible, pendingRead == key, threadFailure == nil,
              !messages.isEmpty else { return nil }
        return rowContactVisit(for: key)
    }

    func contactVisit(for key: MailKey) -> ContactVisit? {
        #if os(macOS)
        // Drafts can open over an unrelated conversation, including one with
        // the same correspondent. Wait for the draft's own message to load.
        if let editor, let thread = editor.replyThread {
            guard let engine, engine === editor.engine, !removingAccount, !changingAddress,
                  editor.account.id == key.accountId, thread == key.threadId,
                  accounts.contains(editor.account), !departing.contains(key),
                  let target = editor.replyTarget, target.key == key,
                  let address = editor.replyCorrespondent else { return nil }
            return ContactVisit(store: ObjectIdentifier(engine), account: editor.account, key: key,
                                selection: selectionVersion, source: .reply(ObjectIdentifier(editor), target, address: address))
        }
        #endif
        // The reader holds its position until the user reveals new mail.
        // A new participant must not become the compose target in the meantime.
        guard !readerVisible || (pendingRead != key && threadFailure == nil) else { return nil }
        return rowContactVisit(for: key)
    }

    private func rowContactVisit(for key: MailKey) -> ContactVisit? {
        guard let (engine, row, account) = contactSource(for: key) else { return nil }
        return ContactVisit(store: ObjectIdentifier(engine), account: account, key: key,
                            selection: selectionVersion, source: .row(readerVisible: readerVisible,
                                sender: row.sender, at: row.at, count: row.count, version: correspondentVersion))
    }

    // Once opened, a related thread has its own lifetime. Changes to the
    // origin's sender or date should not close it or change the mailbox.
    func canReadRelated(_ thread: ContactThread) -> Bool {
        guard sheet == .related, relatedThread == thread, let visit = thread.visit, let engine else { return false }
        return ObjectIdentifier(engine) == visit.store && selectionVersion == visit.selection &&
            selectedRow?.id == visit.key && !departing.contains(visit.key) &&
            (accountId == nil || accountId == visit.key.accountId) && currentAccount == visit.account &&
            !removingAccount && !changingAddress
    }

    func canActOnContact(_ visit: ContactVisit) -> Bool {
        contactVisit(for: visit.key) == visit && !selecting && marked.isEmpty && !signingIn &&
            editor == nil && pendingEditor == nil && replyReview == nil && threadDraftIssue == nil &&
            sheet == nil && afterSheet == nil && failure == nil
    }

    // An accepted click can race the refresh triggered by marking a message read.
    // Wait for that read, including any newer read that replaced it, before
    // checking the original recipient and selection again.
    func validateContactCompose(_ visit: ContactVisit) async throws {
        while pendingRead == visit.key, readerVisible, let read = threadTask,
              contactDisplayVisit(for: visit.key) == visit {
            try Task.checkCancellation()
            await read.value
            if read == threadTask { break }
        }
        guard !Task.isCancelled, canActOnContact(visit) else { throw CancellationError() }
    }

    private func readyForThreadDraft(_ key: MailKey) -> Bool {
        selection == key && engine != nil && currentAccount?.id == key.accountId &&
            (accountId == nil || accountId == key.accountId) && !working && !selecting &&
            afterSheet == nil && editor == nil && pendingEditor == nil && replyReview == nil &&
            threadDraftIssue == nil
    }

    private func inThreadDraftVisit(_ visit: UInt64, _ key: MailKey) -> Bool {
        !Task.isCancelled && visit == draftVisit && selection == key && !selecting && editor == nil &&
            pendingEditor == nil && replyReview == nil && afterSheet == nil
    }

    private static func check(_ page: DraftPage, in key: MailKey, previews: Bool) throws {
        guard Set(page.rows.map(\.id)).count == page.rows.count, !page.rows.isEmpty || !page.more,
              page.rows.allSatisfy({
                  $0.accountId == key.accountId && $0.revision >= 0 &&
                      (previews || ($0.preview == nil && $0.ccPreview == nil && $0.bccPreview == nil)) &&
                      !$0.id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
              }) else { throw MailFailure(code: "conflict") }
    }

    /// Opens the only saved draft in a conversation, or lists that conversation's drafts.
    /// Never uses beginReply, since that can also start a new reply.
    func openThreadDraft(
        _ key: MailKey,
        readPage: @escaping @MainActor (MailEngine, MailRequest) async throws -> DraftPage = { try await $0.call($1) },
        readDraft: @escaping @MainActor (MailEngine, MailRequest) async throws -> MailReplyStart = { try await $0.call($1) }
    ) {
        guard canOpenThreadDraft(key), let engine else { return }
        let visit = draftVisit
        working = true
        Task {
            defer { working = false }
            do {
                // One extra row distinguishes a single draft from a choice without reading any bodies.
                let page = try await readPage(engine, .init(op: "threadDraftRows", accountId: key.accountId,
                                                            threadId: key.threadId, limit: 2, includePreview: false))
                guard inThreadDraftVisit(visit, key) else { return }
                try Self.check(page, in: key, previews: false)
                guard let row = page.rows.first else { throw MailFailure(code: "conflict") }
                if page.rows.count > 1 || page.more {
                    showThreadDrafts(page, for: key)
                    Task { await loadThreadDrafts(readPage: readPage) }
                    return
                }
                try await openSavedDraft(row, in: key, requireSingle: true, visit: visit, readDraft: readDraft)
            } catch { threadDraftFailed(error, key: key, visit: visit) }
        }
    }

    /// The user picked this draft from the conversation's list, so others may exist.
    func chooseThreadDraft(
        _ row: MailDraftRow,
        readDraft: @escaping @MainActor (MailEngine, MailRequest) async throws -> MailReplyStart = { try await $0.call($1) }
    ) {
        guard let list = threadDrafts, sheet == .threadDrafts, threadDraftReview == nil, list.visit == draftVisit,
              list.rows.contains(where: { $0.key == row.key && $0.revision == row.revision }) else { return }
        reopenThreadDraft(row, in: list, requireSingle: false, reviewed: nil, readDraft: readDraft)
    }

    /// Accepts only the recipients that were on screen.
    func continueThreadDraft(
        _ review: ThreadDraftReview,
        readDraft: @escaping @MainActor (MailEngine, MailRequest) async throws -> MailReplyStart = { try await $0.call($1) }
    ) {
        guard let list = threadDrafts, sheet == .threadDrafts, review.visit == draftVisit,
              threadDraftReview?.draft == review.draft, threadDraftReview?.context == review.context,
              threadDraftReview?.recipientsChanged == review.recipientsChanged else { return }
        reopenThreadDraft(review.row, in: list, requireSingle: review.requireSingle, reviewed: review,
                          readDraft: readDraft)
    }

    func returnToThreadDrafts() {
        guard !working, threadDrafts?.hasChoice == true else { return }
        threadDraftReview = nil
    }

    private func reopenThreadDraft(
        _ row: MailDraftRow, in list: ThreadDrafts, requireSingle: Bool, reviewed: ThreadDraftReview?,
        readDraft: @escaping @MainActor (MailEngine, MailRequest) async throws -> MailReplyStart
    ) {
        guard readyForThreadDraft(list.key) else { return }
        working = true
        Task {
            defer { working = false }
            do {
                try await openSavedDraft(row, in: list.key, requireSingle: requireSingle, reviewed: reviewed,
                                          visit: list.visit, readDraft: readDraft)
            } catch { threadDraftFailed(error, key: list.key, visit: list.visit) }
        }
    }

    private func openSavedDraft(
        _ row: MailDraftRow, in key: MailKey, requireSingle: Bool, reviewed: ThreadDraftReview? = nil, visit: UInt64,
        readDraft: @MainActor (MailEngine, MailRequest) async throws -> MailReplyStart
    ) async throws {
        guard let engine, inThreadDraftVisit(visit, key) else { return }
        let version = selectionVersion
        // A mailbox refresh can arrive while checking the saved sender.
        @MainActor func validate() throws {
            guard inThreadDraftVisit(visit, key) else { throw CancellationError() }
            guard selectedRow?.hasDraft == true,
                  !self.drafts.contains(where: { $0.key == row.key && $0.revision > row.revision }),
                  !self.outbox.contains(where: { $0.accountId == row.accountId && $0.draftId == row.id }),
                  self.delivery[row.accountId]?.uncertain.contains(where: { $0.draftId == row.id }) != true else {
                throw MailFailure(code: "conflict")
            }
        }
        let start = try await readDraft(engine, .init(op: "openThreadDraft", accountId: key.accountId,
            threadId: key.threadId, draftId: row.id, expectedRevision: row.revision, requireSingle: requireSingle))
        try validate()
        let draft = start.draft
        guard start.resumed, start.otherReply == nil, draft.accountId == key.accountId,
              draft.threadId == key.threadId, draft.id == row.id, draft.revision == row.revision,
              start.replyContext?.sender.isEmpty != true,
              start.replyContext?.parentVerified != false || start.recipientsChanged else {
            throw MailFailure(code: "conflict")
        }
        if let reviewed {
            guard reviewed.draft == draft, reviewed.context == start.replyContext,
                  reviewed.recipientsChanged == start.recipientsChanged else { throw MailFailure(code: "conflict") }
        }
        let copies = (draft.cc + draft.bcc).trimmingCharacters(in: .whitespacesAndNewlines)
        if reviewed == nil && (start.recipientsChanged || !copies.isEmpty) {
            if sheet != .threadDrafts { showThreadDrafts(.init(rows: [row], more: false), for: key) }
            threadDraftReview = ThreadDraftReview(draft: draft, context: start.replyContext,
                recipientsChanged: start.recipientsChanged, visit: draftVisit, row: row, requireSingle: requireSingle)
            return
        }
        try await present(draft, selectionAtStart: version, expectedSender: start.replyContext?.sender,
                          trackDraftVisit: true, validate: validate)
    }

    // Showing the sheet starts a new visit. The list belongs to that one.
    private func showThreadDrafts(_ page: DraftPage, for key: MailKey) {
        sheet = .threadDrafts
        threadDrafts = ThreadDrafts(key: key, visit: draftVisit, rows: page.rows, more: page.more)
    }

    /// Reads the first page again, or appends the next one.
    func loadThreadDrafts(
        next: Bool = false,
        readPage: @MainActor (MailEngine, MailRequest) async throws -> DraftPage = { try await $0.call($1) }
    ) async {
        guard let engine, let list = threadDrafts, draftListActive, !next || (list.more && !list.loading) else { return }
        let offset = next ? list.rows.count : 0
        threadDraftLoad &+= 1
        let load = threadDraftLoad
        func current() -> Bool { load == threadDraftLoad && threadDrafts?.visit == list.visit }
        threadDrafts?.loading = true
        defer { if current() { threadDrafts?.loading = false } }
        do {
            let page = try await readPage(engine, .init(
                op: "threadDraftRows", accountId: list.key.accountId, threadId: list.key.threadId,
                limit: next ? 50 : min(max(50, list.rows.count), 200), offset: offset, includePreview: true
            ))
            guard current() else { return }
            try Self.check(page, in: list.key, previews: true)
            var rows = next ? list.rows : []
            var known = Set(rows.map(\.key))
            rows.append(contentsOf: page.rows.filter { known.insert($0.key).inserted })
            threadDrafts?.rows = rows
            threadDrafts?.more = page.more && rows.count > offset && rows.count <= Self.maxDraftOffset
        } catch {
            if current() { show(error, fallback: "Couldn’t load these drafts. Try again.") }
        }
    }

    private func threadDraftFailed(_ error: Error, key: MailKey, visit: UInt64) {
        guard inThreadDraftVisit(visit, key), !(error is CancellationError) else { return }
        guard let account = currentAccount, let code = (error as? MailFailure)?.code,
              code == "conflict" || code == "unavailable" else {
            show(error, fallback: "Couldn’t open this draft. Try again.")
            return
        }
        threadDraftIssue = ThreadDraftIssue(account: account, visit: draftVisit)
        if threadDrafts != nil {
            // The reviewed copy is out of date. Go back to what is saved now.
            threadDraftReview = nil
            Task { await loadThreadDrafts() }
        }
    }

    func resolveThreadDraft(_ issue: ThreadDraftIssue, in destination: MailCommand) {
        guard issue.visit == draftVisit, accounts.contains(issue.account),
              destination == .drafts || destination == .outbox else { return }
        threadDraftIssue = nil
        openReplyList(destination, for: issue.account)
    }

    private func openReplyList(_ destination: MailCommand, for account: MailAccount) {
        let dismissFirst = presentedSheet != nil
        scopeReplyList(to: account)
        if dismissFirst {
            afterSheet = destination
            sheet = nil
        } else {
            destination.run(in: self)
            Task { do { try await loadSideLists() } catch { show(error) } }
        }
    }

    func resolveReply(_ review: ReplyReview, continueDraft: Bool) {
        guard selectionVersion == review.selectionVersion, review.engine === engine, selection == review.key,
              let account = accounts.first(where: { $0.id == review.key.accountId }) else { return }
        replyReview = nil
        if continueDraft, let other = review.other {
            openReplyList(other.inDrafts ? .drafts : .outbox, for: account)
            return
        }
        openComposer(review.mode, from: account, address: review.sender,
                     choice: continueDraft ? .resume(review.draft) : .fresh, source: review.source)
    }

    private func openComposer(_ mode: ComposeMode, from chosen: MailAccount?, address: String?,
                              choice: ReplyChoice, source: ComposeSource?) {
        guard let engine, editor == nil, pendingEditor == nil, !working else { return }
        let visit = sheetGeneration
        let scope = scopeGeneration
        let key = mode == .new ? nil : selection
        let version = selectionVersion
        guard mode == .new || (key != nil && source != nil) else { return }
        guard key == nil || source == composeSource else { return replyTargetChanged() }
        let account: MailAccount
        if let key {
            guard let source = accounts.first(where: { $0.id == key.accountId }),
                  chosen == nil || chosen == source else { return }
            account = source
        } else {
            let available = newMessageAccounts
            if let chosen {
                guard available.contains(chosen) else { return }
                account = chosen
            } else if available.count == 1 {
                account = available[0]
            } else {
                chooseAddress(.new)
                return
            }
        }
        working = true
        Task {
            var needAddress = false
            defer {
                working = false
                if needAddress { chooseAddress(mode) }
            }
            do {
                if mode == .new, address == nil, account.provider == .gmail, !account.sample {
                    let options = try await senders(for: account, engine: engine)
                    guard self.engine === engine, visit == sheetGeneration, scope == scopeGeneration,
                          accounts.contains(account), editor == nil, pendingEditor == nil else { return }
                    if options.addresses.count > 1 {
                        pendingMode = .new
                        senderChoices = [account: options.addresses]
                        sheet = .chooseFrom
                        return
                    }
                }
                let start: MailReplyStart
                let checkSaved: Bool
                if case .fresh = choice { checkSaved = false } else { checkSaved = mode == .reply || mode == .replyAll }
                let request = MailRequest(op: checkSaved ? "beginReply" : "compose", accountId: account.id,
                                          threadId: key?.threadId, mode: mode, expectedSource: source, sender: address)
                if checkSaved {
                    start = try await engine.call(request, lane: .write)
                } else {
                    let draft: ComposeDraft = try await engine.call(request, lane: .write)
                    start = MailReplyStart(draft: draft, resumed: false, recipientsChanged: false, otherReply: nil)
                }
                guard self.engine === engine, editor == nil, pendingEditor == nil, visit == sheetGeneration, scope == scopeGeneration,
                      key == nil || (key == selection && version == selectionVersion && source == composeSource), accounts.contains(account) else { return }
                guard start.draft.accountId == account.id,
                      start.draft.threadId == (mode == .forward ? nil : key?.threadId) else {
                    throw MailFailure(code: "wrongAccount")
                }
                guard !start.draft.id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                      start.resumed ? start.draft.revision >= 0 : start.draft.revision == 0,
                      start.otherReply == nil || (!start.resumed && !start.recipientsChanged) else {
                    throw MailFailure(code: "conflict")
                }
                if case .resume(let reviewed) = choice {
                    // A saved draft can change while the dialog is on screen.
                    guard start.resumed, reviewed == start.draft else { throw MailFailure(code: "conflict") }
                } else if start.recipientsChanged || start.otherReply != nil {
                    guard start.resumed || start.otherReply != nil, let key, let source else { throw MailFailure(code: "conflict") }
                    replyReview = ReplyReview(engine: engine, key: key, source: source, selectionVersion: version, mode: mode, sender: address,
                                              draft: start.draft, other: start.otherReply)
                    return
                }
                let prepared = mode == .reply && !start.resumed ? key.flatMap { preparedReplies[$0] } : nil
                try await present(start.draft, existing: start.resumed, prepared: prepared,
                                  selectionAtStart: key == nil ? nil : version, source: source, expectedSender: address,
                                  isForward: mode == .forward, isNew: mode == .new)
            } catch let failure as MailFailure where failure.code == "replyTargetChanged" {
                guard self.engine === engine, visit == sheetGeneration, scope == scopeGeneration,
                      let key, selection == key, version == selectionVersion else { return }
                replyTargetChanged()
                open(key)
            } catch let failure as MailFailure where failure.code == "chooseSender" {
                guard self.engine === engine, visit == sheetGeneration, scope == scopeGeneration, key == nil || (key == selection && version == selectionVersion && source == composeSource) else { return }
                guard case .check = choice else { show(MailFailure(code: "conflict")); return }
                needAddress = true
            } catch { show(error) }
        }
    }

    // Sender lookup and dismissing the address picker both yield to sync.
    // A saved draft opened by ID does not target the latest message.
    private func canPresentEditor(_ version: UInt64?, source: ComposeSource?, savedDraft: Bool) -> Bool {
        guard let version else { return true }
        return selectionVersion == version && (savedDraft || (!hasNewMessage && (source == nil || source == composeSource)))
    }

    func present(_ d: ComposeDraft, existing: Bool = true, prepared: MailProposal? = nil,
                 selectionAtStart: UInt64? = nil, source: ComposeSource? = nil, expectedSender: String? = nil, isForward: Bool = false,
                 isNew: Bool = false, trackDraftVisit: Bool = false, origin: DraftLocation? = nil,
                 validate: @MainActor () async throws -> Void = {}) async throws {
        guard let engine, let account = accounts.first(where: { $0.id == d.accountId }), editor == nil else {
            throw MailFailure(code: "wrongAccount")
        }
        let visit = sheetGeneration
        let scope = scopeGeneration
        let sender: String = try await engine.call(.init(op: "identity", accountId: d.accountId, draft: d))
        try await validate()
        let options = try await senders(for: account, engine: engine, draftId: existing ? d.id : nil)
        let revoked = options.previousSender?.caseInsensitiveCompare(sender) == .orderedSame
        guard (revoked || options.includes(sender)),
              expectedSender == nil || expectedSender?.caseInsensitiveCompare(sender) == .orderedSame else {
            throw MailFailure(code: "wrongAccount")
        }
        let session = EditorSession(engine: engine, draft: d, account: account, sender: sender, existing: existing,
                                    isForward: isForward, isNew: isNew, endpointKeys: isDemo ? nil : access.endpointKeys, pairing: pairing)
        session.senderUnavailable = revoked
        if let prepared, let id = prepared.proposalId, preparingMailboxes.contains(d.accountId) {
            let check = MailRequest(op: "checkSuggestion", accountId: d.accountId, draft: d, proposalId: id)
            // The user can always reply even if a proposal went stale while opening.
            if (try? await engine.perform(check, lane: .read)) != nil {
                session.prepared = prepared
            }
        }
        try await validate()
        guard self.engine === engine, editor == nil, pendingEditor == nil,
              visit == sheetGeneration, scope == scopeGeneration, accounts.contains(account),
              canPresentEditor(selectionAtStart, source: source, savedDraft: trackDraftVisit),
              existing || d.threadId == nil || (selection?.accountId == d.accountId && selection?.threadId == d.threadId) else { return }
        session.draftOrigin = origin
        if presentedSheet != nil {
            pendingEditor = PendingEditor(session: session, selectionAtStart: selectionAtStart, source: source)
            sheet = nil
            // Closing the sheet ends its visit. Anything after that is a departure.
            if trackDraftVisit {
                pendingEditor = PendingEditor(session: session, selectionAtStart: selectionAtStart, draftVisit: draftVisit)
            }
        } else {
            sheet = nil
            activateEditor(session)
        }
    }

    func replaceEditor(_ source: EditorSession, copy: ComposeDraft) throws {
        guard let engine, engine === source.engine, editor === source,
              let account = accounts.first(where: { $0 == source.account }),
              copy.accountId == account.id, copy.threadId == source.draft.threadId else {
            throw MailFailure(code: "wrongAccount")
        }
        let replacement = EditorSession(engine: engine, draft: copy, account: account, sender: account.email,
                                        existing: true, isForward: source.isForward, wasSeparate: source.wasSeparate,
                                        endpointKeys: isDemo ? nil : access.endpointKeys, pairing: pairing)
        if let origin = source.draftOrigin {
            replacement.draftOrigin = DraftLocation(key: .init(accountId: account.id, draftId: copy.id),
                account: origin.account, loaded: origin.loaded, scope: origin.scope)
        }
        activateEditor(replacement)
        Task { try? await loadSideLists() }
    }

    private func activateEditor(_ session: EditorSession) {
        preparationTask?.cancel()
        if let key = selection, let prepared = session.prepared,
           preparedReplies[key]?.proposalId == prepared.proposalId {
            preparedReplies[key] = nil
        }
        #if os(macOS)
        // A list shortcut and the command palette should open the same reader
        // as Return. A draft from another conversation retains its own context.
        if let thread = session.replyThread, session.draftOrigin == nil,
           let row = selectedRow, row.threadId == thread, row.accountId == session.account.id,
           !showsSplitReader, !drawsReader {
            releaseReaderFrame()
            readerPresented = true
            requestReadVisit()
        }
        #endif
        editor = session
    }

    func sheetDismissed() {
        defer { offerSendNotice() }
        labelContext = nil
        if let deferredCommand {
            afterSheet = nil
            deferredCommand.resolve(in: self)?.run(in: self)
        }
        guard let pending = pendingEditor else { return }
        pendingEditor = nil
        let session = pending.session
        guard sheet == nil, editor == nil, session.engine === engine, accounts.contains(session.account),
              canPresentEditor(pending.selectionAtStart, source: pending.source, savedDraft: pending.draftVisit != nil),
              pending.draftVisit == nil || pending.draftVisit == draftVisit else { return }
        activateEditor(session)
    }

    func closeEditor(_ id: String, returnToList: Bool = false) {
        guard let session = editor, session.draft.id == id else { return }
        editor = nil
        if returnToList, let origin = session.draftOrigin, origin.scope == scopeGeneration,
           origin.key.accountId == session.account.id, origin.key.draftId == id,
           engine === session.engine, accounts.contains(session.account), sheet == nil, !removingAccount, !changingAddress {
            draftLocation = origin
            #if os(macOS)
            restoreDraftList()
            #endif
            // DraftList refreshes its own pages, including the saved excerpt.
            reload()
            return
        }
        Task {
            try? await loadSideLists()
            reload()
        }
    }

    // iOS has to dismiss the editor sheet before it can present the list.
    func restoreDraftList() {
        guard let location = draftLocation, location.scope == scopeGeneration,
              editor == nil, pendingEditor == nil, sheet == nil, !removingAccount, !changingAddress,
              let account = accounts.first(where: { $0.id == location.key.accountId }) else { return }
        if location.account != nil { scopeReplyList(to: account) }
        sheet = .drafts
    }

    // Register the click before starting the task. A second Undo may finish
    // first, and neither cancellation should have to wait for the other.
    func editOutbox(_ change: @escaping @MainActor () async throws -> Void,
                    onError: (@MainActor (Error) async -> Void)? = nil) {
        pendingOutboxEdits += 1
        Task {
            defer { pendingOutboxEdits -= 1 }
            do { try await change() }
            catch {
                outboxFailures &+= 1
                if let onError { await onError(error) }
                else { show(error) }
            }
        }
    }

    func withdraw(_ item: DeliveryIssues.Unconfirmed) async throws {
        guard let engine else { return }
        let d: ComposeDraft = try await engine.call(.init(op: "abandon", accountId: item.accountId, draftId: item.draftId,
                                                          internetId: item.internetId, confirmed: true), lane: .write)
        try await loadSideLists()
        try await present(d)
    }

    func changeSendTime(_ item: MailQueue, to date: Date) async throws {
        guard let engine, sheet == .outbox, !removingAccount, !changingAddress,
              item.state == "queued", !item.ticket.isEmpty, visibleOutbox.contains(item),
              listAccount == nil || listAccount == item.accountId,
              accounts.contains(where: { $0.id == item.accountId }) else { throw MailFailure(code: "conflict") }
        let request = MailRequest(op: "rescheduleSend", accountId: item.accountId, draftId: item.draftId,
                                  until: date.unixSeconds, ticket: item.ticket)
        let updated: MailQueue = try await engine.call(request, lane: .write)
        guard self.engine === engine else { throw CancellationError() }
        guard updated.accountId == item.accountId, updated.draftId == item.draftId,
              updated.due == date.unixSeconds, updated.state == "queued",
              updated.threadId == item.threadId, updated.doneAfterSend == item.doneAfterSend,
              updated.separateCount == item.separateCount,
              !updated.ticket.isEmpty, updated.ticket != item.ticket else { throw MailFailure(code: "conflict") }
        planDelivery(updated)
        forgetSends { $0.account.id == item.accountId && $0.ticket == item.ticket }
        // Never reinsert a row removed by a newer refresh or a mailbox switch.
        if let index = outbox.firstIndex(of: item) {
            outbox[index] = updated
            outbox.sort { $0.due < $1.due }
        }
        try? await loadSideLists()
    }

    func restore(
        _ item: MailQueue,
        from thread: MailKey? = nil,
        cancel: @MainActor (MailEngine, MailRequest) async throws -> ComposeDraft = { try await $0.call($1, lane: .write) }
    ) async throws {
        guard let engine else { return }
        let visit = draftVisit
        if let thread {
            guard sheet == nil, readyForThreadDraft(thread), !removingAccount, !changingAddress,
                  !item.ticket.isEmpty, pendingReplies(to: thread) == [item] else { return }
        }
        let account = accounts.first { $0.id == item.accountId }
        let d = try await cancel(engine, item.cancellation)
        if engine === self.engine { forgetSends { $0.ticket == item.ticket && $0.account.id == item.accountId } }
        guard d.id == item.draftId, d.accountId == item.accountId,
              thread == nil || d.threadId == thread?.threadId else { throw MailFailure(code: "wrongAccount") }
        guard engine === self.engine else { return }
        @MainActor func current() -> Bool {
            guard let account, accounts.contains(account) else { return false }
            if let thread {
                return sheet == nil && inThreadDraftVisit(visit, thread) && readyForThreadDraft(thread) &&
                    !removingAccount && !changingAddress
            }
            return !Task.isCancelled && visit == draftVisit && sheet == .outbox && afterSheet == nil &&
                !working && editor == nil && pendingEditor == nil && replyReview == nil
        }
        do {
            // Always refresh Drafts. Only the original conversation or Outbox visit can reopen the editor.
            try await loadSideLists()
            guard current() else { return }
            // Only a new message can be waiting as a group.
            try await present(d, isNew: item.separateCount != nil, trackDraftVisit: true) {
                guard current() else { throw CancellationError() }
            }
        } catch {
            guard current() else { return }
            throw error
        }
    }
}

extension Workspace {
    func waitForRefresh(cancelOnExit: Bool = true) async {
        let task = syncTask
        // The list can leave the screen while a foreground sync serves
        // every mailbox. Only an expiring OS background task owns cancellation.
        if !cancelOnExit {
            await task?.value
            return
        }
        await withTaskCancellationHandler {
            await task?.value
        } onCancel: { task?.cancel() }
    }
}

// The Rust outbox owns the draft. The inbox needs only a one-use cancellation ticket.
extension Workspace {
    private struct QueuedSend {
        let account: MailAccount
        let ticket, draftId, sender: String
        let thread: String?
        let revision: Int64
        let isForward: Bool
        let isNew: Bool
        let title: String
        let suffix: String
        var held: Bool
        var label: String { (held ? "Sign in again to send" : title) + suffix }
        let deadline: ContinuousClock.Instant
        let duration: Duration
        let scheduled: Bool
        var dismissed = false
    }

    /// A password change can pause or release a send while Undo is on screen.
    /// Keep the same receipt, deadline and button, including when cycling through sends.
    private func refreshSendNotices() {
        for index in undoEntries.indices {
            guard var send = undoEntries[index].send, !send.dismissed,
                  let item = outbox.first(where: {
                      $0.state == "queued" && $0.accountId == send.account.id &&
                          $0.draftId == send.draftId && $0.ticket == send.ticket
                  }), send.held != item.waitingForSignIn else { continue }
            send.held = item.waitingForSignIn
            undoEntries[index].send = send
            if let id = undoEntries[index].id, notice?.receipt == id {
                notice?.message = send.label
            }
        }
    }

    private func otherSend(for receipt: String) -> UndoEntry? {
        guard notice?.receipt == receipt, notice?.sendDeadline != nil else { return nil }
        let now = ContinuousClock.now
        let live = undoEntries.filter { entry in
            guard let send = entry.send, !send.dismissed, send.deadline > now else { return false }
            return entry.applies(to: accountId) && !undoing.contains(entry.token)
        }
        guard live.count > 1, let index = live.firstIndex(where: { $0.id == receipt }) else { return nil }
        return live[index == 0 ? live.count - 1 : index - 1]
    }

    func hasOtherSend(for receipt: String) -> Bool { otherSend(for: receipt) != nil }

    func sendDetails(for receipt: String, previews: Bool) -> (recipient: String?, subject: String?)? {
        guard previews, notice?.receipt == receipt,
              let entry = undoEntries.last(where: { $0.id == receipt && $0.applies(to: accountId) }),
              let send = entry.send, let account = accounts.first(where: { $0 == send.account }),
              selection?.accountId != account.id || selection?.threadId != send.thread || hasOtherSend(for: receipt),
              let item = outbox.first(where: { $0.ticket == send.ticket && $0.accountId == account.id }) else { return nil }
        // Send & Done can already be showing a different conversation.
        // Only the queued ticket has the correct To line.
        if accountId == nil && accounts.count > 1 {
            let label = MailAccount.inboxLabels(accounts)[account.id] ?? account.shortName
            return (item.recipientLine, item.subject.isEmpty ? label : "\(label) · \(item.subject)")
        }
        return (item.recipientLine, item.subject.isEmpty ? nil : item.subject)
    }

    func showOtherSend(for receipt: String) {
        guard sheet == nil, editor == nil, pendingEditor == nil,
              let entry = otherSend(for: receipt), let send = entry.send else { return }
        announce(send.label, receipt: entry.id)
    }

    /// Hides the notice without treating it as the user's choice to dismiss a send.
    private func clearNotice() {
        noticeTask?.cancel()
        let shown = notice?.receipt
        notice = nil
        if let index = undoEntries.firstIndex(where: { $0.send != nil && $0.id == shown }) {
            undoEntries[index].send?.dismissed = false
        }
    }

    /// Once nothing covers it, brings back the newest send that can still be
    /// canceled, then any outcome not shown yet. The pause keeps a double tap
    /// on one Undo button from reaching the button that replaces it.
    private func offerSendNotice() {
        guard !sendOutcomes.isEmpty || undoEntries.contains(where: { $0.send != nil }) else { return }
        sendOffer?.cancel()
        sendOffer = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(500))
            guard !Task.isCancelled, let self, notice == nil, sheet == nil,
                  editor == nil, pendingEditor == nil else { return }
            if let entry = undoEntries.last(where: {
                guard let send = $0.send else { return false }
                return !send.dismissed && send.deadline > .now && $0.applies(to: self.accountId)
            }), let send = entry.send {
                announce(send.label, receipt: entry.id)
            } else if !sendOutcomes.isEmpty {
                let (account, canceled) = sendOutcomes.removeFirst()
                let here = accountId == nil || accountId == account.id
                if canceled {
                    announce(here ? "Send canceled. Open Drafts to continue."
                             : "Send canceled. The draft is in its original account.")
                } else {
                    announce("Couldn’t confirm cancellation. Check Outbox and Sent"
                             + (here ? "." : " in the original account."))
                }
            }
        }
    }

    private func forgetSends(where remove: (QueuedSend) -> Bool) {
        let old = undoEntries.filter { $0.send.map(remove) == true }
        guard !old.isEmpty else { return }
        if old.contains(where: { $0.id == notice?.receipt }) { notice = nil }
        undoEntries.removeAll { entry in old.contains { $0.token == entry.token } }
    }

    private func planDelivery(_ item: MailQueue) {
        guard item.state == "queued", !item.waitingForSignIn else { return }
        nextDeliveryCheck = min(nextDeliveryCheck, item.date)
        #if os(iOS)
        if accounts.contains(where: { $0.id == item.accountId && !$0.sample }) {
            Task { await scheduleRefresh(sendAt: item.date) }
        }
        #endif
    }

    func didQueue(_ session: EditorSession, intent: ComposerSendIntent = .send, now: Date = .now) {
        guard editor === session, engine === session.engine, let item = session.queuedItem,
              item.accountId == session.account.id, item.draftId == session.id else { return }
        planDelivery(item)
        closeEditor(session.id)
        guard accounts.contains(session.account), accountId == nil || accountId == item.accountId else { return }
        // The write already returned the durable row. A pre-send overview can
        // finish before closeEditor's refresh and temporarily hide it from Outbox.
        if item.state == "queued", listAccount == nil || listAccount == item.accountId {
            sideGeneration += 1
            var pending = outbox.filter { $0.accountId != item.accountId || $0.draftId != item.draftId }
            pending.append(item)
            outbox = pending.sorted { $0.due < $1.due }
        }
        if intent == .sendAndDone {
            readerPresented = false
            mobileThread = false
            // Keep the source thread until delivery is confirmed. Let the user
            // start reading the next conversation during the undo window.
            if showsSplitReader, item.state == "queued", item.doneAfterSend == true,
               let key = selection, item.belongs(to: key), marked.isEmpty, !selecting,
               let index = rows.firstIndex(where: { $0.id == key }),
               let next = rows.dropFirst(index + 1).first(where: { !departing.contains($0.id) }) {
                open(next.id)
            }
        }
        let scheduled = session.draft.sendAt != nil
        let window = Double(session.queuedDelay.rawValue)
        let remaining = min(window, item.date.timeIntervalSince(now))
        guard item.state == "queued", remaining > 0 else {
            switch item.state {
            case "submitted": announce("Submitted to provider")
            case "sending", "queued": announce(item.waitingForSignIn ? "Sign in again to send" : "Sending…")
            default: announce("Delivery unconfirmed. Check Outbox and Sent.")
            }
            return
        }
        let time = Duration.seconds(remaining)
        let overlap = undoEntries.contains { $0.send != nil }
        sendNumber = overlap ? sendNumber + 1 : 1
        let status = scheduled ? "Scheduled · \(item.date.deliveryTime(relativeTo: .now))" : "Queued"
        let note = intent == .sendAndDone ? "Done after sending" : item.separateLabel
        let title = note.map { "\(status) · \($0)" } ?? status
        let suffix = overlap ? " #\(sendNumber)" : ""
        let send = QueuedSend(account: session.account, ticket: item.ticket, draftId: item.draftId,
                              sender: session.sender, thread: session.replyThread, revision: session.draft.revision,
                              isForward: session.isForward, isNew: session.isNew, title: title, suffix: suffix,
                              held: item.waitingForSignIn, deadline: .now.advanced(by: time),
                              duration: .seconds(window), scheduled: scheduled)
        let receipt = "send-" + UUID().uuidString
        let entry = UndoEntry(id: receipt, accounts: [item.accountId], anchor: nil, send: send)
        undoEntries.append(entry)
        trimUndoHistory()
        announce(send.label, receipt: receipt)
        Task { [weak self, token = entry.token, deadline = send.deadline] in
            try? await Task.sleep(until: deadline, clock: .continuous)
            self?.expireSend(token)
        }
    }

    private func expireSend(_ token: UUID) {
        guard let entry = undoEntries.first(where: { $0.token == token && $0.send != nil }) else { return }
        undoEntries.removeAll { $0.token == token }
        if notice?.receipt == entry.id { notice = nil }
    }

    private func cancelSend(_ send: QueuedSend, entry: UndoEntry, engine: MailEngine,
                            using recover: @escaping @MainActor (MailRequest) async throws -> ComposeDraft) {
        expireSend(entry.token)
        guard send.deadline > .now, accounts.contains(send.account) else { return }
        let request = MailRequest(op: "cancelSend", accountId: send.account.id, draftId: send.draftId,
                                  expectedRevision: send.revision, ticket: send.ticket)
        let visit = draftVisit
        let originalSheet = sheetGeneration
        let version = selectionVersion
        let token = entry.token
        sendRecovery = token
        // Cancellation must reach the writer without waiting for list reads or earlier UI work.
        editOutbox { [self] in
            defer { if sendRecovery == token { sendRecovery = nil } }
            @MainActor func current() -> Bool {
                self.engine === engine && accounts.contains(send.account) && sendRecovery == token &&
                    visit == draftVisit && sheetGeneration == originalSheet && selectionVersion == version &&
                    !removingAccount && !changingAddress && !working && sheet == nil && afterSheet == nil &&
                    editor == nil && pendingEditor == nil && replyReview == nil
            }
            var canceled = false, reopened = false
            do {
                let draft = try await recover(request)
                guard draft.accountId == send.account.id, draft.id == send.draftId,
                      draft.revision == send.revision, draft.threadId == send.thread else {
                    throw MailFailure(code: "conflict")
                }
                canceled = true
                if current() {
                    try await present(draft, expectedSender: send.sender, isForward: send.isForward,
                                      isNew: send.isNew, trackDraftVisit: true) {
                        guard current() else { throw CancellationError() }
                    }
                    // Presenting can also stop without an error after a navigation.
                    reopened = editor?.id == draft.id || pendingEditor?.session.id == draft.id
                    if reopened, showsSplitReader, let thread = draft.threadId {
                        let origin = MailKey(accountId: draft.accountId, threadId: thread)
                        if selection != origin { open(origin) }
                    }
                }
            } catch {
                // Failure to reopen a saved draft does not undo the cancellation.
                if !canceled { outboxFailures &+= 1 }
            }
            // Moving on only gives up reopening. The user still learns what happened.
            if !reopened, self.engine === engine, accounts.contains(send.account) {
                sendOutcomes.append((send.account, canceled))
                offerSendNotice()
            }
            if self.engine === engine, accounts.contains(send.account) {
                try? await loadSideLists()
                if self.engine === engine { reload() }
            }
        }
    }
}
