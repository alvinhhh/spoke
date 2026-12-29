import SwiftUI

/// Share a single lookup policy between the contact column and the phone sheet.
struct ContactLookup: ViewModifier {
    @Environment(Workspace.self) private var model
    let visit: ContactVisit?
    let retry: Int
    @Binding var result: ContactResult?
    var refreshing = false
    @State private var reading: Request?

    private struct Request: Equatable {
        let visit: ContactVisit
        let retry: Int
        let refresh: UInt64
        let refreshing: Bool
    }

    // A sync can finish another page before the current lookup returns.
    // Finish that read and then catch up to the newest refresh.
    private var request: Request? {
        guard let visit else { return nil }
        if !refreshing, let reading, reading.visit == visit, reading.retry == retry { return reading }
        return Request(visit: visit, retry: retry, refresh: model.contactRefresh, refreshing: refreshing)
    }

    func body(content: Content) -> some View {
        let current = request
        content.task(id: current) {
            guard !Task.isCancelled else { return }
            guard let current else {
                reading = nil
                result = nil
                return
            }
            if current.refreshing {
                reading = nil
                return
            }
            let visit = current.visit
            guard visit == model.contactVisit(for: visit.key) else { return }
            reading = current
            defer {
                if !Task.isCancelled, reading == current { reading = nil }
            }
            let next: ContactResult
            do {
                // Arrow, J and K presses can skip several rows in a fraction of a second.
                if case .row = visit.source { try await Task.sleep(for: .milliseconds(70)) }
                let contact = try await model.contactContext(visit.key)
                next = ContactResult(visit, contact: contact)
            } catch {
                next = ContactResult(visit, error: error, previous: result)
            }
            guard !Task.isCancelled, visit == model.contactVisit(for: visit.key) else { return }
            if result != next { result = next }
        }
    }
}
