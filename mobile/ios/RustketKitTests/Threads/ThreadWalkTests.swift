import RustketCore
import XCTest

@testable import RustketKit

/// A person who goes through rooms, lists of threads and threads in any order, while openings hang and rooms and
/// threads end, against a plain model of the rules: what is on top, what is before the eyes, where each text is, what a
/// list shows, and that each handle is let go of once. All names are the test's own.
@MainActor
final class ThreadWalkTests: ThreadTestCase {
    private enum Step: CaseIterable {
        case list, thread, message, link, back, leave, type, send, fail, threadGone, roomGone, refused, slow, answer
        case scene, background, notification, button, filter, search, listGone

        var weight: Int {
            switch self {
            case .list, .thread, .button: return 8
            case .message, .link, .back, .type: return 5
            case .slow, .answer, .scene, .notification, .filter, .search, .fail: return 3
            case .leave, .send, .threadGone, .refused, .background: return 2
            case .roomGone, .listGone: return 1
            }
        }
        static let all = allCases.flatMap { Array(repeating: $0, count: $0.weight) }
    }

    private static let rooms = ["general", "random"]
    private static let ids = ["p", "q"]

    private struct Asked: Equatable {
        var filter = ThreadFilter.all
        var words = ""
    }

    private var places: [HomePlace] = []
    /// What each list that is there was asked for.
    private var asked: [String: Asked] = [:]
    private var listModels: [String: ObjectIdentifier] = [:]
    private var texts: [Chat: String] = [:]
    /// The replies of each thread that failed. The app marks them while the thread is open, and the core else.
    private var failed: [Chat: [String]] = [:]
    /// Numbered as the texts, by the tap on "Send".
    private var lastFailed: [Chat: Int] = [:]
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
        a.answerKept { [outbox = a.outbox] in outbox.kept }
        a.onOpened { [parent, question, outbox = a.outbox] in
            version += 1000
            let failed = $0.tmid().map { [rid = $0.rid()] in outbox.rows(in: Chat(rid: rid, thread: $0)) } ?? []
            $0.set(Records.timeline([parent, question] + failed, rid: $0.rid(), version: version))
            $0.onThreadList { list in
                try list.publish(list.next(Self.rows(list.filter).map { Records.threadRow($0) }))
            }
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
            if let chat = hanging?.chat, !isThere(chat) { hanging?.isThere = false }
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
        // The next walk begins with empty fields and without the replies of this one.
        for chat in Set(texts.keys).union(failed.keys).sorted(by: { name(.chat($0)) < name(.chat($1)) }) {
            app.navigator.path = HomePath(server: "a", places: [.chat(chat)])
            let model = try XCTUnwrap(app.room(chat))
            try await waitUntil("open") { model.phase == .open }
            type("", model.writing.composer)
            for row in try handle(chat).snapshot().rows where row.isFailed { model.writing.discard(row.id) }
            gone.remove(chat)
        }
        (texts, failed) = ([:], [:])
        leave()
        try await check()
    }

    // The rules

    private func goes(to chat: Chat) {
        if let at = places.firstIndex(of: .chat(chat)) {
            places = Array(places[...at])
        } else if chat.thread == nil {
            places.append(.chat(chat))
        } else {
            goes(to: Chat(rid: chat.rid))
            places.append(.chat(chat))
        }
    }

    private func isThere(_ chat: Chat) -> Bool { places.contains(.chat(chat)) }

    private nonisolated static func rows(_ filter: ThreadFilter) -> [String] {
        switch filter {
        case .all: ["p", "q"]
        case .following: ["q"]
        case .unread: []
        }
    }

    /// Those with a text of the person's first, the newest of them on top, unless something is searched for.
    private func rows(of rid: String) -> [String] {
        let asked = asked[rid] ?? Asked()
        let found = Self.rows(asked.filter)
        guard asked.words.isEmpty else { return found }
        let waiting = Self.ids.filter { hasText(rid, $0) }.sorted { number(rid, $0) > number(rid, $1) }
        return waiting + found.filter { !waiting.contains($0) }
    }

    private func hasText(_ rid: String, _ id: String) -> Bool { number(rid, id) > 0 }

