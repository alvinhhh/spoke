import Foundation
import FoundationModels

/// One request for the model on this device. The Rust engine builds it after checking consent and
/// choosing the least text the task needs. It reaches the model unchanged.
struct DeviceModelRequest: Decodable, Equatable, Sendable {
    /// Spoke's own fixed wording. The model obeys this over `prompt`, so mail and anything the
    /// user typed must never be in it.
    let instructions: String
    /// The task and the approved text. Untrusted.
    let prompt: String
}

/// Why the model on this device can't write, in words that can be shown as they are.
enum DeviceModelError: LocalizedError, Equatable, Sendable {
    /// Older than iOS 26 or macOS 26.
    case unsupportedSystem
    /// Wrong device, language or region, or too little storage.
    case notEligible
    case turnedOff
    /// Still downloading, or removed while Spoke was running.
    case notReady
    /// The request and the reply share one limit.
    case tooLong
    /// Stopped by Apple's safety checks or refused by the model.
    case declined
    case unsupportedLanguage
    /// The system limits requests from apps in the background.
    case busy
    case failed

    var errorDescription: String? {
        switch self {
        case .unsupportedSystem:
            #if os(macOS)
            return "Writing on this Mac needs Apple Intelligence and macOS 26 or later."
            #else
            return "Writing on this device needs Apple Intelligence and iOS 26 or iPadOS 26 or later."
            #endif
        case .notEligible:
            return "Apple Intelligence isn’t available here. It needs a supported device, language and region, and enough free storage."
        case .turnedOff:
            #if os(macOS)
            return "Apple Intelligence is off. Turn it on in System Settings, then try again."
            #else
            return "Apple Intelligence is off. Turn it on in Settings, then try again."
            #endif
        case .notReady:
            return "The on-device model isn’t ready. It may still be downloading. Connect to power and Wi-Fi, then try again later."
        case .tooLong:
            return "There is too much text for the on-device model. Shorten it or ask for a shorter reply."
        case .declined:
            return "Apple Intelligence declined this request. Try asking in a different way."
        case .unsupportedLanguage:
            return "Apple Intelligence doesn’t support one of the languages in this request."
        case .busy:
            return "The on-device model is busy. Keep Spoke open and try again."
        case .failed:
            return "The on-device model stopped unexpectedly. Try again."
        }
    }
}

/// Writes with the Apple Intelligence model on this device. It works offline, has no tools and
/// keeps nothing between requests. Consent, limits and checking the result are the caller's job.
struct DeviceModel: Sendable {
    /// Reports all of the text so far each time there is more. Returns when the model is done.
    typealias Generate = @Sendable (DeviceModelRequest, (String) throws -> Void) async throws -> Void

    private let check: @Sendable () -> DeviceModelError?
    private let generate: Generate

    init() {
        self.init(check: Self.systemCheck, generate: Self.systemGenerate)
    }

    /// Tests pass stand-ins, so they never reach the real model.
    init(check: @escaping @Sendable () -> DeviceModelError?, generate: @escaping Generate) {
        self.check = check
        self.generate = generate
    }

    /// Nil when the model can write now. This can change while Spoke is running. Asking the system
    /// can take a tenth of a second, so this is async to keep it off the main actor.
    var unavailableReason: DeviceModelError? { get async { check() } }

    /// Writes one reply and returns all of it, only if the model finished. `onText` gets each new
    /// piece as it arrives, to add to the end of the last one.
    ///
    /// Canceling the task stops the model and throws `CancellationError`, whatever else went
    /// wrong. Every other error is a `DeviceModelError`.
    func write(_ request: DeviceModelRequest, onText: @Sendable (String) -> Void) async throws -> String {
        do {
            try Task.checkCancellation()
            if let reason = await unavailableReason { throw reason }
            var text = ""
            try await generate(request) { latest in
                try Task.checkCancellation()
                // Compares bytes, because new text can join the last character, as an accent does.
                // Pieces already handed over can't be taken back, so a rewrite is a failure.
                guard latest.utf8.starts(with: text.utf8) else { throw DeviceModelError.failed }
                let more = String(decoding: latest.utf8.dropFirst(text.utf8.count), as: UTF8.self)
                text = latest
                if !more.isEmpty { onText(more) }
            }
            // Apple's stream can end without an error when canceled. Half a reply must not look finished.
            try Task.checkCancellation()
            return text
        } catch {
            if Task.isCancelled { throw CancellationError() }
            throw DeviceModelError(error)
        }
    }
}

// MARK: - Apple Intelligence

extension DeviceModelError {
    /// Keeps only the category, because framework errors can describe the request.
    ///
    /// Xcode 26 builds get `GenerationError` on every system. Xcode 27 builds get
    /// `LanguageModelError` and others instead, which need cases here or they read as `failed`.
    init(_ error: Error) {
        if let known = error as? DeviceModelError {
            self = known
            return
        }
        guard #available(iOS 26.0, macOS 26.0, *),
              let error = error as? LanguageModelSession.GenerationError else {
            self = .failed
            return
        }
        switch error {
        case .assetsUnavailable: self = .notReady
        case .exceededContextWindowSize: self = .tooLong
        case .guardrailViolation, .refusal: self = .declined
        case .unsupportedLanguageOrLocale: self = .unsupportedLanguage
        case .rateLimited, .concurrentRequests: self = .busy
        default: self = .failed
        }
    }
}

private extension DeviceModel {
    @Sendable static func systemCheck() -> DeviceModelError? {
        guard #available(iOS 26.0, macOS 26.0, *) else { return .unsupportedSystem }
        switch SystemLanguageModel.default.availability {
        case .available: return nil
        case .unavailable(.deviceNotEligible): return .notEligible
        case .unavailable(.appleIntelligenceNotEnabled): return .turnedOff
        case .unavailable: return .notReady
        }
    }

    /// The session holds the history, so each request gets its own. With no tools, the model can
    /// only return text.
    @Sendable static func systemGenerate(
        _ request: DeviceModelRequest, _ onText: (String) throws -> Void
    ) async throws {
        guard #available(iOS 26.0, macOS 26.0, *) else { throw DeviceModelError.unsupportedSystem }
        let session = LanguageModelSession(model: .default, tools: [], instructions: request.instructions)
        for try await snapshot in session.streamResponse(to: request.prompt) {
            try onText(snapshot.content)
        }
    }
}
