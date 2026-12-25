#if os(iOS)
import AVFoundation
import SwiftUI

/// Shows the camera and reports the first QR code that is in view on its own.
///
/// The text goes to the caller as it is. Nothing here opens it, looks for a link in it or keeps a
/// picture.
struct CodeScanner: UIViewRepresentable {
    let onCode: @MainActor (String) -> Void
    /// Whether the camera can't be used right now, such as beside another app on an iPad.
    let onInterruption: @MainActor (Bool) -> Void

    static func askForCamera() async -> PhonePairing.Camera {
        guard AVCaptureDevice.default(for: .video) != nil else { return .missing }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: return .allowed
        case .notDetermined: return await AVCaptureDevice.requestAccess(for: .video) ? .allowed : .denied
        default: return .denied
        }
    }

    func makeCoordinator() -> CodeCapture { CodeCapture(onCode: onCode, onInterruption: onInterruption) }

    func makeUIView(context: Context) -> CameraPreview {
        let view = CameraPreview()
        view.layer.masksToBounds = true
        view.preview?.videoGravity = .resizeAspectFill
        view.preview?.session = context.coordinator.session
        context.coordinator.start(in: view)
        return view
    }

    func updateUIView(_ view: CameraPreview, context: Context) {}

    static func dismantleUIView(_ view: CameraPreview, coordinator: CodeCapture) { coordinator.stop() }
}

final class CameraPreview: UIView {
    private var rotation: AVCaptureDevice.RotationCoordinator?
    private var observation: NSKeyValueObservation?

    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    var preview: AVCaptureVideoPreviewLayer? { layer as? AVCaptureVideoPreviewLayer }

    /// Keeps the picture upright, however the device is held.
    func follow(_ camera: AVCaptureDevice) {
        guard let preview else { return }
        let rotation = AVCaptureDevice.RotationCoordinator(device: camera, previewLayer: preview)
        self.rotation = rotation
        observation = rotation.observe(\.videoRotationAngleForHorizonLevelPreview, options: .initial) { [weak self] rotation, _ in
            let angle = rotation.videoRotationAngleForHorizonLevelPreview
            DispatchQueue.main.async {
                guard let connection = self?.preview?.connection, connection.isVideoRotationAngleSupported(angle) else { return }
                connection.videoRotationAngle = angle
            }
        }
    }
}

/// Starting and stopping a camera can block, so both happen on a queue of their own.
final class CodeCapture: NSObject, AVCaptureMetadataOutputObjectsDelegate, @unchecked Sendable {
    let session = AVCaptureSession()
    private let queue = DispatchQueue(label: "org.spoke.scanner", qos: .userInitiated)
    private let onCode: @MainActor (String) -> Void
    private let onInterruption: @MainActor (Bool) -> Void
    /// Only used on `queue`.
    private var isDone = false
    private var observers = [NSObjectProtocol]()

    init(onCode: @escaping @MainActor (String) -> Void, onInterruption: @escaping @MainActor (Bool) -> Void) {
        self.onCode = onCode
        self.onInterruption = onInterruption
    }

    @MainActor
    func start(in view: CameraPreview) {
        let signals: [(Notification.Name, Bool)] = [
            (AVCaptureSession.wasInterruptedNotification, true), (AVCaptureSession.runtimeErrorNotification, true),
            (AVCaptureSession.interruptionEndedNotification, false),
        ]
        observers = signals.map { name, isInterrupted in
            NotificationCenter.default.addObserver(forName: name, object: session, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.onInterruption(isInterrupted) }
            }
        }
        queue.async { [self] in
            guard !isDone else { return }
            guard let camera = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: camera) else {
                return tell { $0.onInterruption(true) }
            }
            let output = AVCaptureMetadataOutput()
            session.beginConfiguration()
            let fits = session.canAddInput(input) && session.canAddOutput(output)
            if fits {
                session.addInput(input)
                session.addOutput(output)
                output.setMetadataObjectsDelegate(self, queue: queue)
            }
            session.commitConfiguration()
            guard fits, output.availableMetadataObjectTypes.contains(.qr) else { return tell { $0.onInterruption(true) } }
            output.metadataObjectTypes = [.qr]
            DispatchQueue.main.async { [weak view] in view?.follow(camera) }
            session.startRunning()
        }
    }

    @MainActor
    func stop() {
        observers.forEach(NotificationCenter.default.removeObserver)
        observers = []
        queue.async { [self] in finish() }
    }

    func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
        let codes = objects.compactMap { ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue }
        // With several codes in view, nobody can tell which one was meant.
        guard !isDone, objects.count == 1, let text = codes.first else { return }
        finish()
        tell { $0.onCode(text) }
    }

    private func finish() {
        isDone = true
        if session.isRunning { session.stopRunning() }
    }

    private func tell(_ action: @escaping @MainActor (CodeCapture) -> Void) {
        DispatchQueue.main.async { MainActor.assumeIsolated { action(self) } }
    }
}
#endif
