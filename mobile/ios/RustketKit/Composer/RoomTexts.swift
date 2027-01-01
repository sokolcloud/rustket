import RustketCore

/// Whoever keeps the texts of a page beyond its composer (`RoomTexts`). Each is told in the turn in which the text
/// changes hands.
@MainActor
protocol ComposerKeeper: AnyObject {
    /// The composer's text is another one, or the word in it that is being composed, or what it quotes.
    func changed()
    /// A message has taken text and quotes. Its number for what follows; nil: it is not kept.
    func took(_ message: Written) -> Int?
    /// The id with which it goes out; nil: the core makes it.
    func newId(_ number: Int) -> String?
    /// The core has made a row of it. `room`: as it is now.
    func noted(_ number: Int, _ id: String, in room: TimelineSnapshot)
    /// The text of the message stands in the composer again.
    func returned(_ number: Int)
}

/// Joins one page's composer, its rows, the store and the core's draft: here a text changes hands. It lives as long as
/// the composer.
@MainActor
final class RoomTexts: ComposerKeeper, RoomWatch {
    private let chat: Chat
    private let store: TextStore
    private unowned let composer: ComposerModel
    private unowned let edit: MessageEdit
    private let clock: ModelClock
    private let log: @Sendable (String) -> Void
    private let coreDraft: CoreDraft
    /// While a page has the room open.
    private var unsent: Unsent?
    /// Of a room, for as long.
    private var missing: MissingThreads?
    /// Of that page: a message from before stands in the field again.
    private var cameBack: @MainActor (LeftEnd) -> Void = { _ in }
    /// A page has the room, or whoever waits for a message there after it was left.
    private(set) var isWatched = false
    /// While a page has it open.
    private var calls: (any RoomCalls)?
    private var tracker: CallTracker?
    /// How often a page has opened it.
    private(set) var openings = 0
    /// A page has the room.
    var opens: @MainActor () -> Void = {}
    /// Of a room: its threads whose first message is asked for once the room does not show it, and what is done with the
    /// texts of one that is gone.
    var threads: @MainActor () -> Set<String> = { [] }
    var threadIsGone: @MainActor (String) -> Void = { _ in }
    /// The last handle of the page is gone.
    var unheard: @MainActor () -> Void = {}
    /// Something is here again of a thread that is gone.
    var goesOn: @MainActor () -> Void = {}
    /// Whoever typed here is not signed in any more.
    private var isDropped = false
    /// The account is online.
    var isOnline: Bool {
        didSet {
            guard isOnline != oldValue else { return }
            unsent?.online(isOnline)
            wentOnline(isOnline)
            looksForThreads()
        }
    }
    /// What is typed in the page's field from now on is no secret any more, as what stood there until now was.
    var freed: @MainActor () -> Void = {}
    private var wasSecret = false
    /// Of the page that has the room open.
    var wentOnline: @MainActor (Bool) -> Void = { _ in }
    /// The app is not in the background.
    var isInFront: Bool { didSet { looksForThreads() } }

    init(
        _ chat: Chat, _ store: TextStore, _ composer: ComposerModel, _ edit: MessageEdit, clock: ModelClock,
        isOnline: Bool, isInFront: Bool, log: @escaping @Sendable (String) -> Void
    ) {
        self.chat = chat
        self.store = store
        (self.composer, self.edit) = (composer, edit)
        self.clock = clock
        (self.isOnline, self.isInFront) = (isOnline, isInFront)
        self.log = log
        coreDraft = CoreDraft(clock: clock)
        secretFollows()
        composer.isRefusedByDisk = store.isRefused
        if let draft = store.draft(chat) { composer.restore(draft) }
        secretFollows()
        composer.isOnDisk = store.isOnDisk(chat, composer.whole.text)
        edit.restore(store.edits(chat))
        edit.changed = { [weak self] in self?.editChanged() }
        editFollows()
    }

    var isOpen: Bool { unsent != nil }

    /// The file has been read, or its owner is back: what it holds stands in front of what was typed since.
    func opened() {
        let hasText = !composer.whole.text.isEmpty
        if let draft = store.draft(chat) { composer.restore(draft) }
        changed()
        edit.restore(store.edits(chat), hasText: hasText)
        editChanged()
        unsent?.go()
    }

    // From the composer

    func changed() {
        guard !isDropped else { return }
        store.typed(chat, composer.whole)
        secretFollows()
        followed()
        movesOn()
    }

    /// Of a thread that is gone.
    func movesOn() {
        if store.goneThreads.contains(chat), composer.whole != .none || !edit.kept.isEmpty { goesOn() }
    }

    // From the edit

    private func editChanged() {
        guard !isDropped else { return }
        store.edited(chat, edit.kept)
        editFollows()
    }

    /// As `storeChanged` for the composer.
    private func editFollows() {
        if store.secrecy(chat.rid) == .secret { edit.isSecret() }
        let isInMemoryOnly = store.secrecy(chat.rid) == .secret || edit.secret != nil
        if edit.isInMemoryOnly != isInMemoryOnly { edit.isInMemoryOnly = isInMemoryOnly }
        if edit.isRefusedByDisk != store.isRefused { edit.isRefusedByDisk = store.isRefused }
        let isOnDisk = edit.isChanged && edit.kept.first.map { store.isOnDisk(chat, $0) } ?? false
        if edit.isOnDisk != isOnDisk { edit.isOnDisk = isOnDisk }
    }

    /// The core's draft knows no quotes, and never an edit.
    private func followed() { coreDraft.follow(store.isSecret(chat) ? "" : composer.text) }

