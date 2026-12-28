#if os(macOS)
import SwiftUI
import XCTest
@testable import Spoke

/// The Mac side: what makes it listen, what makes it stop, and what a phone can get from it.
@MainActor
final class PairingDeskTests: PairingTestCase {
    private static let home = LocalNetwork(interface: "en0", label: "Wi-Fi", host: "192.168.1.20")
    private static let office = LocalNetwork(interface: "en7", label: "Ethernet", host: "10.0.0.5")
    private static let atHome = NetworkState(networks: [home], route: ["connected", "en0", "192.168.1.1"])

    /// Stands in for Apple Intelligence.
    private final class Model: @unchecked Sendable {
        private let lock = NSLock()
        private var state = (problem: DeviceModelError?.none, failure: DeviceModelError?.none, waits: false, requests: [DeviceModelRequest](), stopped: 0)

        var problem: DeviceModelError? { get { lock.withLock { state.problem } } set { lock.withLock { state.problem = newValue } } }
        var failure: DeviceModelError? { get { lock.withLock { state.failure } } set { lock.withLock { state.failure = newValue } } }
        var waits: Bool { get { lock.withLock { state.waits } } set { lock.withLock { state.waits = newValue } } }
        var requests: [DeviceModelRequest] { lock.withLock { state.requests } }
        var stopped: Int { lock.withLock { state.stopped } }

        var model: DeviceModel {
            DeviceModel(check: { self.problem }, generate: { request, onText in
                self.lock.withLock { self.state.requests.append(request) }
                while self.waits {
                    do { try await Task.sleep(for: .milliseconds(1)) } catch {
                        self.lock.withLock { self.state.stopped += 1 }
                        throw error
                    }
                }
                if let failure = self.failure { throw failure }
                try onText("Could you hold")
                try onText("Could you hold the quote?")
            })
        }
    }

    private let library = PairingLibrary()
    private let world = PairingWorld()
    private let model = Model()
    private var savedAddress: String?
    private var attracted = 0
    private var changeNetwork: (@MainActor (NetworkState) -> Void)?
    private lazy var center = PairingCenter(engine: library, host: world.host)

    func testConnectedSettingsHideUnusedPairingAndKeepRevocationAvailable() async throws {
        library.enabled = false
        let hidden = await center.shouldShowSettings(testMailbox: false)
        XCTAssertFalse(hidden)
        try await eventually { self.library.actions.last == "pause" }
        XCTAssertEqual(library.actions, ["status", "pause"])

        library.enabled = true
        let visible = await center.shouldShowSettings(testMailbox: false)
        XCTAssertTrue(visible)
        try await eventually { self.library.actions.count == 4 }
        XCTAssertEqual(library.actions, ["status", "pause", "status", "pause"])
        XCTAssertTrue(library.enabled)
        XCTAssertFalse(library.isOpen)
    }

    func testFictionalMailboxCanConfigurePairingWithoutStartingASession() async {
        library.enabled = false
        let visible = await center.shouldShowSettings(testMailbox: true)
        XCTAssertTrue(visible)
        XCTAssertTrue(library.actions.isEmpty)
    }

