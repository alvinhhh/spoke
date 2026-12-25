#if os(macOS)
import CoreImage
import SwiftUI
import XCTest
@testable import Spoke

/// The same calls to the real library, in a folder of its own. It listens only on this Mac's
/// loopback address, and there is no mail.
@MainActor
final class PairingLibraryTests: PairingTestCase {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("spoke-pairing-" + UUID().uuidString, isDirectory: true)
    private var engine: MailEngine!

    override func setUp() async throws {
        engine = try await MailEngine.open(directory: folder.appendingPathComponent("mail"), key: Data(repeating: 41, count: 32).base64EncodedString())
    }

    override func tearDown() async throws {
        await engine?.shutdown()
        try? FileManager.default.removeItem(at: folder)
    }

    /// Reading a command comes before anything else, so this also covers what only a phone can do.
    func testTheLibraryCanReadEveryCommand() async throws {
        struct Unreadable: Encodable { let op = "pairing", action = "decline", promptId = "x", other = true }
        let unread = await failure { try await self.engine.extensionPerform(Unreadable(), lane: .sync) }
        XCTAssertNotNil(unread)
        _ = try await PairingClient(engine: engine).enable()

        let draft = ComposeDraft(id: "d1", accountId: "work", threadId: "quote", to: "maya@paper.example", subject: "Quote", body: "Hello",
                                 attachments: [ComposeAttachment(name: "a.txt", mime: "text/plain", data: "QQ==")], revision: 1)
        // This Mac isn't a phone, and nobody is there. So all of them have to fail, but for that reason.
        let commands: [Pairing.Command] = [
            .remove(deviceId: "x"), .decline(promptId: "x"), .invite, .approvePhone(promptId: "x", code: "123456"),
            .beginWriting(promptId: "x"), .finishWriting(promptId: "x", writingId: "x", text: "Hi"),
            .scan(invitation: "x"), .approveDesktop(promptId: "x"), .reachability,
            .permission(accountId: "work", enabled: nil), .permission(accountId: "work", enabled: true),
            .prepare(draft, instruction: ""), .approveRequest(draft, requestId: "x"), .sendRequest(draft, approvalId: "x"),
            .apply(draft, proposalId: "x", message: "Hi"), .dismiss(accountId: "work", handle: "x"),
        ]
        for command in commands {
            let failure = await failure { try await self.engine.extensionPerform(command, lane: .sync) }
            XCTAssertTrue(["unavailable", "conflict", "notPaired"].contains(failure), "\(command.action) \(failure ?? "worked")")
            XCTAssertNotEqual(failure, unread, command.action)
        }
    }

    func testOnlyAPrivateNetworkThatIsTrustedWorks() async throws {
        let client = PairingClient(engine: engine)
        _ = try await client.enable()
        let port = try TakenPort()
        port.release()
        let foreign = await failure { _ = try await client.listen(on: "8.8.8.8:\(port.number)", trusted: true) }
        XCTAssertEqual(foreign, "address")
        let untrusted = await failure { _ = try await client.listen(on: "127.0.0.1:\(port.number)", trusted: false) }
        XCTAssertEqual(untrusted, "denied")
        XCTAssertFalse(TakenPort.answers(port.number))
    }

