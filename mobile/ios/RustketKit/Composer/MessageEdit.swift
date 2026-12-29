import Observation
import RustketCore

/// What an edit needs of its open room.
@MainActor
protocol EditRoom: AnyObject {
    /// One call, which nothing here ends. `ended` runs once, unless whoever is signed in leaves; it says whether the
    /// edit is there still. False: nothing was asked for.
    func save(_ text: String, of message: Quote, base: String?, ended: @escaping @MainActor (EditEnd) -> Bool) -> Bool
    func delete(_ message: String)
    /// Asks for the text of a message; `opens` follows, or `isRefused`.
    func askSource(_ id: String, atMs: Int64?, _ number: Int)
    /// The person's choice from before the edit has ended.
    func goOn(with next: EditNext)
    /// The person does something.
    func acts()
}

/// The edit of a message, one at a time for each room, beside the room's composer: that one's text and quotes stay as
/// they are and have the field again when the edit ends. It outlives the room's page once something is changed.
///
/// A changed text leaves it only when the server has it, or by the person's yes to `question`.
@MainActor
@Observable
public final class MessageEdit: FieldOwner {
    /// The message whose text stands in the field. Nil: no edit is open.
    public private(set) var message: String?
    /// The beginning of the message as the edit began, for the bar over the field. Nil: there is nothing to show.
    public private(set) var excerpt: String?
    /// Grows with each "Edit" that was taken, also of the message that is being edited: the field is asked for. An edit
    /// that comes from the disk does not count.
    public private(set) var begun = 0
    /// A call is under way.
    public private(set) var isSaving = false
    /// Why the last save was not done, or that nobody knows it. It stays until the text is another one.
    public private(set) var error: LocalizedText?
    /// Grows with each `error`: the same sentence twice is two of them.
    public private(set) var failures = 0
    /// Nobody knows whether the last save was done.
    public private(set) var isUnsure = false
    /// To be asked over the page, and answered by `RoomModel.answer`.
    public private(set) var question: EditQuestion?

    // As in `ComposerModel`.
    var isInMemoryOnly = false
    var isRefusedByDisk = false
    var isOnDisk = false

    private var content = ComposerText()
    /// The text that the server is known to have. Nil: nobody knows it.
    private var known: String?

    /// When the message was sent; nil: not known, as after a new start.
    @ObservationIgnored private(set) var atMs: Int64?
    /// The text that the edit takes the place of, by the core's word at its beginning. Nil: whatever is there.
    @ObservationIgnored private var base: String?
    /// The person was told that the message has another text: the next save takes the place of whatever is there.
    @ObservationIgnored private var mayReplace = false
    @ObservationIgnored private var thread: String?
    @ObservationIgnored private var saving: Save?
    /// Of the message, when its deletion was asked for.
    @ObservationIgnored private var deleting: (message: String, text: String)?
    /// Edits from the disk for which there was no place: each is open once the one before has ended.
    @ObservationIgnored private var waiting: [KeptTexts.Edit] = []
    /// The number of the question for a message's text.
    @ObservationIgnored private var asking: Int?
    @ObservationIgnored private var numbers = 0
    @ObservationIgnored private var isDropped = false

    @ObservationIgnored weak var room: (any EditRoom)?
    @ObservationIgnored weak var field: RoomField?
    @ObservationIgnored weak var link: FieldLink?
    /// What is to be kept may be another text.
    @ObservationIgnored var changed: @MainActor () -> Void = {}

    private struct Save: Unprinted {
        let number: Int
        let text: String
        /// `known` before it.
        let known: String?
    }

    init() {}

    public var isOpen: Bool { message != nil }
    public var text: String { content.text }
    public var version: UInt64 { content.version }

    /// Something would be lost with it.
    public var isChanged: Bool { isOpen && (known == nil || content.whole != known) }

