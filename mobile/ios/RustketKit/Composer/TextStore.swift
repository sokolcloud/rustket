import Foundation
import RustketCore

/// What was typed on one workspace and is not on the server: the drafts, and the messages between the tap on "Send"
/// and the server's word. It is the one owner of a text that stands neither in a field nor in a row, and alone writes
/// the file. A text changes hands within one call here, with what it quotes.
///
/// Whose the texts are is in `TextOwners`; that of a room that is encrypted is in memory only (`RoomSecrecy`).
@MainActor
final class TextStore {
    typealias Message = KeptTexts.Message

    enum State {
        /// On its way out of this process, or its row is.
        case going
        /// Its row says that it failed, or that it is sent later: it may stay so for hours.
        case stays
        /// Nobody here waits for its end: `Unsent` finds it out.
        case left
    }

    /// From a change until it is written.
    static let pause = Duration.milliseconds(500)
    /// How long a message, or somebody who leaves, waits for the disk.
    static let patience = Duration.seconds(1)
    /// How long the texts of a room are kept that is not in the list any more.
    private static let keepsMissing: Int64 = 30 * 24 * 3600 * 1000

    private var drafts: [String: KeptTexts.Draft] = [:]
    private var messages: [Message] = []
    private var states: [Int: State] = [:]
    private var numbers = 0
    private var secrecy: [String: RoomSecrecy] = [:]

    private(set) var owners: TextOwners
    private let server: String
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

    init(
        server: String = "", files: (any TextFiles)? = nil, clock: ModelClock = .system,
        today: @escaping @Sendable () -> Date = { Date() }, log: @escaping @Sendable (String) -> Void
    ) {
        self.server = server
        self.files = files
        self.clock = clock
        self.today = today
        self.log = log
        owners = TextOwners(isRead: files == nil)
    }

    private var now: Int64 { Int64(today().timeIntervalSince1970 * 1000) }

    // The texts of whoever is signed in

    func draft(_ rid: String) -> Written? { owners.isOpen ? drafts[rid]?.written : nil }

    /// The composer's text is another one, or what it quotes.
    func typed(_ rid: String, _ written: Written) {
        let old = drafts[rid]
        guard owners.isOpen, setDraft(rid, written) else { return }
        let (text, ids) = (drafts[rid]?.text.isEmpty ?? true, Set((drafts[rid]?.quotes ?? []).map(\.id)))
        // A text that is gone altogether stays in no file, nor does a quote; a text that is another one is new.
        if text && old?.text.isEmpty == false || old?.quotes.allSatisfy({ ids.contains($0.id) }) == false {
            move(.emptied(rid: rid, text: text, keeps: ids))
        }
        change()
        saveSoon()
    }

    /// The composer has given `message` to one that goes out, and has `rest` now. Nil: it is not known whose it is.
    func took(_ rid: String, _ message: Written, rest: Written) -> Int? {
        guard owners.isKnown else { return nil }
        numbers += 1
        messages.append(Message(number: numbers, rid: rid, text: message.text, quotes: message.kept, at: now))
        states[numbers] = .going
        if owners.isOpen {
            move(.took(rid: rid, number: numbers))
            _ = setDraft(rid, rest)
        }
        change()
        return numbers
    }

    /// The core has made a row of the message.
    func noted(_ number: Int, _ id: String, isWatched: Bool) {
        guard let index = messages.firstIndex(where: { $0.number == number }) else { return }
        messages[index].id = id
        if !isWatched { states[number] = .left }
        change()
        save()
    }

    /// The message is in the composer again, which has `written` now.
    func returned(_ number: Int, _ rid: String, _ written: Written) {
        move(.returned(number: number, rid: rid))
        guard remove(number) else { return }
        if owners.isOpen { _ = setDraft(rid, written) }
        change()
        save()
    }

    /// The server has it, or the person has thrown it away.
    func ended(_ number: Int) {
        guard remove(number) else { return }
        change()
        save()
    }

