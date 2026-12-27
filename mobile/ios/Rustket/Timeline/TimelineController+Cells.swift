import RustketKit
import SwiftUI
import UIKit

/// The list and what stands in its cells.
extension TimelineController {
    func cell(_ id: String) -> TimelineCell? {
        layout.table.index(of: id).flatMap { list.cellForItem(at: IndexPath(item: $0, section: 0)) as? TimelineCell }
    }

    /// The line under this place of the list.
    func line(at place: CGPoint) -> String? { list.indexPathForItem(at: place).flatMap { line($0.item)?.id } }

    /// The message of a line, and how it is drawn. Nil: the line has gone, or is none of a message.
    func message(_ id: String) -> (row: RowValue, face: RowFace)? {
        guard let line = layout.table.index(of: id).map({ layout.table.lines[$0] }),
            case .message(let row)? = shown?.item(id)
        else { return nil }
        return (
            row,
            row.face(startsGroup: line.startsGroup, showsAnyway: line.showsAnyway, showsSpoilers: line.opensSpoilers)
        )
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
