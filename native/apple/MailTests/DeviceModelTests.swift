import FoundationModels
import XCTest
@testable import Spoke

private let request = DeviceModelRequest(instructions: "Write a reply.", prompt: "Can we meet on Friday?")

private final class Recorder: @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [String] = []
    var values: [String] { lock.withLock { recorded } }
    func add(_ value: String) { lock.withLock { recorded.append(value) } }
}

/// Every test uses a stand-in, so none of them loads, downloads or runs the real model.
final class DeviceModelTests: XCTestCase {
    private func failure(of model: DeviceModel, _ pieces: Recorder = Recorder()) async -> Error? {
        do {
            _ = try await model.write(request) { pieces.add($0) }
            return nil
        } catch { return error }
    }

    func testAnUnavailableModelIsNeverCalled() async {
        for reason in [DeviceModelError.unsupportedSystem, .notEligible, .turnedOff, .notReady] {
            let model = DeviceModel(check: { reason }) { _, _ in XCTFail("Reached the model") }
            let shown = await model.unavailableReason
            XCTAssertEqual(shown, reason)
            XCTAssertEqual(reason.localizedDescription, reason.errorDescription, "The composer shows this text")
            let error = await failure(of: model)
            XCTAssertEqual(error as? DeviceModelError, reason)
        }
    }

    func testAvailabilityIsCheckedAgainForEachRequest() async throws {
        let isOff = Recorder()
        let model = DeviceModel(check: { isOff.values.isEmpty ? nil : .turnedOff }) { _, onText in
            try onText("Yes")
        }
        let reply = try await model.write(request) { _ in }
        XCTAssertEqual(reply, "Yes")
        isOff.add("off")
        let error = await failure(of: model)
        XCTAssertEqual(error as? DeviceModelError, .turnedOff)
    }

    @MainActor
    func testAvailabilityIsCheckedOffTheMainThread() async {
        let onMain = Recorder()
        let model = DeviceModel(check: {
            if Thread.isMainThread { onMain.add("main") }
            return nil
        }) { _, _ in }
        _ = await model.unavailableReason
        XCTAssertEqual(onMain.values, [])
    }

    func testPiecesAddUpToTheReplyEvenInsideACharacter() async throws {
        let snapshots = ["Caf", "Cafe", "Cafe\u{301}", "Cafe\u{301}", "Cafe\u{301} 👩", "Cafe\u{301} 👩\u{200D}💻"]
        let model = DeviceModel(check: { nil }) { received, onText in
            XCTAssertEqual(received, request, "The model gets the request unchanged")
            for snapshot in snapshots { try onText(snapshot) }
        }
        let pieces = Recorder()
        let reply = try await model.write(request) { pieces.add($0) }
        XCTAssertEqual(pieces.values, ["Caf", "e", "\u{301}", " 👩", "\u{200D}💻"])
        // Compares bytes. Strings can be equal with different ones.
        XCTAssertEqual(Array(pieces.values.joined().utf8), Array(snapshots.last!.utf8))
        XCTAssertEqual(Array(reply.utf8), Array(snapshots.last!.utf8))
    }

    func testCancelingStopsTheModelHoweverItEnds() async {
        let endings: [@Sendable ((String) throws -> Void) throws -> Void] = [
            { _ in },  // Apple's stream ends quietly, as if the reply were complete.
            { onText in try onText("Half a reply") },
            { _ in throw URLError(.cancelled) },
        ]
        for ending in endings {
            let pieces = Recorder(), stopped = Recorder()
            let model = DeviceModel(check: { nil }) { _, onText in
                try onText("Half")
                try? await Task.sleep(for: .seconds(5))
                if Task.isCancelled { stopped.add("yes") }
                try ending(onText)
            }
            let arrived = expectation(description: "The first piece arrived")
            arrived.assertForOverFulfill = false
            let task = Task {
                try await model.write(request) {
                    pieces.add($0)
                    arrived.fulfill()
                }
            }
            await fulfillment(of: [arrived], timeout: 2)
            task.cancel()
            let result = await task.result
            XCTAssertThrowsError(try result.get()) { XCTAssertTrue($0 is CancellationError, "\($0)") }
            XCTAssertEqual(stopped.values, ["yes"])
            XCTAssertEqual(pieces.values, ["Half"], "Late text is dropped")
        }
    }

    func testCancelingBeforeTheStartNeverReachesTheModel() async {
        let model = DeviceModel(check: { nil }) { _, _ in XCTFail("Reached the model") }
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await model.write(request) { _ in }
        }
        let result = await task.result
        XCTAssertThrowsError(try result.get()) { XCTAssertTrue($0 is CancellationError, "\($0)") }
    }

    func testACancellationNobodyAskedForIsAFailure() async {
        let error = await failure(of: DeviceModel(check: { nil }) { _, _ in throw CancellationError() })
        XCTAssertEqual(error as? DeviceModelError, .failed)
    }

    func testRewritingTextAlreadyHandedOverIsAFailure() async {
        let pieces = Recorder()
        let model = DeviceModel(check: { nil }) { _, onText in
            try onText("Yes, Friday works.")
            try onText("No, Friday is full.")
        }
        let error = await failure(of: model, pieces)
        XCTAssertEqual(error as? DeviceModelError, .failed)
        XCTAssertEqual(pieces.values, ["Yes, Friday works."])
    }

    func testAnOutageDuringAReplySaysWhatHappened() async throws {
        guard #available(iOS 26.0, macOS 26.0, *) else { throw XCTSkip("These errors need macOS 26") }
        typealias Failure = LanguageModelSession.GenerationError
        let detail = Failure.Context(debugDescription: "Synthetic")
        let expected: [(Failure, DeviceModelError)] = [
            (.assetsUnavailable(detail), .notReady),
            (.exceededContextWindowSize(detail), .tooLong),
            (.guardrailViolation(detail), .declined),
            (.refusal(.init(transcriptEntries: []), detail), .declined),
            (.unsupportedLanguageOrLocale(detail), .unsupportedLanguage),
            (.rateLimited(detail), .busy),
            (.concurrentRequests(detail), .busy),
            (.decodingFailure(detail), .failed),
        ]
        for (failure, reason) in expected {
            let pieces = Recorder()
            let model = DeviceModel(check: { nil }) { _, onText in
                try onText("Half")
                throw failure
            }
            let error = await self.failure(of: model, pieces)
            XCTAssertEqual(error as? DeviceModelError, reason)
            XCTAssertEqual(pieces.values, ["Half"])
        }
    }

    func testRequestDecodesFromTheEngine() throws {
        let json = #"{"instructions":"Write a reply.","prompt":"Can we meet on Friday?"}"#
        XCTAssertEqual(try JSONDecoder().decode(DeviceModelRequest.self, from: Data(json.utf8)), request)
    }
}