    func number(_ rid: String, id: String) -> Int? { messages.first { $0.rid == rid && $0.id == id }?.number }

    /// The rows of the room as they are now.
    func saw(_ rid: String, _ rows: [MessageRow]) {
        var known: [String: Int] = [:]
        for message in messages where message.rid == rid {
            if let id = message.id { known[id] = message.number }
        }
        guard !known.isEmpty else { return }
        var (isSent, isOther) = (false, false)
        for row in rows {
            guard let number = known[row.id] else { continue }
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

    /// Nobody hears of the room's rows any more.
    func unwatched(_ rid: String) {
        var isOther = false
        for message in messages where message.rid == rid && message.id != nil && states[message.number] != .left {
            (states[message.number], isOther) = (.left, true)
        }
        guard isOther else { return }
        changed()
        tryAgain()
    }

    /// Those that nobody waits for, the newest first: each comes back in front of the one before.
    func left(_ rid: String) -> [Message] {
        guard owners.isOpen else { return [] }
        return messages.reversed().filter { $0.rid == rid && states[$0.number] == .left }
    }

    /// The rooms in which a text of the person's waits. Quotes alone are none.
    var rooms: Set<String> { draftRooms.union(messageRooms) }

    var draftRooms: Set<String> { owners.isOpen ? Set(drafts.filter { !$0.value.text.isEmpty }.keys) : [] }

    /// Of the messages that failed, wait or were left behind, never of one that is on its way.
    var messageRooms: Set<String> {
        owners.isOpen ? Set(messages.filter { states[$0.number] != .going }.map(\.rid)) : []
    }

    /// The rooms with something that goes with the process, since the disk refuses: a draft, or a message that failed,
    /// waits or was left behind; with `goingToo` also one that is on its way, which can still come back. `typed`: what
    /// stands in the composers, which is not here before the file was read. What an encrypted room has is in memory only
    /// anyway.
    func unsaved(_ typed: [String: String], goingToo: Bool = false) -> (drafts: Set<String>, messages: Set<String>) {
        guard isRefused else { return ([], []) }
        let texts = drafts.mapValues(\.text).merging(typed) { $1 }.filter { rid, text in
            !FieldRules.isBlank(text) && secrecy(rid) == .plain && !isOnDisk(rid, text)
        }
        let waiting = messages.filter {
            (goingToo || states[$0.number] != .going) && secrecy($0.rid) == .plain && !isOnDisk($0)
        }
        return (Set(texts.keys), Set(waiting.map(\.rid)))
    }

    /// The file has this text of the room, as far as is known: as its draft, or as the message that has come back. It is
    /// in the field after a new start.
    func isOnDisk(_ rid: String, _ text: String) -> Bool {
        guard let onDisk else { return false }
        return onDisk.drafts[rid]?.text == text || stays.drafts[rid]?.text == text
    }

    /// Also as the draft that it was.
    private func isOnDisk(_ message: Message) -> Bool {
        onDisk != nil && stays.messages[message.number]?.text == message.text
    }

    /// The file may hold texts that are not in memory. In doubt it does.
    var isUnread: Bool { !owners.isRead && (owners.isKnown || hasFile != false) }

    /// Nobody is signed in, or it is not known who, and there are texts of whoever was: `rooms` does not tell of them.
    var hasTextsOfNobody: Bool {
        !owners.isKnown && !(messages.isEmpty && drafts.values.allSatisfy(\.text.isEmpty))
    }

    // Encrypted rooms

    func secrecy(_ rid: String) -> RoomSecrecy.Level { secrecy[rid]?.level ?? .plain }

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
            move(.banned(rid: rid, numbers: Set(messages.filter { $0.rid == rid }.map(\.number))))
        }
        change(isBan: room.level != .plain)
        save()
    }

