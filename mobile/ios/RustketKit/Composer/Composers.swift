import RustketCore

/// The composers of one account, one for each room and each thread, each with a line of its own: a page's model ends
/// when somebody leaves the page, the text does not, nor what is on its way. What outlives them is in the `TextStore`.
@MainActor
final class Composers {
    struct Desk: Unprinted {
        let composer: ComposerModel
        let edit: MessageEdit
        let line: OutLine
        let texts: RoomTexts
        let tellers: ReplyTellers
    }

    private var desks: [Chat: Desk] = [:]
    private var isInFront = true
    private var isOnline = false
    private let store: TextStore
    private let tellers = ReplyTellers()
    private let clock: ModelClock
    private let time: (any SendingTime)?
    private let log: @Sendable (String) -> Void
    /// Nil: nobody tells what the core has, or the account has closed.
    private var outbox: CoreOutbox?
    private var marked: Set<Chat> = []
    /// Since the disk refuses: the rooms and threads whose field has said it, and whether `onUnsaved` was told.
    private var said: Set<Chat> = []
    private var isTold = false
    /// The person has agreed to the removal of the workspace, with what is typed there.
    private var isLeaving = false
    /// The rooms that the server's whole list had the last time, and what came since; nil: it is not known.
    private var listed: Set<String>?
    /// The rooms of whose end the person was told.
    private var toldGone: Set<String> = []
    private var coreWord: TextStore.CoreWord
    /// Messages of threads that are gone whose texts are in the room's composer: the core is to forget them. By rooms.
    private var given: [String: Set<String>] = [:]
    /// The texts from the disk are on their way into the composers.
    private var isOpening = false

    /// The rooms in which a text of the person's waits are others.
    var onMarks: @MainActor (Set<String>) -> Void = { _ in }
    /// The threads of this room in which one waits are others: `threads(of:)`.
    var onThreads: @MainActor (String) -> Void = { _ in }
    /// What waits in a thread may be another one: `waiting(in:)`.
    var onTexts: @MainActor () -> Void = {}
    /// True: the disk refuses, and something would go with the process of which no field tells. False: that is over.
    var onUnsaved: @MainActor (Bool) -> Void = { _ in }
    /// A message went with its room, and nothing has told of the room's end. Nil: its name is not known.
    var onRoomGone: @MainActor (String?) -> Void = { _ in }
    /// The room or the thread is on top of all pages.
    var isOnTop: @MainActor (Chat) -> Bool = { _ in true }

    init(
        clock: ModelClock = .system, time: (any SendingTime)? = nil, store: TextStore? = nil,
        log: @escaping @Sendable (String) -> Void
    ) {
        self.clock = clock
        self.time = time
        self.log = log
        let store = store ?? TextStore(clock: clock, log: log)
        self.store = store
        coreWord = store.coreWord
        store.opened = { [weak self] in self?.opened() }
        store.changed = { [weak self] in self?.changed() }
        store.refused = { [weak self] in self?.lookForUnsaved() }
        store.isHeard = { [weak self] in self?.has($0) { $0.isWatched } == true }
        store.handedOn = { [weak self] in self?.desks[$0]?.texts.asksForLeft() }
        store.wentWithRoom = { [weak self] message in
            guard let self, toldGone.insert(message.rid).inserted else { return }
            onRoomGone(message.roomName)
        }
    }

    /// Makes an id for a new message; nil: the account has closed.
    func makeIds(_ newId: @escaping @MainActor () -> String?) { store.newId = newId }

    /// For a store that was made with `asksCore`.
    func ask(_ core: @escaping CoreOutbox.Ask) {
        let outbox = CoreOutbox(core, store: store, clock: clock, log: log)
        self.outbox = outbox
        store.unwatched = { [weak outbox] in outbox?.look() }
    }

