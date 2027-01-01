import Observation
import RustketCore

/// What an edit needs of its open room.
@MainActor
protocol EditRoom: AnyObject {
    /// One call, which nothing here ends, after the older pages where the message is above the loaded ones: `isWanted`
    /// is asked between the two. `ended` runs once, unless whoever is signed in leaves; it says whether the edit is
    /// there still. False: nothing was asked for.
    func save(
        _ text: String, of message: Quote, base: String?, isWanted: @escaping @MainActor () -> Bool,
        ended: @escaping @MainActor (EditEnd) -> Bool
    ) -> Bool
    func delete(_ message: String)
    /// Asks for the text of a message; `opens` follows, or `isRefused`.
    func askSource(_ id: String, atMs: Int64?, _ number: Int)
    /// The choice can be carried out. Else nothing is, and it is said.
    func mayGoOn(with next: EditNext) -> Bool
    /// The person's choice from before the edit has ended.
    func quoteNow(_ id: String, atMs: Int64?)
    /// The person does something.
    func acts()
    /// The row of the message is shown decrypted.
    func isDecrypted(_ message: String) -> Bool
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
    public private(set) var isSaving = false {
        didSet { if isSaving != oldValue { startRing() } }
    }
    /// For longer than `OutLine.quick`.
    private(set) var hasRing = false
    /// Why the last save was not done, or that nobody knows it. It stays until the text is another one.
    public private(set) var error: LocalizedText?
    /// Grows with each `error`: the same sentence twice is two of them.
    public private(set) var failures = 0
    /// Nobody knows whether the last save was done.
    public private(set) var isUnsure = false
    /// To be asked over the page (`RoomModel.over`), and answered by `RoomModel.answer`.
    public private(set) var question: EditQuestion?

    // As in `ComposerModel`.
    var isInMemoryOnly = false
    var isRefusedByDisk = false
    var isOnDisk = false

    /// Of the text and of `base`, for as long as the edit is open: also of one that is as it began.
    private(set) var secret: KeptTexts.Secret?

    private var content = ComposerText()
    /// The text that the server is known to have. Nil: nobody knows it.
    private var known: String?

    /// When the message was sent; nil: not known, as after a new start.
    @ObservationIgnored private(set) var atMs: Int64?
    /// The text that the edit takes the place of, by the core's word at its beginning. Nil: the person was told that the
    /// message has another one, and the next save takes the place of whatever is there.
    @ObservationIgnored private var base: String?
    @ObservationIgnored private var saving: Save?
    /// The question before a deletion stands there, or was answered with a yes: the edit's text as it was then.
    @ObservationIgnored private var seen: (message: String, text: String?)?
    /// By message, the text of its edit that goes with it.
    @ObservationIgnored private var deleting: [String: String] = [:]
    /// Edits from the disk for which there was no place: each is open once the one before has ended.
    @ObservationIgnored private var waiting: [KeptTexts.Edit] = []
    /// Not before the page is opened anew, or by the person's choice: they have typed a message there.
    @ObservationIgnored private var holdsBack = false
    /// The number of the question for a message's text.
    @ObservationIgnored private var asking: Int?
    @ObservationIgnored private var numbers = 0
    @ObservationIgnored private var isDropped = false
    @ObservationIgnored private var ring: Task<Void, Never>?
    @ObservationIgnored private let clock: ModelClock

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

    init(clock: ModelClock = .system) { self.clock = clock }

