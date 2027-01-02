import RustketCore
import XCTest

@testable import RustketKit

/// Texts that change hands in any order, before, during and after a write, against a plain model of what the file must
/// and may hold. The words are numbers, so a failure may name them, with the seed that makes it again.
@MainActor
final class TextOrderTests: XCTestCase {
    private struct Sent {
        let number: Int
        let chat: Chat
        let words: [String]
        var id: String?
        var isSecret = false
    }

    /// Each about 5 ms.
    private static let seeds: ClosedRange<UInt64> = 1...200

    /// The second one is a thread of the first.
    private let chats = [Chat(rid: "r1"), Chat(rid: "r1", thread: "t"), Chat(rid: "r2")]
    private var drafts: [Chat: [String]] = [:]
    private var messages: [Sent] = []
    /// The drafts of which a part was typed in an encrypted room, or stood there as the room became one.
    private var secrets: Set<Chat> = []
    /// By room.
    private var level: [String: RoomSecrecy.Level] = [:]
    /// Words that were in a room while it was plain, and no secret.
    private var may: Set<String> = []
    /// Words that the file had when all was quiet last.
    private var must: Set<String> = []
    private var words = 0
    /// Of each room and thread, the quoted message that was taken away last: it can be chosen again.
    private var removed: [Chat: String] = [:]
    private var trail: [String] = []
    private var user = "u"

    func testOnePerson() async { await play(withPeople: false) }

    func testPeopleWhoComeAndGo() async { await play(withPeople: true) }

    private func play(withPeople: Bool) async {
        for seed in Self.seeds {
            (drafts, messages, level, may, must) = ([:], [], [:], [], [])
            (words, removed, trail, user, secrets) = (0, [:], [], "u", [])
            guard await game(seed, withPeople: withPeople) else { return }
        }
    }

    private func game(_ seed: UInt64, withPeople: Bool) async -> Bool {
        var dice = Dice(state: seed &* 7919)
        let files = MemoryFiles()
        var store = await start(files)
        func steps(_ most: Int) {
            for _ in 0..<Int.random(in: 0...most, using: &dice) { step(store, &dice, withPeople: withPeople) }
        }
        for _ in 0..<Int.random(in: 3...8, using: &dice) {
            steps(3)
            let place = MemoryFiles.Place.allCases.randomElement(using: &dice)!
            let gate = files.hold(place)
            let refusal = Int.random(in: 0..<10, using: &dice)
            files.refuse(refusal < 4, refusal < 2 ? [.write, .delete] : refusal == 2 ? [.write] : [.delete])
            files.fill(refusal == 4)
            trail.append("held \(place), refusal \(refusal)")
            let task = store.save()
            // There may be nothing to write.
            for _ in 0..<50 where !files.isReached { await Task.yield() }
            steps(4)
            trail.append("opened")
            gate.open()
            if Bool.random(using: &dice) { await task.value }
            steps(2)
            await task.value
            await store.idle()
            // What may not lie there is gone at once where the disk deletes.
            if refusal == 2 || refusal == 4, let file = files.stored {
                let written = Set((Array(file.drafts.keys) + file.messages.map(\.chat)).map(\.rid))
                guard !written.contains(where: { level[$0] == .secret }) else {
                    XCTFail("seed \(seed): a secret in the file after \(trail)")
                    return false
                }
            }
            files.refuse(false)
            files.fill(false)
            store.readAgain()
            await quiet(store)
            trail.append("quiet")
            let faults = faults(files.stored)
            guard faults.isEmpty else {
                XCTFail("seed \(seed): \(faults) after \(trail)")
                return false
            }
            let count = files.writes
            await quiet(store)
            XCTAssertEqual(files.writes, count, "seed \(seed) writes again")
            if Int.random(in: 0..<6, using: &dice) == 0 {
                trail.append("new start")
                store = await start(files)
                read(files.stored, store, seed)
            }
        }
        return true
    }

    private func start(_ files: MemoryFiles) async -> TextStore {
        let store = TextStore(server: "a", files: files, clock: ManualClock().model, log: { _ in })
        store.signedIn(user)
        await store.idle()
        return store
    }

    private func quiet(_ store: TextStore) async {
        for _ in 0..<3 { await store.save().value }
        await store.idle()
    }

    // The model

    private func memory(_ chat: Chat) -> [String] {
        (drafts[chat] ?? []) + messages.filter { $0.chat == chat }.flatMap(\.words)
    }

