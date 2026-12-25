#if SPOKE_BENCHMARK
import SwiftUI
import QuartzCore
import os

enum BenchmarkContent: Equatable {
    case row(MailKey, String, first: Bool)
    case message(MailKey)
    case notice(UUID, [MailKey])
}

/// Only the requested, visible piece of mail has a marker. The first display
/// link after draw supplies a predicted presentation time.
struct BenchmarkMarker: View {
    let content: BenchmarkContent
    init(_ content: BenchmarkContent) { self.content = content }
    var body: some View {
        if let serial = InboxBenchmark.shared.requested(content) {
            FrameObserver(serial: serial)
                .frame(width: 1, height: 1)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
    }
}

#if os(macOS)
private typealias PlatformView = NSView
private struct FrameObserver: NSViewRepresentable {
    let serial: Int
    func makeNSView(context: Context) -> PaintMonitor { PaintMonitor(frame: .zero) }
    func updateNSView(_ view: PaintMonitor, context: Context) { view.request(serial) }
    static func dismantleNSView(_ view: PaintMonitor, coordinator: Void) { view.stop() }
}
#else
private typealias PlatformView = UIView
private struct FrameObserver: UIViewRepresentable {
    let serial: Int
    func makeUIView(context: Context) -> PaintMonitor {
        let view = PaintMonitor(frame: .zero)
        view.isOpaque = false
        view.backgroundColor = .clear
        return view
    }
    func updateUIView(_ view: PaintMonitor, context: Context) { view.request(serial) }
    static func dismantleUIView(_ view: PaintMonitor, coordinator: Void) { view.stop() }
}
#endif

@MainActor
private final class PaintMonitor: PlatformView {
    private var serial = -1
    private var link: CADisplayLink?
    private var drawn: UInt64 = 0

    func request(_ serial: Int) {
        if self.serial == serial { return }
        stop()
        self.serial = serial
        #if os(macOS)
        needsDisplay = true
        #else
        setNeedsDisplay()
        #endif
    }

    override func draw(_ rect: CGRect) {
        guard link == nil, serial >= 0, !rect.isEmpty else { return }
        #if os(macOS)
        guard window?.isVisible == true, !visibleRect.isEmpty, !isHiddenOrHasHiddenAncestor, alphaValue > 0 else { return }
        let display = displayLink(target: self, selector: #selector(displayed))
        #else
        guard let window, !window.isHidden, convert(bounds, to: window).intersects(window.bounds) else { return }
        var ancestor: UIView? = self
        while let view = ancestor {
            guard !view.isHidden, view.alpha > 0 else { return }
            ancestor = view.superview
        }
        let display = CADisplayLink(target: self, selector: #selector(displayed))
        #endif
        drawn = DispatchTime.now().uptimeNanoseconds
        BenchmarkTiming.signpost("Marker draw", serial)
        link = display
        display.add(to: .main, forMode: .common)
    }

    @objc private func displayed(_ display: CADisplayLink) {
        guard display === link, window != nil else { return }
        let callback = BenchmarkTiming.now
        let target = display.targetTimestamp
        let period = target - display.timestamp
        // A late callback cannot establish that the pending frame made that deadline.
        guard target.isFinite, period > 0, period < 1,
              target * 1e9 > Double(callback) else { return }
        let frame = BenchmarkFrame(draw: drawn, callback: callback,
                                   target: UInt64((target * 1e9).rounded(.up)),
                                   refresh: UInt64((period * 1e9).rounded()))
        BenchmarkTiming.signpost("Display callback", serial)
        stop()
        InboxBenchmark.shared.displayed(serial, frame: frame)
    }

    func stop() {
        link?.invalidate()
        link = nil
    }
}

struct BenchmarkFrame {
    let draw, callback, target, refresh: UInt64
}

enum BenchmarkTiming {
    @TaskLocal static var serial: Int?
    static var now: UInt64 { DispatchTime.now().uptimeNanoseconds }
    private static let log = OSLog(subsystem: "org.spoke.benchmark", category: .pointsOfInterest)

    static func signpost(_ name: StaticString, _ id: Int) {
        os_signpost(.event, log: log, name: name, "sample %{public}d", id)
    }

    struct Call: Encodable {
        let op, lane: String
        let limit, offset: Int?
        let beginNs, queuedNs, bindingNs, engineNs, endNs: UInt64
        var own = false
    }

    struct Pending {
        let id: Int?
        let op, lane: String
        let limit, offset: Int?
        let queued: UInt64

        func finish(awake: UInt64, engine: UInt64?) {
            let end = now
            store.lock.withLock {
                guard let engine, awake >= queued, end >= awake, end - awake >= engine else {
                    store.invalid = true
                    return
                }
                let call = Call(op: op, lane: lane, limit: limit, offset: offset, beginNs: queued,
                                queuedNs: awake - queued, bindingNs: end - awake - engine,
                                engineNs: engine, endNs: end)
                store.calls.append((id, call))
            }
        }

        // Includes cancellation before the queue runs and decoding failures.
        func leave() {
            store.lock.withLock { store.active[lane, default: 0] -= 1 }
        }
    }

    private final class Record: @unchecked Sendable {
        let lock = NSLock()
        var active: [String: Int] = [:]
        var invalid = false
        var calls = [(Int?, Call)]()
    }
    private static let store = Record()

    static var idle: Bool {
        store.lock.withLock { store.active.values.allSatisfy { $0 == 0 } }
    }

    static var valid: Bool { store.lock.withLock { !store.invalid } }

    static func begin<Q>(_ command: Q, lane: MailEngine.Lane) -> Pending {
        let request = command as? MailRequest
        let name = String(describing: lane)
        store.lock.withLock { store.active[name, default: 0] += 1 }
        return Pending(id: serial, op: request?.op ?? "extension", lane: name,
                       limit: request?.limit, offset: request?.offset, queued: now)
    }

    // Include concurrent completions and requests already queued at input.
    // Keep later completions for the following window.
    static func calls(from start: UInt64, through draw: UInt64, id: Int) -> [Call] {
        store.lock.withLock {
            defer { store.calls.removeAll { $0.1.endNs <= draw } }
            return store.calls.compactMap { owner, call -> Call? in
                guard call.endNs > start, call.endNs <= draw else { return nil }
                var item = call
                item.own = owner == id
                return item
            }.sorted { $0.endNs < $1.endNs }
        }
    }
}
#endif