    /// The same one until the texts are taken away.
    func desk(_ chat: Chat) -> Desk {
        if let desk = desks[chat] { return desk }
        let composer = ComposerModel(before: { [store] in await store.saved() }, log: log)
        let line = OutLine(clock: clock, time: time, isInFront: isInFront)
        let edit = MessageEdit()
        let texts = RoomTexts(
            chat, store, composer, edit, clock: clock, isOnline: isOnline, isInFront: isInFront, log: log)
        composer.keeper = texts
        line.keeper = texts
        if chat.thread == nil {
            texts.opens = { [weak self] in self?.discardGiven(chat.rid) }
            texts.threads = { [weak self] in self?.threadsWithoutPage(chat.rid) ?? [] }
            texts.threadIsGone = { [weak self] in self?.threadIsGone(Chat(rid: chat.rid, thread: $0)) }
        } else {
            texts.goesOn = { [weak self] in
                // While somebody tries to open it once more the text stays under the fingers.
                if let self, !isOnTop(chat) { threadIsGone(chat) }
            }
            texts.unheard = { [weak self] in self?.desks[chat.room]?.texts.looksForThreads() }
        }
        let desk = Desk(composer: composer, edit: edit, line: line, texts: texts, tellers: tellers)
        desks[chat] = desk
        return desk
    }

    func of(_ chat: Chat) -> ComposerModel { desk(chat).composer }

    /// Whether it is so of the room or of a thread of it.
    private func has(_ rid: String, _ isSo: (RoomTexts) -> Bool) -> Bool {
        desks.contains { $0.key.rid == rid && isSo($0.value.texts) }
    }

    /// The person has said yes to its deletion on the page of `chat`: the room's other pages take it as said there.
    func deletes(_ message: String, in chat: Chat) {
        for (other, desk) in desks where other.rid == chat.rid && other != chat { desk.edit.deletes(message) }
    }

    /// The person has deleted this message, which can be shown in the room and in its thread: its edit ends in both.
    func deleted(_ message: String, in rid: String) {
        for (chat, desk) in desks where chat.rid == rid { desk.edit.deleted(message) }
    }

    /// The thread is not there any more, and nobody can reach what was typed for it: the messages that failed and its
    /// draft stand in front of what the room's composer has, in their order and without their quotes. One that the core
    /// has taken and may still send is the core's. Also when more of it comes later, as a message that was at its call.
    func threadIsGone(_ thread: Chat) {
        guard !isOpening else { return }
        let (from, to) = (desk(thread), desk(thread.room))
        // One that is tried again in the room may be on its way by now.
        to.texts.looksAgain()
        let failed = store.failed(thread)
        let texts = failed.map(\.text) + [from.composer.givesAll()]
        let text = texts.reversed().reduce("") { ComposerText.back($1, $0) }
        if !text.isEmpty { to.composer.restore(Written(text: text, quotes: [])) }
        from.edit.threadIsGone()
        store.threadIsGone(thread, back: failed.map(\.number), to.composer.whole)
        let ids = failed.compactMap(\.id)
        guard !ids.isEmpty else { return }
        given[thread.rid, default: []].formUnion(ids)
        discardGiven(thread.rid)
    }

    /// The page of the thread is not there any more. It may have been a try to open one that is gone.
    func left(_ thread: Chat) { desks[thread]?.texts.movesOn() }

    /// The threads of the room in which a text waits and that would not hear of their end: one that somebody has a handle
    /// of does, and one that is on top is being opened.
    private func threadsWithoutPage(_ rid: String) -> Set<String> {
        store.threadsWithTexts(rid).filter {
            let thread = Chat(rid: rid, thread: $0)
            return !isOnTop(thread) && desks[thread]?.texts.isWatched != true
        }
    }

    /// Once the disk has their texts: the core's copy is the only other one.
    private func discardGiven(_ rid: String) {
        guard given[rid] != nil else { return }
        Task {
            // However long it takes: a disk that is slow has the old file still.
            await store.save().value
            guard let ids = given[rid], !store.isRefused || store.secrecy(rid) == .secret else { return }
            if desks[Chat(rid: rid)]?.texts.discard(ids) == true { given[rid] = nil }
        }
    }

