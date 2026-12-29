import XCTest
@testable import Spoke

/// The phone side: one computer, and which mailboxes may ask it.
@MainActor
final class PairingPhoneTests: PairingTestCase {
    static let work = account("work", sample: true)
    static let personal = account("personal", sample: true)
    /// Only a stand-in for an account that isn't a sample. Nothing here belongs to anyone.
    static let other = account("other", sample: false)

    static func account(_ id: String, sample: Bool, provider: MailProvider = .gmail) -> MailAccount {
        MailAccount(id: id, provider: provider, email: "\(id)@northwind.example", name: "Alex Chen", aliases: [], signature: "", sample: sample)
    }

    private static let mac = PairingLibrary.device("Mac123", name: "Spoke desktop")
    private static let oldMac = PairingLibrary.device("OldMac", name: "Spoke desktop")

    private let library = PairingLibrary()
    private let world = PairingWorld()
    private var camera = PhonePairing.Camera.allowed
    private var asked = 0
    private lazy var center = PairingCenter(engine: library, host: world.host)

    private func opened() async throws -> PhonePairing {
        let phone = PhonePairing(center: center, accounts: [Self.work, Self.personal, Self.other]) {
            self.asked += 1
            return self.camera
        }
        phone.open()
        try await eventually("opens") { !phone.isBusy && !phone.isChecking && phone.page != .loading }
        return phone
    }

    /// Afterwards the computer is on screen and waits for the user.
    private func scan(_ phone: PhonePairing) async throws -> Pairing.DesktopPrompt {
        phone.scan()
        try await eventually("shows the camera") { phone.page == .scanning && !phone.isBusy }
        phone.found("SPOKE:TEST")
        var prompt: Pairing.DesktopPrompt?
        try await eventually("shows the computer") {
            if case .confirm(let shown) = phone.page { prompt = shown }
            return prompt != nil
        }
        return try XCTUnwrap(prompt)
    }

    private func scanned() async throws -> (PhonePairing, Pairing.DesktopPrompt) {
        let phone = try await opened()
        return (phone, try await scan(phone))
    }

    // MARK: Opening

    func testOpeningStartsNothing() async throws {
        library.enabled = false
        let phone = try await opened()
        try await settle()
        XCTAssertEqual(phone.page, .off)
        XCTAssertEqual(library.actions, ["status"])
        XCTAssertEqual(asked, 0)

        phone.turnOn()
        try await eventually("turns on") { phone.page == .ready && !phone.isBusy }
        XCTAssertNil(phone.computer)
        XCTAssertEqual(asked, 0)
    }

    /// Pairing is only open while something on screen uses it, whatever was still on its way.
    func testNothingOpensPairingAfterTheLastOneLeft() async throws {
        library.devices = [Self.mac]
        for action in ["status", "reachability"] {
            library.slow = [action]
            let phone = PhonePairing(center: center, accounts: [Self.work]) { .missing }
            let before = library.actions.filter { $0 == action }.count
            phone.open()
            try await eventually("asks") { self.library.actions.filter { $0 == action }.count > before }
            phone.close()
            library.slow = []
            try await eventually("pauses") { self.library.actions.last == "pause" }
            try await settle()
            XCTAssertEqual(library.actions.last, "pause", action)
            XCTAssertFalse(library.isOpen, action)
        }
    }

    func testAProblemOnOpeningCanBeTriedAgain() async throws {
        library.refusals["status"] = ["locked"]
        let phone = try await opened()
        XCTAssertEqual(phone.page, .broken)
        XCTAssertNotNil(phone.notice)
        phone.load()
        try await eventually("opens") { phone.page == .ready }
    }

    // MARK: Camera

    func testTheCameraIsAskedForOnlyToScan() async throws {
        let phone = try await opened()
        XCTAssertEqual(asked, 0)
        for (answer, isDenied) in [(PhonePairing.Camera.denied, true), (.missing, false)] {
            camera = answer
            phone.scan()
            try await eventually("answers") { !phone.isBusy && phone.notice != nil }
            XCTAssertEqual(phone.page, .ready)
            XCTAssertEqual(phone.isCameraDenied, isDenied)
        }
        XCTAssertEqual(asked, 2)
        XCTAssertFalse(library.actions.contains("scan"))
    }

