import RustketCore

@testable import RustketKit

/// The app's field for a message (`MessageField`) without UIKit: the same turns, the same rules. The cursor stands at
/// the end, a word that is composed too.
@MainActor
final class FakeField {
    private let model: any FieldOwner
    private let composer: ComposerModel
    /// Of the page of a room: the field follows whoever owns the text.
    private var link: RoomField?
    private(set) var text = ""
    private(set) var word: String?
    private(set) var version: UInt64 = 0
    /// How often nothing could be undone any more.
    private(set) var forgotten = 0
    private var told = ""
    private var toldWithWord: String?
    private var held: (text: String, version: UInt64, told: String)?
    /// Each change of the model is written in the same turn, as the screen does it. False: only by `update()`.
    var isPrompt: Bool
    /// What the page has drawn the button for. Nil: what it is for now.
    var drawn: FieldTap?
    private weak var writing: RoomWriting?
    private var clock: ManualClock?
    /// The quotes whose bars stand over it. Nil: those that there are.
    var bars: [String]?

    init(_ model: ComposerModel, isPrompt: Bool = true) {
        (self.model, composer) = (model, model)
        self.isPrompt = isPrompt
        model.fieldIsNew()
        turn()
    }

    /// As `RoomKeeper` makes it. `clock`: `send()` lets it go on until the button takes a tap.
    init(_ writing: RoomWriting, clock: ManualClock? = nil) {
        (model, composer, isPrompt) = (writing.composer, writing.composer, false)
        (self.writing, self.clock) = (writing, clock)
        link = RoomField(writing) { [weak self] in
            self?.replace($0, version: $1)
        } write: { [weak self] in
            self?.write($0, version: $1)
        }
        link?.forgetsUndo = { [weak self] in self?.forgotten += 1 }
    }

    /// The page goes.
    func ends() {
        link?.ends()
        link = nil
    }

    private func replace(_ text: String, version: UInt64) {
        (held, word) = (nil, nil)
        (self.text, self.version, told, toldWithWord) = (text, version, text, nil)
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

    /// A tap of a person who waits until the button takes it.
    func send() {
        rested()
        tap()
    }

    func rested() {
        if let clock, let until = writing?.restsUntil, clock.now < until {
            clock.advance(by: clock.now.duration(to: until))
        }
    }

    /// A tap at once.
    func tap() {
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
        let seen = bars ?? composer.quotes.map(\.id)
        guard let link else { return model.send(text, base: version, seen: seen, onlyEncrypted: false) }
        link.sent(text, base: version, seen: seen, for: drawn ?? writing?.button)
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
        if let link {
            link.typed(text, base: version, withWord: withWord)
        } else {
            model.typed(text, base: version, withWord: withWord)
        }
    }
}
