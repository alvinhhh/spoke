import SwiftUI

/// What a draft belongs to. Both parts are fixed for the life of a draft.
struct DraftIdentity: Hashable, Sendable {
    let id: String
    let accountId: String

    init(_ draft: ComposeDraft) {
        id = draft.id
        accountId = draft.accountId
    }
}

/// The only way the composer writes to a draft. It is tied to one draft, so work that ends
/// late cannot reach whichever draft the binding holds by then.
@MainActor
struct DraftEditor {
    let identity: DraftIdentity
    let draft: Binding<ComposeDraft>
    let autosave: @MainActor (ComposeDraft) -> Void

    /// The draft as it is now, or nil if the binding has moved on to another one.
    var current: ComposeDraft? {
        let value = draft.wrappedValue
        return DraftIdentity(value) == identity ? value : nil
    }

    /// Applies a change with the next revision, then autosaves that same value.
    /// Returns the resulting draft, or nil if the binding has moved on to another one.
    @discardableResult
    func apply(_ change: (inout ComposeDraft) -> Void) -> ComposeDraft? {
        guard let old = current else { return nil }
        var next = old
        change(&next)
        next.to = RecipientFieldState.bareAddresses(in: next.to)
        next.cc = RecipientFieldState.bareAddresses(in: next.cc)
        next.bcc = RecipientFieldState.bareAddresses(in: next.bcc)
        next.revision = old.revision
        guard DraftIdentity(next) == identity,
              next != old || !next.body.utf8.elementsEqual(old.body.utf8) else { return old }
        next.revision += 1
        draft.wrappedValue = next
        autosave(next)
        return next
    }
}
