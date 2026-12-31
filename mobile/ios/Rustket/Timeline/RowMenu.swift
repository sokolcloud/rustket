import RustketKit
import UIKit

/// The menu that a long press anywhere on a message opens: one interaction for the whole list. It holds the line's id
/// and never its place, which moves when a page comes from above or a message at the end.
@MainActor
final class RowMenu: NSObject, UIContextMenuInteractionDelegate {
    /// One opening of the menu. The system hands it back with each question about it, and may print it.
    final class Opening: NSObject, NSCopying {
        let line: String
        /// The message's own.
        let id: String
        /// When it was sent: its row can be gone when something is chosen.
        let atMs: Int64
        /// What the core says of it, as far as it has.
        let core: MenuOpening

        init(_ line: String, _ id: String, _ atMs: Int64, _ core: MenuOpening) {
            (self.line, self.id, self.atMs, self.core) = (line, id, atMs, core)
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

    /// All of the menu, from what is there by now: about half a second after the core was asked. Nothing is added to it
    /// later, since an entry could come under a finger that is on its way to another. What is missing is in the sheet.
    func made(_ opening: Opening) -> UIMenu {
        guard let list else { return UIMenu() }
        let (menu, texts) = (opening.core.menu, list.drawing.texts)
        var parts = quick(menu.quick, opening, list)
        parts += menu.parts.map { part in
            switch part {
            case .entries(let group):
                line(
                    group.map { entry in
                        UIAction(
                            title: texts.resolve(entry.name), image: UIImage(systemName: entry.symbol),
                            attributes: entry.isDestructive ? .destructive : []
                        ) { [weak list] _ in
                            // The message may be gone by now, and its line be another one's.
                            list?.drawing.acts.choose(entry, opening.id, atMs: opening.atMs)
                        }
                    })
            case .files(let files):
                line(
                    files.map { file in
                        let action = UIAction(
                            title: texts.resolve(file.share), image: UIImage(systemName: MenuEntry.shareSymbol)
                        ) { [weak list] _ in
                            list?.drawing.acts.shareFile(FilePlace(message: opening.id, number: file.number))
                        }
                        action.accessibilityIdentifier = "menu.shareFile.\(file.number)"
                        return action
                    })
            }
        }
        if !opening.core.isAnswered {
            let more = UIAction(
                title: texts.resolve(L10n.room_timeline_more), image: UIImage(systemName: MenuEntry.moreSymbol)
            ) { [weak list] _ in list?.drawing.acts.more(opening.id, opening.atMs, opening.core) }
            parts.append(line([more]))
        }
        return UIMenu(children: parts)
    }

    private func line(_ children: [UIMenuElement]) -> UIMenu { UIMenu(options: .displayInline, children: children) }

    /// Two lines of small elements. In one the system draws only four beside each other, and a palette hides its end.
    private func quick(_ reactions: [QuickReaction], _ opening: Opening, _ list: TimelineController) -> [UIMenu] {
        guard !reactions.isEmpty else { return [] }
        let texts = list.drawing.texts
        var elements = reactions.map { reaction in
            let name = texts.resolve(reaction.spoken)
            let action = UIAction(
                title: name, image: EmojiPicture.of(reaction.emoji, list.traitCollection),
                state: reaction.isGiven ? .on : .off
            ) { [weak list] _ in list?.drawing.acts.react(reaction, opening.id, opening.atMs) }
            action.accessibilityLabel = name
            return action
        }
        elements.append(
            UIAction(
                title: texts.resolve(L10n.room_timeline_act_react), image: UIImage(systemName: MenuEntry.pickerSymbol)
            ) { [weak list] _ in list?.drawing.acts.pick(opening.id, opening.atMs) })
        return [Array(elements.prefix(4)), Array(elements.dropFirst(4))].map { part in
            let menu = line(part)
            menu.preferredElementSize = .small
            return menu
        }
    }

    func contextMenuInteraction(
        _ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint
    ) -> UIContextMenuConfiguration? {
        guard let list, !isOnBar(location), let line = list.line(at: location), let message = list.message(line),
            message.face.choices.any, let core = list.drawing.acts.offers(message.row.id)
        else { return nil }
        let opening = Opening(line, message.row.id, message.row.atMs, core)
        return UIContextMenuConfiguration(identifier: opening, previewProvider: nil) { [weak self] _ in
            self?.made(opening)
        }
    }

    /// Of a sound that is open: the finger that rests there holds its place.
    private func isOnBar(_ location: CGPoint) -> Bool {
        sequence(first: list?.list.hitTest(location, with: nil)) { $0?.superview }
            .contains { ($0 as? UISlider)?.isEnabled == true }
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
