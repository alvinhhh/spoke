import SwiftUI

/// These destinations never contain a mailbox identifier or a sign-in token.
enum ProviderAccess: String, Identifiable {
    case google = "https://myaccount.google.com/linkedapps"
    case work = "https://myapplications.microsoft.com/"
    case personal = "https://account.live.com/consent/Manage"

    var id: Self { self }
    var title: String {
        switch self {
        case .google: "Review Google access"
        case .work: "Work or school account"
        case .personal: "Personal Microsoft account"
        }
    }

    static func destinations(for account: MailAccount) -> [Self] {
        guard !account.sample else { return [] }
        switch account.provider {
        case .gmail: return [.google]
        case .graph: return [.work, .personal]
        case .imap, .pop3: return []
        }
    }

    static func removalMessage(for account: MailAccount) -> String {
        var text = "This deletes cached mail, local drafts, queued and scheduled mail, search and style data for \(account.email) from this device. Check Drafts and Outbox first."
        if !account.sample {
            text += account.provider.isStandard
                ? " To revoke the app password, use your provider’s security settings."
                : " Removing this account won’t revoke Spoke’s access at \(account.provider.title)."
            text += " To stop image tracking, open Tracking and receipts → Image history before removal."
        }
        return text
    }
}

struct ReviewAccess: View {
    let account: MailAccount
    @Environment(\.openURL) private var openURL
    @Environment(Workspace.self) private var model

    var body: some View {
        let choices = ProviderAccess.destinations(for: account)
        if choices.count > 1 {
            Menu("Review Microsoft access") {
                ForEach(choices) { choice in button(choice) }
            }
        } else if let choice = choices.first {
            button(choice)
        }
    }

    private func button(_ choice: ProviderAccess) -> some View {
        Button {
            guard let url = URL(string: choice.rawValue) else { return }
            openURL(url) { opened in
                if !opened { model.failure = "Couldn’t open the access page. Open \(choice.rawValue) in a browser signed in as \(account.email)." }
            }
        } label: {
            Label(choice.title, systemImage: "arrow.up.right")
        }
    }
}
