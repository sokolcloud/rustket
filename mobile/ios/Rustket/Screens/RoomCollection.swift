import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// The list of the rooms.
struct RoomCollection: UIViewControllerRepresentable, Unprinted {
    let head: [HeadLine]
    let items: [RoomItem]
    let drawing: RowDrawing
    /// How much of the list's upper end lies under the strip.
    let covered: CGFloat
    /// How much of its lower end lies under a short message.
    var coveredBelow: CGFloat = 0
    let texts: Texts
    var avatars: AvatarSource?
    let rooms: RoomListModel
    let retry: @MainActor () -> Void
    var keys = KeysActs()
    /// A tap on a line. It decides itself whether the list is in front.
    let act: @MainActor (RoomItem) -> Void

    func makeUIViewController(context: Context) -> RoomCollectionController { RoomCollectionController(self) }

    func updateUIViewController(_ controller: RoomCollectionController, context: Context) {
        controller.update.show(in: controller) { [weak controller] in controller?.show(self) }
    }

    static func dismantleUIViewController(_ controller: RoomCollectionController, coordinator: ()) {
        controller.update.drop()
        controller.letGo()
    }
}

enum RoomCollectionLine: PlacedLine {
    case head(HeadLine)
    case item(RoomItem)

    var id: String {
        switch self {
        case .head(.strip): "h:strip"
        case .head(.encryption): "h:encryption"
        case .head(.secrets): "h:secrets"
        case .item(let item): item.id
        }
    }

    var takesTap: Bool { if case .item = self { true } else { false } }

    fileprivate var isRoom: Bool { if case .item(.room) = self { true } else { false } }
}

extension RoomCollection {
    fileprivate var lines: [RoomCollectionLine] {
        head.map(RoomCollectionLine.head) + items.map(RoomCollectionLine.item)
    }

    fileprivate var insets: UIEdgeInsets { UIEdgeInsets(top: covered, left: 0, bottom: coveredBelow, right: 0) }
}

final class RoomCollectionController: PlacedListController<RoomCollectionLine> {
    private var shown: RoomCollection

    init(_ shown: RoomCollection) {
        self.shown = shown
        super.init(shown.lines, covered: shown.insets, identifier: "rooms.list")
    }

    func show(_ next: RoomCollection) {
        let redrawn = next.drawing != shown.drawing
        shown = next
        show(next.lines, covered: next.insets, redrawn: redrawn)
    }

    override func letGo() {
        super.letGo()
        shown.rooms.letGo()
    }

    override func touches(_ down: Bool) { shown.rooms.touch(down) }

    override func scrolls(_ moving: Bool) { shown.rooms.scroll(moving) }

    /// It decides itself whether nothing covers the list.
    override func tapped(_ line: RoomCollectionLine) { if case .item(let item) = line { shown.act(item) } }

    override func hasSeparator(above: RoomCollectionLine, below: RoomCollectionLine) -> Bool {
        above.isRoom && below.isRoom
    }

    override func draw(_ line: RoomCollectionLine, in cell: UICollectionViewCell) {
        let shown = shown
        cell.contentConfiguration = UIHostingConfiguration {
            Group {
                switch line {
                case .head(let head):
                    HeadLineView(
                        line: head, retry: { [weak self] in self?.shown.retry() },
                        keys: KeysActs(
                            open: { [weak self] in self?.shown.keys.open() },
                            retry: { [weak self] in self?.shown.keys.retry() },
                            later: { [weak self] in self?.shown.keys.later() }))
                case .item(let item):
                    RoomLine(item: item, drawing: shown.drawing) { [weak self] in self?.act(line.id) }
                }
            }
            .environment(\.texts, shown.texts)
            .environment(\.avatars, shown.avatars)
        }
        .margins(.all, 0)
        // From iOS 26 on a cell of a list has a least height of UIKit's own.
        .minSize(width: 0, height: 0)
    }
}
