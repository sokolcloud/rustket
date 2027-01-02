import XCTest

/// The steps of the walks that write in a room. No failure holds a word of what was typed.
extension Walk {
    // The field

    var field: XCUIElement { app.textViews["composer.field"].firstMatch }

    /// What stands in the field.
    var typed: String { field.value as? String ?? "" }

    /// A tap on the field; the page has come to rest before it, for a tap that comes with the end of a transition does
    /// nothing, and after it over the keyboard.
    func openField() async throws {
        try await need(field, "composer.field")
        try await needPageRest()
        // Behind the last letter; the element's own tap comes down before the first one.
        field.coordinate(withNormalizedOffset: CGVector(dx: 0.93, dy: 0.8)).tap()
        // An empty room has no list to tell of a rest: there the first tap can be lost.
        if !element("timeline").exists, try await !wait(5, { keyboard != nil }) {
            try note("keyboard", "a tap in a room without a list opened none")
            field.coordinate(withNormalizedOffset: CGVector(dx: 0.93, dy: 0.8)).tap()
        }
        try await need("a tap on the field opens no keyboard") { keyboard != nil }
        typedInto = "composer.field"
        try await needPageRest()
        try await need("the field does not have the keyboard") { frames?.last?.writing?.isFirstResponder != false }
    }

    /// Behind what stands there.
    func write(_ text: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let whole = typed + text
        field.typeText(text)
        try await need("the field does not hold what was typed", timeout: 10) { typed == whole }
    }

