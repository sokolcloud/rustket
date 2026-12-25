import RustketKit
import SwiftUI

/// A stack whose pages are those of `path`. While something else moves, such as a search field that opens, UIKit
/// of iOS 26 can refuse other pages ("the navigation stack will not be updated"), and SwiftUI does not ask again:
/// the page of a tapped room would not come. So it is asked again here.
struct PageStack<Place: Hashable & Sendable, Root: View>: View {
    @Binding var path: [Place]
    @ViewBuilder let root: Root

    @State private var pages = Pages<Place>()

    var body: some View {
        NavigationStack(
            path: Binding(
                get: { pages.old ?? path },
                set: { if pages.isWay(from: path) { path = $0 } })
        ) {
            root.background { StackFinder { pages.finder = $0 }.accessibilityHidden(true) }
        }
        .task(id: path) { await pages.follow(path) }
    }
}

/// Whether UIKit shows the pages that SwiftUI was told of.
@MainActor
@Observable
private final class Pages<Place: Hashable & Sendable> {
    /// For the moment in which SwiftUI goes back to them, so that the new ones are news once more.
    private(set) var old: [Place]?

    @ObservationIgnored weak var finder: UIViewController?
    /// The last ones that came.
    @ObservationIgnored private var shown: [Place] = []

    /// Whether what SwiftUI tells is a way that a person has gone, and not the old pages while the new ones have not
    /// come: it tells them when they are asked for here, and when UIKit refuses a page of a stack that has just begun.
    func isWay(from path: [Place]) -> Bool {
        guard old == nil else { return false }
        guard shown != path, let stack = finder?.navigationController else { return true }
        return stack.viewControllers.count == path.count + 1
    }

    func follow(_ path: [Place]) async {
        old = nil
        do {
            // On a slow phone SwiftUI can miss the moment, or UIKit refuse once more: until they are there.
            var pause = 50
            while try await !haveCome(path) {
                old = shown
                try await Task.sleep(for: .milliseconds(pause))
                old = nil
                pause = min(2 * pause, 400)
            }
        } catch {
            // Another path has come.
        }
    }

    /// False: nothing moves any more, and they are not there. One in the place of another needs nothing of UIKit:
    /// SwiftUI draws it into the page that is there.
    private func haveCome(_ path: [Place]) async throws -> Bool {
        var quiet = 0
        while quiet < 10 {
            guard let stack = finder?.navigationController else { return true }
            if stack.viewControllers.count == path.count + 1 {
                shown = path
                return true
            }
            quiet = Self.isMoving(stack) ? 0 : quiet + 1
            try await Task.sleep(for: .milliseconds(30))
        }
        return false
    }

    private static func isMoving(_ stack: UINavigationController) -> Bool {
        let over = stack.topViewController?.presentedViewController
        return stack.transitionCoordinator != nil || over?.isBeingPresented == true || over?.isBeingDismissed == true
    }
}

private struct StackFinder: UIViewControllerRepresentable {
    let found: (UIViewController) -> Void

    func makeUIViewController(context: Context) -> UIViewController {
        let controller = UIViewController()
        controller.view.isUserInteractionEnabled = false
        found(controller)
        return controller
    }

    func updateUIViewController(_ controller: UIViewController, context: Context) {}
}
