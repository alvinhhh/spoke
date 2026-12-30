#if os(iOS)
import SwiftUI
import UIKit

/// Keep the inbox and its scroll position alive between reads. UIKit owns
/// the back button and interactive transition, including a cancelled swipe.
struct MailStack: UIViewControllerRepresentable {
    let model: Workspace
    let split: Bool
    let reading: Bool

    func makeUIViewController(context: Context) -> MailNavigation {
        MailNavigation(model: model)
    }

    func updateUIViewController(_ controller: MailNavigation, context: Context) {
        controller.setSplit(split)
        controller.setReading(reading)
    }
}

final class MailNavigation: UINavigationController, UINavigationControllerDelegate {
    private let model: Workspace
    private let inbox: UIHostingController<InboxRoot>
    private let reader: UIViewController
    private var leaving: (key: MailKey, request: UInt64)?
    private var transition: UInt64 = 0
    private var completed: UInt64 = 0
    private var navigating = false
    private var changingStack = false

    init(model: Workspace) {
        self.model = model
        inbox = UIHostingController(rootView: InboxRoot(model: model, split: false))
        reader = UIHostingController(rootView: CompactReader().environment(model)
            .defaultAppStorage(model.preferences).tint(ComposerStyle.accent))
        super.init(nibName: nil, bundle: nil)
        inbox.navigationItem.backButtonDisplayMode = .minimal
        reader.navigationItem.rightBarButtonItem = UIBarButtonItem(customView:
            UIHostingConfiguration {
                CompactReaderControls().environment(model).defaultAppStorage(model.preferences)
            }.margins(.all, 0).makeContentView()
        )
        navigationBar.tintColor = .label
        setNavigationBarHidden(true, animated: false)
        setViewControllers([inbox], animated: false)
        delegate = self
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    // A size change should not dispose of the scroll or search state.
    func setSplit(_ split: Bool) {
        if inbox.rootView.split != split {
            inbox.rootView = InboxRoot(model: model, split: split)
        }
    }

    func setReading(_ reading: Bool) {
        guard !navigating, (topViewController === reader) != reading else { return }
        changingStack = true
        defer { changingStack = false }
        if reading {
            #if SPOKE_BENCHMARK
            let key = model.selection
            let started = BenchmarkTiming.now
            #endif
            pushViewController(reader, animated: false)
            #if SPOKE_BENCHMARK
            InboxBenchmark.shared.pushed(key, from: started)
            #endif
        } else {
            popToRootViewController(animated: false)
        }
    }

    func navigationController(_ controller: UINavigationController,
                              willShow screen: UIViewController, animated: Bool) {
        transition &+= 1
        let current = transition
        navigating = animated
        leaving = nil
        if screen === inbox, !changingStack, model.mobileThread, let key = model.selection {
            leaving = (key, model.readerRequest)
        }
        setNavigationBarHidden(screen === inbox, animated: animated)
        if animated {
            // A cancelled interactive pop may omit didShow. Whichever
            // callback arrives first reconciles this transition once.
            controller.transitionCoordinator?.animate(alongsideTransition: nil) { [weak self] context in
                self?.finish(current, cancelled: context.isCancelled)
            }
        }
    }

    func navigationController(_ controller: UINavigationController,
                              didShow screen: UIViewController, animated: Bool) {
        guard screen === controller.topViewController else { return }
        finish(transition, cancelled: leaving != nil && screen === reader)
    }

    private func finish(_ current: UInt64, cancelled: Bool) {
        guard current == transition, completed != current else { return }
        completed = current
        let wasNavigating = navigating
        navigating = false
        let atInbox = !cancelled && topViewController === inbox
        if isNavigationBarHidden != atInbox {
            setNavigationBarHidden(atInbox, animated: false)
        }
        if atInbox, let leaving, leaving.key == model.selection,
           leaving.request == model.readerRequest, model.mobileThread {
            model.leaveReader()
        }
        leaving = nil
        if wasNavigating {
            // A new tap, sync or size change may have arrived during the swipe.
            Task { @MainActor [weak self] in
                guard let self, current == transition else { return }
                setReading(!inbox.rootView.split && model.mobileThread)
            }
        }
    }
}

private struct InboxRoot: View {
    let model: Workspace
    let split: Bool
    var body: some View {
        MailList(showsReadingPane: split).environment(model)
            .defaultAppStorage(model.preferences).tint(ComposerStyle.accent)
    }
}

private struct CompactReader: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        if model.mobileThread {
            ReadingPane().id(model.selection)
        }
    }
}

private struct CompactReaderControls: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        Group {
            if model.mobileThread, let row = model.selectedRow {
                ReaderControls(row: row)
            }
        }
        .frame(width: 94, height: 44)
    }
}
#endif
