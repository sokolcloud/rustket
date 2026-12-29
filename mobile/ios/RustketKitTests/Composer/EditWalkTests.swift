import RustketCore
import XCTest

@testable import RustketKit

/// A person who types, edits, saves, leaves and comes back in any order, in a room and in a thread of it, while each
/// save ends when and as it likes, against a plain model of where every text has to be. The words are numbers, so a
/// failure may name them.
@MainActor
final class EditWalkTests: EditTestCase {
    private struct Edit: Equatable {
        let id: String
        var text: String
        /// What the server is known to have.
        var known: String?
        var base: String?
        var saving: Int?
        var isChanged: Bool { known == nil || text != known }
    }

    /// What the other page has.
    private struct Desk {
        var draft = ""
        var now: Edit?
        var waiting: [Edit] = []
        var isEmpty: Bool { draft.isEmpty && waiting.isEmpty && now?.isChanged != true }
    }

    private struct Held {
        let number: Int
        let id: String
        let text: String
        let known: String?
        let end: End
        let gate: Gate
    }

    private enum End: CaseIterable {
        case done, changed, offline, unsureDone, unsureNot, refused

        var error: FfiError? {
            switch self {
            case .done: return nil
            case .changed: return .Refused(refusal: .changedMeanwhile)
            case .offline: return .NotConnected
            case .unsureDone, .unsureNot: return .Timeout
            case .refused: return .Refused(refusal: .notAllowed)
            }
        }
        var isDone: Bool { self == .done || self == .unsureDone }
    }

    private enum Step: CaseIterable {
        case type, compose, choose, back, edit, editSlowly, save, answer, cancel, quote, leave, disk, signOut, gone
        case encrypted, restart, lateRestart, delete, send, turn

        var weight: Int {
            switch self {
            case .type: return 14
            case .compose, .back, .edit, .answer: return 9
            case .save: return 12
            case .choose, .editSlowly, .cancel, .turn: return 4
            case .quote, .leave, .send: return 3
            case .disk, .signOut, .gone, .encrypted, .restart, .lateRestart, .delete: return 1
            }
        }
        static let all = allCases.flatMap { Array(repeating: $0, count: $0.weight) }
    }

    private var draft = ""
    private var now: Edit?
    private var waiting: [Edit] = []
    private var other = Desk()
    private var isInThread = false
    /// They wait for a new page, or to be chosen.
    private var isHoldingBack = false
    /// For the composer, on this page.
    private var isTyped = false
    /// The field is another one's just now, or a failure is said: a second tap does nothing.
    private var isNews = false
    /// So many sentences are to be told.
    private var says = 0
    private var held: [Held] = []
    private var server = ["m": "old", "n": "other"]
    private var isSecret = false
    private var isRefusing = false
    private var words = 0
    private var numbers = 0
    private var revision: UInt64 = 20
    private var user = "alice"
    private var trail: [String] = []
    private var answers = WalkAnswers()

    /// Kept short: `RUSTKET_WALKS=300 RUSTKET_STEPS=100` is the long one.
    func testEveryTextIsInExactlyOnePlace() async throws {
        let all = ProcessInfo.processInfo.environment
        let walks = all["RUSTKET_WALKS"].flatMap(UInt64.init) ?? 12
        let steps = all["RUSTKET_STEPS"].flatMap(Int.init) ?? 40
        for seed in 1...walks {
            do {
                try await walk(seed, steps)
            } catch {
                XCTFail("seed \(seed): \(error), \(trail.suffix(12))")
                return
            }
        }
        if walks > 12 { print("walks: \(walks) of \(steps) steps, seeds 1...\(walks)") }
    }

    private func walk(_ seed: UInt64, _ steps: Int) async throws {
        var dice = WalkDice(seed)
        (draft, now, waiting, held, isSecret, isRefusing, trail) = ("", nil, [], [], false, false, [])
        (server, user) = (["m": "old", "n": "other"], "alice")
        (other, isInThread) = (Desk(), false)
        try await freshStart()
        for _ in 0..<steps {
            let step = Step.all.randomElement(using: &dice)!
            trail.append("\(step)")
            (isNews, says) = (false, 0)
            try await take(step, &dice)
            let heard = drain()
            // What a room tells that goes, or a disk that refuses, is not asked for here.
            if [.save, .answer, .cancel, .quote, .edit, .editSlowly, .send].contains(step) {
                try same("what is told", heard, says)
            }
            try await check()
            if isNews {
                try tapAgain()
                try await check()
            }
        }
        for one in held { one.gate.open() }
        held = []
    }

