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
    private var threads: Set<Chat> = []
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
    /// The threads that are gone whose texts the core was asked for and has not given back yet.
    private var recovering: Set<Chat> = []
    /// Those that it has refused to, with the opening of the room (`RoomTexts.openings`) in which it did.
    private var refused: [Chat: Int] = [:]
    /// The texts from the disk are on their way into the composers.
    private var isOpening = false

    /// The rooms in which a text of the person's waits are others.
    var onMarks: @MainActor (Set<String>) -> Void = { _ in }
    /// The threads of this room in which one waits are others: `threads(of:)`, `hasThreads(in:)`.
    var onThreads: @MainActor (String) -> Void = { _ in }
    /// What waits in a thread may be another one: `waiting(in:)`.
    var onTexts: @MainActor () -> Void = {}
    /// True: the disk refuses, and something would go with the process of which no field tells. False: that is over.
    var onUnsaved: @MainActor (Bool) -> Void = { _ in }
    /// A message went with its room, and nothing has told of the room's end. Nil: its name is not known.
    var onRoomGone: @MainActor (String?) -> Void = { _ in }
    /// The words that stand with the files chosen in a thread that is gone; the files go.
    var wordsWithFiles: @MainActor (Chat) -> String? = { _ in nil }
    /// The rooms that the server's whole list has.
    var onListed: @MainActor (Set<String>) -> Void = { _ in }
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
        let edit = MessageEdit(clock: clock)
        let texts = RoomTexts(
            chat, store, composer, edit, clock: clock, isOnline: isOnline, isInFront: isInFront, log: log)
        composer.keeper = texts
        line.keeper = texts
        if chat.thread == nil {
            texts.opens = { [weak self] in
                // A page hears of its threads only once it is open.
                self?.onThreads(chat.rid)
                self?.recoversGone(in: chat.rid)
            }
            texts.threads = { [weak self] in self?.threadsWithoutPage(chat.rid) ?? [] }
            texts.threadIsGone = { [weak self] in self?.threadIsGone(Chat(rid: chat.rid, thread: $0)) }
        } else {
            // It was there again: what the core refused before says nothing of its next end.
            texts.opens = { [weak self] in self?.refused[chat] = nil }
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

    /// The thread is not there any more, and nobody can reach what was typed for it: it goes to the room's composer. Also
    /// when more of it comes later, as a message that was at its call.
    func threadIsGone(_ thread: Chat) {
        guard !isOpening else { return }
        if let words = wordsWithFiles(thread) { of(thread).restore(Written(text: words, quotes: [])) }
        desk(thread).edit.threadIsGone()
        // First, or a message that the room asks the server for could come before them.
        recovers(thread)
        store.threadIsGone(thread)
    }

    /// Of the room, or of all: what waited for the room, for the disk or for the core's word that a reply has failed.
    private func recoversGone(in rid: String? = nil) {
        for thread in store.goneThreads where rid ?? thread.rid == thread.rid && !isOnTop(thread) { recovers(thread) }
    }

    /// The replies that failed there and the draft stand in front of what the room's composer has, once the core has
    /// given them back. Until then all stays where it is, on the disk too: with the thread. The core throws its copies
    /// away with its answer, and one step here takes ours into the room, so that a process that ends between the two
    /// finds each text once.
    private func recovers(_ thread: Chat) {
        guard let id = thread.thread, !recovering.contains(thread) else { return }
        let (from, to) = (desk(thread), desk(thread.room))
        let whole = from.composer.whole
        // The core's own draft may be older: it hears of none once the thread's handle has ended.
        let draft = FieldRules.isBlank(whole.text) ? "" : whole.text
        guard !draft.isEmpty || store.hasFailed(thread) else {
            if whole != .none {
                from.composer.isEmptied()
                store.typed(thread, .none)
                // No reply waits for it any more.
                store.threadIsGone(thread)
            }
            return
        }
        // The core writes nothing in the background: what it throws away there comes back in the next process.
        guard isInFront else { return }
        let opening = to.texts.openings
        guard to.texts.isOpen, refused[thread] != opening, let asked = store.recovers(thread) else { return }
        recovering.insert(thread)
        // The core would write it into its draft of the room.
        let isSecret = store.isSecret(thread)
        Task {
            let answer: Result<String?, any Error>
            do {
                let given = try await to.texts.recover(id, draft: isSecret ? "" : draft)
                let own = isSecret && !draft.isEmpty ? [FieldRules.trimmed(draft)] : []
                answer = .success((([given].compactMap(\.self)) + own).joined(separator: "\n"))
            } catch {
                answer = .failure(error)
            }
            // Whoever typed it is not signed in any more.
            guard desks[thread]?.composer === from.composer else { return }
            recovering.remove(thread)
            switch answer {
            case .success(let text): recovered(thread, asked, text ?? "", whole: whole.text)
            case .failure(let error):
                log("texts of a deleted thread not given back: \(ErrorName.of(error))")
                refused[thread] = opening
                store.notRecovered(thread, asked)
                // The room may be open anew.
                if !isOnTop(thread) { recovers(thread) }
            }
        }
    }

    /// `whole`: what stood in the thread's composer at the question.
    private func recovered(_ thread: Chat, _ asked: TextStore.Asked, _ text: String, whole: String) {
        let (from, to) = (desk(thread), desk(thread.room))
        // Else it stays there, under the fingers or with what came since, and follows as a whole.
        let isAll = from.composer.whole.text == whole && !isOnTop(thread)
        let moved = isAll ? text : Self.replies(in: text, before: whole)
        if isAll { from.composer.isEmptied() }
        if !moved.isEmpty { to.composer.restore(Written(text: moved, quotes: [])) }
        store.recovered(thread, asked, in: text, draft: isAll, to.composer.whole)
        to.texts.giveDraft()
        to.texts.emptiesDraft()
    }

    /// The core's answer without the draft that it was given.
    private static func replies(in text: String, before draft: String) -> String {
        let (all, last) = (text.unicodeScalars, FieldRules.trimmed(draft).unicodeScalars)
        guard !last.isEmpty, all.reversed().starts(with: last.reversed()) else { return text }
        return FieldRules.trimmed(String(all.dropLast(last.count)))
    }

    /// The page of the thread is not there any more. It may have been a try to open one that is gone.
    func left(_ thread: Chat) {
        desks[thread]?.texts.movesOn()
        recoversGone(in: thread.rid)
    }

    /// The threads of the room in which a text waits and that would not hear of their end: one that somebody has a handle
    /// of does, and one that is on top is being opened.
    private func threadsWithoutPage(_ rid: String) -> Set<String> {
        store.threadsWithTexts(rid).filter {
            let thread = Chat(rid: rid, thread: $0)
            return !isOnTop(thread) && desks[thread]?.texts.isWatched != true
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
        if !isOpening { recoversGone() }
        if isTold || !said.isEmpty, isAllSaved { isSaved() }
        defer { onTexts() }
        let (before, old) = (marked, threads)
        (marked, threads) = (store.chats, store.threads)
        guard marked != before || threads != old else { return }
        let rooms = Set(marked.map(\.rid))
        if rooms != Set(before.map(\.rid)) { onMarks(rooms) }
        let others = marked.symmetricDifference(before).filter { $0.thread != nil }
        for rid in Set(others.union(threads.symmetricDifference(old)).map(\.rid)) { onThreads(rid) }
    }

    /// The threads of a room in which a text of the person's waits, by their ids. A reply that the core has is not one:
    /// the row of the first message tells of it.
    func threads(of rid: String) -> Set<String> { Set(marked.lazy.filter { $0.rid == rid }.compactMap(\.thread)) }

    /// There is one, or a reply that the core has and did not send.
    func hasThreads(in rid: String) -> Bool { threads.contains { $0.rid == rid } }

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
        if isBack {
            outbox?.look()
            recoversGone()
        }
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
        onListed(rids)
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
        (desks, recovering, refused) = ([:], [], [:])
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