    func testACodeReachesTheEngineUnchangedAndOnlyWhileScanning() async throws {
        let text = " spoke:1?x=ÅÄ%20\u{200B}http://example.com "
        let phone = try await opened()
        phone.found(text)
        try await settle()
        XCTAssertFalse(library.actions.contains("scan"))

        phone.scan()
        try await eventually("shows the camera") { phone.page == .scanning }
        phone.found(text)
        phone.found("another")
        try await eventually("connects") { if case .confirm = phone.page { true } else { false } }
        XCTAssertEqual(library.calls.filter { $0.action == "scan" }.map { $0.fields["invitation"] as? String }, [text])
    }

    func testAComputerThatWasOutOfReachCanBeTriedWithTheSameCode() async throws {
        let phone = try await opened()
        library.refusals["scan"] = ["offline", "invitation"]
        phone.scan()
        try await eventually("shows the camera") { phone.page == .scanning && !phone.isBusy }
        phone.found("SPOKE:TEST")
        try await eventually("fails") { phone.canTryAgain }
        // This time the code is no good any more.
        phone.tryAgain()
        try await eventually("fails") { phone.page == .ready && phone.notice != nil }
        XCTAssertFalse(phone.canTryAgain)
        XCTAssertEqual(library.calls.filter { $0.action == "scan" }.map { $0.fields["invitation"] as? String }, ["SPOKE:TEST", "SPOKE:TEST"])
    }

    func testAComputerLeftFromBeforeIsTurnedAwayFirst() async throws {
        let phone = try await opened()
        library.prompts = [["promptId": "old", "kind": "desktop", "name": "Spoke desktop", "code": "1", "replaces": NSNull()]]
        phone.scan()
        try await eventually("shows the camera") { phone.page == .scanning }
        phone.found("SPOKE:TEST")
        try await eventually("connects") { if case .confirm = phone.page { true } else { false } }
        XCTAssertEqual(library.calls.first { $0.action == "decline" }?.fields["promptId"] as? String, "old")
    }

    // MARK: Approval

    func testPairingTakesTheUsersApproval() async throws {
        library.devices = [Self.oldMac]
        library.permissions = ["work"]
        let (phone, prompt) = try await scanned()
        try await settle()
        XCTAssertFalse(library.actions.contains("approveDesktop"))
        XCTAssertEqual(prompt.code, PairingLibrary.code)
        XCTAssertEqual(prompt.replaces?.tag, "OldMac")

        library.holds = ["approveDesktop"]
        phone.confirm(prompt)
        try await eventually("waits") { self.library.actions.contains("approveDesktop") }
        try await settle()
        // The digits are still needed, and the phone must not lock.
        XCTAssertEqual(phone.page, .confirm(prompt))
        XCTAssertTrue(phone.isApproving)
        XCTAssertEqual(world.awake, 1)

        library.holds = []
        try await eventually("pairs") { phone.page == .ready }
        XCTAssertEqual(phone.computer?.tag, "Mac123")
        XCTAssertEqual(phone.reachability, .online)
        XCTAssertEqual(phone.notice?.isProblem, false)
        XCTAssertEqual(phone.allowed["work"], false)
        XCTAssertEqual(world.awake, 0)
    }

    func testCancellingBeforeTheApprovalDeclines() async throws {
        let (phone, _) = try await scanned()
        phone.cancel()
        XCTAssertEqual(phone.page, .ready)
        try await eventually("declines") { self.library.prompts.isEmpty }
        XCTAssertFalse(library.actions.contains("approveDesktop"))
    }

