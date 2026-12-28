#if os(macOS)
import SwiftUI

/// Snooze, Move or label and Send from on the Mac: one short column of mail choices instead of a form.
/// The sheet is as tall as its content. Escape and the close button both leave it.
struct MailActionSheet<Content: View>: View {
    let title: String
    var note: String?
    var width: CGFloat = 380
    let close: () -> Void
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                HStack(alignment: .firstTextBaseline, spacing: 7) {
                    Text(title)
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(MailColor.ink)
                        .accessibilityAddTraits(.isHeader)
                    if let note {
                        Text(note)
                            .font(.system(size: 12))
                            .monospacedDigit()
                            .foregroundStyle(MailColor.secondary)
                    }
                }
                .lineLimit(1)
                Spacer(minLength: 8)
                Button(action: close) {
                    Image(systemName: "xmark")
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(MailColor.muted)
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(QuietButton())
                .keyboardShortcut(.cancelAction)
                .accessibilityLabel("Close")
                .help("Close")
            }
            .padding(.leading, MailChoiceMetrics.margin)
            .padding(.trailing, 9)
            .frame(height: 42)
            content
        }
        .frame(width: width)
        .fixedSize(horizontal: false, vertical: true)
        .background(MailColor.paper)
        .presentationBackground(MailColor.paper)
    }
}

enum MailSheetFocus: Hashable { case choices, field }

enum MailChoiceMetrics {
    /// Space between the sheet edge and a row's highlight.
    static let inset: CGFloat = 6
    /// Space between a row's highlight and its symbol.
    static let padding: CGFloat = 10
    static let row: CGFloat = 32
    static let header: CGFloat = 24
    static let divider: CGFloat = 11
    static let symbol: CGFloat = 20
    static let gap: CGFloat = 8
    /// Where symbols start, measured from the sheet edge.
    static let margin = inset + padding
    /// Where titles start, measured from the sheet edge.
    static let textColumn = margin + symbol + gap
}

struct MailChoice: Identifiable {
    let id: String
    let symbol: String
    var symbolSize: CGFloat = 13
    var tint: Color?
    let title: Text
    /// Shown at the trailing edge, such as the exact time a snooze ends.
    var detail: String?
    var help: String?
    var isEnabled = true
    let action: () -> Void
}

struct MailChoiceGroup: Identifiable {
    let id: String
    var header: String?
    let choices: [MailChoice]
}

/// Full-width rows that work with the pointer, with VoiceOver and Full Keyboard Access as buttons, and
/// with the arrow keys once the list has focus. Return or Space takes the row the arrows chose. Without
/// one, Return is left for the sheet's default button.
struct MailChoiceList: View {
    let groups: [MailChoiceGroup]
    let focus: FocusState<MailSheetFocus?>.Binding
    /// The sheet reads its own focus state and passes the answer, so this view follows every change.
    let navigating: Bool
    var startsOnFirst = false
    var reveal: (String) -> Void = { _ in }

    @State private var moved = false
    @State private var highlight: String?

    private var enabled: [MailChoice] { groups.flatMap(\.choices).filter(\.isEnabled) }

    private var chosen: MailChoice? {
        if moved { return enabled.first { $0.id == highlight } }
        return startsOnFirst ? enabled.first : nil
    }