    func testRevocationSurvivesStatusErrorAndCannotStartAnotherPairing() async throws {
        let existing = PairingCenter(engine: library, host: world.host, allowsSetup: false)
        library.mishaps["status"] = "storage"
        let reachable = await existing.shouldShowSettings(testMailbox: false)
        XCTAssertTrue(reachable)
        try await eventually { self.library.actions.last == "pause" }
        let visit = existing.enter(nil)
        defer { visit.end() }
        do {
            _ = try await existing.enable()
            XCTFail("Connected mail cannot set up a new pairing")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "unavailable")
        }
        let outcome = try await existing.disable()
        XCTAssertFalse(outcome.status.enabled)
        XCTAssertFalse(library.actions.contains("enable"))
    }

    private func makeDesk() -> DeskPairing {
        DeskPairing(center: center, desk: DeskHost(
            watchNetworks: { report in
                self.changeNetwork = report
                report(Self.atHome)
                return { self.changeNetwork = nil }
            },
            model: model.model,
            savedAddress: { self.savedAddress }, saveAddress: { self.savedAddress = $0 },
            attract: { self.attracted += 1 }))
    }

    private func opened() async throws -> DeskPairing {
        let desk = makeDesk()
        desk.open()
        try await eventually("opens") { !desk.isBusy && desk.page != .loading }
        return desk
    }

    private func listening() async throws -> DeskPairing {
        let desk = try await opened()
        desk.askForTrust()
        desk.listen(try XCTUnwrap(desk.offer))
        try await eventually("listens") { desk.address != nil && !desk.isBusy }
        return desk
    }

    private func isListening(_ desk: DeskPairing) -> Bool { desk.address != nil || library.address != nil }

    // MARK: Listening

    func testOpeningNeverListens() async throws {
        for enabled in [false, true] {
            library.enabled = enabled
            let desk = try await opened()
            try await settle()
            XCTAssertEqual(desk.page, enabled ? .ready : .off)
            XCTAssertFalse(isListening(desk))
            desk.close()
        }
        XCTAssertTrue(Set(library.actions).isSubset(of: ["status", "pause"]))
    }

    func testAListenerFromBeforeIsStopped() async throws {
        let first = try await listening()
        library.refusals["pause"] = ["internal", "internal", "internal"]
        first.close()
        try await eventually("gives up") { self.library.actions.filter { $0 == "pause" }.count == 3 }
        XCTAssertNotNil(library.address)

        let second = try await opened()
        XCTAssertFalse(isListening(second))
    }

    func testListeningTakesAnAnswerAboutExactlyThisAddress() async throws {
        let desk = try await opened()
        XCTAssertEqual(desk.chosen, Self.home)
        desk.askForTrust()
        let offer = try XCTUnwrap(desk.offer)
        XCTAssertEqual(offer.address.text, "192.168.1.20:48972")
        try await settle()
        XCTAssertFalse(library.actions.contains("listen"))

        desk.listen(offer)
        try await eventually("listens") { desk.address != nil }
        let call = try XCTUnwrap(library.calls.last { $0.action == "listen" })
        XCTAssertEqual(call.fields["address"] as? String, "192.168.1.20:48972")
        XCTAssertEqual(call.fields["trusted"] as? Bool, true)
        XCTAssertEqual(world.awake, 1)
    }

    func testAnAnswerAboutAnEarlierNetworkIsWorthNothing() async throws {
        let desk = try await opened()
        desk.askForTrust()
        let offer = try XCTUnwrap(desk.offer)
        // Even if things are just as they were, another network can have been in between.
        changeNetwork?(NetworkState(networks: [Self.office], route: ["connected", "en7"]))
        XCTAssertNil(desk.offer)
        changeNetwork?(Self.atHome)
        desk.listen(offer)
        try await eventually("answers") { !desk.isBusy && desk.notice != nil }
        XCTAssertFalse(library.actions.contains("listen"))
    }

    func testWithoutAModelNothingListens() async throws {
        model.problem = .turnedOff
        let desk = try await opened()
        XCTAssertFalse(desk.canListen)
        desk.askForTrust()
        XCTAssertNil(desk.offer)

        model.problem = nil
        desk.checkModelAgain()
        try await eventually("sees the model") { desk.canListen }
    }

    func testAnyChangeOfTheNetworkStopsListening() async throws {
        let changes = [
            NetworkState(), NetworkState(networks: [Self.office], route: ["connected", "en7"]),
            NetworkState(networks: [Self.home], route: ["connected", "en0", "192.168.1.254"]),
        ]
        for state in changes {
            let desk = try await listening()
            changeNetwork?(state)
            XCTAssertNil(desk.address)
            try await eventually("stops") { !desk.isBusy && desk.notice != nil }
            XCTAssertNil(library.address)
            desk.close()
        }
    }

    func testListeningEndsWithTheWindow() async throws {
        let closed = try await listening()
        closed.close()
        try await eventually("stops") { self.library.address == nil }

        // Also if nobody told the model.
        var lost: DeskPairing? = try await listening()
        weak let weakly = lost
        lost = nil
        try await eventually("stops") { self.library.address == nil }
        XCTAssertNil(weakly)
        try await eventually("lets the Mac rest") { self.world.awake == 0 }
        XCTAssertFalse(world.isWatched)
    }

    func testListeningEndsOutOfSight() async throws {
        let desk = try await listening()
        desk.isInSight = { false }
        try await settle()
        world.now += 9
        try await settle()
        XCTAssertNotNil(desk.address)
        // A glance is enough to start again.
        desk.isInSight = { true }
        try await settle()
        desk.isInSight = { false }
        world.now += 9
        try await settle()
        XCTAssertNotNil(desk.address)

        world.now += 10
        try await eventually("stops") { self.library.address == nil }
    }

    func testListeningEndsAfterAnHourWithoutUse() async throws {
        let desk = try await listening()
        world.now += 3599
        try await settle()
        XCTAssertNotNil(desk.address)
        world.now += 1
        try await eventually("stops") { self.library.address == nil }
    }

    func testLeavingSpokeDropsEverythingAndNothingStartsAgain() async throws {
        let desk = try await listening()
        library.phoneScans()
        library.phoneAsks()
        try await eventually("shows both") { desk.waiting == 1 }
        desk.code = "123"
        world.leaveSpoke()
        XCTAssertNil(desk.prompt)
        XCTAssertNil(desk.invitation)
        XCTAssertEqual(desk.code, "")
        XCTAssertNil(desk.address)
        try await eventually("stops") { self.library.address == nil }

        world.returnToSpoke()
        try await eventually("opens") { desk.page == .ready && !desk.isBusy }
        try await settle()
        XCTAssertFalse(isListening(desk))
        XCTAssertNotNil(desk.notice)
    }

    func testAFailedStartLeavesNothingListening() async throws {
        let desk = try await opened()
        // Started, but the answer got lost.
        library.mishaps["listen"] = "offline"
        desk.askForTrust()
        desk.listen(try XCTUnwrap(desk.offer))
        try await eventually("fails") { !desk.isBusy && desk.notice != nil }
        XCTAssertFalse(isListening(desk))
        XCTAssertTrue(desk.showsPort)
    }

    func testAListenerThatMayStillRunIsReported() async throws {
        let desk = try await listening()
        library.refusals["pause"] = ["internal", "internal", "internal"]
        desk.stopListening()
        try await eventually("reports") { desk.notice?.text.contains("Quit Spoke") == true }
    }

    func testAListenerThatDiedIsNoticed() async throws {
        let desk = try await listening()
        library.loseListener()
        try await eventually("notices") { desk.address == nil && !desk.isBusy }
        XCTAssertNotNil(desk.notice)
    }

    // MARK: Phones

    func testACodeIsHiddenOnceItExpiresOrWasScanned() async throws {
        let desk = try await listening()
        desk.showCode()
        try await eventually("shows") { desk.invitation != nil }
        world.now += 120
        try await eventually("expires") { desk.invitation == nil }

        world.now -= 120
        desk.showCode()
        try await eventually("shows") { desk.invitation != nil && !desk.isBusy }
        library.phoneScans()
        try await eventually("is used up") { desk.invitation == nil && desk.prompt != nil }
        XCTAssertEqual(attracted, 1)
    }

    func testPairingTakesTheDigitsFromThePhone() async throws {
        let desk = try await listening()
        library.phoneScans()
        try await eventually("shows the phone") { !desk.phones.isEmpty }
        let phone = desk.phones[0]
        XCTAssertEqual(desk.code, "")
        for typed in ["", "12345", "1234567", "abcdef"] {
            desk.code = typed
            desk.pair(phone)
        }
        try await settle()
        XCTAssertFalse(library.actions.contains("approvePhone"))

        desk.code = "654321"
        desk.pair(phone)
        try await eventually("refuses") { desk.work == nil && desk.notice?.isProblem == true }
        try await eventually("still asks") { desk.prompt?.id == phone.id }

        desk.code = "123 456"
        desk.pair(phone)
        try await eventually("pairs") { desk.devices.count == 1 && desk.work == nil }
        XCTAssertEqual(desk.notice?.isProblem, false)
        XCTAssertEqual(savedAddress, "192.168.1.20:48972")
    }

    func testThePhoneStaysOnScreenWhileItsOwnerDecides() async throws {
        let desk = try await listening()
        library.holds = ["approvePhone"]
        library.phoneScans()
        try await eventually("shows the phone") { !desk.phones.isEmpty }
        desk.code = "123456"
        desk.pair(desk.phones[0])
        try await eventually("waits") { self.library.actions.contains("approvePhone") }
        try await settle()
        XCTAssertEqual(desk.prompt?.id, "phone-prompt")

        desk.decline(try XCTUnwrap(desk.prompt))
        try await eventually("ends") { desk.prompt == nil }
        XCTAssertTrue(library.devices.isEmpty)
        XCTAssertNil(desk.notice)
    }

    func testADeclineThatCameTooLateIsReported() async throws {
        let desk = try await listening()
        library.holds = ["approvePhone"]
        library.commitsLate = true
        library.phoneScans()
        try await eventually("shows the phone") { !desk.phones.isEmpty }
        desk.code = "123456"
        desk.pair(desk.phones[0])
        try await eventually("waits") { self.library.actions.contains("approvePhone") }
        desk.decline(try XCTUnwrap(desk.prompt))
        try await eventually("reports") { desk.notice?.text.contains("before this could stop") == true }
        XCTAssertEqual(desk.devices.count, 1)
    }

    func testAnApprovalThatFailedAfterPairingIsReported() async throws {
        let desk = try await listening()
        library.mishaps["approvePhone"] = "offline"
        library.phoneScans()
        try await eventually("shows the phone") { !desk.phones.isEmpty }
        desk.code = "123456"
        desk.pair(desk.phones[0])
        try await eventually("reports") { desk.notice?.text.contains("before this could stop") == true }
        XCTAssertEqual(desk.devices.count, 1)
    }

    func testARemovalThatIsNotSavedCanBeRepeated() async throws {
        library.devices = [PairingLibrary.device()]
        let desk = try await opened()
        library.mishaps["remove"] = "storage"
        desk.remove(desk.devices[0])
        try await eventually("reports") { desk.unsaved != nil && !desk.isBusy }
        XCTAssertTrue(desk.devices.isEmpty)
        XCTAssertEqual(desk.notice?.isProblem, true)

        desk.remove(try XCTUnwrap(desk.unsaved))
        try await eventually("finishes") { desk.unsaved == nil && !desk.isBusy }
        XCTAssertEqual(desk.notice?.isProblem, false)
    }

    /// Every save covers all of it. A button to finish something that is done would never go away.
    func testALaterPairingAlsoSavesARemoval() async throws {
        library.devices = [PairingLibrary.device("Zy98xW")]
        let desk = try await listening()
        library.mishaps["remove"] = "storage"
        let removed = desk.devices[0]
        desk.remove(removed)
        try await eventually("reports") { desk.unsaved != nil && !desk.isBusy }
        library.phoneScans()
        try await eventually("shows the phone") { !desk.phones.isEmpty }
        desk.code = "123456"
        desk.pair(desk.phones[0])
        try await eventually("pairs") { desk.devices.count == 1 && desk.work == nil }
        XCTAssertNil(desk.unsaved)

        desk.remove(removed)
        try await eventually("answers") { !desk.isBusy }
        XCTAssertEqual(desk.notice?.isProblem, false)
        XCTAssertNil(desk.unsaved)
        XCTAssertEqual(desk.devices.count, 1)
    }

    func testClosingWaitsForARemoval() async throws {
        library.devices = [PairingLibrary.device()]
        library.slow = ["remove"]
        let desk = try await opened()
        desk.remove(desk.devices[0])
        desk.close()
        try await eventually("removes") { self.library.actions.last == "remove" }
        try await settle()
        XCTAssertFalse(library.actions.contains("pause"), "This would end the session of the removal")
        library.slow = []
        try await eventually("pauses") { self.library.actions.last == "pause" }
        XCTAssertTrue(library.devices.isEmpty)
    }

    func testTurningOffSaysWhatIsLeft() async throws {
        library.devices = [PairingLibrary.device()]
        savedAddress = "192.168.1.20:48972"
        let desk = try await opened()
        library.mishaps["disable"] = "storage"
        desk.turnOff()
        try await eventually("reports") { desk.hasLeftovers && !desk.isBusy }
        XCTAssertEqual(desk.page, .off)
        XCTAssertNil(savedAddress)
        desk.turnOff()
        try await eventually("finishes") { !desk.hasLeftovers && !desk.isBusy }

        library.enabled = true
        let again = try await opened()
        library.refusals["disable"] = ["storage"]
        again.turnOff()
        try await eventually("reports") { again.notice != nil && !again.isBusy }
        XCTAssertEqual(again.page, .ready)
        XCTAssertFalse(again.hasLeftovers)
    }

    // MARK: Requests

    private func asked() async throws -> DeskPairing {
        let desk = try await listening()
        library.phoneAsks()
        try await eventually("can be answered") { desk.canAnswer }
        return desk
    }

    func testTheModelGetsTheEnginesWordsAndItsTextGoesBackOnce() async throws {
        let desk = try await asked()
        XCTAssertEqual(desk.drafts[0].brief.instruction, "Ask them to hold the quote.")
        XCTAssertFalse(library.actions.contains("beginWriting"))
        desk.answer(desk.drafts[0])
        try await eventually("returns") { desk.work == nil && !self.library.returned.isEmpty }
        XCTAssertEqual(model.requests, [DeviceModelRequest(instructions: "Fixed instructions", prompt: "The brief as a prompt")])
        XCTAssertEqual(library.returned, ["Could you hold the quote?"])
        XCTAssertFalse(library.actions.contains("decline"))
        XCTAssertNil(desk.prompt)
    }

    /// A click that was meant for one request must not approve the next.
    func testARequestCantBeApprovedInTheMomentItAppears() async throws {
        let desk = try await listening()
        library.phoneAsks("first")
        try await eventually("shows the first") { desk.canAnswer }
        let first = desk.drafts[0]
        world.looks = 0
        try await settle()
        library.phoneAsks("second")
        library.hangUp("first")
        world.looks = 1
        try await eventually("shows the second") { desk.prompt?.id == "second" }
        XCTAssertFalse(desk.canAnswer)
        desk.answer(desk.drafts[0])
        desk.answer(first)
        XCTAssertNil(desk.work)

        world.looks = 1
        try await eventually("lets the second be answered") { desk.canAnswer }
    }

    func testARequestIsNotStartedWithoutAModel() async throws {
        let desk = try await asked()
        model.problem = .notReady
        desk.answer(desk.drafts[0])
        try await eventually("reports") { desk.modelProblem != nil && desk.work == nil }
        XCTAssertFalse(library.actions.contains("beginWriting"))
        XCTAssertNotNil(desk.prompt)
        XCTAssertFalse(desk.canAnswer)
    }

    func testAFailedReplyIsDeclined() async throws {
        let desk = try await asked()
        model.failure = .declined
        desk.answer(desk.drafts[0])
        try await eventually("reports") { desk.work == nil && desk.notice?.isProblem == true }
        XCTAssertEqual(library.actions.filter { ["beginWriting", "finishWriting", "decline"].contains($0) }, ["beginWriting", "decline"])
        XCTAssertNil(desk.prompt)
    }

    func testAReplyThatCouldNotBeReturnedIsDeclined() async throws {
        let desk = try await asked()
        library.refusals["finishWriting"] = ["offline"]
        desk.answer(desk.drafts[0])
        try await eventually("reports") { desk.work == nil && desk.notice?.isProblem == true }
        XCTAssertEqual(library.actions.last { $0 != "poll" }, "decline")
    }

    func testAPhoneThatHangsUpStopsTheModelAndIsDeclinedAnyway() async throws {
        let desk = try await asked()
        model.waits = true
        desk.answer(desk.drafts[0])
        try await eventually("writes") { !self.model.requests.isEmpty }
        library.hangUp("draft-prompt")
        try await eventually("stops") { self.model.stopped == 1 && desk.work == nil }
        XCTAssertTrue(library.actions.contains("decline"))
        XCTAssertTrue(library.returned.isEmpty)
        XCTAssertEqual(desk.notice?.text, "The phone stopped waiting.")
    }

    func testStoppingAndTheTimeLimitReturnNothing() async throws {
        for isStopped in [true, false] {
            let desk = try await asked()
            model.waits = true
            let (requests, stopped) = (model.requests.count, model.stopped)
            desk.answer(desk.drafts[0])
            try await eventually("writes") { self.model.requests.count > requests }
            try await settle()
            if isStopped { desk.stopWriting() } else { world.now += 180 }
            try await eventually("stops") { self.model.stopped > stopped && desk.work == nil }
            XCTAssertTrue(library.returned.isEmpty)
            XCTAssertEqual(library.actions.last { $0 != "poll" }, "decline")
            desk.close()
            try await eventually("pauses") { !self.library.isOpen }
        }
    }

    func testClosingStopsTheModel() async throws {
        let desk = try await asked()
        model.waits = true
        desk.answer(desk.drafts[0])
        try await eventually("writes") { !self.model.requests.isEmpty }
        desk.close()
        try await eventually("stops") { self.model.stopped == 1 && !self.library.isOpen }
        XCTAssertTrue(library.returned.isEmpty)
    }

    // MARK: Views

    /// Each page has to lay out, also with long text from another device.
    func testEveryPageLaysOut() async throws {
        let desk = try await listening()
        library.phoneScans(replaces: PairingLibrary.device())
        library.phoneAsks()
        try await eventually("shows both") { desk.waiting == 1 }
        // One view for all of them, because the model closes with it.
        let view = NSHostingView(rootView: DeskPairingView(model: desk))
        view.frame = CGRect(x: 0, y: 0, width: 520, height: 600)
        func layOut() {
            view.layoutSubtreeIfNeeded()
            XCTAssertGreaterThan(view.fittingSize.height, 100)
        }
        layOut()
        desk.decline(try XCTUnwrap(desk.prompt))
        layOut()
        desk.decline(try XCTUnwrap(desk.prompt))
        desk.showCode()
        try await eventually("shows the code") { desk.invitation != nil }
        layOut()
        desk.stopListening()
        try await eventually("stops") { !desk.isBusy }
        layOut()
    }
}
#endif