    func testCancellingTheWaitSaysHowItReallyEnded() async throws {
        for isLate in [false, true] {
            library.holds = ["approveDesktop"]
            library.commitsLate = isLate
            library.devices = []
            let (phone, prompt) = try await scanned()
            phone.confirm(prompt)
            try await eventually("waits") { self.library.actions.last { $0 != "poll" } == "approveDesktop" }
            phone.cancel()
            try await eventually("ends") { phone.page == .ready }
            XCTAssertEqual(phone.computer != nil, isLate)
            XCTAssertEqual(phone.notice?.text.contains("before this could stop") ?? false, isLate)
            XCTAssertEqual(world.awake, 0)
            phone.close()
            try await eventually("pauses") { !self.library.isOpen }
        }
    }

    func testAComputerThatGivesUpIsNoticed() async throws {
        let (phone, _) = try await scanned()
        library.hangUp("desktop-prompt")
        try await eventually("notices") { phone.page == .ready }
        XCTAssertNotNil(phone.notice)
    }

    func testClosingTurnsTheComputerAway() async throws {
        let (phone, _) = try await scanned()
        // Something else keeps pairing open, so the pause doesn't do this.
        let other = try await opened()
        phone.close()
        try await eventually("declines") { self.library.prompts.isEmpty }
        XCTAssertFalse(library.actions.contains("pause"))
        other.close()
        try await eventually("pauses") { !self.library.isOpen }
    }

    func testLeavingSpokeEndsPairing() async throws {
        for isApproving in [false, true] {
            library.holds = isApproving ? ["approveDesktop"] : []
            let (phone, prompt) = try await scanned()
            if isApproving {
                phone.confirm(prompt)
                try await eventually("waits") { self.library.actions.last { $0 != "poll" } == "approveDesktop" }
            }
            world.leaveSpoke()
            XCTAssertEqual(phone.page, .ready)
            XCTAssertFalse(phone.isApproving)
            try await eventually("pauses") { !self.library.isOpen && self.world.awake == 0 }
            world.returnToSpoke()
            try await eventually("opens") { !phone.isBusy && phone.page == .ready }
            XCTAssertNotNil(phone.notice)
            XCTAssertNil(phone.computer)
            phone.close()
            try await eventually("pauses") { !self.library.isOpen }
        }
    }

    // MARK: Computer

    func testAProblemWithTheConnectionIsShown() async throws {
        library.devices = [Self.mac]
        library.reachability = "refused"
        let phone = try await opened()
        XCTAssertEqual(phone.reachability, .refused)
        XCTAssertEqual(phone.computer?.tag, "Mac123")
        library.reachability = "online"
        phone.checkConnection()
        try await eventually("reconnects") { phone.reachability == .online }
    }

    func testARemovalThatIsNotSavedCanBeRepeated() async throws {
        library.devices = [Self.mac]
        let phone = try await opened()
        library.mishaps["remove"] = "storage"
        phone.remove(try XCTUnwrap(phone.computer))
        try await eventually("reports") { phone.unsaved != nil && !phone.isBusy }
        XCTAssertNil(phone.computer)
        XCTAssertEqual(phone.notice?.isProblem, true)
        phone.remove(try XCTUnwrap(phone.unsaved))
        try await eventually("finishes") { phone.unsaved == nil && !phone.isBusy }
        XCTAssertEqual(phone.notice?.isProblem, false)

        library.devices = [Self.mac]
        phone.load()
        try await eventually("shows it") { phone.computer != nil && !phone.isBusy }
        library.refusals["remove"] = ["conflict"]
        phone.remove(try XCTUnwrap(phone.computer))
        try await eventually("reports") { phone.notice != nil && !phone.isBusy }
        XCTAssertNotNil(phone.computer)
        XCTAssertNil(phone.unsaved)
    }

    func testALaterPairingAlsoSavesARemoval() async throws {
        library.devices = [Self.oldMac]
        let phone = try await opened()
        library.mishaps["remove"] = "storage"
        phone.remove(try XCTUnwrap(phone.computer))
        try await eventually("reports") { phone.unsaved != nil && !phone.isBusy }
        phone.confirm(try await scan(phone))
        try await eventually("pairs") { phone.computer?.tag == "Mac123" }
        XCTAssertNil(phone.unsaved)
    }