    private func secretFollows() {
        let secret = store.secret(chat)
        let isInMemoryOnly = store.secrecy(chat.rid) == .secret || secret != nil
        if composer.isInMemoryOnly != isInMemoryOnly { composer.isInMemoryOnly = isInMemoryOnly }
        if composer.isTypedInSecret != (secret == .typed) { composer.isTypedInSecret = secret == .typed }
        let isSecret = store.isSecret(chat)
        let isFreed = wasSecret && !isSecret
        wasSecret = isSecret
        if isFreed { freed() }
    }

    /// What stands in the page's field is not for the person's other devices, nor for another app.
    var staysHere: Bool {
        edit.isOpen ? store.secrecy(chat.rid) != .plain || edit.secret != nil : store.isSecret(chat)
    }

    /// Nor is a message of the person's that the server does not have.
    func staysHere(unsent id: String) -> Bool { store.isSecret(chat.rid, unsent: id) }

    func took(_ message: Written) -> Int? {
        guard !isDropped else { return nil }
        defer {
            secretFollows()
            followed()
        }
        return store.took(chat, message, rest: composer.whole)
    }

    func newId(_ number: Int) -> String? { store.newId(number) }

    func noted(_ number: Int, _ id: String, in room: TimelineSnapshot) {
        store.noted(number, id, isWatched: isWatched)
        // Its end may have come before its id. The handle of the call may be closed, and `room` the last it had: the
        // one that is open now knows better, and while nobody watches only what was sent counts.
        store.saw(chat, isWatched ? (unsent?.now ?? room).rows : room.rows.filter { $0.delivery == .sent })
    }

    func returned(_ number: Int) {
        guard !isDropped else { return }
        store.returned(number, chat, composer.whole)
        changed()
    }

    // From the room's line

    func saw(_ room: TimelineSnapshot, isFresh: Bool) -> Bool {
        let isDoubted = store.saw(chat.rid, room.header, isFresh: isFresh)
        store.saw(chat, room.rows)
        return isDoubted
    }

    func discarded(_ id: String) { if let number = store.number(chat, id: id) { store.ended(number) } }

    func watched(_ on: Bool) {
        isWatched = on
        guard !on else { return }
        store.unwatched(chat)
        unheard()
    }

    /// What is known of the room's encryption, or whether the disk takes anything, may have changed.
    func storeChanged() {
        guard !isDropped else { return }
        // The store has none before the file was read.
        store.marks(chat, composer.whole.text, .turned)
        secretFollows()
        if composer.isRefusedByDisk != store.isRefused { composer.isRefusedByDisk = store.isRefused }
        let isOnDisk = store.isOnDisk(chat, composer.whole.text)
        if composer.isOnDisk != isOnDisk { composer.isOnDisk = isOnDisk }
        editFollows()
        followed()
        looksForThreads()
    }

    /// It may be known now what the core has, or something was left behind here.
    func asksForLeft() { unsent?.go() }

    /// Whether the first message of a thread is asked for may have changed.
    func looksForThreads() { missing?.go() }

    /// Of a room: takes from the core what was written in this thread, which is gone (`RoomCalls.recoverThread`).
    /// `draft`: the thread's field, also when it is empty.
    func recover(_ thread: String, draft: String) async throws -> String? {
        guard let calls, let tracker else { throw FfiError.UnknownRoom }
        coreDraft.give()
        return try await tracker.run { try await calls.recoverThread(thread, draft: draft) }
    }

    // The page

    func open(
        _ calls: any RoomCalls, tracker: CallTracker, cameBack: @escaping @MainActor (LeftEnd) -> Void = { _ in },
        threadGone: @escaping @MainActor () -> Void = {}, room: @escaping @MainActor () -> TimelineSnapshot?
    ) {
        guard !isDropped else { return }
        self.cameBack = cameBack
        (self.calls, self.tracker) = (calls, tracker)
        openings += 1
        store.threadIsBack(chat)
        followed()
        coreDraft.open(calls)
        unsent = Unsent(self, calls, tracker: tracker, clock: clock, isOnline: isOnline, room: room, log: log)
        unsent?.go()
        if chat.thread == nil {
            missing = MissingThreads(
                calls, tracker: tracker, threads: { [weak self] in self?.askable ?? [] },
                isGone: { [weak self] in
                    self?.threadIsGone($0)
                    threadGone()
                }, log: log)
        }
        opens()
    }

    private var askable: Set<String> { isOnline && isInFront ? threads() : [] }

    func look(_ room: TimelineSnapshot) {
        unsent?.look(room)
        missing?.look(room)
    }

    /// The room is about to be left.
    func close() {
        coreDraft.close()
        unsent?.end()
        missing?.end()
        (unsent, missing, calls, tracker, cameBack) = (nil, nil, nil, nil, { _ in })
        if composer.isUnconfirmed { composer.isUnconfirmed = false }
    }

    func giveDraft() { coreDraft.give() }

    /// The core has put into its draft of the room what it has given back.
    func emptiesDraft() { if store.isSecret(chat) { coreDraft.empties() } }

    func drop() {
        isDropped = true
        coreDraft.drop()
        close()
    }

    // For `Unsent`

    var left: [TextStore.Message] { isDropped ? [] : store.left(chat) }

    /// Once it is known what the core has, that is not to be asked for, nor does it come back.
    var coreWord: TextStore.CoreWord { store.coreWord }

    func isUnconfirmed(_ on: Bool) { if !isDropped, composer.isUnconfirmed != on { composer.isUnconfirmed = on } }

    /// The server has the message.
    func found(_ message: TextStore.Message) { store.ended(message.number) }

    /// Its text stands in the field again, and its quotes over it.
    func comesBack(_ message: TextStore.Message, isCertain: Bool) {
        composer.returns(message.written, isCertain: isCertain)
        returned(message.number)
        cameBack(isCertain ? .notSent : .maybeSent)
    }
}

extension RoomTexts: CustomReflectable {
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