    /// As of `ComposerModel`.
    public var keptNote: LocalizedText? {
        guard isInMemoryOnly || isRefusedByDisk && !isOnDisk, isChanged, !FieldRules.isBlank(content.whole)
        else { return nil }
        return isInMemoryOnly ? L10n.mobile_composer_kept_memory : L10n.mobile_composer_kept_until_closed
    }

    var saysKept: Bool { keptNote != nil && error == nil }

    /// What is to be kept, with a word that is being composed; the first one is open.
    var kept: [KeptTexts.Edit] {
        guard let message, isChanged else { return waiting }
        return [KeptTexts.Edit(message: message, base: base, text: content.whole, thread: thread)] + waiting
    }

    // How it begins

    /// The person's choice "Edit". Of the message that is being edited nothing changes but `begun`.
    func begin(_ id: String, atMs: Int64?) {
        guard !isDropped else { return }
        // One from the disk may follow it, of this very message.
        if isOpen, message != id, !isChanged { close() }
        if message == id {
            begun += 1
            return
        }
        guard asking == nil, yields(to: .edit(id, atMs: atMs)), let room else { return }
        numbers += 1
        asking = numbers
        room.askSource(id, atMs: atMs, numbers)
    }

    /// The core has given the text. `may`: the room still takes edits.
    func opens(_ id: String, _ source: String, atMs: Int64?, _ number: Int, may: Bool) {
        guard isAsked(number), may else { return }
        // One may have come from the disk meanwhile: it is seen then, and nothing takes its place.
        if !isOpen { shows(KeptTexts.Edit(message: id, base: source, text: source), known: source, atMs: atMs) }
        begun += 1
    }

    /// False: nobody waits for it any more.
    func isAsked(_ number: Int) -> Bool {
        guard asking == number else { return false }
        asking = nil
        return true
    }

    /// Those of an earlier process or session. What was typed since stands behind them.
    func restore(_ edits: [KeptTexts.Edit]) {
        guard !isDropped else { return }
        for edit in edits {
            if message == edit.message {
                let isNew = !isChanged
                (base, known, mayReplace, thread) = (edit.base, nil, false, edit.thread)
                if isNew { content.clear() }
                content.comesBack(edit.text)
                field?.follow()
            } else if let index = waiting.firstIndex(where: { $0.message == edit.message }) {
                waiting[index] = edit.back(waiting[index])
            } else if isOpen {
                waiting.append(edit)
            } else {
                shows(edit)
            }
        }
    }

    private func shows(_ edit: KeptTexts.Edit, known: String? = nil, atMs: Int64? = nil) {
        (base, self.known, self.atMs, thread, mayReplace) = (edit.base, known, atMs, edit.thread, false)
        content.clear()
        content.comesBack(edit.text)
        excerpt = Self.excerpt(edit.base ?? edit.text)
        message = edit.message
        field?.follow()
    }

    /// The first line that is not blank, of no more than what a message may have at its start.
    static func excerpt(_ text: String) -> String? {
        let lines = text.unicodeScalars.prefix(10_000).split(separator: "\n")
        return lines.lazy.compactMap { QuoteRules.excerpt(String($0)) }.first
    }

    // The field

    func fieldIsNew() { if isOpen { content.fieldIsNew() } }

    func fieldEnds() {
        guard isOpen, content.isComposing else { return }
        content.fieldIsNew()
        changed()
    }

    func typed(_ text: String, base: UInt64, withWord: String?) {
        guard isOpen else { return }
        let before = content.whole
        let isOther = content.typed(text, base: base, withWord: withWord)
        if content.whole != before { room?.acts() }
        if isOther { forgetError() }
        changed()
        link?.tell()
    }

    /// The tap on "Save". The text stays in the field, and what is typed from now on is a new change of this edit.
    func send(_ text: String, base: UInt64, seen: [String]) {
        guard isOpen else { return }
        room?.acts()
        let isWhole = content.sent(text, base: base, mayGo: false) == text
        changed()
        link?.tell()
        // Of a field from before nothing goes out.
        if isWhole { save() }
    }

