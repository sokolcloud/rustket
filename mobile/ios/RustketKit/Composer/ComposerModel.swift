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
    /// Long enough for a ring on the button. Observed.
    var isLasting: Bool { get }
    /// The core has said that the room is not there any more.
    var isGone: Bool { get }
    /// The room as last published.
    func snapshot() -> TimelineSnapshot
    /// At the tap: what is tapped later goes out later.
    func takePlace() -> Int
    /// Loads older pages until these messages are there, or one of them is gone.
    func load(_ quotes: [Quote]) async -> QuotePages.End
    func stopLoading()
    /// Through `SendCall`, once it is this one's turn, also when the room is left meanwhile.
    /// `newId`: the message's id; nil: the core makes it.
    func send(_ message: Written, as newId: String?, at place: Int) async throws -> String
    /// Once for each `takePlace`, when the text is where it belongs.
    func leave(_ place: Int, _ end: OutEnd)
}

/// The text typed in one room, with the messages that it quotes. It outlives the room's page. A text leaves it only when
/// it is in the timeline; one that does not get there stands in front of what was typed since, and so do its quotes.
///
/// The field owns the text while somebody types and tells of each change. Whoever owns the field writes `text` with
/// `version` into it, in the same turn in which `version` grew, and calls `fieldIsNew()` first for each new field:
/// `FieldLink` does both.
@MainActor
@Observable
public final class ComposerModel {
    public enum State: Hashable, Sendable {
        case ready
        /// A message waits for the older pages with what it quotes. Its text and quotes stand here until it goes out.
        case loading
        /// A message was taken from the field and is not in the timeline yet.
        case taking
        /// Something of the room is on its way.
        case waiting
    }

    public enum Choice: Sendable {
        case added
        /// It is quoted already, and nothing has changed.
        case there
        /// `QuoteRules.most` are quoted.
        case full
    }

    /// The person's last choice of a message, also of one that was quoted already.
    public struct Chosen: Equatable, Sendable, Unprinted {
        public let id: String
        /// Another one with each choice.
        public let number: Int
    }

    public private(set) var chosen: Chosen?
    /// In the order in which they were chosen, each message once.
    public private(set) var quotes: [Quote] = []
    /// Why the last message came back. It stays until the text or the quotes are others.
    public private(set) var error: LocalizedText?
    /// Of the quotes those that made the last message come back: they are not there any more. As long as `error`.
    public private(set) var gone: Set<String> = []
    /// Grows with each `error`: the same sentence twice is two of them.
    public private(set) var failures = 0
    /// Grows with each message that is in the timeline now: the list goes to its end.
    public private(set) var sent = 0

    /// For good, by `drop()`: it takes nothing more, and "Send" is off. Whoever writes in the room again has another one.
    public private(set) var isDropped = false
    /// A message from before is not confirmed, and nobody could be asked for it yet. Set by `RoomTexts`, as is the next.
    var isUnconfirmed = false
    /// The room is encrypted, or was when this was typed: what stands here is not on the disk.
    var isInMemoryOnly = false
    /// The room was encrypted already as it was typed: nobody has to be told there (`KeptTexts.Secret`).
    var isTypedInSecret = false
    /// The disk took or gave nothing when it was tried last (`TextStore.isRefused`).
    var isRefusedByDisk = false
    /// The file has the text as it stands here.
    var isOnDisk = false

    /// "Also send to channel" of a thread. It stays with the text while the app runs.
    private var alsoSend = AlsoSendBox()
    private var content = ComposerText()
    private var isTaking = false
    private var loading: Loading?
    private var out: (any RoomOut)?

    /// A tap on "Send" that waits for older pages. Whatever changes meanwhile ends it.
    private struct Loading: Unprinted {
        let number: Int
        let place: Int
        let out: any RoomOut
        /// What stood here at the tap.
        let message: Written
        /// The pages are there, and the room's keys are not.
        var isLoaded = false
    }