    /// A new process with an empty disk.
    private func freshStart() async throws {
        disk.refuseWrites(nil)
        field?.ends()
        for one in held { one.gate.open() }
        try await restart {
            for name in files!.names { try FileManager.default.removeItem(at: files!.file(name)) }
        }
        try await ready()
        try await page()
    }

    private func page() async throws {
        (isTyped, isHoldingBack, isNews) = (false, false, false)
        if now == nil { close() }
        try await enter(thread: isInThread ? "t" : nil)
        isNews = false
        answers.set(server)
        edits.onSource { [answers] in answers.text($0) }
        edits.onSave { [answers] _ in try await answers.pass() }
        if isSecret { try await publish(encrypted: true) }
    }

    // What has to be

    private func same<T: Equatable>(_ what: String, _ is: T, _ has: T) throws {
        if `is` != has { throw WrongWalk(description: "\(what): \(`is`), not \(has)") }
    }

    private func check() async throws {
        try same("the draft", composer.whole.text, draft)
        try same("the message", edit.message, now?.id)
        try same("changed", edit.isChanged, now?.isChanged ?? false)
        try same("saving", edit.isSaving, now?.saving != nil)
        let all = (now.map { [$0] } ?? []).filter(\.isChanged) + waiting
        try same("the edits", edit.kept.map(\.text), all.map(\.text))
        try same("their messages", edit.kept.map(\.message), all.map(\.id))
        try same("their bases", edit.kept.map(\.base), all.map(\.base))
        try same("the field", field.shown, now?.text ?? draft)
        try same("the mark", isMarked(), !draft.isEmpty || !all.isEmpty || !other.isEmpty)
        if isSecret {
            try await written()
            try same("a secret on the disk", disk.holds("zz"), false)
        }
    }

    // The model

    private func close() {
        now = waiting.isEmpty || isHoldingBack ? nil : waiting.removeFirst()
        isNews = true
    }

    private func types(_ change: (inout String) -> Void) {
        guard now == nil else { return change(&now!.text) }
        let before = draft
        change(&draft)
        if draft != before { isTyped = true }
    }

    private func drain() -> Int {
        var count = 0
        while let next = app.messages.current {
            if next.text != L10n.mobile_composer_unsaved { count += 1 }
            app.messages.close(next.id)
        }
        return count
    }

    /// The second tap of a double tap.
    private func tapAgain() throws {
        let before = (saves: edits.saves.count, changes: account.changes.count, failures: edit.failures)
        field.tap()
        try same("a save by a second tap", edits.saves.count, before.saves)
        try same("a change by a second tap", account.changes.count, before.changes)
        try same("a failure by a second tap", edit.failures, before.failures)
        XCTAssertNil(composer.inFlight)
        // It has chosen the word.
        if let word = field.word { throw WrongWalk(description: "\(word) is composed still") }
    }

    /// The process or the session has ended: each edit that is left is one from before.
    private func fromBefore() {
        waiting = (now.map { [$0] } ?? []).filter(\.isChanged) + waiting
        for index in waiting.indices {
            (waiting[index].known, waiting[index].saving) = (nil, nil)
        }
        (now, isHoldingBack) = (nil, false)
        close()
    }

    private func turn() {
        let here = Desk(draft: draft, now: now, waiting: waiting)
        (draft, now, waiting) = (other.draft, other.now, other.waiting)
        other = here
    }

    private func onBothPages(_ change: () -> Void) {
        for _ in 0..<2 {
            change()
            turn()
        }
    }

    private func pageWent() { if let one = now, !one.isChanged { close() } }

    /// Whoever was asked for has gone; the server does it all the same.
    private func nobodyListens() {
        for one in held {
            if one.end.isDone { server[one.id] = one.text }
            one.gate.open()
        }
        held = []
    }

    // The steps

