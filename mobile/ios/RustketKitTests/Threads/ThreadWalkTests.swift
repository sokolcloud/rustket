import RustketCore
import XCTest

@testable import RustketKit

/// A person who goes through rooms and threads in any order, while openings hang and rooms and threads end, against a
/// plain model of the rules: what is on top, what is before the eyes, where each text is, and that each handle is let
/// go of once. All names are the test's own.
@MainActor
final class ThreadWalkTests: ThreadTestCase {
    private enum Step: CaseIterable {
        case list, thread, message, link, back, leave, type, send, threadGone, roomGone, refused, slow, answer
        case scene, background, notification

        var weight: Int {
            switch self {
            case .list, .thread: return 8
            case .message, .link, .back, .type: return 5
            case .slow, .answer, .scene, .notification: return 3
            case .leave, .send, .threadGone, .refused, .background: return 2
            case .roomGone: return 1
            }
        }
        static let all = allCases.flatMap { Array(repeating: $0, count: $0.weight) }
    }

    private static let rooms = ["general", "random"]
    private static let ids = ["p", "q"]

    private var places: [Chat] = []
    private var texts: [Chat: String] = [:]
    private var isActive = true
    /// A thread whose opening hangs. `isThere`: the page that asked is. `isOutside`: a notification
    /// asks for it as well.
    private var hanging: (chat: Chat, gate: Gate, isThere: Bool, isOutside: Bool)?
    private var sentences = 0
    private var words = 0
    private var trail: [String] = []
    private var lists: [ObjectIdentifier: ScreenList] = [:]
    /// The model of each place, for as long as the place is there.
    private var models: [Chat: ObjectIdentifier] = [:]
    private var taps = 0
    /// The threads that are gone and have not opened since.
    private var gone: Set<Chat> = []

    /// `RUSTKET_WALKS=300 RUSTKET_STEPS=100` is the long one.
    func testRoomsAndThreadsStandWhereTheRulesSay() async throws {
        let all = ProcessInfo.processInfo.environment
        let walks = all["RUSTKET_WALKS"].flatMap(UInt64.init) ?? 12
        let steps = all["RUSTKET_STEPS"].flatMap(Int.init) ?? 40
        // Of two handles of a room the later one has the later timelines, as from the core.
        var version: UInt64 = 0
        a.onOpened { [parent, question] in
            version += 1000
            $0.set(Records.timeline([parent, question], rid: $0.rid(), version: version))
        }
        for seed in 1...walks {
            do {
                try await walk(seed, steps)
            } catch {
                hanging?.gate.open()
                XCTFail("seed \(seed): \(error), \(trail.suffix(12))")
                return
            }
        }
        if walks > 12 { print("walks: \(walks) of \(steps) steps, seeds 1...\(walks)") }
        _ = log.taken()
    }

    private func walk(_ seed: UInt64, _ steps: Int) async throws {
        var dice = WalkDice(seed)
        trail = []
        for _ in 0..<steps {
            let step = Step.all.randomElement(using: &dice)!
            trail.append("\(step)")
            sentences = 0
            try await take(step, &dice)
            if let chat = hanging?.chat, !places.contains(chat) { hanging?.isThere = false }
            try await check()
        }
        trail.append("the end")
        try await answers()
        sentences = 0
        // A thread that opens now is there, and keeps its text.
        try await check()
        if !isActive { app.scene(.active) }
        isActive = true
        app.setPath([], for: "a")
        places = []
        sentences = 0
        try await check()
        // The next walk begins with empty fields.
        for chat in texts.keys.sorted(by: { "\($0.rid)/\($0.thread ?? "")" < "\($1.rid)/\($1.thread ?? "")" }) {
            app.navigator.path = HomePath(server: "a", places: [.chat(chat)])
            type("", try XCTUnwrap(app.room(chat)).writing.composer)
        }
        texts = [:]
        leave()
        try await check()
    }

    // The rules

    private func goes(to chat: Chat) {
        if let at = places.firstIndex(of: chat) {
            places = Array(places[...at])
        } else if chat.thread == nil {
            places.append(chat)
        } else {
            goes(to: Chat(rid: chat.rid))
            places.append(chat)
        }
    }

    /// What was typed in a thread that is gone stands before the room's own.
    private func textsGo(from thread: Chat) {
        guard let text = texts.removeValue(forKey: thread) else { return }
        let room = Chat(rid: thread.rid)
        texts[room] = [text, texts[room]].compactMap { $0 }.joined(separator: "\n")
    }