    var body: some View {
        let highlighted = navigating ? chosen?.id : nil
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(groups.enumerated()), id: \.element.id) { index, group in
                if Self.divides(groups, at: index) {
                    Rectangle().fill(MailColor.line)
                        .frame(height: 1)
                        .padding(.horizontal, MailChoiceMetrics.padding)
                        .frame(height: MailChoiceMetrics.divider)
                }
                if let header = group.header {
                    Text(verbatim: header)
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(MailColor.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .padding(.bottom, 4)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .frame(height: MailChoiceMetrics.header, alignment: .bottom)
                        .padding(.horizontal, MailChoiceMetrics.padding)
                        .accessibilityAddTraits(.isHeader)
                }
                ForEach(group.choices) { choice in
                    MailChoiceRow(choice: choice, highlighted: choice.id == highlighted)
                        .id(choice.id)
                }
            }
        }
        .padding(.horizontal, MailChoiceMetrics.inset)
        // The arrow keys' focus sits behind the rows, not around them. Hiding its focus ring would
        // otherwise hide each row's own ring from Full Keyboard Access.
        .background {
            Color.clear
                .focusable()
                .focusEffectDisabled()
                .focused(focus, equals: .choices)
                .onKeyPress(phases: [.down, .repeat]) { press($0) }
                .accessibilityHidden(true)
        }
    }

    private func press(_ event: KeyPress) -> KeyPress.Result {
        guard navigating, event.modifiers.intersection([.command, .control, .option, .shift]).isEmpty
        else { return .ignored }
        switch event.key {
        case .upArrow: step(-1)
        case .downArrow: step(1)
        case .return, .space:
            guard event.phase == .down, let choice = chosen else { return .ignored }
            choice.action()
        default: return .ignored
        }
        return .handled
    }

    private func step(_ offset: Int) {
        let ids = enabled.map(\.id)
        guard !ids.isEmpty else { return }
        let next: String
        if let current = chosen?.id, let index = ids.firstIndex(of: current) {
            next = ids[min(max(index + offset, 0), ids.count - 1)]
        } else {
            next = offset > 0 ? ids[0] : ids[ids.count - 1]
        }
        moved = true
        highlight = next
        reveal(next)
    }

    /// A rule keeps an account without a heading apart from the addresses of the account above it.
    static func divides(_ groups: [MailChoiceGroup], at index: Int) -> Bool {
        index > 0 && (groups[index].header != nil || groups[index - 1].header != nil)
    }

    /// Rows have fixed heights, so a scrolling sheet can be exactly as tall as a short list.
    static func height(of groups: [MailChoiceGroup]) -> CGFloat {
        var total: CGFloat = 0
        for index in groups.indices {
            if divides(groups, at: index) { total += MailChoiceMetrics.divider }
            if groups[index].header != nil { total += MailChoiceMetrics.header }
            total += CGFloat(groups[index].choices.count) * MailChoiceMetrics.row
        }
        return total
    }
}

private struct MailChoiceRow: View {
    let choice: MailChoice
    let highlighted: Bool

    var body: some View {
        Button(action: choice.action) {
            HStack(spacing: MailChoiceMetrics.gap) {
                MailSheetSymbol(choice.symbol, size: choice.symbolSize, tint: choice.tint)
                choice.title
                    .font(.system(size: 13))
                    .foregroundStyle(MailColor.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 12)
                if let detail = choice.detail {
                    Text(detail)
                        .font(.system(size: 12))
                        .monospacedDigit()
                        .foregroundStyle(MailColor.secondary)
                        .lineLimit(1)
                        .layoutPriority(1)
                }
            }
            .padding(.horizontal, MailChoiceMetrics.padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: MailChoiceMetrics.row)
        }
        .buttonStyle(MailChoiceStyle(highlighted: highlighted))
        .disabled(!choice.isEnabled)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(highlighted ? .isSelected : [])
        .modifier(MailChoiceHelp(text: choice.help))
    }
}

private struct MailChoiceHelp: ViewModifier {
    let text: String?

    func body(content: Content) -> some View {
        if let text { content.help(text) } else { content }
    }
}

/// Hover and press fill the whole row. The row the arrow keys chose also gets the focus outline.
private struct MailChoiceStyle: ButtonStyle {
    let highlighted: Bool

    func makeBody(configuration: Configuration) -> some View {
        Face(label: configuration.label, pressed: configuration.isPressed, highlighted: highlighted)
    }

    private struct Face: View {
        let label: ButtonStyleConfiguration.Label
        let pressed: Bool
        let highlighted: Bool
        @Environment(\.isEnabled) private var enabled
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        @Environment(\.colorSchemeContrast) private var contrast
        @State private var hovered = false

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: 7, style: .continuous)
            let chosen = enabled && highlighted
            let active = enabled && (pressed || hovered || highlighted)
            let fill = !active ? Color.clear : pressed ? MailColor.inboxPressed : MailColor.inboxHover
            let outline = chosen ? MailColor.focus : active && contrast == .increased ? MailColor.ink.opacity(0.65) : Color.clear
            label
                .opacity(enabled ? 1 : 0.45)
                .contentShape(Rectangle())
                .background {
                    shape.fill(fill)
                        .overlay { shape.strokeBorder(outline, lineWidth: 1) }
                        .padding(.vertical, 1)
                        .animation(reduceMotion || pressed ? nil : .easeOut(duration: 0.10), value: active)
                        .allowsHitTesting(false)
                }
                .onHover { hovered = $0 }
                .onDisappear { hovered = false }
        }
    }
}

/// Symbols share one column, so every title in a sheet starts on the same line.
struct MailSheetSymbol: View {
    let name: String
    var size: CGFloat = 13
    var tint: Color?

    init(_ name: String, size: CGFloat = 13, tint: Color? = nil) {
        self.name = name
        self.size = size
        self.tint = tint
    }

