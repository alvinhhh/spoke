import Foundation

// Use the app's actual transport and the compiled MSAL helper, with the network
// disabled. Reject the callback before any code can be redeemed.
@main
struct Interop {
    @MainActor
    static func main() async {
        do { try await check() }
        catch {
            print("Microsoft sign-in protocol check failed.")
            exit(1)
        }
    }

    @MainActor
    static func check() async throws {
        let helper = URL(fileURLWithPath: CommandLine.arguments[1])
        let client = "11111111-2222-4333-8444-555555555555"
        let channel = SignInChannel(executable: helper)
        defer { channel.close() }
        let request = LocalMicrosoft.Request(clientId: client, hint: nil, subject: nil, cache: nil, forceRefresh: false)
        let page = try await channel.exchange(request)
        guard let url = page.url, let state = LocalMicrosoft.state(in: url, clientId: client) else {
            throw Failure.missingPage
        }
        let callback = "msauth.org.spoke.mail.mac://auth?code=test&state=wrong"
        guard !LocalMicrosoft.accepts(URL(string: callback)!, state: state),
              try await channel.exchange(["callback": callback]).error == "unauthorized" else {
            throw Failure.wrongState
        }
        let silent = SignInChannel(executable: helper)
        defer { silent.close() }
        let invalid = LocalMicrosoft.Request(clientId: client, hint: nil, subject: "missing",
                                             cache: Data("{}".utf8), forceRefresh: true)
        guard try await silent.exchange(invalid).error == "unauthorized" else { throw Failure.silent }
        print("Microsoft sign-in request, rejected callback and silent renewal checks passed.")
    }

    enum Failure: Error { case missingPage, wrongState, silent }
}
