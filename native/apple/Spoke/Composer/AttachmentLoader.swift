import Foundation
import UniformTypeIdentifiers

enum AttachmentError: LocalizedError, Equatable {
    case tooLarge(name: String, limit: Int)
    case unreadable(name: String)

    var errorDescription: String? {
        switch self {
        case .tooLarge(let name, let limit):
            return "“\(name)” was not attached. It would go over the \(limit.formatted(.byteCount(style: .file))) limit."
        case .unreadable(let name):
            return "“\(name)” could not be read."
        }
    }
}

enum AttachmentLoader {
    /// Keeps the slow part of `load` off the main actor.
    @Sendable static func loadInBackground(_ url: URL, remaining: Int, limit: Int) async throws -> ComposeAttachment {
        try await Task.detached { try load(url, remaining: remaining, limit: limit) }.value
    }

    /// Reads a file the user picked. Checks the size first so a huge file is never loaded.
    static func load(_ url: URL, remaining: Int, limit: Int) throws -> ComposeAttachment {
        let hasAccess = url.startAccessingSecurityScopedResource()
        defer { if hasAccess { url.stopAccessingSecurityScopedResource() } }

        let name = url.lastPathComponent
        var coordinationError: NSError?
        var result: Result<Data, Error> = .failure(AttachmentError.unreadable(name: name))
        NSFileCoordinator().coordinate(readingItemAt: url, error: &coordinationError) { readable in
            result = Result {
                let values = try readable.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
                guard values.isRegularFile == true, let size = values.fileSize else {
                    throw AttachmentError.unreadable(name: name)
                }
                guard size <= remaining else { throw AttachmentError.tooLarge(name: name, limit: limit) }
                return try Data(contentsOf: readable)
            }
        }
        do {
            let data = try result.get()
            guard data.count <= remaining else { throw AttachmentError.tooLarge(name: name, limit: limit) }
            let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType
            return ComposeAttachment(
                name: name, mime: mime ?? "application/octet-stream", data: data.base64EncodedString())
        } catch let error as AttachmentError {
            throw error
        } catch {
            throw AttachmentError.unreadable(name: name)
        }
    }
}
