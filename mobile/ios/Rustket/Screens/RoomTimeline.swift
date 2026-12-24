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
    let open: @MainActor (URL) -> Void

    func makeUIViewController(context: Context) -> TimelineController {
        let controller = TimelineController(drawing, place: model.place)
        controller.topShown = { [weak model] in model?.topReached($0) }
        controller.leaves = { [weak model] in model?.keep($0, epoch: $1) }
        drawing.acts.loadOlder = { [weak model] in model?.loadOlder() }
        drawing.acts.show = { [weak model] in model?.showAnyway($0) }
        drawing.acts.uncover = { [weak model] in model?.openSpoilers(of: $0) }
        drawing.acts.open = open
        update(controller)
        return controller
    }

    func updateUIViewController(_ controller: TimelineController, context: Context) { update(controller) }

    private func update(_ controller: TimelineController) {
        controller.isCovered = !isShown
        controller.show(view, drawing, end: end)
        controller.cover(top: top, bottom: bottom)
    }
}