    /// The whole list as the server has it, without a filter. `isOpen`: a page shows the room.
    func forgetMissing(in rids: Set<String>, isOpen: (String) -> Bool) {
        guard owners.isOpen else { return }
        let oldest = now - Self.keepsMissing
        func isOver(_ rid: String, _ at: Int64) -> Bool { at < oldest && !rids.contains(rid) && !isOpen(rid) }
        let (old, over) = (drafts, messages.filter { isOver($0.rid, $0.at) })
        drafts = drafts.filter { !isOver($0, $1.at) }
        for message in over { _ = remove(message.number) }
        for rid in old.keys where drafts[rid] == nil { move(.emptied(rid: rid, text: true, keeps: [])) }
        guard drafts.count != old.count || !over.isEmpty else { return }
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

    /// The server has ended the session, or somebody else is here now. `typed`: what stands in the composers. It is in
    /// the file, for the same person only.
    func sessionEnded(_ typed: [String: Written]) {
        guard !owners.isClosed else { return }
        if owners.isKnown {
            for (rid, written) in typed {
                // What the file holds of the room is not known before it was read.
                let old = owners.isOpen ? nil : drafts[rid]?.written
                _ = setDraft(rid, Written.back(old ?? .none, written))
            }
        }
        for number in states.keys { states[number] = .left }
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

    private func setDraft(_ rid: String, _ written: Written) -> Bool {
        let text = FieldRules.isBlank(written.text) ? "" : written.text
        let next = KeptTexts.Draft(text: text, quotes: written.kept, at: now)
        guard next.text != drafts[rid]?.text ?? "" || next.quotes != drafts[rid]?.quotes ?? [] else { return false }
        drafts[rid] = next.isEmpty ? nil : next
        return true
    }

    private func remove(_ number: Int) -> Bool {
        guard let index = messages.firstIndex(where: { $0.number == number }) else { return false }
        messages.remove(at: index)
        states[number] = nil
        move(.ended(number: number))
        return true
    }

    private func move(_ move: WrittenTexts.Move) { stays.move(move, after: revision) }

    private func forget() {
        (drafts, messages, states, onDisk) = ([:], [], [:], nil)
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
        for (rid, draft) in drafts {
            switch secrecy(rid) {
            case .plain: texts.drafts[rid] = draft
            // Nothing new.
            case .unsure: texts.drafts[rid] = stays.drafts[rid]
            case .secret: break
            }
        }
        texts.messages = messages.compactMap { message in
            switch secrecy(message.rid) {
            case .plain: return message
            case .unsure:
                var kept = stays.messages[message.number]
                kept?.id = message.id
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
        return onDisk.drafts.keys.contains { secrecy($0) == .secret }
            || onDisk.messages.contains { secrecy($0.rid) == .secret }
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
            for (rid, draft) in texts.drafts {
                guard let since = drafts[rid] else {
                    drafts[rid] = draft
                    continue
                }
                drafts[rid] = KeptTexts.Draft(Written.back(draft.written, since.written), at: since.at)
            }
            var before = texts.messages
            for index in before.indices {
                numbers += 1
                before[index].number = numbers
                states[numbers] = .left
            }
            messages = before + messages
            let read = KeptTexts(user: texts.user, drafts: texts.drafts, messages: before)
            onDisk = read
            stays.hold(read)
        } else if texts != nil {
            delete()
        }
        open()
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
        let first = First()
        let limit = Task { [clock] in
            try? await clock.wait(until)
            first.come()
        }
        Task {
            await work.value
            first.come()
        }
        await first.came()
        limit.cancel()
    }
}

/// The first of several to come.
@MainActor
private final class First {
    private var isHere = false
    private var waiting: CheckedContinuation<Void, Never>?

    func come() {
        isHere = true
        waiting?.resume()
        waiting = nil
    }

    func came() async {
        if !isHere { await withCheckedContinuation { waiting = $0 } }
    }
}

extension TextStore: CustomReflectable {
    /// `dump` would print the texts.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}