    /// Takes all away that stands there; the keyboard is open. The simulator loses a key now and then: only then more are
    /// typed, for what is left, with a line in `audit.txt`.
    func emptyField() async throws {
        for round in 1...3 {
            let count = typed.utf16.count
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: count))
            if try await wait(5, { typed.isEmpty }) { return }
            if round < 3 { try note("composer.field", "lost key", "\(typed.utf16.count) of \(count) are left") }
        }
        try await need("the field cannot be emptied", timeout: 0) { typed.isEmpty }
    }

    func closeKeyboardByButton() async throws {
        try await need(button("composer.keyboard"), "composer.keyboard")
        button("composer.keyboard").tap()
        try await expectNoKeyboard(after: "its button")
        try await needPageRest()
    }

    /// A finger comes down in the list and takes the keyboard with it.
    func pullKeyboardDown() async throws {
        let edge = try XCTUnwrap(frame.writing).composer[0]
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        let x = window.width / 2
        origin.withOffset(CGVector(dx: x, dy: edge - 160)).press(
            forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: x, dy: edge + 250)), withVelocity: 1000,
            thenHoldForDuration: 0)
        try await expectNoKeyboard(after: "a finger pulled it down")
        try await needPageRest()
    }

    /// Until neither list nor composer moves; gives the mark of the last frame. Without a list nothing is told.
    @discardableResult
    func needPageRest() async throws -> Int {
        guard element("timeline").exists else { return frames?.mark ?? 0 }
        var (last, since) = (try? frame, Date())
        try await need("the page does not come to rest") {
            let now = try? frame
            let isStill =
                now != nil && now?.lines == last?.lines && now?.writing?.composer == last?.writing?.composer
                && now?.movement == "none" && now?.writing?.isUnderWay != true
            if !isStill { (last, since) = (now, Date()) }
            return Date().timeIntervalSince(since) > 0.5
        }
        return frames?.mark ?? 0
    }

    // Sending

    /// The row with these words.
    func row(_ words: String) -> XCUIElement {
        app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'row.' AND label CONTAINS %@", words)
        ).firstMatch
    }

    /// Taps "Send" with `words` in the field, the first line of them; gives the message's id. In the frame that shows
    /// the message first the field is empty already.
    @discardableResult
    func send(_ words: String, file: StaticString = #filePath, line: UInt = #line) async throws -> String {
        let send = button("composer.send")
        try await need("\"Send\" stays off") { send.exists && send.isEnabled }
        let mark = frames?.mark ?? 0
        let isOpen = keyboard != nil
        send.tap()
        let row = row(words)
        try await need("no row of the message") { row.exists }
        let id = String(row.identifier.dropFirst("row.".count))
        try await needPageRest()
        try await need("the newest message is not on screen") { (try? frame.messages.last?.id) == "m:\(id)" }
        XCTAssertTrue(typed.isEmpty, "a text is left in the field", file: file, line: line)
        XCTAssertEqual(keyboard != nil, isOpen, "the keyboard after \"Send\"", file: file, line: line)
        let seen = frames?.since(mark) ?? []
        let first = seen.first { $0.line("m:\(id)") != nil }
        XCTAssertEqual(first?.writing?.length, 0, "the field when the message came", file: file, line: line)
        if isOpen {
            let closed = seen.first { $0.writing?.isFirstResponder == false }
            XCTAssertNil(closed, "the keyboard goes in frame \(closed?.number ?? 0)", file: file, line: line)
        }
        return id
    }

    private func says(_ id: String, _ key: String) throws -> Bool {
        let (row, words) = (element("row.\(id)"), try words(key))
        return row.exists && row.label.contains(words)
    }

    /// It is on its way, or its retry waits.
    func needSending(_ id: String) async throws {
        try await need("the message is not on its way") { (try? says(id, "mobile.room.sending")) == true }
    }

    /// The server has given it back.
    func needSent(_ id: String) async throws {
        let others = [
            "mobile.room.sending", "mobile.room.maybe_sent", "room_timeline.not_sent", "mobile.room.waiting",
            "cache.waiting_earlier", "cache.waiting_retry", "cache.waiting_key", "cache.waiting_key_plain",
        ]
        try await need("the message does not become a sent one", timeout: 90) {
            element("row.\(id)").exists && others.allSatisfy { (try? says(id, $0)) == false }
        }
    }

    func needFailed(_ id: String, maybeSent: Bool) async throws {
        try await need("the message does not fail so", timeout: 90) {
            (try? says(id, maybeSent ? "mobile.room.maybe_sent" : "room_timeline.not_sent")) == true
        }
        for name in ["retry", "discard"] { try await need(button("row.\(id).\(name)"), "row.\(name)") }
        try await needPageRest()
    }

    /// The app sends it by itself: for want of a connection once there is one, after the one before it, or after a
    /// pause, the first of which is 15 seconds. `key`: which of them it says.
    func needWaiting(_ id: String, _ key: String) async throws {
        try await need("the message does not wait so", timeout: 90) { (try? says(id, key)) == true }
        for name in ["retry", "discard"] { try await need(button("row.\(id).\(name)"), "row.\(name)") }
        try await needPageRest()
    }

    /// Until a further try of `id`, which waits for its next one, has failed. Right after it the next is farthest away:
    /// a message that leaves by itself takes "Send now" from under the finger, and the name of its author comes there.
    func needNextTry(_ server: Mock.Server, _ id: String) async throws {
        func tries() async throws -> Int { try await mock.sent(server).filter { $0.id == id }.count }
        let (before, end) = (try await tries(), Date().addingTimeInterval(90))
        while try await tries() == before {
            guard Date() < end else { throw Stuck(what: "a message that waits is not tried again") }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        try await needPageRest()
        try await needWaiting(id, "cache.waiting_retry")
    }

    /// "Retry" or "Send now".
    func tapRetry(of id: String) async throws {
        let retry = button("row.\(id).retry")
        XCTAssertTrue(retry.isEnabled, "\"Retry\" is off")
        try await touch(retry, "row.retry")
    }

    /// `composer.line` says exactly this.
    func needLine(_ sentence: String) async throws {
        try await need("the line over the field says something else") {
            element("composer.line").exists && element("composer.line").label == sentence
        }
    }

    // What the server has

    /// `chat.sendMessage` came in for exactly these `texts`, in this order; and those that say `stored` stand in the
    /// room once each, in this order, beside no other message of the person. A message that the server did not keep is
    /// tried again by itself: such tries of one after the other count once.
    func expectServer(
        _ server: Mock.Server, _ rid: String, _ texts: [(text: String, stored: Bool)],
        file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let end = Date().addingTimeInterval(20)
        func sent() async throws -> [Mock.Sending] {
            try await mock.sent(server).reduce(into: []) { all, next in
                if let last = all.last, last.id == next.id, !last.stored, !next.stored { return }
                all.append(next)
            }
        }
        while try await sent().count < texts.count, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        // One too many would come on the heels of what the walk did last.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        func number(_ text: String) -> String {
            texts.firstIndex { $0.text == text }.map { "text \($0 + 1)" } ?? "another text"
        }
        let sent = try await sent()
        XCTAssertEqual(
            sent.map { "\(number($0.text)), stored \($0.stored), \($0.rid == rid)" },
            texts.map { "\(number($0.text)), stored \($0.stored), true" }, "what was sent", file: file, line: line)
        // Those that were there from the start have ids of the scene.
        let mine = try await mock.messages(server, in: rid).filter {
            $0.author.username == Mock.userName && !$0.id.hasPrefix("demo-")
        }
        let kept = sent.filter(\.stored)
        XCTAssertEqual(
            mine.map { number($0.text) }, texts.filter(\.stored).map { number($0.text) },
            "the person's messages in the room", file: file, line: line)
        XCTAssertTrue(mine.map(\.id) == kept.map(\.id), "other ids than were sent", file: file, line: line)
        XCTAssertEqual(Set(mine.map(\.id)).count, mine.count, "a message is there twice", file: file, line: line)
    }

    // What every frame shows

    /// In each frame `id` is the newest message and ends above the composer, and no place is empty; at the end it stands
    /// right on the composer, and that right on the keyboard.
    func expectNewestWhole(
        _ seen: [FrameLog.Frame], _ id: String, _ what: String, file: StaticString = #filePath, line: UInt = #line
    ) throws {
        var worst: (under: CGFloat, hole: CGFloat, frame: Int) = (0, 0, 0)
        for frame in seen {
            guard let page = frame.writing, let shown = frame.line(id) else {
                return XCTFail("\(id) is not in frame \(frame.number), \(what)", file: file, line: line)
            }
            let under = shown.bottom - page.composer[0]
            if under > worst.under { (worst.under, worst.frame) = (under, frame.number) }
            worst.hole = max(worst.hole, page.hole)
        }
        XCTAssertLessThanOrEqual(
            worst.under, 1, "\(id) lies under the composer in frame \(worst.frame), \(what)", file: file, line: line)
        XCTAssertLessThanOrEqual(worst.hole, 1, "an empty place, \(what)", file: file, line: line)
        let (last, places) = (try XCTUnwrap(seen.last), Set(seen.compactMap { $0.writing?.composer[0] }).count)
        let page = try XCTUnwrap(last.writing)
        XCTAssertEqual(
            (last.line("end") ?? last.line(id))?.bottom ?? 0, page.composer[0], accuracy: 1, "the end, \(what)",
            file: file, line: line)
        XCTAssertEqual(page.composer[1], page.keyboard, accuracy: 1, "a gap, \(what)", file: file, line: line)
        try note(
            "frames", what, "\(seen.count) that differ, composer in \(places) places",
            "newest message at most \(worst.under) pt under it, empty at most \(worst.hole) pt")
    }

    /// While a finger pulls the keyboard down: the newest message goes down with it and never up into the composer's
    /// place, the composer only down, right on the keyboard, and no place is empty.
    func expectPulled(
        _ seen: [FrameLog.Frame], _ id: String, file: StaticString = #filePath, line: UInt = #line
    ) throws {
        let pages = seen.compactMap(\.writing)
        let pulled = seen.filter { $0.movement == "finger" && $0.writing?.isFirstResponder == true }
        // A busy machine draws few frames of it: seen between its ends, and by the clock on its way, 0.2 seconds of it.
        let places = pulled.compactMap { $0.writing?.composer[0] }
        XCTAssertGreaterThan(Set(places).count, 2, "the composer does not go with the finger", file: file, line: line)
        let begin = pulled.last { $0.writing?.composer[0] == places.first }?.time ?? 0
        let end = pulled.first { $0.writing?.composer[0] == places.last }?.time ?? 0
        XCTAssertGreaterThan(end - begin, 0.1, "the composer jumps under the finger", file: file, line: line)
        for (one, next) in zip(pages, pages.dropFirst()) where next.composer[0] < one.composer[0] - 1 {
            XCTFail("the composer goes up from \(one.composer) to \(next.composer)", file: file, line: line)
        }
        let hole = pages.map(\.hole).max() ?? 0
        XCTAssertLessThanOrEqual(hole, 1, "an empty place under a finger", file: file, line: line)
        for frame in seen {
            guard let shown = frame.line(id), let page = frame.writing else { continue }
            guard shown.bottom >= page.composer[0] - 1 else {
                XCTFail("\(id) leaves the composer in frame \(frame.number)", file: file, line: line)
                break
            }
        }
    }

    /// Drags up until the list is at its end.
    func pullToEnd() async throws {
        for _ in 0..<4 {
            let (page, last) = (try XCTUnwrap(frame.writing), try frame.lines?.last)
            if let last, abs(last.bottom - page.composer[0]) <= 1 { return }
            app.windows.firstMatch.swipeUp()
            try await needPageRest()
        }
        try await need("the list does not come to its end", timeout: 0) { false }
    }

    // Checks of a picture

    /// A picture with the system's audit, and what holds of every state of the composer. `holds`: the field's text; nil:
    /// there is no field.
    func shootWriting(
        _ name: String, holds text: String?, last: XCUIElement? = nil, audited: Bool = false, still: Bool = true,
        file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await needPageRest()
        XCTAssertEqual(field.exists, text != nil, "\(name): the field", file: file, line: line)
        if let text {
            XCTAssertFalse(field.label.isEmpty, "\(name): the field has no name", file: file, line: line)
            XCTAssertTrue(typed == text, "\(name): the field has another value", file: file, line: line)
            for id in ["composer.send"] + (keyboard == nil ? [] : ["composer.keyboard"]) {
                XCTAssertTrue(button(id).exists, "\(name): no \(id)", file: file, line: line)
                XCTAssertFalse(button(id).label.isEmpty, "\(name): \(id) has no name", file: file, line: line)
            }
            XCTAssertGreaterThanOrEqual(field.frame.height, 43.99, "\(name): the field", file: file, line: line)
        }
        if let keyboard {
            // The list goes on under the keyboard, with the buttons of its rows.
            for part in Shown(try app.snapshot()).controls where !part.id.hasPrefix("row.") {
                XCTAssertLessThanOrEqual(
                    part.frame.maxY, keyboard.minY + 0.5, "\(name): \(part.name) lies under the keyboard",
                    file: file, line: line)
            }
        }
        let wasAtEnd = isLargest && !button("button.newest").exists
        try await shoot(name, to: last, audited: audited, still: still, file: file, line: line)
        // The audit changes the text size, and a list with a message higher than the room can stay elsewhere by that.
        if wasAtEnd, button("button.newest").exists {
            button("button.newest").tap()
            try await need("no way back to the end after the audit") { !button("button.newest").exists }
            try await needPageRest()
        }
    }
}
