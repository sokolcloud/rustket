import Observation
import RustketCore

/// What became of a text that a composer took.
enum OutEnd {
    /// It is a row, or nobody wants it any more. `row`: one that the call did not name.
    case gone(row: String? = nil)
    /// It is in the field again. `isCertain`: it was not sent.
    case cameBack(isCertain: Bool)
}

/// What a composer needs of its open room: whether something is on its way there, and somebody who makes the call.
@MainActor
protocol RoomOut: AnyObject {
    /// A message or a retry of the room is on its way or waits for its turn. Observed; true from `takePlace` until the
    /// row has settled.
    var isBusy: Bool { get }
    /// It has been so for a while. Observed.
    var isSlow: Bool { get }
    /// The core has said that the room is not there any more.
    var isGone: Bool { get }
    /// The room as last published.
    func snapshot() -> TimelineSnapshot
    /// At the tap: what is tapped later goes out later.
    func takePlace() -> Int
    /// Through `SendCall`, once it is this one's turn, also when the room is left meanwhile.
    func send(_ text: String, at place: Int) async throws -> String
    /// Once for each `takePlace`, when the text is where it belongs.
    func leave(_ place: Int, _ end: OutEnd)
}

/// Whoever keeps the texts of a room beyond its composer (`RoomTexts`). Each is told in the turn in which the text
/// changes hands.
@MainActor
protocol ComposerKeeper: AnyObject {
    /// The composer's text is another one, or the word in it that is being composed.
    func changed()
    /// A message has taken `text`. Its number for what follows; nil: it is not kept.
    func took(_ text: String) -> Int?
    /// The core has made a row of it. `room`: as it is now.
    func noted(_ number: Int, _ id: String, in room: TimelineSnapshot)
    /// The text of the message stands in the composer again.
    func returned(_ number: Int)
}

/// The text typed in one room. It outlives the room's page. A text leaves it only when it is in the timeline; one that
/// does not get there stands in front of what was typed since.
///
/// The field owns the text while somebody types and tells of each change. Whoever owns the field writes `text` with
/// `version` into it, in the same turn in which `version` grew, and calls `fieldIsNew()` first for each new field:
/// `FieldLink` does both.
@MainActor
@Observable
public final class ComposerModel {
    public enum State: Hashable, Sendable {
        case ready
        /// A message was taken from the field and is not in the timeline yet.
        case taking
        /// Something of the room is on its way.
        case waiting
    }

    /// Why the last message came back. It stays until the text is another one.
    public private(set) var error: LocalizedText?
    /// Grows with each `error`: the same sentence twice is two of them.
    public private(set) var failures = 0
    /// Grows with each message that is in the timeline now: the list goes to its end.
    public private(set) var sent = 0

    /// For good, by `drop()`: it takes nothing more, and "Send" is off. Whoever writes in the room again has another one.
    public private(set) var isDropped = false
    /// A message from before is not confirmed, and nobody could be asked for it yet. Set by `RoomTexts`, as is the next.
    var isUnconfirmed = false
    /// The room is encrypted: what stands here is not on the disk.
    var isInMemoryOnly = false
    /// The disk took or gave nothing when it was tried last (`TextStore.isRefused`).
    var isRefusedByDisk = false

    private var content = ComposerText()
    private var isTaking = false
    private var out: (any RoomOut)?

    /// The newest field.
    @ObservationIgnored weak var link: FieldLink?
    @ObservationIgnored var keeper: (any ComposerKeeper)?
    /// The message that was taken, until the call has returned.
    @ObservationIgnored private(set) var inFlight: String?
    /// Another one after each send and after `drop()`: the answer to an older one counts no more.
    @ObservationIgnored private var number = 0
    @ObservationIgnored private let before: @MainActor () async -> Void
    @ObservationIgnored private let log: @Sendable (String) -> Void

    /// `before` is awaited after a text was taken and before its call.
    init(before: @escaping @MainActor () async -> Void = {}, log: @escaping @Sendable (String) -> Void) {
        self.before = before
        self.log = log
    }

    public var text: String { content.text }
    public var version: UInt64 { content.version }

    public var state: State {
        if isTaking { return .taking }
        return out?.isBusy == true ? .waiting : .ready
    }

    public var canSend: Bool { out != nil && state == .ready && !FieldRules.isBlank(text) }

    /// Why the last message came back, else what a text that stands there waits for. Which sentence is shown says
    /// `ComposerNote`.
    public var note: LocalizedText? {
        if let error { return error }
        if isUnconfirmed { return L10n.mobile_composer_unsent_waiting }
        return out?.isSlow == true && !FieldRules.isBlank(text) ? L10n.mobile_composer_waits : nil
    }

    /// Beside a text that stands there without a field: it goes with the process.
    public var keptNote: LocalizedText? {
        guard isInMemoryOnly || isRefusedByDisk, !FieldRules.isBlank(text) else { return nil }
        return isInMemoryOnly ? L10n.mobile_composer_kept_memory : L10n.mobile_composer_kept_until_closed
    }

    /// The text with a word that is being composed.
    var whole: String { content.whole }

    // The room

    func open(_ out: any RoomOut) {
        if !isDropped { self.out = out }
    }

    /// The room was left. Nothing when it is open again already.
    func leave(_ out: any RoomOut) {
        if self.out === out { self.out = nil }
    }

    // The field

    public func fieldIsNew() {
        if !isDropped { content.fieldIsNew() }
    }

