import RustketCore

/// The composers of one account, one for each room, each with the room's line: a room's model ends when somebody
/// leaves the room, the text does not, nor what is on its way. What outlives them is in the `TextStore`.
@MainActor
final class Composers {
    struct Desk: Unprinted {
        let composer: ComposerModel
        let line: OutLine
        let texts: RoomTexts
    }

    private var desks: [String: Desk] = [:]
    private var isInFront = true
    private var isOnline = false
    private let store: TextStore
    private let clock: ModelClock
    private let time: (any SendingTime)?
    private let log: @Sendable (String) -> Void
    private var marked: Set<String> = []
    /// Since the disk refuses: the rooms whose field has said it, and whether `onUnsaved` was told.
    private var said: Set<String> = []
    private var isTold = false

    /// The rooms in which a text of the person's waits are others.
    var onMarks: @MainActor (Set<String>) -> Void = { _ in }
    /// True: the disk refuses, and something would go with the process of which no field tells. False: that is over.
    var onUnsaved: @MainActor (Bool) -> Void = { _ in }
    /// The room is on top of all pages.
    var isOnTop: @MainActor (String) -> Bool = { _ in true }
    /// The room is in the list, or it is not known: what belongs to another one nobody could read.
    var isThere: @MainActor (String) -> Bool = { _ in true }

    init(
        clock: ModelClock = .system, time: (any SendingTime)? = nil, store: TextStore? = nil,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.clock = clock
        self.time = time
        self.log = log
        let store = store ?? TextStore(clock: clock, log: log)
        self.store = store
        store.opened = { [weak self] in self?.opened() }
        store.changed = { [weak self] in self?.changed() }
        store.refused = { [weak self] in self?.lookForUnsaved() }
    }

    /// The same one until the texts are taken away.
    func desk(_ rid: String) -> Desk {
        if let desk = desks[rid] { return desk }
        let composer = ComposerModel(before: { [store] in await store.saved() }, log: log)
        let line = OutLine(clock: clock, time: time, isInFront: isInFront)
        let texts = RoomTexts(rid, store, composer, clock: clock, isOnline: isOnline, log: log)
        composer.keeper = texts
        line.keeper = texts
        let desk = Desk(composer: composer, line: line, texts: texts)
        desks[rid] = desk
        return desk
    }

    func of(_ rid: String) -> ComposerModel { desk(rid).composer }

    private func opened() { for desk in desks.values { desk.texts.opened() } }

    private func changed() {
        for desk in desks.values { desk.texts.storeChanged() }
        if !store.isRefused { isSaved() }
        let rooms = store.rooms
        guard rooms != marked else { return }
        marked = rooms
        onMarks(rooms)
    }

    /// After a try that has failed. The field of a room tells of its draft, never of a message.
    private func lookForUnsaved() {
        guard store.isRefused else { return }
        let unsaved = store.unsaved(desks.mapValues(\.composer.whole.text))
        let (drafts, messages) = (unsaved.drafts.filter(isThere), unsaved.messages.filter(isThere))
        said.formUnion(drafts.filter(saysSo))
        guard !isTold, !messages.isEmpty || !drafts.isSubset(of: said) else { return }
        isTold = true
        onUnsaved(true)
    }

    /// Nothing is at risk any more.
    private func isSaved() {
        said = []
        guard isTold else { return }
        isTold = false
        onUnsaved(false)
    }

    /// Over the field stands that its text goes with the app, and somebody can see it.
    private func saysSo(_ rid: String) -> Bool {
        guard let desk = desks[rid], desk.texts.isOpen, isOnTop(rid) else { return false }
        return desk.composer.saysKept
    }

    // What the account tells

    /// The app came to the front or went to the background.
    func scene(inFront: Bool) {
        isInFront = inFront
        for desk in desks.values { desk.line.scene(inFront: inFront) }
    }

    func online(_ on: Bool) {
        isOnline = on
        for desk in desks.values { desk.texts.isOnline = on }
    }

    /// Any list says which rooms are encrypted; the whole one of the server also which are there.
    func take(_ list: RoomListSnapshot) {
        let rows = list.sections.flatMap(\.rooms)
        for row in rows { store.saw(row.rid, rowIsEncrypted: row.encrypted) }
        guard list.loaded, list.revision > 0, SpokenRules.said(list.filter) == nil else { return }
        store.forgetMissing(in: Set(rows.map(\.rid))) { desks[$0]?.texts.isOpen == true }
    }

    func entered() { store.entered() }

    func signedIn(_ user: String) { store.signedIn(user) }

    /// The core says that nobody is signed in, or not yet who.
    func nobodyKnown() { store.nobodyKnown() }

    /// A file that could not be read may be readable now.
    func readAgain() { store.readAgain() }

    /// Whoever is about to leave the app may not come back. Ends when it is on the disk.
    @discardableResult
    func save() -> Task<Void, Never> {
        for desk in desks.values { desk.texts.giveDraft() }
        return store.save()
    }

    /// What of the person's would go with a sign-out or a removal: drafts, and messages that failed, wait or are from
    /// before, also of a session that has ended. In doubt both. `isThere`: the room is still in the list.
    func lostTexts(_ isThere: (String) -> Bool) -> Set<LeaveLoss> {
        if store.isUnread || store.hasTextsOfNobody { return [.drafts, .messages] }
        // Also typed before it is known by whom.
        let typed = desks.filter { !FieldRules.isBlank($0.value.composer.whole.text) }.keys
        var lost: Set<LeaveLoss> = []
        if store.draftRooms.union(typed).contains(where: isThere) { lost.insert(.drafts) }
        if store.messageRooms.contains(where: isThere) { lost.insert(.messages) }
        return lost
    }

    // How it ends

    /// The server has ended the session, or somebody else is here now: the store has everything before the composers
    /// are emptied, for the same person only.
    func sessionEnded() {
        store.sessionEnded(desks.mapValues(\.composer.whole))
        drop()
    }

    /// The person has signed out: nothing stays, and nothing is written until somebody signs in.
    func signedOut() {
        store.signedOut()
        isSaved()
        drop()
    }

    /// Of `signedOut()`; not for long.
    func deleted() async { await store.deleted() }

    /// Before the workspace is removed. The texts stay in memory: the removal can fail.
    func hold() async { await store.hold() }

    func release() { store.release() }

    /// The app's model ends; `idle()` ends when all is written.
    func close() {
        save()
        drop()
    }

    func idle() async { await store.idle() }

    /// The memory is emptied, and nothing goes out any more.
    private func drop() {
        let all = desks.values
        desks = [:]
        // The composers first: what the lines break off then brings no text back.
        for desk in all { desk.texts.drop() }
        for desk in all { desk.composer.drop() }
        for desk in all { desk.line.drop() }
    }
}

extension Composers: CustomReflectable {
    /// `dump` would print the rooms.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
