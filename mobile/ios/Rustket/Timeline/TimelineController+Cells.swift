import RustketKit
import SwiftUI
import UIKit

/// The list and what stands in its cells.
extension TimelineController {
    func cell(_ id: String) -> TimelineCell? {
        layout.table.index(of: id).flatMap { list.cellForItem(at: IndexPath(item: $0, section: 0)) as? TimelineCell }
    }

    /// Some of it stands in the free part of the list.
    func isInSight(_ id: String) -> Bool {
        guard let cell = cell(id) else { return false }
        let free = list.free(list.adjustedContentInset)
        let place = cell.frame.offsetBy(dx: 0, dy: -list.contentOffset.y)
        return place.maxY > free.lowerBound && place.minY < free.upperBound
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
            row.face(
                startsGroup: line.startsGroup, showsAnyway: line.showsAnyway, showsSpoilers: line.opensSpoilers,
                hasThreadText: line.hasThreadText)
        )
    }

    func makeList() -> UICollectionView {
        let list = UICollectionView(frame: .zero, collectionViewLayout: layout)
        list.delegate = self
        list.alwaysBounceVertical = true
        list.allowsSelection = false
        list.backgroundColor = .systemBackground
        list.accessibilityIdentifier = "timeline"
        list.passesUnderBar()
        let cell = UICollectionView.CellRegistration<TimelineCell, TimelineKey> { [weak self] cell, _, key in
            self?.draw(key.id, in: cell)
        }
        source = UICollectionViewDiffableDataSource(collectionView: list) { list, path, key in
            list.dequeueConfiguredReusableCell(using: cell, for: path, item: key)
        }
        return list
    }

    /// The cell may wait long for its next line, and the pictures of one message can take a hundred megabytes.
    func collectionView(
        _ list: UICollectionView, didEndDisplaying cell: UICollectionViewCell, forItemAt path: IndexPath
    ) {
        guard let cell = cell as? TimelineCell else { return }
        cell.dropPictures { [weak self, weak cell] line in
            if let cell { self?.draw(line, in: cell) }
        }
    }

    /// The list can take a cell back for the same line without asking for it.
    func collectionView(_ list: UICollectionView, willDisplay cell: UICollectionViewCell, forItemAt path: IndexPath) {
        (cell as? TimelineCell)?.fill()
    }

    func draw(_ id: String, in cell: TimelineCell) {
        cellsDrawn += 1
        cell.holds = (id, message(id)?.face.pictures.count ?? 0)
        cell.light(id == lit)
        if id == Self.endId, let first = end?.first {
            return cell.show(RoomEndLine(end: first, unlock: drawing.acts.unlock), texts: drawing.texts)
        }
        if id == Self.noteId, let note = end?.more { return cell.show(RoomNoteLine(note: note), texts: drawing.texts) }
        cell.show(layout.table.index(of: id).map { layout.table.lines[$0] }, shown?.item(id), drawing)
    }
}
