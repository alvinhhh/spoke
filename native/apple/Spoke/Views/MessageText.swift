import SwiftUI

/// Render only inert text and the five styles allowed by the mail parser.
struct MessageText: View {
    let bodyText: String
    let runs: [BodyRun]
    var searchHit: NSRange? = nil

    #if !os(iOS)
    @State private var styled: Styled?

    private struct Content: Equatable, Sendable {
        let text: String
        let runs: [BodyRun]
        let match: NSRange?
    }
    private struct Styled {
        let source: Content
        let value: AttributedString
    }
    #endif

    nonisolated static var regular: Font {
        #if os(macOS)
        .system(size: 15)
        #else
        .body
        #endif
    }

    var body: some View {
        #if os(iOS)
        SelectableMessageText(text: bodyText, runs: runs, searchHit: searchHit)
        #else
        let input = Content(text: bodyText, runs: runs, match: searchHit)
        let message = if let styled, styled.source == input {
            Text(styled.value)
        } else {
            Text(verbatim: bodyText)
        }
        message
            .font(Self.regular)
            .lineLimit(nil)
            .task(id: input) {
                styled = nil
                guard !input.runs.isEmpty || input.match != nil else { return }
                let work = Task.detached(priority: .userInitiated) { () -> AttributedString? in
                    let formatted = Self.formatted(input.text, input.runs)
                    guard let hit = input.match, !Task.isCancelled else { return formatted }
                    var result = formatted ?? AttributedString(input.text)
                    if let range = Range(hit, in: result) {
                        result[range].backgroundColor = MailColor.searchHighlight
                    }
                    return result
                }
                let value = await withTaskCancellationHandler { await work.value } onCancel: { work.cancel() }
                if let value, !Task.isCancelled { styled = Styled(source: input, value: value) }
            }
        #endif
    }

    nonisolated static func validRuns(_ runs: [BodyRun], in source: NSString) -> Bool {
        guard !runs.isEmpty, runs.count <= 1024 else { return false }
        func boundary(_ position: Int) -> Bool {
            position == 0 || position == source.length ||
                !UTF16.isTrailSurrogate(source.character(at: position))
        }
        var previous = 0
        for run in runs {
            guard !Task.isCancelled, run.start >= previous, run.length > 0,
                  run.length <= source.length - run.start, (1 ... 31).contains(run.style),
                  boundary(run.start), boundary(run.start + run.length)
            else { return false }
            previous = run.start + run.length
        }
        return true
    }

    nonisolated static func formatted(_ text: String, _ runs: [BodyRun]) -> AttributedString? {
        let source = text as NSString
        guard validRuns(runs, in: source) else { return nil }
        var result = AttributedString()
        var previous = 0
        for run in runs {
            guard !Task.isCancelled else { return nil }
            if previous < run.start {
                result.append(AttributedString(source.substring(with: NSRange(location: previous, length: run.start - previous))))
            }
            var part = AttributedString(source.substring(with: NSRange(location: run.start, length: run.length)))
            var font = run.style & 8 != 0 ? Font.headline : regular
            if run.style & 1 != 0 { font = font.bold() }
            if run.style & (2 | 16) != 0 { font = font.italic() }
            if run.style & 4 != 0 { font = font.monospaced() }
            part.font = font
            result.append(part)
            previous = run.start + run.length
        }
        if previous < source.length { result.append(AttributedString(source.substring(from: previous))) }
        return result
    }
}