    func testTurningOffForgetsEverything() async throws {
        library.devices = [Self.mac]
        library.permissions = ["work"]
        let phone = try await opened()
        XCTAssertEqual(phone.allowed, ["work": true, "personal": false])
        phone.turnOff()
        try await eventually("turns off") { phone.page == .off && !phone.isBusy }
        XCTAssertNil(phone.computer)
        XCTAssertTrue(phone.allowed.isEmpty)
        XCTAssertTrue(library.permissions.isEmpty)
    }

    // MARK: Mailboxes

    func testConnectedMailboxOptInExcludesGmailAndDoesNotGrantOtherAccounts() async throws {
        library.devices = [Self.mac]
        let outlook = Self.account("office", sample: false, provider: .graph)
        let imap = Self.account("imap", sample: false, provider: .imap)
        let pop = Self.account("pop", sample: false, provider: .pop3)
        let phone = PhonePairing(center: center, accounts: [Self.other, outlook, imap, pop]) { .missing }
        phone.open()
        defer { phone.close() }
        try await eventually("opens") { phone.page == .ready && !phone.isBusy }
        XCTAssertTrue(phone.allowsSetup)
        XCTAssertEqual(phone.mailboxes, [outlook, imap, pop])
        XCTAssertEqual(phone.allowed, ["office": false, "imap": false, "pop": false])
        phone.allow(true, Self.other)
        XCTAssertFalse(phone.isBusy)
        phone.allow(true, imap)
        try await eventually("allows") { phone.allowed["imap"] == true && !phone.isBusy }
        XCTAssertEqual(library.permissions, ["imap"])
        XCTAssertEqual(phone.allowed, ["office": false, "imap": true, "pop": false])
    }

    func testLastEligibleMailboxRemovedStillAllowsDisconnect() async throws {
        library.devices = [Self.mac]
        let phone = PhonePairing(center: center, accounts: [Self.other]) { .allowed }
        phone.open()
        defer { phone.close() }
        try await eventually("opens") { phone.page == .ready && !phone.isBusy }
        XCTAssertFalse(phone.allowsSetup)
        XCTAssertNotNil(phone.computer)
        phone.turnOff()
        try await eventually("turns off") { phone.page == .off && !phone.isBusy }
        XCTAssertNil(phone.computer)
        phone.turnOn()
        XCTAssertFalse(phone.isBusy)
    }

    func testEachMailboxIsAChoiceOfItsOwnAndStartsOff() async throws {
        library.devices = [Self.mac]
        let phone = try await opened()
        XCTAssertEqual(phone.mailboxes.map(\.id), ["work", "personal"])
        XCTAssertEqual(phone.allowed, ["work": false, "personal": false])
        XCTAssertFalse(library.calls.contains { $0.fields["enabled"] != nil })

        phone.allow(true, Self.work)
        try await eventually("allows") { phone.allowed["work"] == true && !phone.isBusy }
        XCTAssertEqual(library.permissions, ["work"])
        XCTAssertEqual(phone.allowed["personal"], false)
        phone.allow(false, Self.work)
        try await eventually("takes it back") { phone.allowed["work"] == false && !phone.isBusy }
        XCTAssertTrue(library.permissions.isEmpty)
    }

    func testAChoiceThatFailedShowsWhatIsTrue() async throws {
        library.devices = [Self.mac]
        library.permissions = ["work"]
        let phone = try await opened()
        // Nothing changed.
        library.refusals["permission"] = ["storage"]
        phone.allow(false, Self.work)
        try await eventually("reports") { phone.notice != nil && !phone.isBusy }
        XCTAssertEqual(phone.allowed["work"], true)
        // It changed, but the answer got lost.
        library.mishaps["permission"] = "internal"
        phone.allow(false, Self.work)
        try await eventually("reports") { phone.allowed["work"] == false && !phone.isBusy }
        XCTAssertNotNil(phone.notice)
    }
}