    func testAMacFromTurningPairingOnToTurningItOff() async throws {
        let network = LocalNetwork(interface: "lo0", label: "This Mac", host: "127.0.0.1")
        var saved: String?
        let desk = DeskPairing(
            center: PairingCenter(engine: engine, host: PairingHost(watchApp: { _ in {} }, stayAwake: { {} }, keepRunning: { {} })),
            desk: DeskHost(
                watchNetworks: { report in
                    report(NetworkState(networks: [network]))
                    return {}
                },
                model: DeviceModel(check: { nil }, generate: { _, _ in }),
                savedAddress: { saved }, saveAddress: { saved = $0 }, attract: {}))
        func listen() throws {
            desk.askForTrust()
            desk.listen(try XCTUnwrap(desk.offer))
        }

        desk.open()
        try await eventually("opens") { desk.page == .off && !desk.isBusy }
        desk.turnOn()
        try await eventually("turns on") { desk.page == .ready && !desk.isBusy }
        XCTAssertNil(desk.address)

        // Something else has this port at first.
        let port = try TakenPort()
        desk.port = String(port.number)
        try listen()
        try await eventually("reports the port") { desk.showsPort && !desk.isBusy }
        XCTAssertNil(desk.address)
        port.release()

        try listen()
        try await eventually("listens") { desk.address == "127.0.0.1:\(port.number)" && !desk.isBusy }
        XCTAssertTrue(TakenPort.answers(port.number))

        desk.showCode()
        try await eventually("shows a code") { desk.invitation != nil && !desk.isBusy }
        let first = try XCTUnwrap(desk.invitation)
        XCTAssertGreaterThan(first.expiry.timeIntervalSinceNow, 30)
        XCTAssertLessThan(first.expiry.timeIntervalSinceNow, 900)
        let text = try read(first, scale: 1)
        XCTAssertFalse(text.isEmpty)
        XCTAssertEqual(try read(first, scale: 2), text)
        desk.hideCode()
        desk.showCode()
        try await eventually("shows a new code") { desk.invitation != nil && !desk.isBusy }
        XCTAssertNotEqual(try read(XCTUnwrap(desk.invitation), scale: 2), text)

        desk.close()
        try await eventually("stops") { !TakenPort.answers(port.number) }
        desk.open()
        try await eventually("opens again") { desk.page == .ready && !desk.isBusy }
        XCTAssertNil(desk.address)
        XCTAssertFalse(TakenPort.answers(port.number))

        desk.turnOff()
        try await eventually("turns off") { desk.page == .off && !desk.isBusy }
        XCTAssertNil(desk.notice)
        XCTAssertFalse(desk.hasLeftovers)
        XCTAssertNil(saved)
        desk.close()
    }

    // MARK: Parts

    /// What a camera would read from the code on screen. Never part of a message, because it works like a password.
    private func read(_ invitation: Pairing.Invitation, scale: CGFloat) throws -> String {
        let renderer = ImageRenderer(content: QRCode(modules: invitation.modules).frame(width: 264, height: 264))
        renderer.scale = scale
        let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: nil, options: [CIDetectorAccuracy: CIDetectorAccuracyHigh])
        let found = try XCTUnwrap(detector).features(in: CIImage(cgImage: try XCTUnwrap(renderer.cgImage)))
        XCTAssertEqual(found.count, 1)
        return try XCTUnwrap((found.first as? CIQRCodeFeature)?.messageString)
    }

    private func failure(_ call: () async throws -> Void) async -> String? {
        do { try await call() } catch { return (error as? MailFailure)?.code ?? "\(type(of: error))" }
        return nil
    }

    /// A port of this Mac that something else uses, until it is released.
    private final class TakenPort {
        let number: UInt16
        private let socket: Int32

        init() throws {
            socket = Darwin.socket(AF_INET, SOCK_STREAM, 0)
            var address = Self.address(0)
            var size = socklen_t(MemoryLayout<sockaddr_in>.size)
            let socket = socket
            let isBound = withUnsafeMutablePointer(to: &address) {
                $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    Darwin.bind(socket, $0, size) == 0 && Darwin.listen(socket, 1) == 0 && getsockname(socket, $0, &size) == 0
                }
            }
            number = UInt16(bigEndian: address.sin_port)
            guard isBound else { throw MailFailure(code: "offline") }
        }

        func release() { Darwin.close(socket) }

        /// Whether anything accepts a connection there.
        static func answers(_ port: UInt16) -> Bool {
            let socket = Darwin.socket(AF_INET, SOCK_STREAM, 0)
            defer { Darwin.close(socket) }
            var address = address(port)
            return withUnsafePointer(to: &address) {
                $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(socket, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0 }
            }
        }

        private static func address(_ port: UInt16) -> sockaddr_in {
            var address = sockaddr_in()
            address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
            address.sin_family = sa_family_t(AF_INET)
            address.sin_port = port.bigEndian
            address.sin_addr.s_addr = inet_addr("127.0.0.1")
            return address
        }
    }
}
#endif