    private func startRing() {
        ring?.cancel()
        ring = nil
        if hasRing { hasRing = false }
        guard isSaving else { return }
        let until = clock.now() + OutLine.quick
        ring = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            if !Task.isCancelled { self?.hasRing = true }
        }
    }

    public var isOpen: Bool { message != nil }
    /// Of the message, in the list. Nil: no edit is open.
    public var line: String? { message.map(TimelineLines.id(ofMessage:)) }
    public var text: String { content.text }
    public var version: UInt64 { content.version }

    /// Something would be lost with it.
    public var isChanged: Bool { isOpen && (known == nil || content.whole != known) }

    /// As of `ComposerModel`.
    public var keptNote: LocalizedText? {
        guard isInMemoryOnly || isRefusedByDisk && !isOnDisk, isChanged, !FieldRules.isBlank(content.whole)
        else { return nil }
        return isInMemoryOnly && !isTypedInSecret
            ? L10n.mobile_composer_kept_memory : L10n.mobile_composer_kept_until_closed
    }

    var isTypedInSecret: Bool { secret == .typed }

    /// The room is encrypted.
    func isSecret() {
        if isOpen, secret == nil { secret = isChanged ? .turned : .typed }
        for index in waiting.indices where waiting[index].secret == nil { waiting[index].secret = .turned }
    }

    var saysKept: Bool { keptNote != nil && error == nil }

    /// What is to be kept, with a word that is being composed; the first one is open.
    var kept: [KeptTexts.Edit] {
        guard let message, isChanged else { return waiting }
        return [KeptTexts.Edit(message: message, base: base, text: content.whole, atMs: atMs, secret: secret)]
            + waiting
    }

    // How it begins

    /// The person's choice "Edit". Of the message that is being edited nothing changes but `begun`. An open edit of
    /// another one stays until the text of this one is there.
    func begin(_ id: String, atMs: Int64?) {
        guard !isDropped else { return }
        if message == id {
            asking = nil
            begun += 1
        } else if waiting.contains(where: { $0.message == id }) {
            asking = nil
            offers(id, source: nil, atMs: atMs)
        } else if asking == nil, let room {
            numbers += 1
            asking = numbers
            room.askSource(id, atMs: atMs, numbers)
        }
    }

    private func offers(_ id: String, source: String?, atMs: Int64?) {
        let next = EditNext.edit(id, source: source, atMs: atMs)
        if isChanged { asks(.discard, next) } else { close(then: next) }
    }

    /// The core has given the text. `may`: the room still takes edits.
    func opens(_ id: String, _ source: String, atMs: Int64?, _ number: Int, may: Bool) {
        guard isAsked(number), may else { return }
        // One of it may have come from the disk meanwhile.
        if message == id { begun += 1 } else { offers(id, source: source, atMs: atMs) }
    }

    /// False: nobody waits for it any more.
    func isAsked(_ number: Int) -> Bool {
        guard asking == number else { return false }
        asking = nil
        return true
    }

    /// Those of an earlier process or session. What was typed since stands behind them. `hasText`: the composer had one
    /// before.
    func restore(_ edits: [KeptTexts.Edit], hasText: Bool = false) {
        guard !isDropped, !edits.isEmpty else { return }
        if let field, field.isTyped || hasText { holdsBack = true }
        for edit in edits {
            if message == edit.message {
                let isNew = !isChanged
                (base, known) = (edit.base, nil)
                atMs = atMs ?? edit.atMs
                secret = secret ?? edit.secret
                if isNew { content.clear() }
                content.comesBack(edit.text)
                field?.follow()
                saysWhatItReplaces()
            } else if let index = waiting.firstIndex(where: { $0.message == edit.message }) {
                waiting[index] = edit.back(waiting[index])
            } else if isOpen || holdsBack {
                waiting.append(edit)
            } else {
                shows(edit)
            }
        }
    }

    /// The page is opened anew.
    func pageIsNew() {
        holdsBack = false
        guard !isOpen, !waiting.isEmpty else { return }
        field?.ends()
        shows(waiting.removeFirst())
    }

    private func shows(_ edit: KeptTexts.Edit, known: String? = nil) {
        (base, self.known, atMs) = (edit.base, known, edit.atMs)
        content.clear()
        content.comesBack(edit.text)
        excerpt = Self.excerpt(edit.base ?? edit.text)
        message = edit.message
        secret = edit.secret ?? (room?.isDecrypted(edit.message) == true ? .typed : nil)
        field?.follow()
        saysWhatItReplaces()
    }

    /// An edit without a `base` comes from an earlier process, whose sentence nobody may have read.
    private func saysWhatItReplaces() { if base == nil { says(.changedMeanwhile) } }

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
    func send(_ text: String, base: UInt64, seen: [String]?, onlyEncrypted: Bool) {
        guard isOpen else { return }
        room?.acts()
        let isWhole = content.sent(text, base: base, mayGo: false) == text
        changed()
        link?.tell()
        // Of a field from before nothing goes out.
        if isWhole, seen != nil { save() }
    }

    /// The tap on "Save", of the text without a word that is being composed. A blank one is never saved.
    func save() {
        guard let message, let room, saving == nil else { return }
        if FieldRules.isBlank(content.whole) { return asks(.delete) }
        guard !FieldRules.isBlank(text) else { return }
        numbers += 1
        let save = Save(number: numbers, text: text, known: known)
        let isAsked = room.save(text, of: Quote(id: message, atMs: atMs, words: nil), base: base) { [weak self] in
            self?.saving?.number == save.number
        } ended: { [weak self] in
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
                let next = question?.next
                close(then: next.flatMap { room?.mayGoOn(with: $0) == true ? $0 : nil })
                return true
            }
            // The message has this text now, also for the next process. The leave to replace whatever is there was for
            // this save alone.
            base = FieldRules.trimmed(save.text)
        case .refused, .notFound, .notLoaded: known = save.known
        case .changedMeanwhile: (known, base) = (nil, nil)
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
        link?.fails()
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
        seen = nil
        if kind == .delete, let message { deletionIsAsked(message) }
        numbers += 1
        question = EditQuestion(id: numbers, kind: kind, next: next)
    }

    /// Once for each question.
    func answer(_ id: Int, _ yes: Bool) {
        guard let question, question.id == id else { return }
        self.question = nil
        guard yes, let message else {
            seen = nil
            return
        }
        room?.acts()
        switch question.kind {
        case .delete: room?.delete(message)
        case .discard:
            // What the person has chosen may not be possible any more: then nothing is thrown away for it.
            if let next = question.next, room?.mayGoOn(with: next) != true { return }
            close(then: question.next)
        }
    }

    /// The question before the deletion of a message is put to the person, by whomever: the yes is for the text of now.
    func deletionIsAsked(_ id: String) { seen = (id, text(of: id)) }

    /// The deletion of a message was asked for, by whichever way.
    func deletes(_ id: String) {
        deleting[id] = seen?.message == id ? seen?.text : text(of: id)
        seen = nil
    }

    private func text(of id: String) -> String? {
        message == id ? content.whole : waiting.first { $0.message == id }?.text
    }

    /// It is done: the edit has nothing left to change. A text that the person did not know of at the yes stays, to be
    /// copied.
    func deleted(_ id: String) {
        guard let text = deleting.removeValue(forKey: id), self.text(of: id) == text else { return }
        if message == id { return close() }
        waiting.removeAll { $0.message == id }
        changed()
    }

    /// The message was deleted, by whomever. The text stays until the person ends the edit.
    func messageIsGone() { if question?.kind == .delete { (question, seen) = (nil, nil) } }

    /// The thread is gone, and its messages with it.
    func threadIsGone() {
        (waiting, asking, seen, deleting) = ([], nil, nil, [:])
        if isOpen { close() } else { changed() }
    }

    /// The room's page goes.
    func leave(_ room: any EditRoom) {
        guard self.room === room else { return }
        // What the page shows while it slides away stays.
        (self.room, field, question, seen, asking) = (nil, nil, nil, nil, nil)
        if isOpen, !isChanged { close() }
    }

    /// Whatever stands there goes. `next`: what the person has chosen in its place.
    private func close(then next: EditNext? = nil) {
        (saving, isSaving, isUnsure, known, base, atMs) = (nil, false, false, nil, nil, nil)
        (message, excerpt, question, secret) = (nil, nil, nil, nil)
        forgetError()
        content.clear()
        if case .edit(let id, let source, let atMs)? = next, let edit = taken(id, source, atMs) {
            shows(edit.kept, known: edit.known)
            begun += 1
        } else if waiting.isEmpty || holdsBack {
            field?.follow()
        } else {
            shows(waiting.removeFirst())
        }
        changed()
        if case .quote(let id, let atMs)? = next { room?.quoteNow(id, atMs: atMs) }
    }

    /// The one that waits, else a new one.
    private func taken(_ id: String, _ source: String?, _ atMs: Int64?) -> (kept: KeptTexts.Edit, known: String?)? {
        if let index = waiting.firstIndex(where: { $0.message == id }) { return (waiting.remove(at: index), nil) }
        return source.map { (KeptTexts.Edit(message: id, base: $0, text: $0, atMs: atMs), $0) }
    }

    /// As of `ComposerModel`.
    func drop() {
        isDropped = true
        (waiting, asking, seen, deleting, changed) = ([], nil, nil, [:], {})
        if isOpen { close() }
        room = nil
    }
}

extension MessageEdit: CustomReflectable {
    /// `dump` would print what was typed.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