    /// The words of a message for its bar, of the newest page.
    @ObservationIgnored private var words: @MainActor (String) -> QuoteWords? = { _ in nil }
    /// The newest field.
    @ObservationIgnored weak var link: FieldLink?
    @ObservationIgnored var keeper: (any ComposerKeeper)?
    /// The person has typed, tapped "Send", or chosen or removed a quote. Nothing that the app writes here itself.
    @ObservationIgnored var acted: @MainActor () -> Void = {}
    /// The message that was taken, until the call has returned.
    @ObservationIgnored private(set) var inFlight: Written?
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
        if loading != nil { return .loading }
        if isTaking { return .taking }
        return out?.isBusy == true ? .waiting : .ready
    }

    /// "Send" shows that it waits by a ring; until then it is only off.
    public var hasRing: Bool { state != .ready && out?.isLasting == true }

    public var canSend: Bool { out != nil && state == .ready && !FieldRules.isBlank(text) }

    /// Why the last message came back, else what the text that stands there waits for. Which sentence is shown says
    /// `ComposerNote`.
    public var note: LocalizedText? {
        if let error { return error }
        if loading != nil { return L10n.mobile_composer_quote_loading }
        if isUnconfirmed { return L10n.mobile_composer_unsent_waiting }
        return out?.isSlow == true && !FieldRules.isBlank(text) ? L10n.mobile_composer_waits : nil
    }

    /// Beside a text that stands there without a field: it goes with the process.
    public var keptNote: LocalizedText? {
        guard isInMemoryOnly || isRefusedByDisk && !isOnDisk, !FieldRules.isBlank(text) else { return nil }
        return isInMemoryOnly && !isTypedInSecret
            ? L10n.mobile_composer_kept_memory : L10n.mobile_composer_kept_until_closed
    }

    /// The note stands there: nothing that goes before it does (`ComposerNote`).
    var saysKept: Bool { keptNote != nil && error == nil && loading == nil }

    /// Whatever is typed here goes with the process.
    public var isKeptNowhere: Bool { isInMemoryOnly || isRefusedByDisk }

    /// The text with a word that is being composed, and the quotes.
    var whole: Written { Written(text: content.whole, quotes: quotes, alsoToRoom: alsoSend.isOn) }

    // The room

    func open(_ out: any RoomOut) {
        guard !isDropped else { return }
        self.out = out
        // What the person has not chosen follows the server's word anew with each page.
        if !alsoSend.isChosen { alsoSend = AlsoSendBox() }
    }

    /// The room was left. Nothing when it is open again already.
    func leave(_ out: any RoomOut) {
        guard self.out === out else { return }
        self.out = nil
        guard let loading else { return }
        self.loading = nil
        // Only in a later turn somebody listens who tells that it was not sent (`LeftRooms`).
        Task { out.leave(loading.place, .cameBack(isCertain: true)) }
    }

    /// The room as it was published. Where nobody can write any more nothing waits to be sent.
    func saw(_ header: RoomHeader) {
        guard let loading else { return }
        switch ComposerLine.of(header) {
        case .field: if loading.isLoaded { loaded(loading, .loaded) }
        // It ends by itself, and the tap counts still.
        case .held: break
        case .unknown, .question, .closed: stopLoading()
        }
    }

    // Of a thread

    var isAlsoToRoom: Bool { alsoSend.isOn }

    func thread(_ thread: ThreadInfo?) {
        var next = alsoSend
        next.says(thread?.alsoSendDefault)
        if next != alsoSend { alsoSend = next }
    }

    func setAlsoToRoom(_ on: Bool) {
        guard !isDropped else { return }
        acted()
        alsoSend.set(on)
        stopLoading()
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
        let before = content.whole
        let isOther = content.typed(text, base: base, withWord: withWord)
        if content.whole != before { acted() }
        if isOther { forgetError() }
        if isOther || content.isComposing { stopLoading() }
        keeper?.changed()
        link?.tell()
    }

    /// The tap on "Send". The field has given its text away and is empty. What may not go out now, or was not seen as a
    /// whole, is written into it again. `seen`: the ids of the quotes whose bars stand on the page, in their order; nil:
    /// the tap does not count. `onlyEncrypted`: it was made under the closed lock.
    public func send(_ text: String, base: UInt64, seen: [String]?, onlyEncrypted: Bool) {
        guard !isDropped else { return }
        acted()
        defer { link?.tell() }
        let (old, room) = (content.text, out?.snapshot())
        let mayGo =
            state == .ready && !FieldRules.isBlank(text) && ComposerLine.of(room?.header) == .field
            && seen == quotes.map(\.id)
        let waits = mayGo && room.map { QuoteRules.needPages(quotes, in: $0) } ?? false
        // What a tap without that would do.
        var tried = content
        let loads = waits && tried.sent(text, base: base, mayGo: true) == nil
        if let back = content.sent(text, base: base, mayGo: mayGo && !waits) {
            if back != old {
                forgetError()
                stopLoading()
            }
            keeper?.changed()
            if loads, let out { load(out, onlyEncrypted) }
            return
        }
        guard let out, let room else { return }
        goes(text, (alsoSend.tap(), onlyEncrypted), out, room, out.takePlace())
    }

    /// The field has given `text` away. `tap`: the box and the lock as they were then.
    private func goes(
        _ text: String, _ tap: (also: Bool, onlyEncrypted: Bool), _ out: any RoomOut, _ room: TimelineSnapshot,
        _ place: Int
    ) {
        let message = Written(text: text, quotes: quotes, alsoToRoom: tap.also, onlyEncrypted: tap.onlyEncrypted)
        forgetError()
        quotes = []
        inFlight = message
        isTaking = true
        number += 1
        let (number, known) = (number, Set(room.rows.map(\.id)))
        let kept = keeper?.took(message)
        Task { out.leave(place, await take(message, out, place, known, number, kept)) }
    }

    // The quotes

    /// Nil: nobody writes here any more.
    func choose(_ quote: Quote) -> Choice? {
        guard !isDropped else { return nil }
        acted()
        let next = Chosen(id: quote.id, number: (chosen?.number ?? 0) + 1)
        if quotes.contains(where: { $0.id == quote.id }) {
            chosen = next
            return .there
        }
        guard !isFull(for: quote.id) else { return .full }
        quotes.append(quote)
        chosen = next
        quotesChanged()
        return .added
    }

    /// With those on their way, which may come back.
    func isFull(for id: String) -> Bool {
        Set((inFlight?.quotes ?? []).map(\.id) + quotes.map(\.id) + [id]).count > QuoteRules.most
    }

    public func removeQuote(_ id: String) {
        guard !isDropped, let index = quotes.firstIndex(where: { $0.id == id }) else { return }
        acted()
        quotes.remove(at: index)
        quotesChanged()
    }

    private func quotesChanged() {
        forgetError()
        stopLoading()
        keeper?.changed()
    }

    /// `words`: of the messages as a page shows them now. It is asked for each quote that has none, or a name alone.
    func look(_ words: @escaping @MainActor (String) -> QuoteWords?) {
        self.words = words
        nameQuotes()
    }

    private func nameQuotes() {
        for index in quotes.indices where quotes[index].words?.excerpt == nil {
            if let new = words(quotes[index].id), new != quotes[index].words { quotes[index].words = new }
        }
    }

    // The older pages

    /// Text and quotes stay where they are until all pages are there.
    private func load(_ out: any RoomOut, _ onlyEncrypted: Bool) {
        forgetError()
        number += 1
        let number = number
        loading = Loading(
            number: number, place: out.takePlace(), out: out,
            message: Written(
                text: content.text, quotes: quotes, alsoToRoom: alsoSend.tap(), onlyEncrypted: onlyEncrypted))
        Task {
            guard let loading, loading.number == number else { return }
            let end = await out.load(loading.message.quotes)
            if self.loading?.number == number { loaded(loading, end) }
        }
    }

    /// There is no tap now: what a tap asks is asked again, but for the room's rest, which this one's own place
    /// disturbs, and for the quotes, which the pages have just answered.
    private func loaded(_ loading: Loading, _ end: QuotePages.End) {
        let room = loading.out.snapshot()
        if end == .loaded, ComposerLine.of(room.header) == .held {
            self.loading?.isLoaded = true
            return
        }
        guard end == .loaded, out === loading.out, !content.isComposing, whole.isSame(as: loading.message),
            ComposerLine.of(room.header) == .field
        else {
            if end == .failed { says(L10n.mobile_composer_quote_not_loaded) }
            return stopLoading()
        }
        self.loading = nil
        defer { link?.tell() }
        let text = content.text
        guard content.sent(text, base: content.version, mayGo: true) == nil else {
            return loading.out.leave(loading.place, .cameBack(isCertain: true))
        }
        goes(
            text, (loading.message.alsoToRoom, loading.message.onlyEncrypted), loading.out, room, loading.place)
    }

    /// "Cancel", and whatever else ends the waiting: nothing goes out, and nothing has to come back.
    public func stopLoading() {
        guard let loading else { return }
        self.loading = nil
        loading.out.stopLoading()
        loading.out.leave(loading.place, .cameBack(isCertain: true))
    }

    private func take(
        _ message: Written, _ out: any RoomOut, _ place: Int, _ known: Set<String>, _ number: Int,
        _ kept: Int?
    ) async -> OutEnd {
        await before()
        // Dropped meanwhile: nothing of it goes out.
        guard number == self.number else { return .gone() }
        do {
            let id = try await out.send(message, as: kept.flatMap { keeper?.newId($0) }, at: place)
            // Also when the text was dropped meanwhile: the store has it.
            if let kept { keeper?.noted(kept, id, in: out.snapshot()) }
            guard number == self.number else { return .gone() }
            settle()
            sent += 1
            alsoSend.sent(out.snapshot().thread?.alsoSendDefault)
            return .gone()
        } catch {
            guard number == self.number else { return .gone() }
            settle()
            return failed(error, message, out, known, kept)
        }
    }

    private func settle() {
        inFlight = nil
        isTaking = false
    }

    private func failed(
        _ error: any Error, _ message: Written, _ out: any RoomOut, _ known: Set<String>, _ kept: Int?
    ) -> OutEnd {
        defer { link?.tell() }
        // First, or the text of a room that is encrypted by now would be written.
        let room = out.snapshot()
        if error is NotWritable {
            comesBack(message, kept)
            return .cameBack(isCertain: true)
        }
        if error is TooLate {
            says(L10n.room_timeline_not_sent)
            comesBack(message, kept)
            return .cameBack(isCertain: true)
        }
        log("message not taken: \(ErrorName.of(error))")
        let isCertain = SendFailure.isCertain(error)
        let newId = kept.flatMap { keeper?.newId($0) }
        if let why = SendFailure.lessSecret(error, onlyEncrypted: message.onlyEncrypted) {
            says(why)
        } else if isCertain, Self.isSaidByLine(error, room.header) {
            forgetError()
        } else if isCertain {
            let (quoting, notLoaded) = (!message.quotes.isEmpty, QuoteRules.needPages(message.quotes, in: room))
            says(
                SendFailure.text(
                    error, send: room.header.send, isGone: out.isGone, quoting: quoting, notLoaded: notLoaded))
            if self.error == L10n.mobile_composer_quote_unavailable {
                gone = Set(message.quotes.filter { QuoteRules.place($0, in: room) == .gone }.map(\.id))
            }
        } else if let row = room.rows.first(where: {
            $0.id == newId || newId == nil && (!known.contains($0.id) && Self.isMade($0, of: message.text))
        }) {
            sent += 1
            alsoSend.sent(room.thread?.alsoSendDefault)
            if let kept { keeper?.noted(kept, row.id, in: room) }
            return .gone(row: row.id)
        } else {
            says(L10n.mobile_composer_came_back_unsure)
        }
        comesBack(message, kept)
        return .cameBack(isCertain: isCertain)
    }

    private func comesBack(_ message: Written, _ kept: Int?) {
        stands(message)
        if message.alsoToRoom != alsoSend.isOn { alsoSend.set(message.alsoToRoom) }
        if let kept { keeper?.returned(kept) } else { keeper?.changed() }
    }

    // From the store

    /// The draft of an earlier process or session. What was typed since stands behind it.
    func restore(_ draft: Written) {
        stopLoading()
        stands(draft)
        link?.tell()
    }

    /// In front of what is here.
    private func stands(_ message: Written) {
        content.comesBack(message.text)
        quotes = QuoteRules.back(message.quotes, quotes)
        nameQuotes()
    }

    /// The thread is gone: its text belongs to the room, and nothing else stays here. A message at its call may still
    /// come back.
    func isEmptied() {
        forgetError()
        content.clear()
        (quotes, chosen, alsoSend) = ([], nil, AlsoSendBox())
        link?.tell()
    }

    /// A message from before that is not in the room, or of which nobody knows it.
    func returns(_ message: Written, isCertain: Bool) {
        // Of several the one that may have gone out is said.
        if isCertain, error != L10n.mobile_composer_came_back_unsure {
            says(L10n.mobile_composer_came_back)
        } else {
            says(L10n.mobile_composer_came_back_unsure)
        }
        restore(message)
    }

    private func says(_ sentence: LocalizedText) {
        error = sentence
        gone = []
        failures += 1
        link?.fails()
    }

    private func forgetError() {
        if error != nil { error = nil }
        if !gone.isEmpty { gone = [] }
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
        stopLoading()
        number += 1
        settle()
        forgetError()
        isUnconfirmed = false
        out = nil
        words = { _ in nil }
        content.clear()
        quotes = []
        alsoSend = AlsoSendBox()
        chosen = nil
        link?.tell()
    }
}

extension ComposerModel: CustomReflectable {
    /// `dump` would print what was typed.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