    /// What the app itself marks: not a reply that failed once its thread is left, for then the core does.
    private func isMarkedHere(_ rid: String, _ id: String) -> Bool {
        let chat = Chat(rid: rid, thread: id)
        return texts[chat] != nil || isOpen(chat) && failed[chat] != nil
    }

    /// A reply that failed before the draft. Texts are numbered as they are typed.
    private func number(_ rid: String, _ id: String) -> Int {
        let chat = Chat(rid: rid, thread: id)
        if failed[chat] != nil { return lastFailed[chat] ?? 0 }
        return texts[chat].flatMap { Int($0.drop { $0 == "z" }) } ?? 0
    }

    /// Of a thread that is gone the replies that failed and then the draft stand before the room's own text, once the
    /// room is open: also what was typed while the thread was tried again, when its page is left.
    private func goneThreadsMoveOn() {
        gone = gone.filter { !isOpen($0) }
        // Two at a time have no order.
        for chat in gone.sorted(by: { name(.chat($0)) < name(.chat($1)) }) {
            let room = Chat(rid: chat.rid)
            guard !isThere(chat), isOpen(room) else { continue }
            let own = (failed.removeValue(forKey: chat) ?? []) + [texts.removeValue(forKey: chat)].compactMap { $0 }
            if !own.isEmpty { texts[room] = (own + [texts[room]].compactMap { $0 }).joined(separator: "\n") }
        }
    }

    private func isOpen(_ chat: Chat) -> Bool {
        isThere(chat) && (hanging?.chat != chat || hanging?.isThere == false)
    }

    // The steps

    private func take(_ step: Step, _ dice: inout WalkDice) async throws {
        let rid = Self.rooms.randomElement(using: &dice)!
        let id = Self.ids.randomElement(using: &dice)!
        guard let place = places.last else { return try await fromTheList(step, rid, id) }
        guard case .chat(let top) = place else { return try await fromThreads(step, rid, id, &dice) }
        let model = try XCTUnwrap(app.room(top))
        switch step {
        case .list, .thread, .slow, .refused:
            guard top.thread == nil, isOpen(top) else { return }
            try await openThread(step, id, top.rid) { app.openThread(of: id, in: model) }
        case .button:
            guard isOpen(top) else { return }
            app.openThreads(of: model)
            // A thread has no such button.
            if top.thread == nil { places.append(.threads(rid: top.rid)) }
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
            // The next one is typed later.
            try await Task.sleep(for: .milliseconds(2))
        case .send:
            guard isOpen(top), let text = texts[top], model.writing.composer.state == .ready else { return }
            model.writing.composer.send(text, base: model.writing.composer.version)
            texts[top] = nil
            let room = try handle(top)
            try await waitUntil("a row") { !room.snapshot().onItsWay.isEmpty }
            for id in room.snapshot().onItsWay { try room.settle(id) }
            try await waitUntil("sent") { model.writing.composer.state == .ready }
        case .fail:
            // One that fails while nobody looks is told of besides.
            guard isActive, top.thread != nil, isOpen(top), let text = texts[top],
                model.writing.composer.state == .ready
            else { return }
            model.writing.composer.send(text, base: model.writing.composer.version)
            texts[top] = nil
            failed[top, default: []].append(text)
            words += 1
            lastFailed[top] = words
            let room = try handle(top)
            try await waitUntil("a row") { !room.snapshot().onItsWay.isEmpty }
            for id in room.snapshot().onItsWay { try room.settle(id, Self.failure) }
            try await waitUntil("failed") { model.writing.composer.state == .ready }
            try await Task.sleep(for: .milliseconds(2))
        case .roomGone:
            guard isOpen(top) else { return }
            try roomGoes(top.rid, isListFirst: Bool.random(using: &dice))
        case .threadGone, .listGone, .answer, .scene, .background, .notification:
            try await anywhere(step, rid, id, &dice)
        case .filter, .search: break
        }
    }

    private func anywhere(_ step: Step, _ rid: String, _ id: String, _ dice: inout WalkDice) async throws {
        switch step {
        case .threadGone:
            guard let gone = chats.filter({ $0.thread != nil && isOpen($0) }).randomElement(using: &dice) else {
                return
            }
            try handle(gone).end(.threadGone)
            places.removeAll { $0 == .chat(gone) }
            self.gone.insert(gone)
            sentences = 1
        case .listGone:
            guard let rid = Self.rooms.first(where: { places.contains(.threads(rid: $0)) }) else { return }
            try threadList(rid)?.end(.gone)
            places.removeAll { $0 == .threads(rid: rid) }
        case .answer: try await answers()
        default: try await outside(step, rid, id)
        }
    }

