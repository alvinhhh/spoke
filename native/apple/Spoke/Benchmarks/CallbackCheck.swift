#if SPOKE_CALLBACK_PROBE && os(iOS)
import SwiftUI
import UIKit

/// An isolated test target. The linked library replaces the mail engine with
/// the actual loopback receiver and accepts only synthetic callback commands.
struct CallbackCheck: View {
    @Environment(\.scenePhase) private var phase
    @State private var session: MailEngine?
    @State private var message = "The browser will open a test address on this device. Return here to check the result."
    @State private var launching = false
    @State private var attempt: UUID?
    @State private var leftApp = false

    private struct Command: Encodable, Sendable {
        let op = "callbackProbe"
        let action: String
    }

    private struct Response: Decodable, Sendable {
        let status: String
        let url: String?
    }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 24) {
                Text(message)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityIdentifier("callback.status")
                if attempt == nil {
                    Button("Test browser return") { Task { await begin() } }
                        .buttonStyle(.borderedProminent)
                        .disabled(launching)
                } else {
                    Button("Cancel") { Task { await stop("Test cancelled.") } }
                }
                Spacer()
            }
            .padding(24)
            .navigationTitle("Browser return")
        }
        .onChange(of: phase) {
            if phase == .background, attempt != nil { leftApp = true }
        }
        .task(id: phase == .active && leftApp ? attempt : nil) {
            if phase == .active, leftApp, let id = attempt { await check(id) }
        }
    }

    private static func destination(_ raw: String?) -> URL? {
        guard let raw, let url = URLComponents(string: raw),
              url.scheme == "http", url.host == "127.0.0.1",
              let port = url.port, (1024...65535).contains(port),
              url.user == nil, url.password == nil, url.fragment == nil,
              url.percentEncodedPath == "/auth/callback",
              let items = url.queryItems, items.count == 3,
              items.contains(URLQueryItem(name: "code", value: "synthetic-probe-code")),
              items.contains(URLQueryItem(name: "client_id", value: "synthetic-probe-client")),
              items.contains(where: { $0.name == "state" && $0.value?.isEmpty == false })
        else { return nil }
        return url.url
    }

    private func begin() async {
        guard !launching, attempt == nil else { return }
        launching = true
        defer { launching = false }
        do {
            let key = Data((0..<32).map { _ in UInt8.random(in: 0...255) }).base64EncodedString()
            let path = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            let engine = try await MailEngine.open(directory: path, key: key)
            session = engine
            let response: Response = try await engine.extensionCall(Command(action: "start"))
            guard response.status == "waiting", let url = Self.destination(response.url) else {
                await stop("The test address was invalid.")
                return
            }
            leftApp = false
            attempt = UUID()
            message = "Waiting for the browser to return the test code."
            if !(await UIApplication.shared.open(url)) {
                await stop("The browser couldn’t open the test address.")
            }
        } catch {
            await stop("Couldn’t start the local test.")
        }
    }

    private func check(_ id: UUID) async {
        guard let session else { return }
        var first = true
        do {
            while attempt == id && phase == .active && !Task.isCancelled {
                let result: Response = try await session.extensionCall(Command(action: "status"))
                guard attempt == id && !Task.isCancelled else { return }
                switch result.status {
                case "passed":
                    await stop(first ? "Passed. The callback was present at the first check after return."
                               : "Passed. The callback arrived after returning to Spoke.")
                    return
                case "waiting":
                    first = false
                    try await Task.sleep(for: .milliseconds(300))
                case "expired":
                    await stop("No callback arrived within 90 seconds.")
                    return
                default:
                    await stop("The listener rejected the callback.")
                    return
                }
            }
        } catch {
            if attempt == id && !Task.isCancelled { await stop("Couldn’t check the callback.") }
        }
    }

    private func stop(_ result: String) async {
        let previous = session
        session = nil
        attempt = nil
        leftApp = false
        message = result
        await previous?.shutdown()
    }
}
#endif
