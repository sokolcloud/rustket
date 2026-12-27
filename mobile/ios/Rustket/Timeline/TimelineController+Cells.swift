import RustketKit
import SwiftUI
import UIKit

/// The list and what stands in its cells.
extension TimelineController {
    func cell(_ id: String) -> TimelineCell? {
        layout.table.index(of: id).flatMap { list.cellForItem(at: IndexPath(item: $0, section: 0)) as? TimelineCell }
    }

    func makeList() -> UICollectionView {
        let list = UICollectionView(frame: .zero, collectionViewLayout: layout)
        list.delegate = self
        list.alwaysBounceVertical = true
        list.allowsSelection = false
        list.backgroundColor = .systemBackground
        list.accessibilityIdentifier = "timeline"
        let cell = UICollectionView.CellRegistration<TimelineCell, TimelineKey> { [weak self] cell, _, key in
            self?.draw(key.id, in: cell)
        }
        source = UICollectionViewDiffableDataSource(collectionView: list) { list, path, key in
            list.dequeueConfiguredReusableCell(using: cell, for: path, item: key)
        }
        return list
    }

    func draw(_ id: String, in cell: TimelineCell) {
        cellsDrawn += 1
        cell.light(id == lit)
        if id == Self.endId, let first = end?.first { return cell.show(RoomEndLine(end: first), texts: drawing.texts) }
        if id == Self.noteId, let note = end?.more { return cell.show(RoomNoteLine(note: note), texts: drawing.texts) }
        cell.show(layout.table.index(of: id).map { layout.table.lines[$0] }, shown?.item(id), drawing)
    }
}