    private func opened() {
        isOpening = true
        for desk in desks.values { desk.texts.opened() }
        isOpening = false
        for thread in store.goneThreads where !isOnTop(thread) { threadIsGone(thread) }
    }

    private func changed() {
        let isOtherWord = coreWord != store.coreWord
        coreWord = store.coreWord
        for desk in desks.values {
            desk.texts.storeChanged()
            if isOtherWord { desk.texts.asksForLeft() }
        }
        if isTold || !said.isEmpty, isAllSaved { isSaved() }
        defer { onTexts() }
        let (before, chats) = (marked, store.chats)
        guard chats != before else { return }
        marked = chats
        let rooms = Set(chats.map(\.rid))
        if rooms != Set(before.map(\.rid)) { onMarks(rooms) }
        for rid in Set(chats.symmetricDifference(before).filter { $0.thread != nil }.map(\.rid)) { onThreads(rid) }
    }

    /// The threads of a room in which a text of the person's waits, by their ids.
    func threads(of rid: String) -> Set<String> { Set(marked.lazy.filter { $0.rid == rid }.compactMap(\.thread)) }

    /// The texts of the person's that wait in the threads of a room, for their rows.
    func waiting(in rid: String) -> [WaitingText] { store.waiting(rid) }

    /// After a try that has failed. The field of a page tells of its draft, never of a message. While nobody is signed
    /// in the page belongs to the sign-in: whoever comes back is told, with the next try.
    private func lookForUnsaved() {
        guard store.owners.isKnown, !isLeaving else { return }
        // The store tries again after the answer.
        if store.hasToAsk { outbox?.look() }
        let (drafts, messages) = unsaved()
        said.formUnion(drafts.filter(saysSo))
        guard !isTold, !messages.isEmpty || !drafts.isSubset(of: said) else { return }
        isTold = true
        onUnsaved(true)
    }

    /// What belongs to a room that is not in the list any more nobody could read, but for one that is open by a link.
    private func isThere(_ rid: String) -> Bool { listed?.contains(rid) ?? true || has(rid) { $0.isOpen } }

    private func unsaved(goingToo: Bool = false) -> (drafts: Set<Chat>, messages: Set<Chat>) {
        let all = store.unsaved(
            desks.mapValues(\.composer.whole.text), edited: desks.mapValues(\.edit.kept), goingToo: goingToo)
        return (all.drafts.filter { isThere($0.rid) }, all.messages.filter { isThere($0.rid) })
    }

    /// Also when the disk refuses still. A message on its way does not count as saved, or each try would tell anew.
    private var isAllSaved: Bool {
        let (drafts, messages) = unsaved(goingToo: true)
        return drafts.isEmpty && messages.isEmpty
    }

    /// Nothing is at risk any more.
    private func isSaved() {
        said = []
        guard isTold else { return }
        isTold = false
        onUnsaved(false)
    }

    /// Over the field stands that its text goes with the app, and somebody can see it.
    private func saysSo(_ chat: Chat) -> Bool {
        guard let desk = desks[chat], desk.texts.isOpen, isOnTop(chat) else { return false }
        return desk.edit.isOpen ? desk.edit.saysKept : desk.composer.saysKept
    }

    // What the account tells

    /// The app came to the front or went to the background.
    func scene(inFront: Bool) {
        let isBack = inFront && !isInFront
        isInFront = inFront
        for desk in desks.values {
            desk.line.scene(inFront: inFront)
            desk.texts.isInFront = inFront
        }
        // Whether a message is on the core's disk by now has no number, and the last answer may be an error.
        if isBack { outbox?.look() }
    }

    func online(_ on: Bool) {
        isOnline = on
        for desk in desks.values { desk.texts.isOnline = on }
    }

