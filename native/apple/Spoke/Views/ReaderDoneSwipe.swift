#if os(iOS)
import SwiftUI
import UIKit

/// Positive motion reveals the left side of the reader. Lock that choice
/// once, but always use the actual distance at release, never momentum.
struct ReaderSwipeMotion {
    let sign: CGFloat
    let threshold: CGFloat

    init?(start: CGFloat, width: CGFloat, translation: CGPoint, elapsed: TimeInterval,
          leading: SwipeCommand, trailing: SwipeCommand, rtl: Bool) {
        guard start > 32, start < width - 32, elapsed < 0.35,
              abs(translation.x) > 2 * abs(translation.y) else { return nil }
        let rightward = translation.x > 0
        guard (rightward != rtl ? leading : trailing) == .archive else { return nil }
        sign = rightward ? 1 : -1
        threshold = min(144, max(88, width * 0.3))
    }

    func progress(_ translation: CGPoint) -> CGFloat {
        let travel = sign * translation.x
        guard travel > 2 * abs(translation.y), abs(translation.y) < threshold * 0.5 else { return 0 }
        return min(1, travel / threshold)
    }
}

/// The probe lives inside the conversation scroll view, including in split
/// layout. Observe that scroll view without covering text or replacing its pan.
struct ReaderDoneSwipe: UIViewRepresentable {
    let actions: ReaderActions
    @AppStorage("leadingAction") private var leading = SwipeCommand.read
    @AppStorage("trailingAction") private var trailing = SwipeCommand.archive
    @Environment(\.layoutDirection) private var direction

    init(actions: ReaderActions) { self.actions = actions }

    func makeUIView(context: Context) -> Probe { Probe() }

    func updateUIView(_ view: Probe, context: Context) {
        view.actions = actions
        if view.leading != leading || view.trailing != trailing || view.rtl != (direction == .rightToLeft) {
            // A settings change during a gesture invalidates the original edge.
            view.pan.isEnabled = false
            view.reset()
        }
        view.leading = leading
        view.trailing = trailing
        view.rtl = direction == .rightToLeft
        view.pan.isEnabled = leading == .archive || trailing == .archive
    }

    static func dismantleUIView(_ view: Probe, coordinator: ()) { view.detach() }

    final class Probe: UIView, UIGestureRecognizerDelegate {
        var actions: ReaderActions?
        var leading = SwipeCommand.read
        var trailing = SwipeCommand.archive
        var rtl = false
        private var start: CGFloat = 0
        private var began: TimeInterval = 0
        private var original: ReaderActions?
        private var motion: ReaderSwipeMotion?
        private var ready = false
        private let feedback = UIImpactFeedbackGenerator(style: .light)
        private let cue: UIView = {
            let icon = UIImageView(image: UIImage(systemName: "checkmark",
                withConfiguration: UIImage.SymbolConfiguration(pointSize: 22, weight: .semibold)))
            icon.tintColor = UIColor(ComposerStyle.accent)
            let label = UILabel()
            label.text = "Done"
            label.font = .preferredFont(forTextStyle: .caption1)
            label.adjustsFontForContentSizeCategory = true
            label.adjustsFontSizeToFitWidth = true
            label.minimumScaleFactor = 0.75
            let content = UIStackView(arrangedSubviews: [icon, label])
            content.axis = .vertical
            content.alignment = .center
            content.spacing = 4
            content.translatesAutoresizingMaskIntoConstraints = false
            let strip = UIView()
            strip.backgroundColor = .secondarySystemBackground
            strip.isUserInteractionEnabled = false
            strip.accessibilityElementsHidden = true
            strip.addSubview(content)
            NSLayoutConstraint.activate([
                content.centerXAnchor.constraint(equalTo: strip.centerXAnchor),
                content.centerYAnchor.constraint(equalTo: strip.centerYAnchor),
                content.widthAnchor.constraint(lessThanOrEqualTo: strip.widthAnchor, constant: -12)
            ])
            return strip
        }()
        lazy var pan: UIPanGestureRecognizer = {
            let pan = UIPanGestureRecognizer(target: self, action: #selector(drag))
            pan.maximumNumberOfTouches = 1
            pan.delegate = self
            pan.cancelsTouchesInView = false
            return pan
        }()

        override func didMoveToWindow() {
            super.didMoveToWindow()
            detach()
            guard window != nil else { return }
            isUserInteractionEnabled = false
            var parent = superview
            while let current = parent, !(current is UIScrollView) { parent = current.superview }
            (parent as? UIScrollView)?.addGestureRecognizer(pan)
        }

        func detach() {
            pan.view?.removeGestureRecognizer(pan)
            reset()
        }

        func reset() {
            cue.removeFromSuperview()
            ready = false
            original = nil
            motion = nil
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            // Let the recognizer see a second finger so its one-touch limit
            // cancels the swipe instead of finishing it during a pinch.
            if pan.numberOfTouches > 0 { return true }
            guard let scroll = pan.view as? UIScrollView, !scroll.isDecelerating,
                  let actions, actions.canMarkDone else { return false }
            var hit = touch.view
            while let view = hit, view !== scroll {
                if view is UIControl || ((view as? UITextView)?.selectedRange.length ?? 0) > 0 ||
                    (view as? LetterWebView)?.hasSelection == true { return false }
                if let nested = view as? UIScrollView, nested.isScrollEnabled,
                   nested.contentSize.width > nested.bounds.width { return false }
                hit = view.superview
            }
            original = actions
            start = touch.location(in: scroll).x - scroll.bounds.minX
            began = touch.timestamp
            return true
        }

        override func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard let scroll = pan.view, original?.canMarkDone == true else { return false }
            let translation = pan.translation(in: scroll)
            motion = ReaderSwipeMotion(start: start, width: scroll.bounds.width,
                                       translation: translation == .zero ? pan.velocity(in: scroll) : translation,
                                       elapsed: ProcessInfo.processInfo.systemUptime - began,
                                       leading: leading, trailing: trailing, rtl: rtl)
            return motion != nil
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer,
                               shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
            other === (pan.view as? UIScrollView)?.panGestureRecognizer
        }

        @objc private func drag() {
            guard let scroll = pan.view, let motion, let original else { return }
            let translation = pan.translation(in: scroll)
            if pan.state == .began && translation == .zero { return }
            let progress = motion.progress(translation)
            if pan.state == .began || pan.state == .changed {
                guard progress > 0, original.canMarkDone else {
                    reset()
                    return
                }
                if cue.superview == nil {
                    feedback.prepare()
                    scroll.addSubview(cue)
                }
                let width = min(96, motion.threshold)
                let x = motion.sign > 0 ? scroll.bounds.minX - width * (1 - progress)
                                       : scroll.bounds.maxX - width * progress
                cue.frame = CGRect(x: x, y: scroll.bounds.minY, width: width, height: scroll.bounds.height)
                cue.alpha = 0.45 + 0.55 * progress
                if progress == 1 && !ready {
                    ready = true
                    feedback.impactOccurred()
                } else if progress < 0.85 { ready = false }
                return
            }
            reset()
            if pan.state == .ended, progress == 1 { original.run(.archive) }
        }
    }
}
#endif
