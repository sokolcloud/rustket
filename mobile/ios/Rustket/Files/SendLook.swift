import Foundation
import RustketCore
import RustketKit

/// What the sheet with the files draws. "Send" takes file after file and the words out of `SendSheet`, and the sheet
/// needs a moment to leave the screen: until it has gone, or stays with what was refused, all looks as at the tap. It
/// lives as long as the sheet's view: nothing of it is there when the sheet comes again.
@MainActor
final class SendLook {
    private(set) var files: [SheetFile] = []
    private(set) var words = ""
    private(set) var wordsError: LocalizedText?
    private(set) var note: LocalizedText?
    private(set) var warning: LocalizedText?
    private(set) var sendText = L10n.room_composer_send
    private(set) var isBusy = false
    private(set) var canSend = false
    /// The core has taken them, and they are drawn still.
    private var taken: Set<Int> = []
    /// The person has taken them out.
    private var removed: Set<Int> = []
    /// The page goes for good: what is chosen from now on is for the next one.
    var isOver = false

    /// Before each drawing.
    func follow(_ sheet: SendSheet) {
        guard sheet.isOpen, !isOver else {
            if sheet.isSending, !isOver { isBusy = true }
            return
        }
        if sheet.isSending {
            let known = Set(files.map(\.id))
            let now = Dictionary(sheet.files.map { ($0.id, $0) }) { first, _ in first }
            files = files.filter { !removed.contains($0.id) }.map { now[$0.id] ?? $0 }
            files += sheet.files.filter { !known.contains($0.id) }
            taken = Set(files.map(\.id)).subtracting(now.keys)
            if !sheet.words.isEmpty { words = sheet.words }
        } else {
            (files, taken, removed) = (sheet.files, [], [])
            words = sheet.words
        }
        (wordsError, note, warning, sendText) = (sheet.wordsError, sheet.note, sheet.warning, sheet.sendText)
        (isBusy, canSend) = (sheet.isSending, sheet.canSend && sheet.restsUntil == nil)
    }

    func isUnderWay(_ file: SheetFile) -> Bool { file.isSending || taken.contains(file.id) }

    /// Nothing can be typed. The field is not switched off for that: its keyboard would close, and the field would drop
    /// through the button before the sheet goes.
    func isLocked(_ sheet: SendSheet) -> Bool { sheet.isSending || !sheet.isOpen || isOver }

    func remove(_ id: Int, from sheet: SendSheet) {
        guard !isOver else { return }
        sheet.remove(id)
        if !sheet.files.contains(where: { $0.id == id }) { removed.insert(id) }
    }
}

extension SendLook: CustomReflectable {
    /// `dump` would print names and words.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
