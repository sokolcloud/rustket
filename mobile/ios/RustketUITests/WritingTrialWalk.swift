import XCTest

/// The page of `RUSTKET_UI_WRITING` with the real keyboard and real fingers. Needs `RUSTKET_SHOTS`, a folder for the
/// pictures and the frames, and in the simulator the keyboards en_US, zh_Hans-Pinyin, ja_JP-Romaji, th_TH, ko_KR.
@MainActor
final class WritingTrialWalk: WritingWalkCase {
    // 3

    private struct Drag {
        let name: String
        /// How far below the composer's upper edge the finger ends.
        let past: CGFloat
        let velocity: XCUIGestureVelocity
        var hold = 0.3
        /// So many frames at least the finger has to hold the composer in.
        var least = 10
    }

    private func drag(_ drag: Drag, _ place: String) async throws {
        let begin = try await rest()
        let edge = try XCTUnwrap(begin.writing).composer[0]
        let mark = frames.mark
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        let x = app.frame.width / 2
        origin.withOffset(CGVector(dx: x, dy: edge - 160)).press(
            forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: x, dy: edge + drag.past)),
            withVelocity: drag.velocity, thenHoldForDuration: drag.hold)
        let end = try await rest()
        let seen = frames.since(mark).filter { $0.writing != nil }
        let held = seen.filter { $0.finger != nil }
        // From the frame after the one in which the finger has crossed its edge the composer begins where the finger is.
        let past = held.drop { ($0.finger ?? 0) <= edge }.dropFirst()
        let against = past.compactMap { frame in
            frame.finger.flatMap { finger in frame.writing.map { $0.composer[0] - finger } }
        }
        // One line of the list to the finger.
        var line: [CGFloat] = []
        for (one, two) in zip(held, held.dropFirst()) {
            guard let old = one.finger, let new = two.finger, let a = one.writing else { continue }
            if a.composer[0] > edge + 0.5, let id = one.uppermost?.id, let from = one.line(id), let to = two.line(id) {
                line.append(to.top - from.top - (new - old))
            }
        }
        func most(_ all: [CGFloat]) -> CGFloat { all.map(abs).max() ?? 0 }
        let hole = seen.compactMap { $0.writing?.hole }.max() ?? 0
        // The keyboard's place is the one it goes to: on the way only a finger's own places compare.
        let gap = held.compactMap { $0.writing.map { abs($0.keyboard - $0.composer[1]) } }.max() ?? 0
        let after = seen.drop { $0.finger == nil }.drop { $0.finger != nil }
        var jump: CGFloat = 0
        for (one, two) in zip(after, after.dropFirst()) {
            guard let id = one.uppermost?.id, let from = one.line(id), let to = two.line(id) else { continue }
            jump = max(jump, abs(to.top - from.top) / CGFloat(max(1, two.number - one.number)))
        }
        say(
            "3 \(place), \(drag.name): \(held.count) frames held, \(against.count) of them past the composer's edge, "
                + "from the finger composer \(most(against)), line \(most(line)) in \(line.count); hole \(hole), "
                + "composer to the keyboard's guide \(gap); let go at \(held.last?.writing?.composer[0] ?? 0) of \(edge), "
                + "keyboard \(isUp(end) ? "open" : "closed"); fastest line afterwards \(jump) a frame")
        XCTAssertGreaterThanOrEqual(against.count, drag.least, "hardly a frame was seen: \(place), \(drag.name)")
        XCTAssertLessThanOrEqual(hole, 1, "an empty place: \(place), \(drag.name)")
        XCTAssertLessThanOrEqual(gap, 1, "a gap: \(place), \(drag.name)")
        XCTAssertLessThanOrEqual(most(line), 1, "the list jumps: \(place), \(drag.name)")
        XCTAssertLessThanOrEqual(most(against), 1, "the composer jumps: \(place), \(drag.name)")
    }

    private func dragAll(_ host: String) async throws {
        try await open(host)
        for place in ["at the end", "in the middle"] {
            for one in [
                Drag(name: "slowly, a little", past: 60, velocity: 200),
                Drag(name: "slowly, far", past: 250, velocity: 200),
                Drag(name: "fast, a little", past: 60, velocity: 1000, hold: 0, least: 2),
                Drag(name: "fast, far", past: 250, velocity: 2000, hold: 0, least: 4),
            ] {
                app.terminate()
                try await open(host)
                if place != "at the end" { app.buttons["writing.middle"].tap() }
                try await openKeyboard()
                try await drag(one, "\(host) \(place)")
                shoot("3-\(host)-\(place)-\(one.name)".replacingOccurrences(of: " ", with: "-"))
            }
        }
    }

    /// For a film of it, taken from outside.
    func testOneDrag() async throws {
        try await open()
        try await openKeyboard()
        try await drag(Drag(name: "slowly, a little", past: 60, velocity: 200), "one")
    }

    /// After the finger the keyboard goes by itself, sometimes all the rest of the way in one frame. The same drags on a
    /// page of the system's own show whose doing that is.
    func testLettingGoBesideAPlainPage() async throws {
        for (past, velocity) in [(60, 200), (250, 200), (60, 1000), (250, 2000)] as [(CGFloat, XCUIGestureVelocity)] {
            try await open()
            try await openKeyboard()
            try await rest()
            var steps: [String: [CGFloat]] = [:]
            func pull(_ edge: CGFloat) {
                let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
                origin.withOffset(CGVector(dx: 200, dy: edge - 160)).press(
                    forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: 200, dy: edge + past)),
                    withVelocity: velocity, thenHoldForDuration: velocity.rawValue > 500 ? 0 : 0.3)
            }
            let mark = frames.mark
            pull(try writing().composer[0])
            try await rest()
            let after = frames.since(mark).drop { $0.finger == nil }.drop { $0.finger != nil }
            steps["ours"] = after.compactMap { $0.writing?.composer[0] }
            app.terminate()
            app.launchEnvironment = ["RUSTKET_UI_NO_CORE": "1", "RUSTKET_UI_WRITING": "plain"]
            app.launch()
            let plain = app.textViews["plain.field"]
            XCTAssertTrue(plain.waitForExistence(timeout: 20), "no plain page")
            plain.tap()
            var (last, since) = (CGFloat(0), Date())
            try await until("no keyboard") {
                if plain.frame.minY != last { (last, since) = (plain.frame.minY, Date()) }
                return last < app.frame.height - 200 && Date().timeIntervalSince(since) > 0.5
            }
            pull(last)
            let places = app.staticTexts["plain.places"]
            try await until("no places") { places.label.count > 10 }
            steps["plain"] = places.label.split(separator: " ").compactMap { Double($0).map { CGFloat($0) } }
            for (whose, places) in steps.sorted(by: { $0.key < $1.key }) {
                let most = zip(places, places.dropFirst()).map { abs($1 - $0) }.max() ?? 0
                say(
                    "3 let go \(past) past the edge at \(velocity.rawValue), \(whose): from \(places.first ?? 0) to "
                        + "\(places.last ?? 0), \(Set(places).count) places, largest step \(most)")
            }
        }
    }

    /// Hardly past the edge: whether the keyboard ever comes back by itself.
    func testSmallDrags() async throws {
        for past in [4, 10, 20, 35] as [CGFloat] {
            for velocity in [60, 200] as [XCUIGestureVelocity] {
                try await open()
                try await openKeyboard()
                let name = "\(past) pt past the edge at \(velocity.rawValue)"
                // The finger is past the edge for no more frames than its way takes.
                let least = Int(past * 60 / velocity.rawValue)
                let drag = Drag(name: name, past: past, velocity: velocity, least: least)
                try await self.drag(drag, "at the end")
            }
        }
    }

    func testDrags() async throws { try await dragAll("uikit") }

    func testDragsInSwiftUI() async throws { try await dragAll("swiftui") }

    // 4b

    private struct Script {
        let name: String
        /// Of the key for a space: by it the keyboard is known.
        let space: String
        let keys: [String]
        /// Whether its letters stand marked until a word is chosen.
        let marks: Bool
    }

    private let scripts = [
        Script(name: "pinyin", space: "空格", keys: ["n", "i", "h", "a", "o"], marks: true),
        Script(name: "japanese", space: "空白", keys: ["k", "a", "n", "j", "i"], marks: true),
        Script(name: "thai", space: "วรรค", keys: ["ก", "า", "น"], marks: false),
        Script(name: "korean", space: "space", keys: ["ㅎ", "ㅏ", "ㄴ"], marks: false),
    ]

    private func change(to script: Script) async throws {
        let space = app.keyboards.keys["space"]
        for _ in 0..<14 {
            let first = script.keys[0]
            // The button names the keyboard that it brings: the label of the space bar can be the last one's.
            let next = app.buttons["Next keyboard"].firstMatch.value as? String
            if space.exists, script.name != "english", space.label.contains(script.space),
                app.keyboards.keys[first].exists || app.keyboards.keys[first.uppercased()].exists
            {
                return
            }
            app.buttons["Next keyboard"].firstMatch.tap()
            // The Japanese one has the same letters, and sometimes the same label.
            if script.name == "english", next == "English (US)" { return }
            // What the system says about it once.
            let hint = app.buttons["Continue"]
            if hint.waitForExistence(timeout: 1) { hint.tap() }
        }
        say("4b \(script.name): the last keyboard's space is \(space.exists ? space.label : "-")")
        throw Walk.Stuck(what: "no keyboard for \(script.name)")
    }

    private func type(_ script: Script) {
        for key in script.keys { app.keyboards.keys[key].tap() }
    }

    private func keyboards(_ script: Script) async throws {
        try await open()
        try await openKeyboard()
        try await change(to: script)
        for isBehind in [false, true] {
            if isBehind {
                type(script)
                app.keyboards.keys["space"].tap()
            }
            type(script)
            try await Task.sleep(for: .milliseconds(300))
            let (shown, page) = (text, try writing())
            shoot("4b-\(script.name)-\(isBehind ? "behind" : "alone")")
            XCTAssertFalse(shown.isEmpty)
            if script.marks { XCTAssertNotNil(page.marked, "\(script.name): nothing is marked") }
            let mark = frames.mark
            send.tap()
            try await until("nothing was sent") { (frames.since(mark).last?.writing?.length ?? 1) == 0 }
            let row = sent(shown)
            let isAsShown = row.waitForExistence(timeout: 3)
            let after = frames.mark
            try await Task.sleep(for: .seconds(1.2))
            let lengths = Set(frames.since(after).compactMap { $0.writing?.length })
            say(
                "4b \(script.name), \(isBehind ? "behind a word" : "alone"): shown \(shown.utf16.count) units, marked "
                    + "\(page.marked ?? []), sent as shown \(isAsShown), afterwards \(lengths) units, "
                    + "button on: \(send.isEnabled)")
            XCTAssertTrue(isAsShown, "\(script.name): something else was sent")
            XCTAssertEqual(lengths, [0], "\(script.name): something came back")
            XCTAssertFalse(send.isEnabled)
        }
        guard script.marks else { return }
        // A write waits while a word is composed; the word is chosen by the space bar.
        for sends in [false, true] {
            // A word that the page knows, and one being composed behind it.
            type(script)
            app.keyboards.keys["space"].tap()
            if script.name == "japanese" { app.keyboards.buttons["Return"].tap() }
            try await until("the word is not chosen") { try writing().marked == nil }
            let known = text
            type(script)
            let composed = text
            app.buttons["writing.write"].tap()
            try await Task.sleep(for: .milliseconds(300))
            XCTAssertTrue(text == composed, "it was written into a word")
            if sends { send.tap() } else { app.keyboards.keys["space"].tap() }
            // Japanese chooses with one more key.
            if !sends, script.name == "japanese" { app.keyboards.buttons["Return"].tap() }
            try await until("the write does not come") { text.hasPrefix("written. ") }
            let isWhole = text.hasPrefix("written. " + known) && text.utf16.count > 9 + known.utf16.count
            say(
                "6b \(script.name), \(sends ? "Send is tapped" : "a word is chosen"): \(composed.utf16.count) units, "
                    + "\(known.utf16.count) of them known, then \(text.utf16.count), written in front of what was known "
                    + "and the word behind: \(isWhole), marked \(try writing().marked ?? [])")
            XCTAssertFalse(known.isEmpty)
            XCTAssertTrue(isWhole, "\(script.name): what was known is not there any more")
            send.tap()
            try await until("nothing was sent") { try writing().length == 0 }
        }
    }

    func testPinyin() async throws { try await keyboards(scripts[0]) }
    func testJapanese() async throws { try await keyboards(scripts[1]) }
    func testThai() async throws { try await keyboards(scripts[2]) }
    func testKorean() async throws { try await keyboards(scripts[3]) }

    // 4

    private let english = Script(name: "english", space: "space", keys: ["t"], marks: false)

    private func keys(_ word: String) {
        for key in word.map(String.init) {
            let small = app.keyboards.keys[key]
            (key == " " ? app.keyboards.keys["space"] : small.exists ? small : app.keyboards.keys[key.uppercased()])
                .tap()
        }
    }

    /// The line that a send makes has these words, and the owner was told the same text before it. Nil: the text is too
    /// long for a line to show its end.
    private func sends(_ words: String?, _ what: String, by tap: () -> Void) async throws {
        let old = try now.lines?.last { $0.id.hasPrefix("m:") }?.id
        tap()
        try await until("nothing was sent") { try writing().length == 0 }
        try await until("no new line") { try now.lines?.last { $0.id.hasPrefix("m:") }?.id != old }
        if let words {
            let row = app.collectionViews["timeline"].descendants(matching: .any)
                .matching(NSPredicate(format: "label MATCHES[c] %@", "(?s).*\\b\(words)\\b.*")).firstMatch
            XCTAssertTrue(row.waitForExistence(timeout: 3), "\(what): another text was sent")
        }
        XCTAssertEqual(send.value as? String, "one text", "\(what): the owner was told another text")
        try await Task.sleep(for: .seconds(1.2))
        XCTAssertEqual(try writing().length, 0, "\(what): something came back")
    }

    private static let misspelt = [
        ("wnat", "want"), ("teh", "the"), ("dont", "don.t"), ("adn", "and"), ("freind", "friend"),
        ("becuase", "because"),
    ]

    /// "Send" with a correction offered in the keyboard's bar: the corrected word goes, as from any field.
    func testCorrections() async throws {
        try await open()
        try await openKeyboard()
        try await change(to: english)
        for (index, (word, right)) in (Self.misspelt + [("hello", "hello"), ("house", "house")]).enumerated() {
            for isBehind in [false, true] {
                keys((isBehind ? "ok " : "") + word)
                // The bar offers its correction a little later.
                let offer = app.buttons.matching(NSPredicate(format: "label MATCHES[c] %@", right)).firstMatch
                XCTAssertTrue(word == right || offer.waitForExistence(timeout: 5), "word \(index): nothing is offered")
                try await Task.sleep(for: .milliseconds(500))
                XCTAssertTrue(text.lowercased().hasSuffix(word), "corrected before the send")
                try await sends((isBehind ? "ok " : "") + right, "word \(index), behind another \(isBehind)") {
                    send.tap()
                }
            }
        }
        // The key of a hardware keyboard ends no word. Not a word from above: the keyboard learns what is sent as it was
        // typed, and after some runs it no longer corrects it.
        keys("becuase")
        try await Task.sleep(for: .milliseconds(500))
        try await sends("becuase", "Command-Return") { field.typeKey("\n", modifierFlags: .command) }
        say("4 with \"Send\": 12 misspelt words, 4 right ones; with Command-Return: one misspelt word")
    }

    /// All there is, from the hardware keyboard: what was refused has left nothing that ends the app.
    private func undoAndRedo(_ what: String) async throws {
        let before = text
        for _ in 1...12 { app.typeKey("z", modifierFlags: .command) }
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(app.state, .runningForeground, "\(what): undo ends the app")
        let undone = text
        for _ in 1...12 { app.typeKey("z", modifierFlags: [.command, .shift]) }
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(app.state, .runningForeground, "\(what): to do it again ends the app")
        say("7 \(what): undone \(before.utf16.count - undone.utf16.count) units, then again \(text == before)")
        XCTAssertTrue(before.hasPrefix(undone), "\(what): undone to another text")
        XCTAssertTrue(text == before, "\(what): another text after undo and redo")
    }

    /// The keyboard's own ways of putting a word in, where the field has no more room: no word is lost or halved.
    func testAtTheBound() async throws {
        // Room for four: neither the correction nor the space goes in. For five: only the space does not.
        for (room, right, cuts) in [(4, "dont", 2), (5, "don't", 1)] {
            try await open(more: ["RUSTKET_UI_ROOM_LEFT": "\(room)"])
            try await openKeyboard()
            try await change(to: english)
            let begin = try writing().length
            keys("dont")
            try await Task.sleep(for: .milliseconds(500))
            app.keyboards.keys["space"].tap()
            try await until("the space bar is not told") {
                app.buttons["composer.keyboard"].value as? String == "\(cuts)"
            }
            try await Task.sleep(for: .milliseconds(500))
            XCTAssertTrue(text.hasSuffix("and I " + right), "room for \(room): another word")
            XCTAssertEqual(try writing().length, begin + room)
            try await undoAndRedo("room for \(room)")
            try await sends(nil, "room for \(room)") { send.tap() }
        }
        try await open(more: ["RUSTKET_UI_ROOM_LEFT": "3"])
        try await openKeyboard()
        let known = text
        try await change(to: scripts[0])
        var lengths: [Int] = []
        for number in 1...3 {
            type(scripts[0])
            app.keyboards.keys["space"].tap()
            try await until("the word is not chosen") { try writing().marked == nil }
            try await Task.sleep(for: .milliseconds(500))
            lengths.append(try writing().length - known.utf16.count)
            XCTAssertTrue(text.hasPrefix(known), "word \(number): what stood there is not there any more")
        }
        say("7 at the bound: a correction, room for 4 and for 5; three words of pinyin, room for 3: \(lengths)")
        XCTAssertEqual(lengths, [2, 3, 3])
    }

    /// Hangul grows by replacing its last sign: a letter without room touches nothing that stands there.
    func testHangulAtTheBound() async throws {
        for (room, right, cuts) in [(0, "", 9), (1, "ㅎ", 8), (2, "한ㄱ", 5), (3, "한국ㅎ", 2)] {
            try await open(more: ["RUSTKET_UI_ROOM_LEFT": "\(room)"])
            try await openKeyboard()
            let before = text
            try await change(to: scripts[3])
            // No syllable twice in a row: one in place of the other would not be seen.
            for key in ["ㅎ", "ㅏ", "ㄴ", "ㄱ", "ㅜ", "ㄱ", "ㅎ", "ㅏ", "ㄴ"] {
                app.keyboards.keys[key].tap()
                try await Task.sleep(for: .milliseconds(200))
                XCTAssertTrue(text.hasPrefix(before), "room for \(room): what stood there is not there any more")
            }
            let told = app.buttons["composer.keyboard"].value as? String
            let count = text.utf16.count - before.utf16.count
            say("7 Hangul, room for \(room): \(count) units went in, told \(told ?? "-")")
            XCTAssertTrue(text == before + right, "room for \(room): another text")
            XCTAssertEqual(told, "\(cuts)", "room for \(room)")
            try await undoAndRedo("Hangul, room for \(room)")
        }
    }

    /// A word that is composed over a chosen one, in a text that the app has written past the bound.
    func testAWordOverAChosenOnePastTheBound() async throws {
        for script in scripts where script.marks {
            try await open(more: ["RUSTKET_UI_ROOM_LEFT": "-10"])
            try await openKeyboard()
            try await change(to: script)
            let before = text
            field.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.5)).doubleTap()
            try await until("no word is chosen") { try writing().selected[1] > 0 }
            let chosen = try writing().selected[1]
            for key in ["n", "i"] { app.keyboards.keys[key].tap() }
            try await until("nothing is composed") { try writing().marked != nil }
            app.keyboards.keys["space"].tap()
            if script.name == "japanese" { app.keyboards.buttons["Return"].tap() }
            try await until("the word is not chosen") { try writing().marked == nil }
            try await Task.sleep(for: .milliseconds(500))
            let signs = text.filter { !$0.isASCII }.count
            say(
                "7 \(script.name) over \(chosen) units past the bound: \(before.utf16.count) then "
                    + "\(text.utf16.count), \(signs) signs of it")
            XCTAssertGreaterThan(signs, 0, "\(script.name): the new word is not there")
            XCTAssertEqual(text.utf16.count, before.utf16.count - chosen + signs, "\(script.name): something else went")
        }
    }

    /// Who does not want the correction gets the letters.
    func testLettersAsTyped() async throws {
        for isOff in [true, false] {
            try await open(more: isOff ? ["RUSTKET_UI_LETTERS": "1"] : [:])
            try await openKeyboard()
            try await change(to: english)
            // Words of its own: the keyboard learns those that are chosen and corrects them no more.
            for (index, word) in ["wrold", "thign", "jsut", "knwo", "whcih", "poeple"].enumerated() {
                keys("ok " + word)
                try await Task.sleep(for: .milliseconds(500))
                if !isOff {
                    let typed = app.buttons["\u{201C}\(word)\u{201D}"]
                    XCTAssertTrue(typed.waitForExistence(timeout: 3), "the bar does not offer the letters")
                    typed.tap()
                }
                try await sends("ok " + word, "word \(index), \(isOff ? "switched off" : "chosen in the bar")") {
                    send.tap()
                }
            }
        }
        say("4 as typed: 6 misspelt words with autocorrection off, 6 chosen in the bar")
    }

    // 9

    private func isOnScreen(_ frame: FrameLog.Frame) -> String {
        guard let page = frame.writing else { return "no page" }
        let parts = [
            ("the scene is not active", !page.isActive), ("not the key window", !page.isInKeyWindow),
            ("has not appeared", !page.hasAppeared), ("in a transition", page.isInTransition),
            ("something is presented over it", page.isPresentedOver),
        ]
        let failing = parts.filter(\.1).map(\.0)
        return failing.isEmpty ? "holds" : failing.joined(separator: ", ")
    }

    func testOnScreen() async throws {
        for host in ["uikit", "swiftui"] {
            try await open(host)
            say("9 \(host), no keyboard: \(try isOnScreen(now))")
            try await openKeyboard()
            say("9 \(host), keyboard open: \(try isOnScreen(now))")
            XCTAssertEqual(try isOnScreen(now), "holds")
            field.typeText("some words")
            field.press(forDuration: 1.2)
            field.doubleTap()
            let item = app.menuItems.firstMatch
            XCTAssertTrue(item.waitForExistence(timeout: 5), "no edit menu")
            // The witness looks twice a second.
            let mark = frames.mark
            try await until("no frames") { frames.since(mark).count > 3 }
            say("9 \(host), edit menu open: \(try isOnScreen(now)), \(app.menuItems.count) items")
            XCTAssertEqual(try isOnScreen(now), "holds")
            shoot("9-\(host)-edit-menu")
        }
    }

    // 10

    func testHalfASwipeBack() async throws {
        for host in ["uikit", "swiftui"] {
            for isMiddle in [false, true] {
                try await open(host)
                if isMiddle { app.buttons["writing.middle"].tap() }
                try await openKeyboard()
                field.typeText("some words of mine")
                field.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.5)).tap()
                let before = try await rest()
                let words = text
                let mark = frames.mark
                let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
                origin.withOffset(CGVector(dx: 1, dy: 300)).press(
                    forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: 130, dy: 300)), withVelocity: 200,
                    thenHoldForDuration: 0.4)
                let after = try await rest()
                let seen = frames.since(mark).compactMap(\.writing)
                let id = try XCTUnwrap(before.uppermost?.id)
                let away = try XCTUnwrap(after.line(id)).top - XCTUnwrap(before.line(id)).top
                let (old, new) = (try XCTUnwrap(before.writing), try XCTUnwrap(after.writing))
                say(
                    "10 \(host) \(isMiddle ? "middle" : "end"): a transition in "
                        + "\(seen.filter(\.isInTransition).count) frames, line away \(away), composer "
                        + "\(old.composer) then \(new.composer), cursor \(old.selected) then \(new.selected), "
                        + "focus \(new.isFirstResponder), \(isOnScreen(after))")
                XCTAssertTrue(text == words, "another text")
                XCTAssertEqual(old.selected, new.selected)
                XCTAssertEqual(old.composer, new.composer)
                XCTAssertEqual(Set(seen.map(\.composer)), [old.composer], "the composer moves up or down")
                XCTAssertLessThanOrEqual(abs(away), 1)
                XCTAssertTrue(new.isFirstResponder)
                XCTAssertTrue(seen.contains(where: \.isInTransition), "no swipe back was seen")
                shoot("10-\(host)-\(isMiddle ? "middle" : "end")")
            }
        }
    }

    // 12a

    func testKeys() async throws {
        try await open()
        try await openKeyboard()
        try await change(to: english)
        field.typeText("one")
        app.keyboards.buttons["Return"].tap()
        field.typeText("two")
        XCTAssertTrue(text == "one\ntwo", "Return makes no line")
        // The Return key of a hardware keyboard is "\n" here; "\r" presses nothing.
        field.typeKey("\n", modifierFlags: [])
        try await until("a hardware Return makes no line") { text == "one\ntwo\n" }
        field.typeKey("3", modifierFlags: [])
        field.typeKey("\n", modifierFlags: .command)
        try await until("nothing was sent") { sent("one\ntwo\n3").exists }
        XCTAssertEqual(try writing().length, 0)
        say("12a Return makes a line on both keyboards, Command-Return sends")
    }

    // How it looks. Light or dark and the text's size are the simulator's, set from outside.

    private func turn(_ to: UIDeviceOrientation) async throws {
        XCUIDevice.shared.orientation = to
        let isWide = to.isLandscape
        try await until("the phone is not turned") { (app.frame.width > app.frame.height) == isWide }
        try await rest()
    }

    func testLooks() async throws {
        let look = ProcessInfo.processInfo.environment["RUSTKET_LOOK"] ?? "look"
        let written =
            "A message of some length, which has to go on in a second line and perhaps in a third one, "
            + "so that the field is seen to grow."
        for host in ["uikit", "swiftui"] {
            var upright: CGFloat = 0
            for isWide in [false, true] {
                let name = "\(look)-\(host)-\(isWide ? "landscape" : "portrait")"
                try await open(host)
                if isWide { try await turn(.landscapeLeft) }
                shoot("\(name)-closed")
                app.buttons["writing.middle"].tap()
                try await rest()
                shoot("\(name)-middle")
                app.buttons["writing.strip"].tap()
                try await openKeyboard()
                shoot("\(name)-open")
                field.typeText(written)
                let full = try await rest()
                shoot("\(name)-long")
                let page = try XCTUnwrap(full.writing)
                say("looks \(name): composer \(page.composer), field \(field.frame), send \(send.frame)")
                XCTAssertTrue(send.isHittable)
                XCTAssertTrue(app.buttons["composer.keyboard"].isHittable)
                app.buttons["composer.keyboard"].tap()
                try await until("the keyboard stays") { try writing().isFirstResponder == false }
                try await rest()
                shoot("\(name)-closed-long")
                if isWide {
                    try await turn(.portrait)
                    shoot("\(name)-turned-back")
                    XCTAssertEqual(field.frame.height, upright, accuracy: 1, "\(name): another height after the turn")
                } else {
                    upright = field.frame.height
                }
            }
        }
    }

    // 13

    func testMenus() async throws {
        for host in ["uikit", "swiftui"] {
            for isMiddle in [false, true] {
                try await open(host)
                if isMiddle { app.buttons["writing.middle"].tap() }
                try await openKeyboard()
                field.typeText("some words")
                for chooses in [true, false] {
                    try await menu("\(host) \(isMiddle ? "middle" : "end")", chooses: chooses)
                }
            }
        }
    }

    func testMenusOverAMarkedWord() async throws {
        for isMiddle in [false, true] {
            try await open()
            if isMiddle { app.buttons["writing.middle"].tap() }
            try await openKeyboard()
            try await change(to: scripts[0])
            type(scripts[0])
            XCTAssertNotNil(try writing().marked)
            for chooses in [true, false] {
                try await menu("marked \(isMiddle ? "middle" : "end")", chooses: chooses)
            }
        }
    }

    private func menu(_ what: String, chooses: Bool) async throws {
        let before = try await rest()
        let words = text
        let mark = frames.mark
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        origin.withOffset(CGVector(dx: 150, dy: 250)).press(forDuration: 1)
        let item = app.buttons["Reply"]
        XCTAssertTrue(item.waitForExistence(timeout: 5), "no menu")
        let open = try now
        shoot("13-\(what)-\(chooses ? "choose" : "cancel")-open".replacingOccurrences(of: " ", with: "-"))
        if chooses { item.tap() } else { origin.withOffset(CGVector(dx: 200, dy: 90)).tap() }
        try await until("the menu stays") { !item.exists }
        let after = try await rest()
        let seen = frames.since(mark)
        let id = try XCTUnwrap(before.uppermost?.id)
        let places = seen.compactMap { $0.line(id)?.top }
        let start = try XCTUnwrap(before.line(id)).top
        let (old, new) = (try XCTUnwrap(before.writing), try XCTUnwrap(after.writing))
        say(
            "13 \(what), \(chooses ? "chosen" : "cancelled"): line at most \(places.map { abs($0 - start) }.max() ?? 0) "
                + "away on the way, \((after.line(id)?.top ?? .nan) - start) at the end, hole "
                + "\(seen.compactMap { $0.writing?.hole }.max() ?? 0); composer \(old.composer) then "
                + "\(seen.compactMap { $0.writing?.composer[0] }.max() ?? 0) at the lowest, then \(new.composer); "
                + "focus \(new.isFirstResponder); marked \(old.marked ?? []) then \(new.marked ?? []); "
                + "with the menu open: \(isOnScreen(open))")
        XCTAssertLessThanOrEqual(abs((after.line(id)?.top ?? .infinity) - start), 1, "\(what): the line has moved")
        // The system tells the height of the pinyin keyboard, 329 pt and not 328, only when it comes up again.
        XCTAssertEqual(new.composer[1], new.keyboard, "\(what): not at the keyboard")
        XCTAssertEqual(new.keyboard, old.keyboard, accuracy: 1, "\(what): the keyboard is not back")
        XCTAssertTrue(new.isFirstResponder)
        XCTAssertEqual(new.marked, old.marked)
        XCTAssertEqual(new.length, old.length)
        XCTAssertTrue(text == words, "another text")
    }
}
