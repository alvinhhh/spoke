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
    private var trace: DisplayTrace?
    #if os(macOS)
    private var observers = [CFRunLoopObserver]()
    private var waitingSince: UInt64?
    private var cpuStart: UInt64?
    #endif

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
        let creation = BenchmarkTiming.now
        let display = displayLink(target: self, selector: #selector(displayed))
        #else
        // UIKit often pre-renders a row before attaching it or while its
        // ancestors are still fading in. A visible cell need not draw again.
        let creation = BenchmarkTiming.now
        let display = CADisplayLink(target: self, selector: #selector(displayed))
        #endif
        drawn = DispatchTime.now().uptimeNanoseconds
        BenchmarkTiming.signpost("Marker draw", serial)
        link = display
        display.add(to: .main, forMode: .common)
        trace = DisplayTrace(creationNs: creation, registeredNs: BenchmarkTiming.now)
        #if os(macOS)
        // Observe the edges of the wait without posting work that wakes the loop.
        // Reading the thread clock separately distinguishes CPU use from wall time.
        cpuStart = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)
        for (phase, order) in [(CFRunLoopActivity.beforeWaiting, Int.max), (.afterWaiting, Int.min)] {
            let observer = CFRunLoopObserverCreateWithHandler(nil, phase.rawValue, true, order) {
                [weak self] _, activity in
                MainActor.assumeIsolated { self?.observe(activity, at: BenchmarkTiming.now) }
            }
            if let observer {
                observers.append(observer)
                CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
            }
        }
        if observers.count == 2 { trace?.runLoop = .init() }
        #endif
    }

    #if os(macOS)
    private func observe(_ phase: CFRunLoopActivity, at now: UInt64) {
        guard cpuStart != nil else { return }
        if phase == .beforeWaiting, trace?.beforeWaitNs == nil { trace?.beforeWaitNs = now }
        if phase == .beforeWaiting {
            waitingSince = now
        } else if let start = waitingSince {
            trace?.runLoop?.waitNs += now - start
            trace?.runLoop?.wakeCount += 1
            waitingSince = nil
        }
    }
    #endif

    #if os(iOS)
    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil {
            stop()
        } else if serial >= 0, link == nil {
            setNeedsDisplay()
        }
    }

    private func visibleInWindow() -> Bool {
        guard let window, window.isKeyWindow, !window.isHidden,
              let paint = layer.presentation(), let screen = window.layer.presentation() else { return false }
        let area = paint.convert(paint.bounds, to: screen)
        guard !area.isEmpty, screen.bounds.intersects(area) else { return false }
        var opacity: Float = 1
        var region = screen.bounds.intersection(area)
        var ancestor: CALayer? = paint
        while let current = ancestor {
            opacity *= current.opacity
            if current.isHidden || opacity <= 0.01 { return false }
            if current.masksToBounds {
                region = region.intersection(current.convert(current.bounds, to: screen))
                if region.isEmpty { return false }
            }
            if current === screen { return true }
            ancestor = current.superlayer
        }
        return false
    }
    #endif

    @objc private func displayed(_ display: CADisplayLink) {
        guard display === link, window != nil else { return }
        #if os(iOS)
        if trace?.firstCheckNs == nil { trace?.firstCheckNs = BenchmarkTiming.now }
        guard visibleInWindow() else {
            trace?.hiddenCallbacks += 1
            return
        }
        #endif
        let callback = BenchmarkTiming.now
        #if os(macOS)
        // Freeze at the first callback, including one that missed its deadline.
        if let start = cpuStart {
            let end = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)
            if end >= start { trace?.runLoop?.cpuNs = end - start }
            cpuStart = nil
        }
        #endif
        let target = display.targetTimestamp
        let period = target - display.timestamp
        guard target.isFinite, target > 0, period > 0, period < 1 else {
            trace?.rejected.append(.init(callbackNs: callback, predictedNs: nil))
            return
        }
        let predicted = UInt64((target * 1e9).rounded(.up))
        #if targetEnvironment(simulator)
        // The simulated display can deliver every callback just after its
        // deadline. Use the later observation, never a time in the past.
        let visible = max(callback, predicted)
        #else
        guard predicted > callback else {
            trace?.rejected.append(.init(callbackNs: callback, predictedNs: predicted))
            return
        }
        let visible = predicted
        #endif
        let frame = BenchmarkFrame(draw: drawn, callback: callback, target: visible,
                                   refresh: UInt64((period * 1e9).rounded()), predicted: predicted, trace: trace)
        BenchmarkTiming.signpost("Display callback", serial)
        stop()
        InboxBenchmark.shared.displayed(serial, frame: frame)
    }

    func stop() {
        link?.invalidate()
        link = nil
        trace = nil
        #if os(macOS)
        observers.forEach { CFRunLoopObserverInvalidate($0) }
        observers.removeAll(keepingCapacity: true)
        waitingSince = nil
        cpuStart = nil
        #endif
    }
}

struct DisplayTrace: Encodable {
    struct Loop: Encodable {
        var waitNs: UInt64 = 0
        var wakeCount = 0
        var cpuNs: UInt64?
    }
    struct Rejected: Encodable {
        let callbackNs: UInt64
        let predictedNs: UInt64?
    }
    let creationNs, registeredNs: UInt64
    var firstCheckNs: UInt64?
    var hiddenCallbacks = 0
    var beforeWaitNs: UInt64?
    var runLoop: Loop?
    var rejected = [Rejected]()
}

struct BenchmarkFrame {
    let draw, callback, target, refresh, predicted: UInt64
    let trace: DisplayTrace?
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