    /// The newest field goes, and none comes in its place: a word that was being composed there belongs to the text.
    func fieldEnds() {
        guard content.isComposing else { return }
        content.fieldIsNew()
        keeper?.changed()
    }

    /// The person changed the text of a field that was written last with the version `base`. `withWord`: that text with
    /// the word that is being composed; nil: there is none.
    public func typed(_ text: String, base: UInt64, withWord: String? = nil) {
        guard !isDropped else { return }
        if content.typed(text, base: base, withWord: withWord) { error = nil }
        keeper?.changed()
        link?.tell()
    }

    /// The tap on "Send". The field has given its text away and is empty. What may not go out now, or was not seen as a
    /// whole, is written into it again.
    public func send(_ text: String, base: UInt64) {
        guard !isDropped else { return }
        defer { link?.tell() }
        let (old, room) = (content.text, out?.snapshot())
        let mayGo = state == .ready && !FieldRules.isBlank(text) && ComposerLine.of(room?.header) == .field
        if let back = content.sent(text, base: base, mayGo: mayGo) {
            if back != old { error = nil }
            keeper?.changed()
            return
        }
        guard let out, let room else { return }
        error = nil
        inFlight = text
        isTaking = true
        number += 1
        let (number, known, place) = (number, Set(room.rows.map(\.id)), out.takePlace())
        let kept = keeper?.took(text)
        Task { out.leave(place, await take(text, out, place, known, number, kept)) }
    }

    private func take(
        _ text: String, _ out: any RoomOut, _ place: Int, _ known: Set<String>, _ number: Int,
        _ kept: Int?
    ) async -> OutEnd {
        await before()
        // Dropped meanwhile: nothing of it goes out.
        guard number == self.number else { return .gone() }
        do {
            let id = try await out.send(text, at: place)
            // Also when the text was dropped meanwhile: the store has it.
            if let kept { keeper?.noted(kept, id, in: out.snapshot()) }
            guard number == self.number else { return .gone() }
            settle()
            sent += 1
            return .gone()
        } catch {
            guard number == self.number else { return .gone() }
            settle()
            return failed(error, text, out, known, kept)
        }
    }

    private func settle() {
        inFlight = nil
        isTaking = false
    }

    private func failed(
        _ error: any Error, _ text: String, _ out: any RoomOut, _ known: Set<String>, _ kept: Int?
    ) -> OutEnd {
        defer { link?.tell() }
        // First, or the text of a room that is encrypted by now would be written.
        let room = out.snapshot()
        if error is NotWritable {
            comesBack(text, kept)
            return .cameBack(isCertain: true)
        }
        if error is TooLate {
            says(L10n.room_timeline_not_sent)
            comesBack(text, kept)
            return .cameBack(isCertain: true)
        }
        log("message not taken: \(ErrorName.of(error))")
        let isCertain = SendFailure.isCertain(error)
        if isCertain, Self.isSaidByLine(error, room.header) {
            self.error = nil
        } else if isCertain {
            says(SendFailure.text(error, send: room.header.send, isGone: out.isGone))
        } else if let row = room.rows.first(where: { !known.contains($0.id) && Self.isMade($0, of: text) }) {
            sent += 1
            if let kept { keeper?.noted(kept, row.id, in: room) }
            return .gone(row: row.id)
        } else {
            says(L10n.mobile_composer_came_back_unsure)
        }
        comesBack(text, kept)
        return .cameBack(isCertain: isCertain)
    }

    private func comesBack(_ text: String, _ kept: Int?) {
        content.comesBack(text)
        if let kept { keeper?.returned(kept) } else { keeper?.changed() }
    }

    // From the store

    /// The draft of an earlier process or session. What was typed since stands behind it.
    func restore(_ text: String) {
        content.comesBack(text)
        link?.tell()
    }

    /// A message from before that is not in the room, or of which nobody knows it.
    func returns(_ text: String, isCertain: Bool) {
        // Of several the one that may have gone out is said.
        if isCertain, error != L10n.mobile_composer_came_back_unsure {
            says(L10n.mobile_composer_came_back)
        } else {
            says(L10n.mobile_composer_came_back_unsure)
        }
        restore(text)
    }

    private func says(_ sentence: LocalizedText) {
        error = sentence
        failures += 1
    }

    /// What the encryption asks for stands in place of the field, as the question does. Over the field, which is there
    /// again only once that is done, it would be wrong.
    private static func isSaidByLine(_ error: any Error, _ header: RoomHeader) -> Bool {
        guard case .encryptionRequired? = (error as? FfiError)?.info().kind else { return false }
        return ComposerLine.of(header) != .field
    }

    /// An own message that has not settled can only be from here. In doubt it is another one: a text that stands there
    /// twice is no harm, one that is gone is.
    private static func isMade(_ row: MessageRow, of text: String) -> Bool {
        guard row.author.isMe, row.delivery != .sent, case .rich(let rich, _) = row.body else { return false }
        func words(_ text: String) -> [Unicode.Scalar] {
            text.unicodeScalars.filter { !$0.properties.isWhitespace }
        }
        return words(rich.blocks.flatMap(\.spans).map(\.text).joined()) == words(text)
    }

    /// Nobody may see the text any more, as after a sign-out. A message whose call was not made yet does not go out. The
    /// field may tell of a word that was being composed only later.
    func drop() {
        isDropped = true
        number += 1
        settle()
        error = nil
        isUnconfirmed = false
        out = nil
        content.clear()
        link?.tell()
    }
}

extension ComposerModel: CustomReflectable {
    /// `dump` would print what was typed.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
