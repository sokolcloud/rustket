import RustketKit
import UIKit

/// The menu that a long press anywhere on a message opens: one interaction for the whole list. It holds the line's id
/// and never its place, which moves when a page comes from above or a message at the end.
@MainActor
final class RowMenu: NSObject, UIContextMenuInteractionDelegate {
    struct Entry: Unprinted {
        let kind: RowAction.Kind
        let title: String

        var symbol: String {
            switch kind {
            case .quote: "text.quote"
            case .copy: "doc.on.doc"
            default: "selection.pin.in.out"
            }
        }
    }

    /// One opening of the menu. The system hands it back with each question about it, and may print it.
    final class Opening: NSObject, NSCopying {
        let line: String
        /// The message's own.
        let id: String
        /// When it was sent: its row can be gone when something is chosen.
        let atMs: Int64
        let entries: [Entry]

        init(_ line: String, _ id: String, _ atMs: Int64, _ entries: [Entry]) {
            (self.line, self.id, self.atMs, self.entries) = (line, id, atMs, entries)
        }

        func copy(with zone: NSZone? = nil) -> Any { self }
        override var description: String { "row" }
        override var debugDescription: String { "row" }
    }

    private weak var list: TimelineController?
    private lazy var interaction = UIContextMenuInteraction(delegate: self)
    /// Of the menu that is open, until its end is told.
    private var open: Opening?

    #if DEBUG
        /// For a test: the system is told to close the menu.
        var closing: () -> Void = {}
    #endif

    init(_ list: TimelineController) {
        self.list = list
        super.init()
        list.list.addInteraction(interaction)
    }

    /// Before the list is taken away: by itself an open menu stays, with the message's words, over whatever comes in
    /// the list's place.
    func close() {
        #if DEBUG
            closing()
        #endif
        interaction.dismissMenu()
    }

    /// Of a message that was deleted the menu stays, and a choice says so. One that is only not loaded any more, as
    /// after a gap in the connection, takes it along: most of the choices would do nothing without a word.
    func linesChanged() {
        guard let list, let open, list.layout.table.index(of: open.line) == nil,
            !list.drawing.acts.isDeleted(open.id, open.atMs)
        else { return }
        close()
    }

    /// What may be done with a message as it is drawn; none: there is no menu.
    static func entries(_ face: RowFace) -> [Entry] {
        face.spoken.actions.filter { [.quote, .copy, .selectText].contains($0.kind) }
            .map { Entry(kind: $0.kind, title: $0.name) }
    }

    /// The message may be gone by now, and its line be another one's.
    func choose(_ entry: Entry, _ opening: Opening) {
        list?.drawing.acts.choose(entry.kind, opening.id, atMs: opening.atMs)
    }

    func contextMenuInteraction(
        _ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint
    ) -> UIContextMenuConfiguration? {
        guard let list, let line = list.line(at: location), let message = list.message(line) else { return nil }
        let opening = Opening(line, message.row.id, message.row.atMs, Self.entries(message.face))
        guard !opening.entries.isEmpty else { return nil }
        return UIContextMenuConfiguration(identifier: opening, previewProvider: nil) { [weak self] _ in
            UIMenu(
                children: opening.entries.map { entry in
                    UIAction(title: entry.title, image: UIImage(systemName: entry.symbol)) { _ in
                        self?.choose(entry, opening)
                    }
                })
        }
    }

    func contextMenuInteraction(
        _ interaction: UIContextMenuInteraction, configuration: UIContextMenuConfiguration,
        highlightPreviewForItemWithIdentifier identifier: any NSCopying
    ) -> UITargetedPreview? { (identifier as? Opening).flatMap { lifted($0.line) } }

    /// The picture fades where it is: on its way back to the row the words would stand there twice.
    func contextMenuInteraction(
        _ interaction: UIContextMenuInteraction, configuration: UIContextMenuConfiguration,
        dismissalPreviewForItemWithIdentifier identifier: any NSCopying
    ) -> UITargetedPreview? { nil }

    func contextMenuInteraction(
        _ interaction: UIContextMenuInteraction, willDisplayMenuFor configuration: UIContextMenuConfiguration,
        animator: (any UIContextMenuInteractionAnimating)?
    ) {
        guard let list, let opening = configuration.identifier as? Opening else { return }
        guard list.menuOpens(opening) else {
            // The list went while the finger was down.
            close()
            animator?.addCompletion { [weak self] in self?.close() }
            return
        }
        open = opening
        linesChanged()
        animator?.addCompletion { [weak self, weak list] in
            list?.witness.menuHasCome(opening)
            // On its way it may not have been closed.
            self?.linesChanged()
        }
    }

    /// Told about a second after a choice.
    func contextMenuInteraction(
        _ interaction: UIContextMenuInteraction, willEndFor configuration: UIContextMenuConfiguration,
        animator: (any UIContextMenuInteractionAnimating)?
    ) {
        guard let list, let opening = configuration.identifier as? Opening else { return }
        if open === opening { open = nil }
        guard let animator else { return list.witness.menuEnds(opening) }
        animator.addCompletion { [weak list] in list?.witness.menuEnds(opening) }
    }

    /// A picture of what is on screen of the row. Not the cell: the list gives that of a deleted message to another one.
    private func lifted(_ line: String) -> UITargetedPreview? {
        guard let list, let cell = list.cell(line), cell.window != nil else { return nil }
        let view = list.list
        let seen = view.bounds.inset(by: view.adjustedContentInset).intersection(cell.frame)
        guard !seen.isEmpty,
            let picture = cell.resizableSnapshotView(
                from: cell.convert(seen, from: view), afterScreenUpdates: false, withCapInsets: .zero)
        else { return nil }
        let look = UIPreviewParameters()
        look.backgroundColor = .systemBackground
        let target = UIPreviewTarget(container: view, center: CGPoint(x: seen.midX, y: seen.midY))
        return UITargetedPreview(view: picture, parameters: look, target: target)
    }
}

extension RowMenu.Opening: CustomReflectable {
    /// `dump` would print the message's id.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