    var body: some View {
        Image(systemName: name)
            .font(.system(size: size))
            .foregroundStyle(tint ?? MailColor.muted)
            .frame(width: MailChoiceMetrics.symbol)
            .accessibilityHidden(true)
    }
}

private struct MailSheetRule: View {
    var body: some View {
        Rectangle().fill(MailColor.line)
            .frame(height: 1)
            .padding(.horizontal, MailChoiceMetrics.margin)
            .padding(.top, 6)
    }
}

/// The line under a sheet's own control. A problem takes its place and reads stronger.
private struct MailSheetNote: View {
    let text: String
    var urgent = false

    var body: some View {
        Text(text)
            .font(.system(size: 11.5, weight: urgent ? .medium : .regular))
            .foregroundStyle(urgent ? MailColor.ink : MailColor.secondary)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.leading, MailChoiceMetrics.textColumn)
            .padding(.trailing, MailChoiceMetrics.margin)
            .padding(.top, 7)
            .padding(.bottom, 14)
    }
}

// MARK: - Snooze

struct SnoozeChoices: View {
    @Binding var date: Date
    @Binding var problem: String?
    let returnsToInbox: Bool
    /// Checks the time, snoozes and closes. Nil returns the conversation to the Inbox.
    let choose: (Date?) -> Void
    let close: () -> Void

    @FocusState private var focus: MailSheetFocus?
    @State private var now = Date()

    var body: some View {
        MailActionSheet(title: "Snooze", width: 372, close: close) {
            MailChoiceList(
                groups: [MailChoiceGroup(id: "times", choices: times)],
                focus: $focus, navigating: focus == .choices)
            MailSheetRule()
            HStack(spacing: MailChoiceMetrics.gap) {
                MailSheetSymbol("calendar")
                DatePicker("Until", selection: $date, in: min(date, Date())...)
                    .labelsHidden()
                    .onChange(of: date) { problem = nil }
                Spacer(minLength: 8)
                Button("Snooze") { choose(TimeSheet.minute(date)) }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .accessibilityLabel("Snooze until \(date.formatted())")
            }
            .padding(.horizontal, MailChoiceMetrics.margin)
            .padding(.top, 10)
            MailSheetNote(text: problem ?? "Snooze applies on this device.", urgent: problem != nil)
        }
        .onAppear { focus = .choices }
        .task { await keepTime() }
    }

    private var times: [MailChoice] {
        let hour = now.addingTimeInterval(3600)
        var rows = [
            MailChoice(id: "hour", symbol: "clock", title: Text("In one hour"), detail: Self.exactTime(hour, now: now)) {
                choose(Date(timeIntervalSinceNow: 3600))
            },
            MailChoice(
                id: "morning", symbol: "sunrise", title: Text("Tomorrow morning"),
                detail: Self.tomorrowMorning(after: now).map { Self.exactTime($0, now: now) }
            ) {
                if let nine = Self.tomorrowMorning(after: Date()) { choose(nine) }
            }
        ]
        if returnsToInbox {
            rows.append(MailChoice(id: "inbox", symbol: "tray.and.arrow.down", title: Text("Return to Inbox")) {
                choose(nil)
            })
        }
        return rows
    }

    static func tomorrowMorning(after now: Date, calendar: Calendar = .current) -> Date? {
        calendar.date(byAdding: .day, value: 1, to: now).flatMap {
            calendar.date(bySettingHour: 9, minute: 0, second: 0, of: $0)
        }
    }

    /// The time alone for later today. Other days add the weekday.
    static func exactTime(_ date: Date, now: Date, calendar: Calendar = .current) -> String {
        if calendar.isDate(date, inSameDayAs: now) { return date.formatted(date: .omitted, time: .shortened) }
        return date.formatted(.dateTime.weekday(.abbreviated).hour().minute())
    }

    /// The times beside each choice stay exact while the sheet is open.
    @MainActor private func keepTime() async {
        while !Task.isCancelled {
            let minute = Calendar.current.nextDate(
                after: Date(), matching: DateComponents(second: 0), matchingPolicy: .nextTime)
            let wait = max(1, (minute ?? Date(timeIntervalSinceNow: 60)).timeIntervalSinceNow)
            try? await Task.sleep(for: .seconds(wait))
            now = Date()
        }
    }
}

// MARK: - Move or label

struct FilingChoices: View {
    struct Situation: Equatable {
        var count: Int
        var inInbox: Bool
        var canMarkDone: Bool
        var working: Bool
    }

    let situation: Situation
    /// False once the sheet starts to close. Its last appearance then stays until it is gone.
    let isOpen: Bool
    @Binding var label: String
    /// Files the conversations under the given notice and closes.
    let move: (MailAction, String) -> Void
    /// Adds the typed label, or removes it, and closes.
    let changeLabel: (Bool) -> Void
    let close: () -> Void

