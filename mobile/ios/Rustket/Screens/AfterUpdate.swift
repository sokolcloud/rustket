import UIKit

/// What SwiftUI hands to a page is shown by the page's next layout: just after SwiftUI's update, and in the same frame.
/// Within the update the page must not lay itself out: UIKit then lays out what else is new in the window, and a title
/// of SwiftUI in the bar, asked for its size in the middle of its own update, goes round in a circle.
@MainActor
final class AfterUpdate {
    private var show: (@MainActor () -> Void)?

    /// The newest counts. A page without a window has no layout to wait for, and no bar.
    func show(in page: UIViewController, _ show: @escaping @MainActor () -> Void) {
        guard let view = page.viewIfLoaded, view.window != nil else {
            self.show = nil
            return show()
        }
        self.show = show
        view.setNeedsLayout()
    }

    /// The page is about to be laid out.
    func now() {
        let show = show
        self.show = nil
        show?()
    }

    /// The page goes.
    func drop() { show = nil }
}
