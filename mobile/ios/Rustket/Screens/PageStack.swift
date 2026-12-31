import RustketKit
import SwiftUI

/// A stack whose pages are those of `path`. Other pages can be lost while something else moves: UIKit of iOS 26 refuses
/// them while an alert comes or a search field opens ("the navigation stack will not be updated"), both systems lose them
/// under a finger that goes back, and iOS 27 in other movements too. SwiftUI does not ask again: the page of a tapped room
/// would not come, and that of a room that was left would stay. So SwiftUI hears of other pages only when they are taken,
/// and is asked again here where they were refused all the same.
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
                set: { if pages.isWay(from: path, to: $0) { path = $0 } })
        ) {
            root.background { finder(of: nil) }
                .navigationDestination(for: Place.self) { place in
                    page(place).background { finder(of: place) }
                }
        }
        .task(id: path) { await pages.follow(path) }
    }

    private func finder(of place: Place?) -> some View {
        StackFinder(place: place) { pages.finders.add($0) }.accessibilityHidden(true)
    }
}

/// Whether UIKit shows the pages that SwiftUI was told of.
@MainActor
@Observable
private final class Pages<Place: Hashable & Sendable> {
    /// For the moment in which SwiftUI goes back to those before, so that the new ones are news once more.
    private var old: [Place]?
    /// Grows when SwiftUI is to ask for the path again.
    private var turn = 0

    /// In the root and in each page: a stack that began with a page draws its root only on the way back to it.
    @ObservationIgnored let finders = NSHashTable<Finder<Place>>.weakObjects()
    /// The last ones that came.
    @ObservationIgnored private var shown: [Place]
    /// The app's own.
    @ObservationIgnored private var wanted: [Place]
    /// What SwiftUI heard of last, and before that.
    @ObservationIgnored private var heard: [Place]
    @ObservationIgnored private var before: [Place]

    /// The stack begins with these.
    init(_ first: [Place]) {
        shown = first
        wanted = first
        heard = first
        before = first
    }

    private var stack: UINavigationController? { finders.allObjects.lazy.compactMap(\.navigationController).first }

    /// What SwiftUI hears of. Asked to go back after a refusal it makes the old page anew: an empty one would come for
    /// a moment. So it does not hear of the new ones too early; and what it has heard is not taken back, whatever moves
    /// when it asks again.
    func told(_ path: [Place]) -> [Place] {
        _ = turn
        wanted = path
        if let old {
            heard = old
        } else if heard != path, !isRefused(path) {
            (before, heard) = (heard, path)
        }
        return heard
    }

    /// Whether what SwiftUI tells is a way that a person has gone, and not the old pages while the new ones have not
    /// come: it tells them when they are asked for here, and when UIKit refuses a page of a stack that has just begun.
    func isWay(from path: [Place], to told: [Place]) -> Bool {
        guard old == nil else { return false }
        guard shown != path, let stack else { return true }
        let count = stack.viewControllers.count
        if count == path.count + 1 { return true }
        // One in the place of another asks nothing of UIKit, so nothing was refused: a page has gone since.
        return heard == path && before == shown && shown.count == path.count && count == told.count + 1
    }

    /// On iOS 26 by the rule of UIKit, for an alert and for the search field, not for a sheet; and under a finger. On
    /// iOS 27 in every movement but one.
    private func isRefused(_ path: [Place]) -> Bool {
        // A way that a person has gone is in the stack before SwiftUI tells of it.
        guard shown != path, let stack, stack.viewControllers.count != path.count + 1,
            let moves = stack.transitionCoordinator
        else { return false }
        // A finger has a page half-way back, and SwiftUI has not told of it.
        let isAhead = stack.viewControllers.count != shown.count + 1
        if #available(iOS 27, *) { return isAhead || !Self.isOnlyTheListComing(stack, moves) }
        if isAhead, moves.initiallyInteractive { return true }
        return [.custom, .currentContext, .overCurrentContext].contains(moves.presentationStyle)
    }

    /// The list slides in, and nothing else moves: a room that is tapped now comes at once.
    private static func isOnlyTheListComing(
        _ stack: UINavigationController, _ moves: any UIViewControllerTransitionCoordinator
    ) -> Bool {
        stack.viewControllers.count == 1 && moves.presentationStyle == .none && !isCovering(stack)
    }

    func follow(_ path: [Place]) async {
        old = nil
        wanted = path
        do {
            // While a question goes SwiftUI can begin no new task for a new path: then this one goes on with it.
            repeat { try await bring(wanted) } while shown != wanted
        } catch {
            // Another path has come.
        }
    }

    private func bring(_ path: [Place]) async throws {
        if heard != path {
            while isRefused(path) { try await Task.sleep(for: .milliseconds(15)) }
            turn += 1
        }
        // On a slow phone SwiftUI can miss the moment, or UIKit refuse once more: until they are there.
        var pause = 50
        while try await !haveCome(path), path == wanted {
            old = before
            try await Task.sleep(for: .milliseconds(pause))
            old = nil
            pause = min(2 * pause, 400)
        }
    }

    /// False: nothing moves any more, and they are not there. One in the place of another needs nothing of UIKit:
    /// SwiftUI draws it into the page that is there, but can lose it while a question goes.
    private func haveCome(_ path: [Place]) async throws -> Bool {
        var quiet = 0
        while quiet < 10 {
            let isMoving = stack.map(Self.isMoving) == true
            if stack?.viewControllers.count == path.count + 1, isDrawn(path.last) {
                shown = path
                // Until it is quiet, those of which SwiftUI heard before can still come over them.
                if !isMoving { return true }
            }
            quiet = isMoving ? 0 : quiet + 1
            try await Task.sleep(for: .milliseconds(30))
        }
        guard stack == nil else { return false }
        // They came before anything was drawn.
        shown = path
        return true
    }

    /// Whether the page on top is this one. It may not be drawn at all yet: then nothing speaks against it.
    private func isDrawn(_ place: Place?) -> Bool {
        guard let top = stack?.topViewController?.viewIfLoaded else { return true }
        let finder = finders.allObjects.first { $0.viewIfLoaded?.isDescendant(of: top) == true }
        return finder.map { $0.place == place } ?? true
    }

    private static func isMoving(_ stack: UINavigationController) -> Bool {
        stack.transitionCoordinator != nil || isCovering(stack)
    }

    /// Something comes over the page, or goes.
    private static func isCovering(_ stack: UINavigationController) -> Bool {
        let over = stack.topViewController?.presentedViewController
        return over?.isBeingPresented == true || over?.isBeingDismissed == true
    }
}

/// Knows for which place its page is drawn; nil: it is in the root.
private final class Finder<Place>: UIViewController {
    var place: Place?
}

private struct StackFinder<Place>: UIViewControllerRepresentable {
    let place: Place?
    let found: (Finder<Place>) -> Void

    func makeUIViewController(context: Context) -> Finder<Place> {
        let controller = Finder<Place>()
        controller.view.isUserInteractionEnabled = false
        controller.place = place
        found(controller)
        return controller
    }

    func updateUIViewController(_ controller: Finder<Place>, context: Context) { controller.place = place }
}
