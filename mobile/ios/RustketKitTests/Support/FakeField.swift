import RustketCore

@testable import RustketKit

/// The app's field for a message (`MessageField`) without UIKit: the same turns, the same rules. The cursor stands at
/// the end, a word that is composed too.
@MainActor
final class FakeField {
    private let model: ComposerModel
    private(set) var text = ""
    private(set) var word: String?
    private(set) var version: UInt64 = 0
    private var told = ""
    private var toldWithWord: String?
    private var held: (text: String, version: UInt64, told: String)?
    /// Each change of the model is written in the same turn, as the screen does it. False: only by `update()`.
    var isPrompt: Bool
    /// The quotes whose bars stand over it. Nil: those that there are.
    var bars: [String]?

    init(_ model: ComposerModel, isPrompt: Bool = true) {
        self.model = model
        self.isPrompt = isPrompt
        model.fieldIsNew()
        turn()
    }

    var shown: String { text + (word ?? "") }

    func update() { write(model.text, version: model.version) }

    /// The end of a turn of the main actor.
    func turn() { if isPrompt { update() } }

    func type(_ keys: String) {
        text += keys
        if held != nil, word == nil { release() } else { tell() }
        turn()
    }

    func deleteLast() {
        text = String(text.dropLast())
        tell()
        turn()
    }

    func compose(_ letters: String) {
        word = (word ?? "") + letters
        tell()
        turn()
    }

    func choose(_ chosen: String? = nil) {
        text += chosen ?? word ?? ""
        word = nil
        if held != nil { release() } else { tell() }
        turn()
    }

    func send() {
        let isOther = held != nil
        if let word {
            text += word
            self.word = nil
            if held == nil { tell() }
        }
        release()
        defer { turn() }
        guard !isOther, !FieldRules.isBlank(text) else { return }
        let text = text
        (self.text, told) = ("", "")
        model.send(text, base: version, seen: bars ?? model.quotes.map(\.id))
    }

    private func write(_ text: String, version: UInt64) {
        guard version > max(self.version, held?.version ?? 0) else { return }
        held = (text, version, told)
        release()
    }

    private func release() {
        guard word == nil, let held else { return }
        self.held = nil
        version = held.version
        text = FieldRules.merged(write: held.text, told: held.told, now: text)
        told = held.text
        tell()
    }

    private func tell() {
        let withWord = word.map { text + $0 }
        guard text != told || withWord != toldWithWord else { return }
        (told, toldWithWord) = (text, withWord)
        model.typed(text, base: version, withWord: withWord)
    }
}