    /// Of one that is gone also what was typed while it was tried again, once its page is left.
    private func goneThreadsMoveOn() {
        gone = gone.filter { !isOpen($0) }
        for chat in gone where !places.contains(chat) { textsGo(from: chat) }
    }

    private func isOpen(_ chat: Chat) -> Bool {
        places.contains(chat) && (hanging?.chat != chat || hanging?.isThere == false)
    }

    // The steps

    private func take(_ step: Step, _ dice: inout WalkDice) async throws {
        let rid = Self.rooms.randomElement(using: &dice)!
        let id = Self.ids.randomElement(using: &dice)!
        guard let top = places.last else { return try await fromTheList(step, rid, id) }
        let model = try XCTUnwrap(app.room(top))
        switch step {
        case .list, .thread, .slow, .refused:
            guard top.thread == nil, isOpen(top) else { return }
            try await openThread(step, id, in: model, top)
        case .message:
            guard isOpen(top) else { return }
            // Of the room, or of either thread.
            let thread = [nil, "p", "q"].randomElement(using: &dice)!
            guard thread != top.thread else { return }
            app.goes(to: FoundElsewhere(message: "q", atMs: 40, thread: thread), from: top, of: "a")
            goes(to: Chat(rid: top.rid, thread: thread))
        case .link:
            guard isOpen(top) else { return }
            a.onLink { _ in LinkTarget(target: .room(rid: rid), messageId: "q") }
            _ = await app.follow(link: "x", in: model)
            // It is the first message of this thread.
            if top != Chat(rid: rid, thread: "q") { goes(to: Chat(rid: rid)) }
        case .back:
            app.setPath(app.places.dropLast(), for: "a")
            places.removeLast()
        case .leave:
            leave()
            places = []
        case .type:
            words += 1
            type("zz\(words)", model.writing.composer)
            texts[top] = "zz\(words)"
        case .send:
            guard isOpen(top), let text = texts[top], model.writing.composer.state == .ready else { return }
            model.writing.composer.send(text, base: model.writing.composer.version)
            texts[top] = nil
            let room = try handle(top)
            try await waitUntil("a row") { !room.snapshot().onItsWay.isEmpty }
            for id in room.snapshot().onItsWay { try room.settle(id) }
            try await waitUntil("sent") { model.writing.composer.state == .ready }
        case .threadGone:
            guard let gone = places.filter({ $0.thread != nil && isOpen($0) }).randomElement(using: &dice) else {
                return
            }
            try handle(gone).end(.threadGone)
            places.removeAll { $0 == gone }
            textsGo(from: gone)
            self.gone.insert(gone)
            sentences = 1
        case .roomGone:
            guard isOpen(top) else { return }
            for one in places where one.rid == top.rid && isOpen(one) { try handle(one).end(.gone) }
            places.removeAll { $0.rid == top.rid }
            sentences = 1
        case .answer: try await answers()
        case .scene, .background, .notification: try await outside(step, rid, id)
        }
    }

    private func fromTheList(_ step: Step, _ rid: String, _ id: String) async throws {
        switch step {
        case .list, .thread, .slow, .refused, .message, .link:
            guard isActive else { return }
            app.open(.room(rid: rid))
            places = [Chat(rid: rid)]
        case .answer: try await answers()
        case .scene, .background, .notification: try await outside(step, rid, id)
        default: break
        }
    }

    private func openThread(_ step: Step, _ id: String, in model: RoomModel, _ top: Chat) async throws {
        let chat = Chat(rid: top.rid, thread: id)
        switch step {
        case .slow:
            guard hanging == nil else { return }
            let gate = Gate()
            let asked = a.openers.count
            a.onOpenChat { if $0 == chat { await gate.pass() } }
            app.openThread(of: id, in: model)
            try await waitUntil("asked") { a.openers.count == asked + 1 }
            a.onOpenChat(nil)
            hanging = (chat, gate, true, false)
            places.append(chat)
        case .refused:
            a.onOpenChat { if $0 == chat { throw FfiError.Refused(refusal: .messageGone) } }
            app.openThread(of: id, in: model)
            try await waitUntil("closed") { app.places.count == places.count }
            a.onOpenChat(nil)
            textsGo(from: chat)
            gone.insert(chat)
            sentences = 1
        default:
            app.openThread(of: id, in: model)
            goes(to: chat)
        }
    }