    /// Of the room and its thread.
    private func memory(ofRoom rid: String) -> [String] { chats.filter { $0.rid == rid }.flatMap(memory) }

    /// What of it the file of a plain room has.
    private func open(_ chat: Chat) -> [String] {
        (secrets.contains(chat) ? [] : drafts[chat] ?? [])
            + messages.filter { $0.chat == chat && !$0.isSecret }.flatMap(\.words)
    }

    /// The draft is another one. It is a secret for as long as it has a text.
    private func marks(_ chat: Chat) {
        if drafts[chat]?.contains(where: { $0.hasPrefix("w") }) != true {
            secrets.remove(chat)
        } else if level[chat.rid] == .secret {
            secrets.insert(chat)
        }
    }

    private func name(_ chat: Chat) -> String { chat.rid + (chat.thread.map { "/\($0)" } ?? "") }

    /// The words of the text, "w1", and behind them the quoted messages, "q2".
    private func split(_ text: String, _ quotes: [KeptTexts.Quote]) -> [String] {
        (text.isEmpty ? [] : text.components(separatedBy: "\n")) + quotes.map(\.id)
    }

    private func sorted(_ words: [String]) -> [String] {
        words.filter { $0.hasPrefix("w") } + words.filter { $0.hasPrefix("q") }
    }

    private var typed: [Chat: Written] {
        drafts.mapValues { words in
            Written(
                text: words.filter { $0.hasPrefix("w") }.joined(separator: "\n"),
                quotes: words.filter { $0.hasPrefix("q") }.map { Quote(id: $0, atMs: 7, words: nil) })
        }
    }

    private func step(_ store: TextStore, _ dice: inout Dice, withPeople: Bool) {
        let chat = chats.randomElement(using: &dice)!
        let kind = Int.random(in: 0..<(withPeople ? 17 : 13), using: &dice)
        trail.append("\(kind) \(name(chat))")
        switch kind {
        case 0, 1, 2:
            words += 1
            var word = (Int.random(in: 0..<5, using: &dice) < 3 ? "q" : "w") + "\(words)"
            if let old = removed.removeValue(forKey: chat), Bool.random(using: &dice) {
                word = old
                trail.append("again \(old)")
            }
            drafts[chat] = sorted((drafts[chat] ?? []) + [word])
            marks(chat)
            if level[chat.rid] ?? .plain == .plain, !secrets.contains(chat) { may.insert(word) }
            store.typed(chat, typed[chat]!)
        case 3:
            // The text, the quotes, both, or one of several quotes.
            let kinds = [["w"], ["q"], ["w", "q"]].randomElement(using: &dice)!
            var goes = (drafts[chat] ?? []).filter { kinds.contains(String($0.prefix(1))) }
            let quotes = (drafts[chat] ?? []).filter { $0.hasPrefix("q") }
            if quotes.count > 1, Int.random(in: 0..<3, using: &dice) > 0, let one = quotes.randomElement(using: &dice) {
                goes = [one]
                removed[chat] = one
                trail.append("one \(one)")
            }
            must.subtract(goes)
            drafts[chat]?.removeAll(where: goes.contains)
            marks(chat)
            if level[chat.rid] ?? .plain == .plain { may.formUnion(open(chat)) }
            store.typed(chat, typed[chat] ?? .none)
        case 4, 5:
            guard let message = typed[chat], !message.text.isEmpty,
                let number = store.took(chat, message, rest: .none)
            else { return }
            let goes = drafts.removeValue(forKey: chat) ?? []
            messages.append(Sent(number: number, chat: chat, words: goes, isSecret: secrets.remove(chat) != nil))
        case 6, 7:
            guard let index = messages.indices.randomElement(using: &dice) else { return }
            let one = messages.remove(at: index)
            drafts[one.chat] = sorted(one.words + (drafts[one.chat] ?? []))
            // The one takes the other with it: the file may have that still, and need not.
            if one.isSecret { secrets.insert(one.chat) }
            if secrets.contains(one.chat) { must.subtract(drafts[one.chat] ?? []) }
            store.returned(one.number, one.chat, typed[one.chat]!)
        case 8:
            guard let index = messages.indices.randomElement(using: &dice) else { return }
            let one = messages.remove(at: index)
            must.subtract(one.words)
            store.ended(one.number)
        case 9:
            guard let index = messages.indices.randomElement(using: &dice), messages[index].id == nil else { return }
            let id = "id\(messages[index].number)"
            messages[index].id = id
            store.noted(messages[index].number, id, isWatched: Bool.random(using: &dice))
        case 10: learn(store, chat.rid, .plain)
        case 11: learn(store, chat.rid, Int.random(in: 0..<4, using: &dice) == 0 ? .secret : .unsure)
        case 12:
            store.sessionEnded(typed)
            store.signedIn(user)
        case 13, 14:
            store.signedOut()
            (drafts, messages, must, secrets) = ([:], [], [], [])
            if Bool.random(using: &dice) { user = user == "u" ? "v" : "u" }
            if Bool.random(using: &dice) { store.readAgain() }
            store.entered()
            store.signedIn(user)
        case 15:
            store.sessionEnded(typed)
            (drafts, messages, must, secrets) = ([:], [], [], [])
            user = user == "u" ? "v" : "u"
            store.signedIn(user)
        default: store.readAgain()
        }
    }

