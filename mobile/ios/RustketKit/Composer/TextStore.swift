import Foundation
import RustketCore

/// What was typed on one workspace and is not on the server: the drafts, the changed edits, and the messages between the
/// tap on "Send" and the server's word. It is the one owner of a text that stands neither in a field nor in a row, and
/// alone writes the file. Each belongs to a room or to one of its threads (`Chat`). A text changes hands within one
/// call here, with what it quotes.
///
/// Whose the texts are is in `TextOwners`; that of a room that is encrypted is in memory only (`RoomSecrecy`), and stays
/// so when the room is not any more (`KeptTexts.Secret`).
@MainActor
final class TextStore {
    typealias Message = KeptTexts.Message

    enum State {
        /// On its way out of this process, or its row is.
        case going
        /// Its row says that it failed, or that it is sent later: it may stay so for hours.
        case stays
        /// The core has it, and no page shows its room: `CoreOutbox` hears of its end.
        case kept
        /// Nobody here waits for its end: `Unsent` finds it out.
        case left
    }

    /// Whether it is known what the core has: what was left behind may be about to go out.
    enum CoreWord {
        /// It was not asked yet, or has not answered yet.
        case waits
        /// It has not answered in time, or with an error.
        case silent
        case known
    }

    /// From a change until it is written.
    static let pause = Duration.milliseconds(500)
    /// How long a message, or somebody who leaves, waits for the disk.
    static let patience = Duration.seconds(1)
    /// How long the texts of a room are kept that is not in the list any more.
    private static let keepsMissing: Int64 = 30 * 24 * 3600 * 1000

    private var drafts: [Chat: KeptTexts.Draft] = [:]
    /// Of the texts that stand in the composers: also before the file was read.
    private var secrets: [Chat: KeptTexts.Secret] = [:]
    /// As `KeptTexts.edits`: the changed ones.
    private var edits: [Chat: [KeptTexts.Edit]] = [:]
    private var messages: [Message] = []
    private var states: [Int: State] = [:]
    /// Those whose row said last that they have failed. The core never sends one again by itself.
    private var failed: Set<Int> = []
    /// A message there belongs to the room, also in the file, unless it has failed. One that may be the core's still
    /// names its thread in memory.
    private(set) var goneThreads: Set<Chat> = []
    /// Those of them whose draft the core has refused to give back: nothing waits for it.
    private var refusedThreads: Set<Chat> = []
    /// The ids of all that the core has named in this session, also of those that are not here, or not yet; and what it
    /// named last as not sent, without those that have ended here since.
    private var known: Set<String> = []
    private var named: [String: CoreMessage] = [:]
    /// Those of which somebody was told that they went with their room: the core names them on, also when it is back.
    private var lost: Set<String> = []
    /// The replies that the core is giving back (`Composers.recovers`): until its answer is here nothing else takes a
    /// copy away or brings it back.
    private var moving: Set<Int> = []
    /// Those about which the core was asked in this session, whether it has answered or not.
    private var answered: Set<Int> = []
    /// Those that were read from the file before the core's first answer. It was asked without them, and yet its answer
    /// counts for them: each is older than the question.
    private var early: Set<Int> = []
    private(set) var coreWord: CoreWord
    /// It has said that it cannot read what it has, and has not answered yet.
    private(set) var isCoreUnread = false
    private var numbers = 0
    private var secrecy: [String: RoomSecrecy] = [:]

    private(set) var owners: TextOwners
    private let server: String
    private let asksCore: Bool
    /// Nil: the texts live as long as the process.
    private let files: (any TextFiles)?
    private let clock: ModelClock
    private let today: @Sendable () -> Date
    private let log: @Sendable (String) -> Void

    private let latest = LatestTexts()
    private var revision = 0
    private var written = 0
    /// What the file holds as far as is known.
    private var onDisk: KeptTexts?
    /// What it may hold of a room whose encryption is not known.
    private var stays = WrittenTexts()
    /// The last try failed, and the log says so.
    private var hasFailed = false
    /// The last look, read or write failed: what is typed now goes with the process. A failed deletion does not count.
    private(set) var isRefused = false
    /// A deletion failed, and nothing was written over the file since: it holds what nobody may find.
    private var hasToDelete = false
    private var isReading = false
    /// Whether there is a file, as far as somebody had to ask before it was known who is here.
    private var hasFile: Bool?
    private var isLooking = false
    private var timer: Task<Void, Never>?
    private var work: Task<Void, Never>?

    /// The texts of whoever is signed in are here now: the composers take theirs.
    var opened: @MainActor () -> Void = {}
    var changed: @MainActor () -> Void = {}
    /// The disk has refused just now, or refuses still when somebody has asked for another try.
    var refused: @MainActor () -> Void = {}
    /// An id for a new message. Nil: nobody gives one any more, and the core would make it.
    var newId: @MainActor () -> String? = { nil }
    /// Nobody here waits any more for messages that the core may have.
    var unwatched: @MainActor () -> Void = {}
    /// Somebody has a handle of the room or of a thread of it, and will hear of its end.
    var isHeard: @MainActor (String) -> Bool = { _ in false }
    /// Messages of a thread that is gone are the room's now, and nobody here waits for them: `left`.
    var handedOn: @MainActor (Chat) -> Void = { _ in }
    /// A message for which nobody here waited went with its room.
    var wentWithRoom: @MainActor (CoreMessage) -> Void = { _ in }