    /// Any list says which rooms are encrypted; the whole one of the server also which are there.
    func take(_ list: RoomListSnapshot) {
        let rows = list.sections.flatMap(\.rooms)
        for row in rows { store.saw(row.rid, rowIsEncrypted: row.encrypted) }
        let rids = Set(rows.map(\.rid))
        // One that came back can end again.
        toldGone.subtract(rids.subtracting(listed ?? []))
        guard list.loaded, list.revision > 0, SpokenRules.said(list.filter) == nil else {
            listed?.formUnion(rids)
            return
        }
        listed = rids
        store.forgetMissing(in: rids) { has($0) { $0.isOpen } }
    }

    /// A page, or whoever waited for a message there, has told that the room is gone, and its messages with it.
    func saidGone(_ rid: String) {
        toldGone.insert(rid)
        store.saidLost(rid)
    }

    /// The room is about to be said to be gone: `TextStore.losesMessage`.
    func losesMessage(_ rid: String, hasEnded: Bool) -> Bool { store.losesMessage(rid, hasEnded: hasEnded) }

    /// `AccountSnapshot.keptRevision` of the newest state. To be told before `signedIn`, which asks by itself.
    func coreKeeps(_ number: UInt64) { outbox?.take(number) }

    func entered() { store.entered() }

    func signedIn(_ user: String) {
        store.signedIn(user)
        outbox?.begin()
    }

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
    /// before, also of a session that has ended; and whatever the core would send, also in a room that is hidden or
    /// with no copy here. Until it has said what it has, each copy may be such a one. In doubt both.
    func lostTexts() -> Set<LeaveLoss> {
        if store.isUnread || store.hasTextsOfNobody { return [.drafts, .messages] }
        // Also typed before it is known by whom.
        let typed = desks.filter { !FieldRules.isBlank($0.value.composer.whole.text) || !$0.value.edit.kept.isEmpty }
            .map(\.key.rid)
        var lost: Set<LeaveLoss> = []
        if store.draftRooms.union(typed).contains(where: isThere) { lost.insert(.drafts) }
        let copies = store.messageRooms
        let isCounted = store.coreWord == .known ? copies.contains(where: isThere) : !copies.isEmpty
        if isCounted || store.coreHasUnsent || store.isCoreUnread { lost.insert(.messages) }
        return lost
    }

    // How it ends

    /// The server has ended the session, or somebody else is here now: the store has everything before the composers
    /// are emptied, for the same person only.
    func sessionEnded() {
        outbox?.ended()
        store.sessionEnded(desks.mapValues(\.composer.whole), edited: desks.mapValues(\.edit.kept))
        drop()
        // The next list may be somebody else's.
        (listed, toldGone) = (nil, [])
    }

    /// The person has signed out: nothing stays, and nothing is written until somebody signs in.
    func signedOut() {
        outbox?.ended()
        store.signedOut()
        isSaved()
        drop()
        (isLeaving, listed, toldGone) = (false, nil, [])
    }

    /// Of `signedOut()`; not for long.
    func deleted() async { await store.deleted() }

    /// Before the workspace is removed. The texts stay in memory: the removal can fail.
    func hold() async {
        isLeaving = true
        await store.hold()
    }

    func release() {
        isLeaving = false
        store.release()
        outbox?.look()
    }

    /// The app's model ends; `idle()` ends when all is written.
    func close() {
        save()
        outbox?.ended()
        outbox = nil
        // A question under way holds the outbox still.
        store.unwatched = {}
        drop()
    }

    func idle() async { await store.idle() }

    /// The memory is emptied, and nothing goes out any more.
    private func drop() {
        let all = desks.values
        (desks, given) = ([:], [:])
        // The composers first: what the lines break off then brings no text back.
        for desk in all { desk.texts.drop() }
        for desk in all { desk.composer.drop() }
        for desk in all { desk.edit.drop() }
        for desk in all { desk.line.drop() }
    }
}

extension Composers: CustomReflectable {
    /// `dump` would print the rooms.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