    private func learn(_ store: TextStore, _ rid: String, _ next: RoomSecrecy.Level) {
        let header =
            switch next {
            case .plain: Records.header()
            case .unsure: Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))
            case .secret: Records.header(encrypted: true)
            }
        _ = store.saw(rid, header, isFresh: true)
        let new = next == .unsure ? max(level[rid] ?? .plain, .unsure) : next
        level[rid] = new
        if new == .plain { for chat in chats where chat.rid == rid { may.formUnion(open(chat)) } }
        if new == .secret {
            for chat in chats where chat.rid == rid { marks(chat) }
            for index in messages.indices where messages[index].chat.rid == rid { messages[index].isSecret = true }
            may.subtract(memory(ofRoom: rid))
            must.subtract(memory(ofRoom: rid))
        }
        XCTAssertEqual(store.secrecy(rid), new)
    }

    private func faults(_ file: KeptTexts?) -> [String] {
        var (seen, faults): ([String], [String]) = ([], [])
        if let file, file.user != user { faults.append("of somebody else") }
        for chat in chats {
            let draft = split(file?.drafts[chat]?.text ?? "", file?.drafts[chat]?.quotes ?? [])
            if draft != (drafts[chat] ?? []).filter(draft.contains) { faults.append("\(name(chat)) the draft") }
            var all = draft
            for message in file?.messages.filter({ $0.chat == chat }) ?? [] {
                let its = split(message.text, message.quotes)
                all += its
                // By its words: a real file has no numbers.
                if let mine = messages.first(where: { $0.chat == chat && Set(its).isSubset(of: $0.words) }) {
                    if mine.id != message.id { faults.append("\(name(chat)) an id") }
                } else {
                    faults.append("\(name(chat)) a message that is gone")
                }
            }
            seen += all
            let here = memory(chat)
            switch level[chat.rid] ?? .plain {
            case .plain:
                let open = open(chat)
                if Set(all) != Set(open) { faults.append("\(name(chat)) plain: \(all) for \(open)") }
            case .unsure:
                if !may.isSuperset(of: all) { faults.append("\(name(chat)) unsure: something new") }
                if !must.intersection(here).isSubset(of: all) { faults.append("\(name(chat)) unsure: something lost") }
            case .secret: if !all.isEmpty { faults.append("\(name(chat)) secret") }
            }
        }
        if Set(seen).count != seen.count { faults.append("twice") }
        must = Set(seen)
        return faults
    }

    /// Another process has read the file.
    private func read(_ file: KeptTexts?, _ store: TextStore, _ seed: UInt64) {
        (level, secrets) = ([:], [])
        drafts = (file?.drafts ?? [:]).mapValues { split($0.text, $0.quotes) }
        messages = []
        for chat in chats {
            let left = store.left(chat).reversed()
            messages += left.map { Sent(number: $0.number, chat: chat, words: split($0.text, $0.quotes), id: $0.id) }
            XCTAssertEqual(store.draft(chat), file?.drafts[chat]?.written, "seed \(seed)")
            XCTAssertEqual(left.count, file?.messages.filter { $0.chat == chat }.count ?? 0, "seed \(seed)")
            may.formUnion(memory(chat))
        }
    }
}

private struct Dice: RandomNumberGenerator {
    var state: UInt64

    mutating func next() -> UInt64 {
        state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
        var x = state
        x ^= x >> 33
        x = x &* 0xff51_afd7_ed55_8ccd
        x ^= x >> 33
        return x
    }
}