    /// `asksCore`: somebody tells what the core has (`CoreOutbox`).
    init(
        server: String = "", files: (any TextFiles)? = nil, asksCore: Bool = false, clock: ModelClock = .system,
        today: @escaping @Sendable () -> Date = { Date() }, log: @escaping @Sendable (String) -> Void
    ) {
        self.asksCore = asksCore
        coreWord = asksCore ? .waits : .known
        self.server = server
        self.files = files
        self.clock = clock
        self.today = today
        self.log = log
        owners = TextOwners(isRead: files == nil)
    }

    private var now: Int64 { Int64(today().timeIntervalSince1970 * 1000) }

    // The texts of whoever is signed in

    func draft(_ chat: Chat) -> Written? { owners.isOpen ? drafts[chat]?.written : nil }

    /// The composer's text is another one, or what it quotes.
    func typed(_ chat: Chat, _ written: Written) {
        let old = drafts[chat]
        marks(chat, written.text, .typed)
        guard owners.isOpen, setDraft(chat, written) else { return }
        let (text, ids) = (drafts[chat]?.text.isEmpty ?? true, Set((drafts[chat]?.quotes ?? []).map(\.id)))
        // A text that is gone altogether stays in no file, nor does a quote; a text that is another one is new.
        if text && old?.text.isEmpty == false || old?.quotes.allSatisfy({ ids.contains($0.id) }) == false {
            move(.emptied(chat: chat, text: text, keeps: ids))
        }
        change()
        saveSoon()
    }

    func edits(_ chat: Chat) -> [KeptTexts.Edit] { owners.isOpen ? edits[chat] ?? [] : [] }

    /// The changed edits of the page are these now. One that is not there any more has ended, or is as it began.
    func edited(_ chat: Chat, _ next: [KeptTexts.Edit]) {
        let (old, ids) = (edits[chat] ?? [], Set(next.map(\.message)))
        guard owners.isOpen, setEdits(chat, next) else { return }
        let isOver = !old.allSatisfy { ids.contains($0.message) }
        // As a draft that was emptied.
        if isOver { move(.edited(chat: chat, keeps: ids)) }
        change()
        if isOver { save() } else { saveSoon() }
    }

    /// The composer has given `message` to one that goes out, and has `rest` now. Nil: it is not known whose it is.
    func took(_ chat: Chat, _ message: Written, rest: Written) -> Int? {
        guard owners.isKnown else { return nil }
        numbers += 1
        messages.append(
            Message(
                number: numbers, chat: chat, newId: newId(), text: message.text, quotes: message.kept, at: now,
                secret: secrets[chat] ?? (secrecy(chat.rid) == .secret ? .typed : nil)))
        states[numbers] = .going
        marks(chat, rest.text, .typed)
        if owners.isOpen {
            move(.took(chat: chat, number: numbers))
            _ = setDraft(chat, rest)
        }
        change()
        return numbers
    }

    /// The id with which the message goes out: on the disk before its call, so that whoever starts after the end of the
    /// process knows it from one that the core sends.
    func newId(_ number: Int) -> String? { messages.first { $0.number == number }?.newId }

    /// The core has made a row of the message.
    func noted(_ number: Int, _ id: String, isWatched: Bool) {
        guard let index = messages.firstIndex(where: { $0.number == number }) else { return }
        messages[index].id = id
        if !isWatched { states[number] = .left }
        let rooms = handOn()
        change()
        save()
        if !isWatched { unwatched() }
        rooms.forEach(handedOn)
    }

    /// The message is in the composer again, which has `written` now.
    func returned(_ number: Int, _ chat: Chat, _ written: Written) {
        hands(messages.first { $0.number == number }?.secret, to: chat)
        move(.returned(number: number, chat: chat))
        guard remove(number) else { return }
        if owners.isOpen { _ = setDraft(chat, written) }
        change()
        save()
    }

    /// The server has it, or the person has thrown it away.
    func ended(_ number: Int) {
        guard remove(number) else { return }
        change()
        save()
    }

    /// Also of one whose call has not returned yet.
    func number(_ chat: Chat, id: String) -> Int? {
        messages.first { $0.chat == chat && ($0.id == id || $0.newId == id) }?.number
    }

    /// The rows of the page as they are now.
    func saw(_ chat: Chat, _ rows: [MessageRow]) {
        var known: [String: (number: Int, chat: Chat)] = [:]
        for message in messages where message.chat.rid == chat.rid {
            if let id = message.id { known[id] = (message.number, message.chat) }
        }
        guard !known.isEmpty else { return }
        var (isSent, isOther) = (false, false)
        for row in rows {
            guard let (number, owner) = known[row.id] else { continue }
            // A reply that the room shows too can be tried again there.
            if row.isFailed { failed.insert(number) } else { failed.remove(number) }
            guard owner == chat else { continue }
            if row.delivery == .sent {
                isSent = remove(number)
            } else {
                let state = row.isUnsent ? State.stays : .going
                if states[number] != state { (states[number], isOther) = (state, true) }
            }
        }
        if isSent || isOther { change() }
        if isSent { save() } else if isOther { tryAgain() }
    }

    /// The threads in which something of the person's waits: what `chats` has, and the replies that failed, whoever hears
    /// of them, also those that only the core has.
    var threads: Set<Chat> {
        guard owners.isOpen else { return [] }
        let replies = messages.lazy.filter { self.failed.contains($0.number) }.map(\.chat)
        let all = chats.union(replies).union(named.values.lazy.filter(\.waitsForPerson).map(\.chat))
        return all.filter { $0.thread != nil }
    }

    /// Those of the room, by their ids, but for the ones that are known to be gone.
    func threadsWithTexts(_ rid: String) -> Set<String> {
        Set(threads.subtracting(goneThreads).filter { $0.rid == rid }.compactMap(\.thread))
    }

    // A thread that is gone

