import RustketKit
import SwiftUI

/// A stack whose pages are those of `path`. While something else moves, such as an alert that comes or a search field
/// that opens, UIKit of iOS 26 can refuse other pages ("the navigation stack will not be updated"), and SwiftUI does
/// not ask again: the page of a tapped room would not come, and that of a room that was left would stay. So SwiftUI
/// hears of other pages only when UIKit takes them, and is asked again here where they were refused all the same.
struct PageStack<Place: Hashable & Sendable, Root: View, Page: View>: View {
    @Binding var path: [Place]
    let root: Root
    let page: (Place) -> Page

    @State private var pages: Pages<Place>

    init(path: Binding<[Place]>, @ViewBuilder root: () -> Root, @ViewBuilder page: @escaping (Place) -> Page) {
        _path = path
        self.root = root()
        self.page = page
        _pages = State(initialValue: Pages(path.wrappedValue))
    }

    var body: some View {
        NavigationStack(
            path: Binding(
                get: { pages.told(path) },
                set: { if pages.isWay(from: path) { path = $0 } })
        ) {
            root.background { finder }
                .navigationDestination(for: Place.self) { page($0).background { finder } }
        }
        .task(id: path) { await pages.follow(path) }
    }

    private var finder: some View { StackFinder { pages.finders.add($0) }.accessibilityHidden(true) }
}

/// Whether UIKit shows the pages that SwiftUI was told of.
@MainActor
@Observable
private final class Pages<Place: Hashable & Sendable> {
    /// For the moment in which SwiftUI goes back to them, so that the new ones are news once more.
    private var old: [Place]?
    /// Grows when SwiftUI is to ask for the path again.
    private var turn = 0

    /// In the root and in each page: a stack that began with a page draws its root only on the way back to it.
    @ObservationIgnored let finders = NSHashTable<UIViewController>.weakObjects()
    /// The last ones that came.
    @ObservationIgnored private var shown: [Place]

    /// The stack begins with these.
    init(_ first: [Place]) { shown = first }

    private var stack: UINavigationController? { finders.allObjects.lazy.compactMap(\.navigationController).first }

    /// What SwiftUI hears of. Asked to go back after a refusal it makes the old page anew: an empty one would come for
    /// a moment. So it does not hear of the new ones too early.
    func told(_ path: [Place]) -> [Place] {
        _ = turn
        return old ?? (isRefused(path) ? shown : path)
    }

    /// Whether what SwiftUI tells is a way that a person has gone, and not the old pages while the new ones have not
    /// come: it tells them when they are asked for here, and when UIKit refuses a page of a stack that has just begun.
    func isWay(from path: [Place]) -> Bool {
        guard old == nil else { return false }
        guard shown != path, let stack else { return true }
        return stack.viewControllers.count == path.count + 1
    }

    /// By the rule of UIKit on iOS 26, for an alert and for the search field, not for a sheet. iOS 27 waits by itself.
    /// A way that a person has gone is in the stack before SwiftUI tells of it.
    private func isRefused(_ path: [Place]) -> Bool {
        if #available(iOS 27, *) { return false }
        guard shown != path, let stack, stack.viewControllers.count != path.count + 1 else { return false }
        return [.custom, .currentContext, .overCurrentContext].contains(stack.transitionCoordinator?.presentationStyle)
    }

    func follow(_ path: [Place]) async {
        old = nil
        do {
            if isRefused(path) {
                while isRefused(path) { try await Task.sleep(for: .milliseconds(15)) }
                turn += 1
            }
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
            if stack?.viewControllers.count == path.count + 1 {
                shown = path
                return true
            }
            quiet = stack.map(Self.isMoving) == true ? 0 : quiet + 1
            try await Task.sleep(for: .milliseconds(30))
        }
        guard stack == nil else { return false }
        // They came before anything was drawn.
        shown = path
        return true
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
