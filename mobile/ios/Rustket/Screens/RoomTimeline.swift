import RustketKit
import SwiftUI

/// The list of a room's messages on its page.
struct RoomTimeline: UIViewControllerRepresentable, Unprinted {
    /// Another one needs another identity.
    let model: RoomModel
    let view: RustketKit.TimelineView
    let drawing: TimelineDrawing
    /// The list's last line; nil: it stands below the list.
    let end: RoomEnd?
    /// How much of the list lies under other things.
    let top: CGFloat
    let bottom: CGFloat
    /// There is room for it.
    let isShown: Bool
    /// Of the model's reading.
    let target: RustketKit.ScrollTarget?
    /// The line that is lit.
    let lit: String?
    let open: @MainActor (URL) -> Void
    let goToQuoted: @MainActor (_ quoted: String, _ message: String) -> Void

    func makeUIViewController(context: Context) -> TimelineController {
        let controller = TimelineController(drawing, place: model.place)
        controller.witness.reading = model.reading
        controller.topShown = { [weak model] in model?.topReached($0) }
        controller.leaves = { [weak model] in model?.keep($0, epoch: $1) }
        drawing.acts.loadOlder = { [weak model] in model?.loadOlder() }
        drawing.acts.show = { [weak model] in model?.showAnyway($0) }
        drawing.acts.uncover = { [weak model] in model?.openSpoilers(of: $0) }
        drawing.acts.open = open
        drawing.acts.goToQuoted = goToQuoted
        update(controller)
        return controller
    }

    func updateUIViewController(_ controller: TimelineController, context: Context) { update(controller) }

    static func dismantleUIViewController(_ controller: TimelineController, coordinator: ()) {
        controller.witness.goes()
    }

    private func update(_ controller: TimelineController) {
        controller.isCovered = !isShown
        controller.show(view, drawing, end: end)
        controller.cover(top: top, bottom: bottom)
        controller.go(to: target)
        controller.lit = lit
    }
}

/// Tells the reading that a room without messages is open: one that is unread all the same, as a new group is, would
/// stay so for good. Nothing is seen by it.
struct EmptyRoomWitness: UIViewControllerRepresentable, Unprinted {
    let reading: ReadingModel

    final class Page: UIViewController {
        private(set) lazy var witness = TimelineWitness(self) { nil }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            witness.appeared {}
        }

        override func viewWillDisappear(_ animated: Bool) {
            super.viewWillDisappear(animated)
            witness.disappears()
        }
    }

    func makeUIViewController(context: Context) -> Page {
        let page = Page()
        page.witness.reading = reading
        page.view.isUserInteractionEnabled = false
        return page
    }

    func updateUIViewController(_ page: Page, context: Context) {}

    static func dismantleUIViewController(_ page: Page, coordinator: ()) { page.witness.goes() }
}