    /// Whoever asked may have gone.
    private func answers() async throws {
        guard let hanging else { return }
        let before = a.opened.count
        hanging.gate.open()
        self.hanging = nil
        try await waitUntil("the handle") { a.opened.count > before }
    }

    private func outside(_ step: Step, _ rid: String, _ id: String) async throws {
        switch step {
        case .scene:
            isActive.toggle()
            app.scene(isActive ? .active : .inactive)
        case .background:
            app.scene(.inactive)
            try await FakeLife.returns("the background") { [app] in await app!.scene(.background)?.value }
            // An opening that hangs is given up, and what was asked for from outside is asked for anew.
            if let hanging, hanging.isThere, places.last == hanging.chat {
                self.hanging?.isThere = false
                for one in places { models[one] = nil }
                places = hanging.isOutside ? [Chat(rid: hanging.chat.rid), hanging.chat] : places.dropLast()
            }
            app.scene(.active)
            isActive = true
            try await waitUntil("back") { app.lifecycle.isResumed }
        default:
            guard isActive else { return }
            app.roomRequest = RoomRequest(server: "a", room: rid, thread: id)
            app.followRequest()
            try await waitUntil("there") { app.roomRequest == nil }
            let chat = Chat(rid: rid, thread: id)
            // Entered anew, or on top already.
            if places.last == chat {
                if hanging?.isThere == true { hanging?.isOutside = true }
            } else {
                for one in places { models[one] = nil }
                hanging?.isThere = false
                places = [Chat(rid: rid), chat]
            }
        }
    }

    // What has to be

    private func handle(_ chat: Chat) throws -> FakeRoom {
        try XCTUnwrap(a.opened.last { $0.chat == chat && $0.count("detach") == 0 })
    }

    private func same<T: Equatable>(_ what: String, _ is: T, _ has: T) throws {
        if `is` != has { throw WrongWalk(description: "\(what): \(`is`), not \(has)") }
    }

    private func check() async throws {
        goneThreadsMoveOn()
        let limit = ContinuousClock.now + .seconds(10)
        while true {
            do {
                try look()
                break
            } catch {
                if ContinuousClock.now > limit { throw error }
                try await Task.sleep(for: .milliseconds(2))
            }
        }
        try same("what is told", messages().count, sentences)
    }

    private func look() throws {
        try same("the places", app.places.map(name), places.map { name(.chat($0)) })
        try same(
            "in front", app.chatInFront.map { name(.chat($0)) }, isActive ? places.last.map { name(.chat($0)) } : nil)
        for chat in places {
            let model = try XCTUnwrap(app.room(chat))
            if let before = models[chat], before != ObjectIdentifier(model) {
                throw WrongWalk(description: "another page of \(name(.chat(chat)))")
            }
            models[chat] = ObjectIdentifier(model)
            try same("open", model.phase == .open, isOpen(chat))
            try same("the text", model.writing.composer.text, texts[chat] ?? "")
            guard isOpen(chat) else { continue }
            if model.view.number == 0 { model.draw(in: Records.setting()) }
            let list = lists[ObjectIdentifier(model)] ?? ScreenList(model)
            lists[ObjectIdentifier(model)] = list
            list.toEnd()
            // A page under another one is not on screen, and its list says so.
            list.lay()
            let isSeen = isActive && chat == places.last
            try same("seen: \(name(.chat(chat)))", try handle(chat).isShown, isSeen)
            guard chat.thread == nil else { continue }
            for id in Self.ids {
                let line = model.view.lines.first { $0.id == TimelineLines.id(ofMessage: id) }
                let has = texts[Chat(rid: chat.rid, thread: id)] != nil
                try same("the line of \(id)", line?.hasThreadText, has)
            }
        }
        for chat in models.keys where !places.contains(chat) { models[chat] = nil }
        for rid in Self.rooms {
            try same("the mark", isMarked(rid), texts.contains { $0.key.rid == rid })
        }
        for chat in Set(a.opened.map(\.chat)) {
            let detached = a.opened.filter { $0.chat == chat }.map { $0.count("detach") }.sorted()
            let held = isOpen(chat) ? [0] : []
            let left = Array(repeating: 1, count: max(detached.count - held.count, 0))
            try same("the handles of \(name(.chat(chat)))", detached, held + left)
        }
    }

    private func name(_ place: HomePlace) -> String {
        guard case .chat(let chat) = place else { return "account" }
        return chat.rid + (chat.thread.map { "/\($0)" } ?? "")
    }
}
