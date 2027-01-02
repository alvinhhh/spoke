import Foundation
import Observation

/// Reads picked files in the background and adds them to the draft they were picked for.
@MainActor
@Observable
final class AttachmentImport {
    typealias Reader<Input> = @Sendable (_ input: Input, _ remaining: Int, _ limit: Int) async throws -> ComposeAttachment
    typealias Loader = Reader<URL>

    private struct Batch {
        let task: Task<Void, Never>
        let report: @MainActor ([String]) -> Void
        var failures: [String] = []
    }

    private var tasks: [UUID: Batch] = [:]

    var isLoading: Bool { !tasks.isEmpty }

    func start(
        _ urls: [URL],
        into editor: DraftEditor,
        limit: Int,
        load: @escaping Loader = AttachmentLoader.loadInBackground,
        onFailure: @escaping @MainActor (String) -> Void
    ) {
        read(urls, into: editor, limit: limit, load: load, insertInline: nil, onFailure: onFailure)
    }

    func read<Input: Sendable>(
        _ inputs: [Input], into editor: DraftEditor, limit: Int, load: @escaping Reader<Input>,
        insertInline: (@MainActor (ComposeAttachment, Int) -> Bool)?,
        onFailure: @escaping @MainActor (String) -> Void
    ) {
        let id = UUID()
        let task = Task { [weak self] in
            for input in inputs {
                guard !Task.isCancelled, let draft = editor.current else { break }
                let remaining = limit - draft.attachments.reduce(0) { $0 + $1.byteCount }
                do {
                    let attachment = try await load(input, remaining, limit)
                    // The user may have left this draft while the file was read.
                    guard !Task.isCancelled, let current = editor.current else { break }
                    // A different batch may have finished during the read.
                    let room = limit - current.attachments.reduce(0) { $0 + $1.byteCount }
                    guard attachment.byteCount <= room else {
                        throw AttachmentError.tooLarge(name: attachment.name, limit: limit)
                    }
                    // Inline insertion records the picture and the file in one undoable edit.
                    if insertInline?(attachment, current.attachments.count) == true { continue }
                    guard editor.apply({ $0.attachments.append(attachment) }) != nil else { break }
                } catch {
                    guard !Task.isCancelled else { break }
                    self?.tasks[id]?.failures.append(error.localizedDescription)
                }
            }
            guard let batch = self?.tasks.removeValue(forKey: id) else { return }
            batch.report(batch.failures)
        }
        tasks[id] = Batch(task: task) { failures in
            if !failures.isEmpty, editor.current != nil { onFailure(failures.joined(separator: " ")) }
        }
    }

    /// Nothing is added after this, even if a file is still being read.
    func cancel() {
        let active = tasks.values
        tasks = [:]
        for batch in active {
            batch.task.cancel()
            // A canceled read may not return promptly. Report earlier failures now.
            batch.report(batch.failures)
        }
    }
}