    /// The tap on "Save", of the text without a word that is being composed. A blank one is never saved.
    func save() {
        guard let message, let room, saving == nil else { return }
        if FieldRules.isBlank(content.whole) { return asks(.delete) }
        guard !FieldRules.isBlank(text) else { return }
        if base == nil, !mayReplace {
            mayReplace = true
            return says(.changedMeanwhile)
        }
        numbers += 1
        let save = Save(number: numbers, text: text, known: known)
        let isAsked = room.save(text, of: Quote(id: message, atMs: atMs, words: nil), base: base) { [weak self] in
            self?.ended(save, $0) ?? false
        }
        guard isAsked else { return }
        (saving, isSaving) = (save, true)
        forgetError()
        // Until its end the message has the one or the other.
        if known != save.text { known = nil }
        changed()
    }

    /// False: the edit has ended before.
    private func ended(_ save: Save, _ end: EditEnd) -> Bool {
        guard saving?.number == save.number else { return false }
        (saving, isSaving, isUnsure) = (nil, false, false)
        switch end {
        case .done:
            known = save.text
            if content.whole == save.text {
                close()
                return true
            }
        // The first `base` stays with an edit that goes on: the core knows its own texts.
        case .refused, .notFound: known = save.known
        case .changedMeanwhile: (known, base, mayReplace) = (nil, nil, true)
        case .unsure: (known, isUnsure) = (nil, true)
        }
        says(end)
        changed()
        return true
    }

    private func says(_ end: EditEnd) {
        guard let why = end.why else { return }
        error = why
        failures += 1
    }

    private func forgetError() { if error != nil { error = nil } }

    // How it ends

    /// The person ends the edit: at once, or `question` asks first.
    func end() { if isChanged { asks(.discard) } else if isOpen { close() } }

    /// True: no edit is open any more. Else `question` stands there, and `next` is done after a yes.
    func yields(to next: EditNext) -> Bool {
        if isOpen, !isChanged { close() }
        // Or one from the disk has followed.
        if isOpen { asks(.discard, next) }
        return !isOpen
    }

    private func asks(_ kind: EditQuestion.Kind, _ next: EditNext? = nil) {
        numbers += 1
        question = EditQuestion(id: numbers, kind: kind, next: next)
    }

    /// Once for each question.
    func answer(_ id: Int, _ yes: Bool) {
        guard let question, question.id == id else { return }
        self.question = nil
        guard yes, let message else { return }
        room?.acts()
        switch question.kind {
        case .delete: room?.delete(message)
        case .discard:
            close()
            if let next = question.next { room?.goOn(with: next) }
        }
    }

    /// The deletion of a message was asked for, by whichever way.
    func deletes(_ id: String) { if message == id { deleting = (id, content.whole) } }

    /// It is done: the edit has nothing left to change. What was typed since the yes stays, to be copied.
    func deleted(_ id: String) {
        guard let deleting, deleting.message == id else { return }
        self.deleting = nil
        if message == id, content.whole == deleting.text { close() }
    }

    /// The message was deleted, by whomever. The text stays until the person ends the edit.
    func messageIsGone() { if question?.kind == .delete { question = nil } }

    /// The room's page goes.
    func leave(_ room: any EditRoom) {
        guard self.room === room else { return }
        // What the page shows while it slides away stays.
        (self.room, field, question, asking) = (nil, nil, nil, nil)
        if isOpen, !isChanged { close() }
    }

    private func close() {
        (saving, isSaving, isUnsure, known, base, atMs, thread) = (nil, false, false, nil, nil, nil, nil)
        (message, excerpt, question, mayReplace, deleting) = (nil, nil, nil, false, nil)
        forgetError()
        content.clear()
        if waiting.isEmpty { field?.follow() } else { shows(waiting.removeFirst()) }
        changed()
    }

    /// As of `ComposerModel`.
    func drop() {
        isDropped = true
        (waiting, asking, changed) = ([], nil, {})
        if isOpen { close() }
        room = nil
    }
}

extension MessageEdit: CustomReflectable {
    /// `dump` would print what was typed.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