    @FocusState private var focus: MailSheetFocus?
    @State private var held: Situation?

    var body: some View {
        let state = isOpen ? situation : held ?? situation
        let blocked = state.working || state.count == 0
        let empty = label.trimmingCharacters(in: .whitespaces).isEmpty
        MailActionSheet(
            title: "Move or label", note: state.count > 1 ? "\(state.count) conversations" : nil,
            width: 388, close: close
        ) {
            if state.count == 0 {
                Text("The selection changed. Close this window and select the conversation again.")
                    .font(.system(size: 12))
                    .foregroundStyle(MailColor.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, MailChoiceMetrics.margin)
                    .padding(.bottom, 8)
            }
            MailChoiceList(
                groups: [MailChoiceGroup(id: "places", choices: places(state, blocked: blocked))],
                focus: $focus, navigating: focus == .choices)
            MailSheetRule()
            HStack(spacing: MailChoiceMetrics.gap) {
                MailSheetSymbol("tag")
                TextField("Label", text: $label)
                    .textFieldStyle(.plain)
                    .font(.system(size: 13))
                    .foregroundStyle(MailColor.ink)
                    .focused($focus, equals: .field)
                    .padding(.horizontal, 8)
                    .frame(height: 26)
                    .background(MailColor.field, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .strokeBorder(focus == .field ? MailColor.focus : Color.clear, lineWidth: 1)
                            .allowsHitTesting(false)
                    }
                Button("Remove") { changeLabel(false) }
                    .disabled(empty)
                    .accessibilityLabel("Remove label")
                    .help("Remove label")
                Button("Add") { changeLabel(true) }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction)
                    .disabled(empty)
                    .accessibilityLabel("Add label")
                    .help("Add label")
            }
            .disabled(blocked)
            .padding(.horizontal, MailChoiceMetrics.margin)
            .padding(.top, 10)
            MailSheetNote(text: "Use an existing provider label or category.")
        }
        .onAppear { focus = .field }
        .onChange(of: situation, initial: true) { _, latest in
            if isOpen { held = latest }
        }
    }

    private func places(_ state: Situation, blocked: Bool) -> [MailChoice] {
        var rows = [
            MailChoice(id: "inbox", symbol: MailView.inbox.icon, title: Text("Inbox"), isEnabled: !blocked) {
                move(.restore, "Moved to Inbox")
            }
        ]
        if state.inInbox {
            rows.append(MailChoice(
                id: "done", symbol: MailView.archive.icon, title: Text("Done"),
                isEnabled: !blocked && state.canMarkDone
            ) {
                move(.archive, "Done")
            })
        }
        rows.append(MailChoice(id: "trash", symbol: MailView.trash.icon, title: Text("Trash"), isEnabled: !blocked) {
            move(.trash, "Moved to Trash")
        })
        return rows
    }
}

// MARK: - Send from

struct SenderChoices: View {
    struct Senders: Equatable, Identifiable {
        let account: MailAccount
        let addresses: [String]
        var id: String { account.id }
    }

    /// Empty once the sheet starts to close. The last addresses then stay until it is gone.
    let senders: [Senders]
    let working: Bool
    let choose: (MailAccount, String) -> Void
    let close: () -> Void

    @FocusState private var focus: MailSheetFocus?
    @State private var held: [Senders] = []

    var body: some View {
        let list = groups
        MailActionSheet(title: "Send from", width: 392, close: close) {
            ScrollViewReader { scroll in
                ScrollView {
                    MailChoiceList(
                        groups: list, focus: $focus, navigating: focus == .choices, startsOnFirst: true
                    ) { scroll.scrollTo($0) }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(height: min(MailChoiceList.height(of: list), 388))
            }
            .padding(.bottom, 8)
        }
        .onAppear { focus = .choices }
        .onChange(of: senders, initial: true) { _, latest in
            if !latest.isEmpty { held = latest }
        }
    }

    private var groups: [MailChoiceGroup] {
        let live = !senders.isEmpty
        return (live ? senders : held).map { sender in
            let account = sender.account
            return MailChoiceGroup(
                id: account.id,
                header: account.sample || sender.addresses.count > 1 ? account.sampleLabel : nil,
                choices: sender.addresses.map { address in
                    MailChoice(
                        id: account.id + "\n" + address, symbol: "circle.fill", symbolSize: 7, tint: account.color,
                        title: Text(verbatim: address), help: address, isEnabled: !working
                    ) {
                        if live { choose(account, address) }
                    }
                })
        }
    }
}
#endif