    private func roomGoes(_ rid: String, isListFirst: Bool) throws {
        let list = threadList(rid)
        if isListFirst { try list?.end(.gone) }
        for one in chats where one.rid == rid && isOpen(one) { try handle(one).end(.gone) }
        if !isListFirst { try list?.end(.gone) }
        places.removeAll { place in
            switch place {
            case .chat(let chat): chat.rid == rid
            case .threads(let other): other == rid
            case .account, .notices: false
            }
        }
        sentences = 1
    }

    /// With the list of this room's threads on top.
    private func fromThreads(_ step: Step, _ other: String, _ id: String, _ dice: inout WalkDice) async throws {
        guard case .threads(let rid)? = places.last else { return }
        let model = try XCTUnwrap(app.threads(of: rid))
        switch step {
        case .list, .thread, .slow, .refused:
            guard rows(of: rid).contains(id) else { return }
            try await openThread(step, id, rid) { app.openThread(id, from: model) }
        case .button:
            // A second tap on the room's button, which came late.
            app.openThreads(of: try XCTUnwrap(app.room(rid)))
        case .filter:
            let filter = ThreadListRules.filters.randomElement(using: &dice)!
            model.choose(filter)
            asked[rid, default: Asked()].filter = filter
        case .search:
            words += 1
            let text = Bool.random(using: &dice) ? "" : "yy\(words)"
            model.type(text)
            asked[rid, default: Asked()].words = text
            guard !text.isEmpty else { return }
            try await waitUntil("the pause") { !clock.waits.isEmpty }
            clock.advance(by: FilterSender.pause)
        case .back:
            app.setPath(app.places.dropLast(), for: "a")
            places.removeLast()
        case .leave:
            leave()
            places = []
        case .roomGone: try roomGoes(rid, isListFirst: Bool.random(using: &dice))
        case .message, .link, .type, .send, .fail: break
        case .threadGone, .listGone, .answer, .scene, .background, .notification:
            try await anywhere(step, other, id, &dice)
        }
    }

    private func fromTheList(_ step: Step, _ rid: String, _ id: String) async throws {
        switch step {
        case .list, .thread, .slow, .refused, .message, .link:
            guard isActive else { return }
            app.open(.room(rid: rid))
            places = [.chat(Chat(rid: rid))]
        case .answer: try await answers()
        case .scene, .background, .notification: try await outside(step, rid, id)
        default: break
        }
    }