    /// Its edits go, and its messages belong to the room. The replies that failed and the draft stay with it until the
    /// core has given them back: `recovered`.
    func threadIsGone(_ thread: Chat) {
        goneThreads.insert(thread)
        move(.gone(thread: thread))
        if owners.isOpen { edits[thread] = nil }
        let rooms = handOn()
        change()
        save()
        rooms.forEach(handedOn)
    }

    /// The copies of the replies that failed there. One of before this start can be the room's here, and the core knows
    /// better.
    private func replies(_ thread: Chat) -> [Message] {
        messages.filter { message in
            failed.contains(message.number)
                && (message.chat == thread || message.id.flatMap { named[$0] }?.chat == thread)
        }
    }

    /// The core has something there that it did not send.
    func hasFailed(_ thread: Chat) -> Bool {
        !replies(thread).isEmpty || named.values.contains { $0.waitsForPerson && $0.chat == thread }
    }

    /// What the core is asked to give back of a thread: our copies, and the ids that it had named as not sent.
    struct Asked {
        fileprivate let replies: [Message]
        fileprivate let ids: Set<String>
    }

    /// The core is about to be asked for what these are. Nil: not yet, for it would throw away the only copy of one that
    /// outlives the process, or it is not known whose they are.
    func recovers(_ thread: Chat) -> Asked? {
        let replies = replies(thread)
        let isKept =
            files == nil || secrecy(thread.rid) == .secret
            || replies.allSatisfy { $0.secret != nil || isOnDisk($0) || $0.id.flatMap { named[$0] }?.isOnDisk == false }
        guard owners.isOpen, isKept else { return nil }
        moving.formUnion(replies.map(\.number))
        return Asked(replies: replies, ids: Set(named.filter { $1.waitsForPerson && $1.chat == thread }.keys))
    }

    /// The core has given `text`, and has nothing of the thread any more that had failed by then. The room's composer has
    /// `written` now. A reply that is not in the text was tried again meanwhile; one that is there can have failed before
    /// the core named it. `draft`: that of the thread is in the text, and nothing else stands there.
    func recovered(_ thread: Chat, _ asked: Asked, in text: String, draft: Bool, _ written: Written) {
        let numbers = Set(asked.replies.map(\.number))
        moving.subtract(numbers)
        refusedThreads.remove(thread)
        let lines = "\n\(text)\n"
        let back = messages.filter { message in
            let isUnnamed = message.chat == thread && message.id.map { named[$0] == nil } == true
            return (numbers.contains(message.number) || isUnnamed)
                && lines.contains("\n\(FieldRules.trimmed(message.text))\n")
        }.map(\.number)
        failed.subtract(numbers)
        for id in asked.ids { named[id]?.isFailed = false }
        move(.handedOn(thread: thread, back: back, draft: draft))
        for message in messages where back.contains(message.number) { hands(message.secret, to: thread.room) }
        if draft { hands(secrets.removeValue(forKey: thread), to: thread.room) }
        for number in back { _ = remove(number) }
        if owners.isOpen {
            if draft { drafts[thread] = nil }
            _ = setDraft(thread.room, written)
        }
        // The core may have said meanwhile what became of the others.
        let gone = settle().gone
        let rooms = handOn()
        change()
        save()
        for message in gone { wentWithRoom(message) }
        rooms.forEach(handedOn)
    }

    /// The core has given nothing back. What it has of these is asked for anew: should it have none, they were not thrown
    /// away by the person.
    func notRecovered(_ thread: Chat, _ asked: Asked) {
        moving.subtract(asked.replies.map(\.number))
        refusedThreads.insert(thread)
        for reply in asked.replies where states[reply.number] != nil {
            if let id = reply.id { known.remove(id) }
            answered.remove(reply.number)
            early.remove(reply.number)
            states[reply.number] = .left
        }
        let rooms = handOn()
        if !rooms.isEmpty {
            change()
            save()
        }
        unwatched()
        rooms.forEach(handedOn)
    }

    /// It is there all the same.
    func threadIsBack(_ thread: Chat) {
        goneThreads.remove(thread)
        refusedThreads.remove(thread)
    }

    /// The draft of the thread is still to go to the room: until then the replies stay behind, or it would stand before
    /// them.
    private func waitsForDraft(_ message: Message) -> Bool {
        guard let draft = drafts[message.chat], !refusedThreads.contains(message.chat) else { return false }
        return !FieldRules.isBlank(draft.text)
    }

    /// The messages of the threads that are gone which the core is known not to have: the room asks for them. One that it
    /// is about to send would come back while it goes out.
    private func handOn() -> Set<Chat> {
        var rooms: Set<Chat> = []
        for (index, message) in messages.enumerated()
        where goneThreads.contains(message.chat) && states[message.number] == .left {
            // Of one that failed the core is asked first.
            guard !failed.contains(message.number), !waitsForDraft(message) else { continue }
            let isAnswered = !asksCore || coreWord == .known && answered.contains(message.number)
            guard message.id == nil || isAnswered else { continue }
            messages[index] = message.ofRoom
            rooms.insert(message.chat.room)
        }
        return rooms
    }

    /// Nobody hears of the page's rows any more.
    func unwatched(_ chat: Chat) {
        var (isThere, isOther) = (false, false)
        for message in messages where message.chat == chat && message.id != nil {
            isThere = true
            let state = message.id.map(known.contains) == true ? State.kept : .left
            if states[message.number] != state { (states[message.number], isOther) = (state, true) }
        }
        if isOther {
            changed()
            tryAgain()
        }
        // What the core said of them meanwhile was left to whoever heard of the rows, and it does not say it again.
        if isThere || losesMessage(chat.rid, hasEnded: false) { unwatched() }
    }

    // What the core has