    private func take(_ step: Step, _ dice: inout WalkDice) async throws {
        switch step {
        case .type:
            word()
            words += 1
            field.type("zz\(words) ")
            types { $0 += "zz\(words) " }
        case .compose:
            field.compose("c")
            types { $0 += "c" }
        case .choose: word()
        case .back:
            word()
            field.deleteLast()
            types { $0 = String($0.dropLast()) }
        case .edit, .editSlowly: try await choose(["m", "n"].randomElement(using: &dice)!, step == .editSlowly, &dice)
        case .save: try await tapSave(&dice)
        case .answer: try await answer(&dice)
        case .cancel:
            model.endEdit()
            guard let one = now else { return }
            if !one.isChanged { return close() }
            if try yes(&dice) { close() }
        case .quote: try quote(&dice)
        case .leave:
            leaveRoom()
            pageWent()
            if Bool.random(using: &dice) { try await answer(&dice) }
            try await page()
        case .turn:
            leaveRoom()
            pageWent()
            turn()
            isInThread.toggle()
            try await page()
        case .disk:
            isRefusing.toggle()
            disk.refuseWrites(isRefusing ? CocoaError(.fileWriteOutOfSpace) : nil)
            try await written()
        case .signOut: try await signOut(&dice)
        case .gone:
            try room.end(.gone)
            try await waitUntil("gone") { app.places.isEmpty }
            field.ends()
            pageWent()
            try await page()
        case .encrypted:
            isSecret = true
            try await publish(encrypted: true)
        case .restart: try await again(late: false, &dice)
        case .lateRestart: try await again(late: true, &dice)
        case .delete:
            guard let id = ((now.map { [$0] } ?? []) + waiting).randomElement(using: &dice)?.id else { return }
            model.change(id, .delete)
            let count = held.count
            try await waitUntil("deleted") { account.changes.count == count }
            if now?.id == id { close() } else { waiting.removeAll { $0.id == id } }
        case .send: try await send(&dice)
        }
    }

    /// A message that does not go out, perhaps under an edit that was begun meanwhile.
    private func send(_ dice: inout WalkDice) async throws {
        guard now == nil, !isSecret, !draft.allSatisfy(\.isWhitespace) else { return }
        let gate = hold(room, .MessageTooLong(max: 3))
        word()
        let (count, failures) = (room.count("send"), composer.failures)
        field.send()
        try await waitUntil("called") { room.count("send") == count + 1 }
        let text = draft
        draft = ""
        if Bool.random(using: &dice) { try await choose("m", false, &dice) }
        if Bool.random(using: &dice) { try await take(.type, &dice) }
        gate.open()
        try await waitUntil("refused") { composer.failures == failures + 1 && composer.inFlight == nil }
        draft = ComposerText.back(text, draft)
        if now == nil { isNews = true } else { says = 1 }
        try await quietWindow(0.002)
    }

    private func word() { if field.word != nil { field.choose() } }

    private func yes(_ dice: inout WalkDice) throws -> Bool {
        guard let question = edit.question else { throw WrongWalk(description: "no question") }
        let yes = Bool.random(using: &dice)
        model.answer(question.id, yes: yes)
        return yes
    }

    private func choose(_ id: String, _ isSlow: Bool, _ dice: inout WalkDice) async throws {
        let gate = Gate()
        answers.set(server)
        edits.onSource { [answers] in
            await gate.pass()
            return answers.text($0)
        }
        if !isSlow { gate.open() }
        model.edit(id)
        if isSecret { says += 1 }
        if isSecret || now?.id == id { return gate.open() }
        let index = waiting.firstIndex { $0.id == id }
        if isSlow, index == nil {
            word()
            words += 1
            field.type("zz\(words) ")
            field.compose("c")
            types { $0 += "zz\(words) c" }
        }
        gate.open()
        try await waitUntil("the text") { edit.message == id || edit.question != nil }
        if now?.isChanged == true, try !yes(&dice) { return }
        let new = Edit(id: id, text: server[id]!, known: server[id], base: server[id])
        now = index.map { waiting.remove(at: $0) } ?? new
        isNews = true
    }

    private func quote(_ dice: inout WalkDice) throws {
        model.quote("q")
        if isSecret { return }
        while let one = now {
            if !one.isChanged {
                close()
                continue
            }
            guard try yes(&dice) else { return }
            close()
        }
        try same("the quote", composer.quotes.map(\.id), ["q"])
        composer.removeQuote("q")
    }