    /// From the page on top, over which it stands. `open` is the tap.
    private func openThread(_ step: Step, _ id: String, _ rid: String, _ open: () -> Void) async throws {
        let chat = Chat(rid: rid, thread: id)
        switch step {
        case .slow:
            guard hanging == nil else { return }
            let gate = Gate()
            let asked = a.openers.count
            a.onOpenChat { if $0 == chat { await gate.pass() } }
            open()
            try await waitUntil("asked") { a.openers.count == asked + 1 }
            a.onOpenChat(nil)
            hanging = (chat, gate, true, false)
            places.append(.chat(chat))
        case .refused:
            a.onOpenChat { if $0 == chat { throw FfiError.Refused(refusal: .messageGone) } }
            open()
            try await waitUntil("closed") { app.places.count == places.count }
            a.onOpenChat(nil)
            gone.insert(chat)
            sentences = 1
        default:
            open()
            places.append(.chat(chat))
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
            if let hanging, hanging.isThere, places.last == .chat(hanging.chat) {
                self.hanging?.isThere = false
                models = [:]
                listModels = [:]
                places =
                    hanging.isOutside
                    ? [.chat(Chat(rid: hanging.chat.rid)), .chat(hanging.chat)] : places.dropLast()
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
            if places.last == .chat(chat) {
                if hanging?.isThere == true { hanging?.isOutside = true }
            } else {
                models = [:]
                listModels = [:]
                hanging?.isThere = false
                places = [.chat(Chat(rid: rid)), .chat(chat)]
            }
        }
    }

    // What has to be

    private func handle(_ chat: Chat) throws -> FakeRoom {
        try XCTUnwrap(a.opened.last { $0.chat == chat && $0.count("detach") == 0 })
    }

    private var chats: [Chat] { places.compactMap { if case .chat(let chat) = $0 { chat } else { nil } } }

    private func allThreadLists(_ rid: String) -> [FakeThreadList] {
        a.opened.filter { $0.chat == Chat(rid: rid) }.flatMap(\.threadLists)
    }

    private func threadList(_ rid: String) -> FakeThreadList? {
        allThreadLists(rid).last { $0.count("detach") == 0 }
    }

    private func same<T: Equatable>(_ what: String, _ is: T, _ has: T) throws {
        if `is` != has { throw WrongWalk(description: "\(what): \(`is`), not \(has)") }
    }

    private func check() async throws {
        goneThreadsMoveOn()
        for rid in Self.rooms where !places.contains(.threads(rid: rid)) { (asked[rid], listModels[rid]) = (nil, nil) }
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
        try same("the places", app.places.map(name), places.map(name))
        let front: Chat? = if isActive, case .chat(let chat)? = places.last { chat } else { nil }
        try same("in front", app.chatInFront.map { name(.chat($0)) }, front.map { name(.chat($0)) })
        for rid in Self.rooms { try look(atThreadsOf: rid) }
        for chat in chats {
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
            let isSeen = chat == front
            try same("seen: \(name(.chat(chat)))", try handle(chat).isShown, isSeen)
            let hasText = chat.thread == nil && Self.ids.contains { self.hasText(chat.rid, $0) }
            try same("the button", model.threadsButton != nil, chat.thread == nil)
            try same("the button's mark", model.threadsButton?.mark == .draft, hasText)
            guard chat.thread == nil else { continue }
            for id in Self.ids {
                let line = model.view.lines.first { $0.id == TimelineLines.id(ofMessage: id) }
                let has = isMarkedHere(chat.rid, id)
                try same("the line of \(id)", line?.hasThreadText, has)
            }
        }
        for chat in models.keys where !isThere(chat) { models[chat] = nil }
        for rid in Self.rooms {
            let hasAny = texts[Chat(rid: rid)] != nil || Self.ids.contains { isMarkedHere(rid, $0) }
            try same("the mark", isMarked(rid), hasAny)
        }
        for chat in Set(a.opened.map(\.chat)) {
            let detached = a.opened.filter { $0.chat == chat }.map { $0.count("detach") }.sorted()
            let held = isOpen(chat) ? [0] : []
            let left = Array(repeating: 1, count: max(detached.count - held.count, 0))
            try same("the handles of \(name(.chat(chat)))", detached, held + left)
        }
    }

    private func look(atThreadsOf rid: String) throws {
        let isThere = places.contains(.threads(rid: rid))
        let detached = allThreadLists(rid).map { $0.count("detach") }
        try same("the lists that are held", detached.filter { $0 == 0 }.count, isThere ? 1 : 0)
        try same("let go of twice", detached.contains { $0 > 1 }, false)
        try same("the list", app.threads(of: rid) != nil, isThere)
        guard let model = app.threads(of: rid) else { return }
        if let before = listModels[rid], before != ObjectIdentifier(model) {
            throw WrongWalk(description: "another list of \(rid)")
        }
        listModels[rid] = ObjectIdentifier(model)
        model.draw(in: Records.setting())
        let asked = asked[rid] ?? Asked()
        try same("asked", Asked(filter: model.filter, words: model.words), asked)
        try same("asked of the room", threadList(rid).map { Asked(filter: $0.filter, words: $0.words) }, asked)
        try same("loading", model.footer == .loading, false)
        try same("the rows", model.rows.map(\.id), rows(of: rid))
        for row in model.rows { try same("what waits in \(row.id)", row.waits != nil, hasText(rid, row.id)) }
    }

    private func name(_ place: HomePlace) -> String {
        switch place {
        case .chat(let chat): chat.rid + (chat.thread.map { "/\($0)" } ?? "")
        case .threads(let rid): rid + "#"
        case .account: "account"
        case .notices: "notices"
        }
    }
}