    /// The core's answer would count, also before our file was read.
    var isAskable: Bool { asksCore && owners.isKnown && !owners.isHeld }

    /// Those that the core can name.
    var numbered: Set<Int> { Set(messages.lazy.filter { $0.id != nil }.map(\.number)) }

    /// The core has these. It was asked when `asked` were here. While the workspace is being removed its messages may
    /// go before the removal fails.
    func coreHas(_ kept: [CoreMessage], of asked: Set<Int>) {
        guard isAskable else { return }
        named = Dictionary(
            kept.lazy.filter { !$0.isSettled }.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        known.formUnion(kept.lazy.map(\.id))
        (coreWord, isCoreUnread) = (.known, false)
        let (isOver, gone) = settle()
        let isNew = covers(asked)
        let rooms = handOn()
        change()
        if isOver { save() }
        if isNew { tryAgain() }
        for message in gone { wentWithRoom(message) }
        rooms.forEach(handedOn)
    }

    /// What the core's last answer says of the messages here. One that it had and has no more was sent, or thrown away;
    /// one that it never named may be newer than the question. One whose room is gone nobody could find here again, but
    /// while somebody can still hear of that end it stays: they tell of it first. `gone`: nobody has told of these.
    private func settle() -> (isOver: Bool, gone: [CoreMessage]) {
        var isOver = false
        var gone = named.filter { $1.isRoomGone && !lost.contains($0) && !isHeard($1.rid) }
        for message in messages where !moving.contains(message.number) {
            guard let id = message.id, known.contains(id), let state = states[message.number] else { continue }
            if let now = named[id] {
                guard state == .left || state == .kept else {
                    gone[id] = nil
                    continue
                }
                states[message.number] = .kept
                // Nobody hears of its row, if there is one.
                if now.isFailed { failed.insert(message.number) } else { failed.remove(message.number) }
                guard now.isRoomGone, !isHeard(message.chat.rid) else { continue }
            }
            isOver = remove(message.number) || isOver
        }
        lost.formUnion(gone.keys)
        return (isOver, Array(gone.values))
    }

    /// The core still sends one of these, or lets it fail, whether it is here or not. Not of one that is on its way.
    var coreHasUnsent: Bool {
        let going = messages.filter { states[$0.number] == .going }.compactMap { $0.id ?? $0.newId }
        return named.contains { !$1.isRoomGone && !going.contains($0) }
    }

    /// A message goes with the room of which nobody has told yet, whether it is here or not. `hasEnded`: the room has,
    /// and takes each with it that the server does not have; else only the core's last answer can say so.
    func losesMessage(_ rid: String, hasEnded: Bool) -> Bool {
        named.contains { $1.rid == rid && (hasEnded || $1.isRoomGone) && !lost.contains($0) }
            || hasEnded && ids(rid).contains { $0.map(lost.contains) != true }
    }

    /// It was told that the room is gone, and what is unsent there with it.
    func saidLost(_ rid: String) {
        lost.formUnion(ids(rid).compactMap(\.self))
        lost.formUnion(named.values.lazy.filter { $0.rid == rid }.map(\.id))
    }

    /// Of the messages of the room and its threads that are here; nil: it has none.
    private func ids(_ rid: String) -> [String?] { messages.filter { $0.chat.rid == rid }.map { $0.id ?? $0.newId } }

    /// No answer yet, or an error: what was left behind is marked, since a text that nobody sees is the worse fault.
    /// The same of one that has come since the question. `isUnread`: it cannot read what it has.
    func coreIsSilent(isUnread: Bool = false) {
        guard isAskable else { return }
        if isUnread, coreWord != .known { isCoreUnread = true }
        let isNew = covers(numbered)
        if coreWord == .waits {
            coreWord = .silent
            changed()
        }
        if isNew { tryAgain() }
    }

    /// False: nothing of it is new.
    private func covers(_ asked: Set<Int>) -> Bool {
        let before = answered.count
        answered.formUnion(asked.union(early).intersection(numbered))
        early = []
        return answered.count > before
    }

    /// Those that nobody waits for, the newest first: each comes back in front of the one before.
    func left(_ chat: Chat) -> [Message] {
        guard owners.isOpen else { return [] }
        return messages.reversed().filter {
            $0.chat == chat && states[$0.number] == .left && !moving.contains($0.number)
        }
    }

    /// The rooms in which a text of the person's waits here, in the room itself or in a thread. Quotes alone are none.
    /// The core marks the rooms of its messages itself: until it has said which these are, what was left behind has no
    /// mark, or it would come and go at each start.
    var rooms: Set<String> { Set(chats.map(\.rid)) }

    /// The same, each room and each thread by itself.
    var chats: Set<Chat> { draftChats.union(messageChats { waits(states[$0.number]) }) }

    private func waits(_ state: State?) -> Bool { state == .stays || state == .left && coreWord != .waits }

    /// Of the messages here: also one that was not sent and that the core keeps, of whose row nobody hears.
    private func isUnsent(_ message: Message) -> Bool {
        let state = states[message.number]
        return waits(state) || state == .kept && failed.contains(message.number)
    }

    /// What waits in the threads of the room, one text of each, the newest first: a message before the draft, and the
    /// draft before an edit.
    func waiting(_ rid: String) -> [WaitingText] {
        let chats = draftChats.union(messageChats(isUnsent)).filter { $0.rid == rid }
        let all = chats.compactMap { chat -> (at: Int64, text: WaitingText)? in
            guard let thread = chat.thread else { return nil }
            if let message = messages.last(where: { $0.chat == chat && isUnsent($0) }) {
                let isFailed = failed.contains(message.number)
                return (message.at, WaitingText(thread: thread, text: message.text, isFailed: isFailed))
            }
            if let draft = drafts[chat], !draft.text.isEmpty {
                return (draft.at, WaitingText(thread: thread, text: draft.text, isFailed: false))
            }
            guard let edit = edits[chat]?.max(by: { $0.at < $1.at }) else { return nil }
            return (edit.at, WaitingText(thread: thread, text: edit.text, isFailed: false))
        }
        return all.sorted { ($1.at, $0.text.thread) < ($0.at, $1.text.thread) }.map(\.text)
    }

    /// Of the drafts and the edits.
    var draftRooms: Set<String> { Set(draftChats.map(\.rid)) }

    private var draftChats: Set<Chat> {
        guard owners.isOpen else { return [] }
        return Set(drafts.lazy.filter { !$0.value.text.isEmpty }.map(\.key)).union(edits.keys)
    }

    /// Of the messages that failed, wait or were left behind, never of one that is on its way.
    var messageRooms: Set<String> { Set(messageChats { states[$0.number] != .going }.map(\.rid)) }

    private func messageChats(_ counts: (Message) -> Bool) -> Set<Chat> {
        owners.isOpen ? Set(messages.filter(counts).map(\.chat)) : []
    }

    /// The rooms and threads with something that goes with the process, since the disk refuses: a draft, or a message
    /// that failed, waits or was left behind; with `goingToo` also one that is on its way, which can still come back.
    /// `typed`: what stands in the composers, which is not here before the file was read. What an encrypted room has is
    /// in memory only anyway. A message that the core may have on its disk does not count before it was asked, but with
    /// `goingToo`. `edited`: the edits there, which count as drafts.
    func unsaved(
        _ typed: [Chat: String], edited: [Chat: [KeptTexts.Edit]] = [:], goingToo: Bool = false
    ) -> (drafts: Set<Chat>, messages: Set<Chat>) {
        guard isRefused else { return ([], []) }
        let texts = drafts.mapValues(\.text).merging(typed) { $1 }.filter { chat, text in
            !FieldRules.isBlank(text) && !isSecret(chat) && !isOnDisk(chat, text)
        }
        let waiting = atRisk(goingToo: goingToo).filter { goingToo || !isToBeAsked($0) }
        let changed = edits.merging(edited) { $1 }.filter { chat, all in
            secrecy(chat.rid) == .plain
                && all.contains { $0.secret == nil && !FieldRules.isBlank($0.text) && !isOnDisk(chat, $0) }
        }
        return (Set(texts.keys).union(changed.keys), Set(waiting.map(\.chat)))
    }

    /// The disk refuses a message, and the core was not asked about it yet.
    var hasToAsk: Bool { isRefused && atRisk().contains(where: isToBeAsked) }

    private func isToBeAsked(_ message: Message) -> Bool {
        isAskable && message.id != nil && !answered.contains(message.number)
    }

    private func atRisk(goingToo: Bool = false) -> [Message] {
        messages.filter {
            (goingToo || states[$0.number] != .going) && secrecy($0.chat.rid) == .plain && $0.secret == nil
                && !isOnDisk($0)
                && $0.id.flatMap { named[$0] }?.isOnDisk != true
        }
    }

    /// The file has this text of the page, as far as is known: as its draft, or as the message that has come back. It
    /// is in the field after a new start.
    func isOnDisk(_ chat: Chat, _ text: String) -> Bool {
        guard let onDisk else { return false }
        return onDisk.drafts[chat]?.text == text || stays.drafts[chat]?.text == text
    }

    /// The file has this text of the edit.
    func isOnDisk(_ chat: Chat, _ edit: KeptTexts.Edit) -> Bool {
        guard onDisk != nil, edit.fits else { return false }
        return stays.edits[chat]?.contains { $0.message == edit.message && $0.text == edit.text } == true
    }

    /// Also as the draft that it was.
    private func isOnDisk(_ message: Message) -> Bool {
        onDisk != nil && stays.messages[message.number]?.text == message.text
    }

    /// The file may hold texts that are not in memory. In doubt it does.
    var isUnread: Bool { !owners.isRead && (owners.isKnown || hasFile != false) }

    /// Nobody is signed in, or it is not known who, and there are texts of whoever was: `rooms` does not tell of them.
    var hasTextsOfNobody: Bool {
        !owners.isKnown && !(messages.isEmpty && edits.isEmpty && drafts.values.allSatisfy(\.text.isEmpty))
    }

    // Encrypted rooms

    func secrecy(_ rid: String) -> RoomSecrecy.Level { secrecy[rid]?.level ?? .plain }

    /// Of the text of the page's composer.
    func secret(_ chat: Chat) -> KeptTexts.Secret? { secrets[chat] }

    /// It goes neither to the disk nor to the core's draft.
    func isSecret(_ chat: Chat) -> Bool { secrecy(chat.rid) != .plain || secrets[chat] != nil }

    /// The same of a message that the server does not have, of the room or of a thread of it.
    func isSecret(_ rid: String, unsent id: String) -> Bool {
        secrecy(rid) != .plain
            || messages.contains { $0.chat.rid == rid && ($0.id == id || $0.newId == id) && $0.secret != nil }
    }

    /// The composer of the page has this text now. `as`: what it is when the room is encrypted and it was not one yet.
    func marks(_ chat: Chat, _ text: String, _ secret: KeptTexts.Secret) {
        if FieldRules.isBlank(text) {
            secrets[chat] = nil
        } else if secrecy(chat.rid) == .secret {
            hands(secret, to: chat)
        }
    }

    private func hands(_ secret: KeptTexts.Secret?, to chat: Chat) {
        if let secret, secrets[chat] == nil { secrets[chat] = secret }
    }

    /// The room is encrypted: what is here of it is a secret from now on.
    private func marksAll(_ rid: String) {
        for (chat, draft) in drafts where chat.rid == rid { marks(chat, draft.text, .turned) }
        for index in messages.indices where messages[index].chat.rid == rid && messages[index].secret == nil {
            messages[index].secret = .turned
        }
        for (chat, all) in edits where chat.rid == rid { edits[chat] = all.map { $0.hidden(.turned) } }
    }

    /// True: only a fresh header may say so (`RoomSecrecy`).
    func saw(_ rid: String, _ header: RoomHeader, isFresh: Bool) -> Bool {
        var isDoubted = false
        learn(rid) { isDoubted = $0.saw(header, isFresh: isFresh) }
        return isDoubted
    }

    func saw(_ rid: String, rowIsEncrypted: Bool) {
        if rowIsEncrypted || secrecy[rid] != nil { learn(rid) { $0.saw(rowIsEncrypted: rowIsEncrypted) } }
    }

    private func learn(_ rid: String, _ news: (inout RoomSecrecy) -> Void) {
        var room = secrecy[rid] ?? RoomSecrecy()
        let before = room.level
        news(&room)
        secrecy[rid] = room
        guard room.level != before else { return }
        if room.level == .secret {
            marksAll(rid)
            move(.banned(rid: rid, numbers: Set(messages.filter { $0.chat.rid == rid }.map(\.number))))
        }
        change(isBan: room.level != .plain)
        save()
    }

    /// The whole list as the server has it, without a filter. `isOpen`: a page shows the room. Of a message that the core
    /// has, or may have before it has answered, the core tells.
    func forgetMissing(in rids: Set<String>, isOpen: (String) -> Bool) {
        guard owners.isOpen else { return }
        let oldest = now - Self.keepsMissing
        func isOver(_ rid: String, _ at: Int64) -> Bool { at < oldest && !rids.contains(rid) && !isOpen(rid) }
        func isTheCores(_ message: Message) -> Bool {
            coreWord != .known || message.id.map(known.contains) == true
        }
        let (old, over) = (drafts, messages.filter { !isTheCores($0) && isOver($0.chat.rid, $0.at) })
        drafts = drafts.filter { !isOver($0.rid, $1.at) }
        for message in over { _ = remove(message.number) }
        for chat in old.keys where drafts[chat] == nil { move(.emptied(chat: chat, text: true, keeps: [])) }
        let ended = edits.filter { chat, all in all.allSatisfy { isOver(chat.rid, $0.at) } }.keys
        for chat in ended {
            edits[chat] = nil
            move(.edited(chat: chat, keeps: []))
        }
        guard drafts.count != old.count || !over.isEmpty || !ended.isEmpty else { return }
        change()
        save()
    }

    // Who is signed in

    /// A session has begun; who it is may be known later.
    func entered() {
        guard owners.isClosed else { return }
        owners.entered()
        deleteAgain()
    }

    /// The core does not say who is signed in: whether there is a file is asked once.
    func nobodyKnown() { if hasFile == nil { look() } }

    func signedIn(_ user: String) {
        switch owners.signedIn(user) {
        case .nothing: break
        case .opens:
            deleteAgain()
            open()
        case .reads: read()
        case .deletes:
            forget()
            delete()
            open()
        }
    }

    /// The server has ended the session, or somebody else is here now. `typed`: what stands in the composers; `edited`:
    /// the edits there. It is in the file, for the same person only.
    func sessionEnded(_ typed: [Chat: Written], edited: [Chat: [KeptTexts.Edit]] = [:]) {
        guard !owners.isClosed else { return }
        if owners.isKnown {
            for (chat, written) in typed {
                // What the file holds of the page is not known before it was read.
                let old = owners.isOpen ? nil : drafts[chat]?.written
                _ = setDraft(chat, Written.back(old ?? .none, written))
            }
            for (chat, all) in edited {
                _ = setEdits(chat, owners.isOpen ? all : KeptTexts.Edit.back(edits[chat] ?? [], all))
            }
        }
        for number in states.keys { states[number] = .left }
        moving = []
        // One whose call was under way may have gone out: the server knows it by the id it went with.
        for index in messages.indices where messages[index].id == nil { messages[index].id = messages[index].newId }
        // What the core had went with the session, and was not sent.
        forgetCore()
        owners.sessionEnded()
        change()
        save()
    }

    /// The person signs out: nothing is written until somebody signs in, and nothing stays.
    func signedOut() {
        owners.signedOut()
        forget()
        delete()
    }

    /// The workspace is about to be removed: what is typed is safe, and from then on nothing is written.
    func hold() async {
        await saved()
        owners.isHeld = true
        change(isBan: true)
    }

    func release() {
        guard owners.isHeld else { return }
        owners.isHeld = false
        // The core may have emptied itself for the removal: what it had and has no more was not sent.
        for (number, state) in states where state == .kept { states[number] = .left }
        // What was told of stays told: the session goes on.
        let told = lost
        forgetCore()
        lost = told
        change()
        save()
    }

    /// The app is in front: what the disk has refused may be possible now, a read, a deletion or a write.
    func readAgain() {
        if owners.isKnown, !owners.isRead { read() }
        if hasToDelete { deleteAgain() } else { save() }
    }

    /// Something is at risk that was not before: whether the disk takes it by now is seen before anybody is told.
    func tryAgain() {
        guard isRefused else { return }
        if written < revision, latest.value != nil { save() } else { refused() }
    }

    private func open() {
        opened()
        change()
        // As a rule nothing is new.
        if let texts = latest.value?.texts, texts == onDisk ?? KeptTexts(user: texts.user) {
            written = revision
            // Nor is anything in memory only.
            refuses(false)
        }
        save()
    }

    // In memory

    private func setDraft(_ chat: Chat, _ written: Written) -> Bool {
        let text = FieldRules.isBlank(written.text) ? "" : written.text
        marks(chat, text, .typed)
        let next = KeptTexts.Draft(text: text, quotes: written.kept, at: now)
        guard next.text != drafts[chat]?.text ?? "" || next.quotes != drafts[chat]?.quotes ?? [] else { return false }
        drafts[chat] = next.isEmpty ? nil : next
        return true
    }

    /// False: they are the same. One that is as it was keeps its time.
    private func setEdits(_ chat: Chat, _ next: [KeptTexts.Edit]) -> Bool {
        let old = edits[chat] ?? []
        guard !old.elementsEqual(next, by: { $0.isSame(as: $1) }) else { return false }
        let all = next.map { edit in
            if let same = old.first(where: { $0.isSame(as: edit) }) { return same }
            var new = edit
            new.at = now
            new.secret =
                edit.secret ?? old.first { $0.message == edit.message }?.secret
                ?? (secrecy(chat.rid) == .secret ? .typed : nil)
            return new
        }
        edits[chat] = all.isEmpty ? nil : all
        return true
    }

    private func remove(_ number: Int) -> Bool {
        guard let index = messages.firstIndex(where: { $0.number == number }) else { return false }
        let message = messages.remove(at: index)
        states[number] = nil
        failed.remove(number)
        moving.remove(number)
        if let id = message.id ?? message.newId { named[id] = nil }
        answered.remove(number)
        move(.ended(number: number))
        return true
    }

    private func forgetCore() {
        (known, named, lost, answered, early) = ([], [:], [], [], [])
        (coreWord, isCoreUnread) = (asksCore ? .waits : .known, false)
    }

    private func move(_ move: WrittenTexts.Move) { stays.move(move, after: revision) }

    private func forget() {
        (drafts, messages, states, edits, onDisk) = ([:], [], [:], [:], nil)
        secrets = [:]
        (failed, goneThreads, refusedThreads, moving) = ([], [], [], [])
        forgetCore()
        move(.forgotten)
        timer?.cancel()
        timer = nil
        change(isBan: true)
    }

    private func change(isBan: Bool = false) {
        let next = writable()
        if isBan || next != latest.value?.texts {
            revision += 1
            latest.set(next, revision: revision, isBan: isBan)
        }
        changed()
    }

    /// What may stand in the file now; nil: it is left as it is.
    private func writable() -> KeptTexts? {
        guard let user = owners.writes else { return nil }
        var texts = KeptTexts(user: user)
        for (chat, draft) in drafts {
            switch secrecy(chat.rid) {
            case .plain: if secrets[chat] == nil { texts.drafts[chat] = draft }
            // Nothing new.
            case .unsure: texts.drafts[chat] = stays.drafts[chat]
            case .secret: break
            }
        }
        for (chat, all) in edits {
            switch secrecy(chat.rid) {
            case .plain:
                let plain = all.filter { $0.secret == nil }
                if !plain.isEmpty { texts.edits[chat] = plain }
            case .unsure: texts.edits[chat] = stays.edits[chat]
            case .secret: break
            }
        }
        texts.messages = messages.compactMap { message in
            // One that failed comes back with the draft, any other after it, and each before it: in the next process, too.
            let isOfRoom =
                goneThreads.contains(message.chat) && !failed.contains(message.number) && !waitsForDraft(message)
            let message = isOfRoom ? message.ofRoom : message
            switch secrecy(message.chat.rid) {
            case .plain: return message.secret == nil ? message : nil
            case .unsure:
                var kept = stays.messages[message.number]
                kept?.id = message.id
                kept?.newId = message.newId
                return kept
            case .secret: return nil
            }
        }
        return texts
    }

    // On the disk

    private func saveSoon() {
        guard files != nil, timer == nil, written < revision else { return }
        // From the first change, not after the last: who types without a pause loses no more than this.
        let until = clock.now() + Self.pause
        timer = Task { [weak self, clock] in
            do { try await clock.wait(until) } catch { return }
            guard let self, !Task.isCancelled else { return }
            save()
        }
    }

    /// Ends when the disk has what is here now, or has refused it.
    @discardableResult
    func save() -> Task<Void, Never> {
        timer?.cancel()
        timer = nil
        guard files != nil, written < revision, latest.value != nil else { return work ?? Task {} }
        return next { await $0.writeNow() }
    }

    private func writeNow() async {
        // The one before this has taken it along.
        guard let files, written < revision else { return }
        do {
            return try await write(files)
        } catch {
            failed("saved", error)
        }
        if holdsSecret {
            // The rest is in memory. Without the old file there may also be room for it.
            do {
                try await files.delete(server)
            } catch {
                hasToDelete = true
                return notWritten()
            }
            (onDisk, hasToDelete) = (nil, false)
            // `open()` may have called written what the old file had.
            written = min(written, revision - 1)
            do {
                return try await write(files)
            } catch {
                failed("saved", error)
            }
        }
        notWritten()
    }

    private func write(_ files: any TextFiles) async throws {
        stays.writeBegins()
        guard let value = try await files.write(server, latest) else { return }
        // Also back: `open()` may have called written what this one did not have.
        written = value.revision
        (hasFailed, hasToDelete) = (false, false)
        stays.hold(value.texts, revision: value.revision)
        refuses(false)
        guard owners.holds(value.texts.user) else { return }
        onDisk = value.texts
        guard owners.writes != nil else { return }
        // A room may have become unsure since the bytes were there: what they have of it stays.
        change()
        saveSoon()
    }

    /// The file has a text of a room that is encrypted by now. While nothing may be written it is left as it is: a
    /// removal that fails writes again.
    private var holdsSecret: Bool {
        guard let onDisk, owners.writes != nil else { return false }
        let numbers = Set(messages.lazy.filter { $0.secret != nil }.map(\.number))
        return onDisk.drafts.keys.contains { secrecy($0.rid) == .secret || secrets[$0] != nil }
            || onDisk.messages.contains { secrecy($0.chat.rid) == .secret || numbers.contains($0.number) }
            || onDisk.edits.contains { chat, all in
                secrecy(chat.rid) == .secret || all.contains { isSecret($0.message, in: chat) }
            }
    }

    private func isSecret(_ edit: String, in chat: Chat) -> Bool {
        edits[chat]?.contains { $0.message == edit && $0.secret != nil } == true
    }

    private func notWritten() {
        // With nothing to keep it was a deletion that failed. What `open()` has called written meanwhile is there.
        guard written < revision, let texts = latest.value?.texts, texts != KeptTexts(user: texts.user) else { return }
        refuses(true)
        refused()
    }

    private func refuses(_ on: Bool) {
        guard on != isRefused else { return }
        isRefused = on
        changed()
    }

    /// The same, waited for as long as somebody should have to wait. A full disk stops no message.
    func saved() async {
        guard files != nil, written < revision, latest.value != nil else { return }
        await wait(for: save())
    }

    /// After `signedOut()`, before the server is told.
    func deleted() async { if let work { await wait(for: work) } }

    /// Nothing is under way any more.
    func idle() async {
        while let last = work {
            await last.value
            if work == last { return }
        }
    }

    private func delete() {
        next { await $0.deleteNow() }
    }

    /// The deletion that failed is made up for, whoever is here by now, and what is theirs is written.
    private func deleteAgain() {
        guard hasToDelete else { return }
        next { store in
            // Something was written over it meanwhile, or it is gone.
            guard store.hasToDelete else { return }
            await store.deleteNow()
        }
        save()
    }

    private func deleteNow() async {
        guard let files else { return }
        do {
            try await files.delete(server)
            (hasFailed, hasToDelete) = (false, false)
        } catch {
            hasToDelete = true
            failed("deleted", error)
            return
        }
        // The write before it may have taken what whoever is here now has typed. Within this step: who waits for the
        // deletion waits for that too.
        onDisk = nil
        guard let texts = latest.value?.texts, texts != KeptTexts(user: texts.user) else { return refuses(false) }
        written = min(written, revision - 1)
        await writeNow()
    }

    private func look() {
        guard let files, !owners.isKnown, !owners.isRead, !isLooking else { return }
        isLooking = true
        next { store in
            defer { store.isLooking = false }
            do {
                store.hasFile = try await files.exists(store.server)
                store.refuses(false)
            } catch {
                store.failed("looked for", error)
                store.refuses(true)
            }
        }
    }

    private func read() {
        guard let files, !isReading else { return }
        isReading = true
        next { store in
            defer { store.isReading = false }
            do {
                let texts = try await files.read(store.server)
                store.refuses(false)
                store.took(texts)
            } catch let broken as BrokenTexts {
                store.log("texts not understood: \(broken.why)")
                store.refuses(false)
                store.took(nil)
            } catch {
                // The file stays as it is, and nothing is written over it.
                store.failed("read", error)
                store.refuses(true)
                store.refused()
            }
        }
    }

    /// The file was read. Not for whoever has left meanwhile.
    private func took(_ texts: KeptTexts?) {
        guard let isTheirs = owners.read(user: texts?.user) else { return }
        if let texts, isTheirs {
            for (chat, draft) in texts.drafts {
                guard let since = drafts[chat] else {
                    drafts[chat] = draft
                    continue
                }
                drafts[chat] = KeptTexts.Draft(Written.back(draft.written, since.written), at: since.at)
            }
            for (chat, all) in texts.edits { edits[chat] = KeptTexts.Edit.back(all, edits[chat] ?? []) }
            var before = texts.messages
            for index in before.indices {
                numbers += 1
                before[index].number = numbers
                states[numbers] = .left
            }
            messages = before + messages
            // They are older than the core's answer, which has named all that it had, or will.
            early = Set(before.map(\.number))
            if coreWord == .known { _ = covers([]) }
            let read = KeptTexts(user: texts.user, drafts: texts.drafts, messages: before, edits: texts.edits)
            onDisk = read
            stays.hold(read)
            for (rid, room) in secrecy where room.level == .secret { marksAll(rid) }
        } else if texts != nil {
            delete()
        }
        // The core may have answered before.
        let gone = settle().gone
        open()
        for message in gone { wentWithRoom(message) }
    }

    /// One after the other.
    @discardableResult
    private func next(_ step: @escaping @MainActor (TextStore) async -> Void) -> Task<Void, Never> {
        let before = work
        let task = Task {
            await before?.value
            await step(self)
        }
        work = task
        return task
    }

    private func failed(_ what: String, _ error: any Error) {
        // Once, not with every key.
        if !hasFailed { log("texts not \(what): \(ErrorName.of(error))") }
        hasFailed = true
    }

    private func wait(for work: Task<Void, Never>) async {
        let until = clock.now() + Self.patience
        let first = First<Void>()
        let limit = Task { [clock] in
            try? await clock.wait(until)
            first.come(())
        }
        Task {
            await work.value
            first.come(())
        }
        await first.came()
        limit.cancel()
    }
}

extension TextStore: CustomReflectable {
    /// `dump` would print the texts.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
