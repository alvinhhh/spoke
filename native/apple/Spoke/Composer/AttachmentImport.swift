import Foundation
import Observation

/// Reads picked files in the background and adds them to the draft they were picked for.
@MainActor
@Observable
final class AttachmentImport {
    typealias Loader = @Sendable (_ url: URL, _ remaining: Int, _ limit: Int) async throws -> ComposeAttachment

    private var tasks: [UUID: Task<Void, Never>] = [:]

    var isLoading: Bool { !tasks.isEmpty }

    func start(
        _ urls: [URL],
        into editor: DraftEditor,
        limit: Int,
        load: @escaping Loader = AttachmentLoader.loadInBackground,
        onFailure: @escaping @MainActor (String) -> Void
    ) {
        let id = UUID()
        tasks[id] = Task { [weak self] in
            var failures: [String] = []
            for url in urls {
                guard !Task.isCancelled, let draft = editor.current else { break }
                let remaining = limit - draft.attachments.reduce(0) { $0 + $1.byteCount }
                do {
                    let attachment = try await load(url, remaining, limit)
                    // The user may have left this draft while the file was read.
                    guard !Task.isCancelled,
                          editor.apply({ $0.attachments.append(attachment) }) != nil else { break }
                } catch {
                    failures.append(error.localizedDescription)
                }
            }
            // `cancel` has already forgotten this task.
            guard !Task.isCancelled else { return }
            self?.tasks[id] = nil
            if !failures.isEmpty, editor.current != nil { onFailure(failures.joined(separator: " ")) }
        }
    }

    /// Nothing is added after this, even if a file is still being read.
    func cancel() {
        tasks.values.forEach { $0.cancel() }
        tasks = [:]
    }
}