    private func tapSave(_ dice: inout WalkDice) async throws {
        guard let one = now else { return }
        let (gate, end) = (Gate(), End.allCases.randomElement(using: &dice)!)
        let (count, running) = (edits.saves.count, account.changes.count)
        // One that has not gone out yet would take these.
        answers.set(gate, end.error)
        if one.text.allSatisfy(\.isWhitespace) {
            word()
            saveEdit()
            guard one.saving == nil else { return }
            guard try yes(&dice) else { return }
            try await waitUntil("deleted") { account.changes.count == running }
            return close()
        }
        field.send()
        guard one.saving == nil else { return }
        // An edit of the same message that was given up is on its way still.
        if held.contains(where: { $0.id == one.id }) { return }
        if isSecret {
            try await waitUntil("refused") { account.changes.count == running }
            isNews = true
            return try same("a save of a secret", edits.saves.count, count)
        }
        try await waitUntil("asked") { edits.saves.count == count + 1 }
        try same("the save", edits.saves.last, .init(message: one.id, text: one.text, base: one.base))
        numbers += 1
        held.append(Held(number: numbers, id: one.id, text: one.text, known: one.known, end: end, gate: gate))
        now?.saving = numbers
        if one.known != one.text { now?.known = nil }
        // It has read its end only once it waits there.
        try await quietWindow(0.002)
    }

    private func answer(_ dice: inout WalkDice) async throws {
        guard let index = held.indices.randomElement(using: &dice) else { return }
        let one = held.remove(at: index)
        one.gate.open()
        try await waitUntil("answered") { account.changes.count == held.count }
        if one.end.isDone { server[one.id] = one.text }
        if other.now?.saving == one.number {
            turn()
            ended(one)
            turn()
            // Nobody sees its field.
            isNews = false
            says = one.end == .done ? 0 : 1
            return
        }
        guard now?.saving == one.number else {
            // Of one that was given up only that it may have been done.
            if one.end == .unsureDone || one.end == .unsureNot { says = 1 }
            return
        }
        ended(one)
    }

    private func ended(_ one: Held) {
        now?.saving = nil
        isNews = true
        switch one.end {
        case .done:
            now?.known = one.text
            if now?.isChanged == false {
                close()
            } else {
                isNews = false
                now?.base = one.text.trimmingCharacters(in: .whitespaces)
            }
        case .changed: (now!.known, now!.base) = (nil, nil)
        case .unsureDone, .unsureNot: now?.known = nil
        case .offline, .refused: now?.known = one.known
        }
    }

    private func signOut(_ dice: inout WalkDice) async throws {
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { app.places.isEmpty && account.state.me == nil }
        field.ends()
        nobodyListens()
        if Int.random(in: 0..<3, using: &dice) == 0 {
            user = user == "alice" ? "bob" : "alice"
            (draft, now, waiting, other) = ("", nil, [], Desk())
        } else {
            onBothPages(fromBefore)
        }
        revision += 20
        a.set(Records.state(revision, phase: .signedIn, connection: .online, user: user))
        try a.publish()
        try await waitUntil("signed in") { account.state.me?.userId == user }
        try await ready()
        try await page()
    }

    private func again(late: Bool, _ dice: inout WalkDice) async throws {
        isRefusing = false
        disk.refuseWrites(nil)
        try await written()
        disk.die()
        nobodyListens()
        field.ends()
        if isSecret {
            (draft, now, waiting, other, isSecret) = ("", nil, [], Desk(), false)
        } else {
            onBothPages(fromBefore)
        }
        try await end()
        let gate = late ? disk.hold(.read) : nil
        try await start(user: user)
        guard let gate else {
            try await ready()
            return try await page()
        }
        let before = (draft: draft, edits: (now.map { [$0] } ?? []) + waiting)
        (draft, now, waiting) = ("", nil, [])
        try await page()
        if Bool.random(using: &dice) { try await take(.type, &dice) }
        if Bool.random(using: &dice) { try await choose("m", false, &dice) }
        if Bool.random(using: &dice) { try await take(.type, &dice) }
        gate.open()
        let isEmpty =
            before.draft.isEmpty && before.edits.isEmpty && draft.isEmpty && now?.isChanged != true
            && other.isEmpty
        try await waitUntil("read") { isEmpty ? !account.hasTexts() : isMarked() }
        if !before.edits.isEmpty, isTyped { isHoldingBack = true }
        draft = ComposerText.back(before.draft, draft)
        for one in before.edits {
            if let since = now, since.id == one.id {
                now = one
                if since.isChanged { now?.text = ComposerText.back(one.text, since.text) }
            } else if now == nil, !isHoldingBack {
                now = one
            } else {
                waiting.append(one)
            }
        }
    }
}
