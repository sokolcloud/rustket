import XCTest

/// Passes 19 and 20: every state of the lower end of a room in which one writes, in another language, look and text
/// size; pass 20 also turns the phone.
final class WriteGalleryWalk: WalkCase {
    private static let quiet = "demo-quiet"

    /// What is typed, in the language of the pass.
    private struct Said {
        let one: String
        /// Five lines.
        let five: String
        /// Thai, Russian and an emoji.
        let mixed: String
        let first: String
        let second: String

        init(_ language: String) {
            mixed = "สวัสดี, привет 🌿"
            if language == "ru" {
                one = "Ключ лежит под ковриком."
                five = "Полки уже здесь.\nЛампы тоже.\nСтулья привезут позже.\nНачинаем в девять.\nДо встречи."
                first = "Первая коробка полная."
                second = "Вторая пока пустая."
            } else {
                one = "กุญแจอยู่ใต้พรม"
                five = "ชั้นวางมาแล้ว\nโคมไฟก็มาแล้ว\nเก้าอี้จะมาทีหลัง\nเราเริ่มเก้าโมง\nแล้วพบกัน"
                first = "กล่องแรกเต็มแล้ว"
                second = "กล่องที่สองยังว่าง"
            }
        }
    }

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    private func enter(
        _ rid: String = quiet, _ name: String = "quiet-corner"
    ) async throws -> (walk: Walk, server: Mock.Server, said: Said) {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.openRoom(rid, name)
        try await walk.need(walk.field, "composer.field")
        return (walk, server, Said(walk.language))
    }

    /// Nothing in it, one line, five, and three scripts.
    @MainActor
    func testField() async throws {
        let (walk, server, said) = try await enter()
        XCTAssertEqual(walk.field.label, try walk.words("room_composer.placeholder"))
        try await walk.shootWriting("field-01-closed", holds: "")
        try await walk.openField()
        try await walk.shootWriting("field-02-empty", holds: "")
        for (name, text) in [("03-one", said.one), ("04-five", said.five), ("05-mixed", said.mixed)] {
            try await walk.write(text)
            try await walk.shootWriting("field-\(name)", holds: text)
            // The audit changes the text size: what is measured comes after it.
            try walk.expectFieldOnScreen("field-\(name)")
            if name != "05-mixed" { try await walk.emptyField() }
        }
        try await walk.needSent(try await walk.send(said.mixed))
        try await walk.shootWriting("field-06-sent", holds: "")
        try await walk.expectServer(server, Self.quiet, [(said.mixed, true)])
    }

    /// A message on its way with another one behind it; one that is sent again later with one that waits for it; both
    /// refused; and one that is back in the field.
    @MainActor
    func testFailures() async throws {
        let (walk, server, said) = try await enter()
        try await walk.openField()
        try await walk.mock.echo(server, .never)
        try await walk.mock.answer(server, on: .send, how: .hold)
        try await walk.write(said.first)
        let first = try await walk.send(said.first)
        try await walk.needSending(first)
        try await walk.write(said.second)
        let waits = try walk.words("mobile.composer.waits")
        try await walk.needLine(waits)
        XCTAssertEqual(walk.button("composer.send").value as? String, waits)
        try await walk.shootWriting("failures-01-waits", holds: said.second, audited: true, still: false)
        try walk.auditAlone("failures-01-waits")
        // The one that is held was stored, and the app finds it.
        try await walk.mock.answer(server, on: .send, how: .cut)
        try await walk.needSent(first)
        let second = try await walk.send(said.second)
        try await walk.needWaiting(second, "cache.waiting_retry")
        try await walk.shootWriting("failures-02-waits", holds: "")
        try await walk.write(said.one)
        let third = try await walk.send(said.one)
        try await walk.needWaiting(third, "cache.waiting_earlier")
        try await walk.shootWriting("failures-03-behind", holds: "")

        // Each is tried in its turn, after its pause.
        try await walk.mock.answer(server, on: .send, how: .refused)
        try await walk.needFailed(third, maybeSent: false)
        try await walk.shootWriting("failures-04-not-sent", holds: "")
        try await walk.closeKeyboardByButton()
        try await walk.shootWriting("failures-05-both", holds: "")

        try await walk.mock.longest(server, 5)
        // What the server tells after the setting comes after it.
        try await walk.needTyping(server, in: Self.quiet, "leo")
        try await walk.mock.typing(server, in: Self.quiet, "leo", false)
        try await walk.openField()
        try await walk.write(said.one)
        walk.button("composer.send").tap()
        try await walk.needLine(try walk.words("room_composer.too_long", count: 5))
        try await walk.shootWriting("failures-06-too-long", holds: said.one)
        try await walk.expectServer(
            server, Self.quiet, [(said.first, true), (said.second, false), (said.one, false)])
    }

    /// Each sentence in place of the field, with a text that was typed and without. That of an archived room cannot be
    /// seen here: its page goes, and no link opens it.
    @MainActor
    func testClosed() async throws {
        let (walk, server, said) = try await enter()
        for (state, key) in [
            (Mock.State.readOnly, "room_composer.block.read_only"), (.muted, "room_composer.block.muted"),
            (.encrypted, "mobile.room.no_encrypted_writing"),
        ] {
            for text in [nil, said.one] {
                if let text {
                    try await walk.openField()
                    try await walk.write(text)
                }
                try await walk.mock.set(server, Self.quiet, state, true)
                try await walk.needClosed(key, keeps: text)
                try await walk.shootWriting(
                    "closed-\(state.rawValue)\(text == nil ? "" : "-kept")", holds: nil, last: walk.lastLine)
                guard state != .encrypted else {
                    try await question(walk, server, said, text)
                    continue
                }
                try await walk.mock.set(server, Self.quiet, state, false)
                try await walk.need(walk.field, "composer.field")
                guard text != nil else { continue }
                try await walk.openField()
                try await walk.emptyField()
                try await walk.closeKeyboardByButton()
            }
        }
        try await walk.expectServer(server, Self.quiet, [])
    }

    @MainActor
    private func question(_ walk: Walk, _ server: Mock.Server, _ said: Said, _ text: String?) async throws {
        let name = "question\(text == nil ? "" : "-kept")"
        try await walk.mock.set(server, Self.quiet, .encrypted, false)
        try await walk.needQuestion(keeps: text)
        try await walk.shootWriting(name, holds: nil)
        if walk.isLargest {
            try await walk.turn()
            try await walk.needPageRest()
            try await walk.shootWriting("\(name)-turned", holds: nil)
            try await walk.turn(to: .portrait)
            try await walk.needPageRest()
        }
        try await walk.agree()
        try await walk.shootWriting("\(name)-agreed", holds: text ?? "")
    }

    /// After a new start: a message that waits still, with its mark in the list.
    @MainActor
    func testKept() async throws {
        let walk = try Walk(self)
        let (state, said) = (Walk.freshState(), Said(walk.language))
        let server = try await walk.enterReading(state: state)
        try await walk.openRoom(Self.quiet, "quiet-corner")
        try await walk.mock.answer(server, on: .send, how: .cut)
        try await walk.openField()
        try await walk.write(said.one)
        let id = try await walk.send(said.one)
        try await walk.needWaiting(id, "cache.waiting_retry")
        walk.app.terminate()
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        try await walk.needLiveRooms()
        try await walk.reachRow("room.\(Self.quiet)")
        try await walk.needMark("mobile.uploads.waiting", in: Self.quiet, true)
        try await walk.shoot("kept-01-mark")
        try await walk.openRoom(Self.quiet, "quiet-corner")
        try await walk.needWaiting(id, "cache.waiting_retry")
        try await walk.shootWriting("kept-02-waits", holds: "")
        try await walk.expectServer(server, Self.quiet, [(said.one, false)])
    }

    /// The questions before one leaves, at their longest.
    @MainActor
    func testLeaving() async throws {
        let walk = try Walk(self)
        let said = Said(walk.language)
        let server = try await walk.enterWithKeysAndTexts(said: said.one)
        try await walk.shootBothWarnings("leaving")
        try await walk.expectServer(server, Walk.withKeys, [(said.one, false)])
    }

    /// In a direct message: who has blocked whom.
    @MainActor
    func testBlocked() async throws {
        let (walk, server, _) = try await enter("demo-dm-priya", "Priya Raman")
        for (state, key) in [
            (Mock.State.blocked, "room_composer.block.blocked"), (.blocker, "room_composer.block.you_blocked"),
        ] {
            try await walk.mock.set(server, "demo-dm-priya", state, true)
            try await walk.needClosed(key, keeps: nil)
            try await walk.shootWriting("blocked-\(state.rawValue)", holds: nil, last: walk.lastLine)
            try await walk.mock.set(server, "demo-dm-priya", state, false)
            try await walk.need(walk.field, "composer.field")
        }
        // Somebody who is no member cannot write either.
        try walk.openLink(to: "path=channel/guests", of: server)
        try await walk.needPlace("guests")
        try await walk.needClosed("room_composer.block.not_subscribed", keeps: nil)
        try await walk.shootWriting("blocked-no-member", holds: nil, last: walk.lastLine)
    }

    /// Who is typing, with the keyboard open and without. Where the room is short this line gives way to the list.
    @MainActor
    func testTyping() async throws {
        let (walk, server, said) = try await enter()
        try await walk.openField()
        try await walk.write(said.one)
        if !walk.isLargest {
            try await walk.whileTyping(server, in: Self.quiet, "leo") {
                try await walk.shootWriting("typing-01-open", holds: said.one, audited: true)
            }
            try await walk.whileTyping(server, in: Self.quiet, "leo") { try walk.auditAlone("typing-01-open") }
        }
        try await walk.closeKeyboardByButton()
        try await walk.whileTyping(server, in: Self.quiet, "leo") {
            try await walk.shootWriting("typing-02-closed", holds: said.one, audited: true)
        }
    }

    /// The way to the newest message, over the field with the keyboard open.
    @MainActor
    func testNewest() async throws {
        let (walk, server, said) = try await enter("demo-long", "release-planning")
        try await walk.openField()
        try await walk.write(said.one)
        try await walk.closeKeyboardByButton()
        try await walk.need("no way to the newest message") {
            if walk.button("button.newest").exists { return true }
            // At the largest text the strip over the messages is most of the page, and a finger on it moves nothing.
            guard let free = (try? walk.frame)?.free else { return false }
            let height = free.upperBound - free.lowerBound
            let list = CGRect(x: 0, y: free.lowerBound, width: walk.free.width, height: height)
            walk.drag(by: height * 0.8, in: list)
            return false
        }
        try await walk.openField()
        try await walk.need(walk.button("button.newest"), "button.newest")
        try await walk.shootWriting("newest-01-open", holds: said.one)
        let id = try await walk.send(said.one)
        try await walk.needSent(id)
        try await walk.needPageRest()
        try walk.expectAtBottom("m:\(id)")
        try await walk.expectServer(server, "demo-long", [(said.one, true)])
    }

    /// The menu of a message, one quote over the field, and three with one whose message is gone; pass 20 also on a turned
    /// phone.
    @MainActor
    func testQuotes() async throws {
        let (walk, server, said) = try await enter()
        func menu(_ name: String, _ line: String) async throws {
            try await walk.openMenu(line)
            try await walk.shoot(name)
            // The audit changes the text size, and the menu may go with that.
            if try walk.choices().isEmpty { try await walk.openMenu(line) }
            // An old message of one's own: neither unread nor to be deleted any more.
            try await walk.expectMenu(
                [.thread, .quote, .copy, .select, .link, .edit, .star, .follow], reacts: true, name)
            try await walk.closeMenu()
            try await walk.needPageRest()
        }
        func id(_ number: Int) -> String { "demo-quiet-h00\(number)" }
        /// At the largest text the bars leave the list little more than a line, too few points to aim at a place.
        func quote(_ number: Int) async throws {
            let line = "m:\(id(number))"
            func part() throws -> CGFloat {
                let frame = try walk.frame
                guard let free = frame.free, let shown = frame.line(line) else { return 0 }
                return min(free.upperBound, shown.bottom) - max(free.lowerBound, shown.top)
            }
            for _ in 0..<40 where try part() < 44 {
                walk.scroll(older: true)
                try await walk.needRest()
            }
            try await walk.quote(line)
            try await walk.needWritable()
            try await walk.closeKeyboardByButton()
        }
        try await menu("quotes-01-menu", "m:\(id(5))")
        if walk.isLargest {
            try await walk.turn()
            try await walk.needPageRest()
            let line = try XCTUnwrap(walk.frame.messages.last { (try? walk.frame.shows($0.id)) == true }).id
            try await menu("quotes-01-turned", line)
            try await walk.turn(to: .portrait)
            try await walk.needPageRest()
        }
        try await quote(5)
        try await walk.shootWriting("quotes-02-one", holds: "")
        try await walk.openField()
        try await walk.write(said.one)
        try await walk.shootWriting("quotes-03-one-open", holds: said.one)
        try walk.expectFieldOnScreen("quotes-03-one-open")
        try await walk.closeKeyboardByButton()
        for number in [4, 3] { try await quote(number) }
        try await walk.mock.delete(server, id(4), in: Self.quiet)
        try await walk.need("the deleted message stays") { !walk.element("row.\(id(4))").exists }
        try await walk.needPageRest()
        try await walk.touch(walk.button("composer.send"), "composer.send")
        try await walk.needLine(try walk.words("mobile.composer.quote_unavailable"))
        try await walk.needBars(3)
        try await walk.shootWriting("quotes-04-three", holds: said.one)
        // The bars take the whole list then: no message is there to open a menu on.
        if walk.isLargest {
            try await walk.turn()
            try await walk.shootWriting("quotes-05-turned", holds: said.one)
            try await walk.turn(to: .portrait)
            try await walk.needPageRest()
        }
        try await walk.removeQuote(2)
        try await walk.need("the error stays") { !walk.element("composer.line").exists }
        try await walk.needSent(try await walk.send(said.one))
        try await walk.shootWriting("quotes-06-sent", holds: "")
        let whole = Walk.quoting([id(5), id(3)], in: "quiet-corner", of: server, said.one)
        try await walk.expectServer(server, Self.quiet, [(whole, true)])
    }

    /// Encryption is on and nobody has the key: a message that came readable has an open lock. Once it is off and the
    /// person has agreed, the field says what goes out, and that the locked messages come later.
    @MainActor
    func testOpenLock() async throws {
        let walk = try Walk(self)
        let (server, said) = (try await walk.enterReading("new-keys"), Said(walk.language))
        try await walk.openRoom("demo-platform-team", "platform-team")
        let id = try await walk.mock.message(server, in: "demo-platform-team", from: "leo", said.one)
        let words = try walk.words("e2e.msg_not_encrypted")
        try await walk.need("no open lock on a readable message") {
            walk.element("row.\(id)").exists && walk.element("row.\(id)").label.contains(words)
        }
        try await walk.needPageRest()
        try await walk.shootWriting("lock-01-open", holds: nil, last: walk.lastLine)
        try await walk.mock.set(server, "demo-platform-team", .encrypted, false)
        try await walk.needQuestion(keeps: nil)
        try await walk.agree()
        try await walk.shootWriting("lock-02-agreed", holds: "")
        XCTAssertEqual(
            walk.field.label,
            try walk.words("room_composer.placeholder_room_readable", ["room": "platform-team"]))
    }

    /// Pass 20: on a turned phone the buttons and one whole line of the field stay over the keyboard, which goes by its
    /// button.
    @MainActor
    func testTurned() async throws {
        let (walk, server, said) = try await enter()
        try XCTSkipUnless(walk.isLargest, "only at the largest text")
        try await walk.turn()
        try await walk.shootWriting("turned-01-closed", holds: "")
        try await walk.openField()
        try await walk.shootWriting("turned-02-empty", holds: "")
        try walk.expectFieldOnScreen("turned-02-empty")
        try await walk.write(said.five)
        try await walk.shootWriting("turned-03-five", holds: said.five)
        try walk.expectFieldOnScreen("turned-03-five")
        try await walk.closeKeyboardByButton()
        try await walk.shootWriting("turned-04-closed-five", holds: said.five)
        try await walk.openField()
        // The list has no place beside the open keyboard, so its rows are not in the tree.
        walk.button("composer.send").tap()
        try await walk.need("a text is left in the field") { walk.typed.isEmpty }
        XCTAssertNotNil(walk.keyboard, "the keyboard goes with \"Send\"")
        try await walk.closeKeyboardByButton()
        let row = walk.row(String(said.five.prefix { $0 != "\n" }))
        try await walk.need("no row of the message") { row.exists }
        try await walk.needSent(String(row.identifier.dropFirst("row.".count)))
        try await walk.turn(to: .portrait)
        try await walk.needPageRest()
        try await walk.shootWriting("turned-05-back", holds: "")
        try await walk.expectServer(server, Self.quiet, [(said.five, true)])
    }

    override func tearDown() { Walk.end() }
}

extension Walk {
    /// With the keyboard open: the two buttons whole, and of the field as much as one line is high, between the bar and
    /// the keyboard. Of the frames and the tree at once.
    func expectFieldOnScreen(_ name: String, file: StaticString = #filePath, line: UInt = #line) throws {
        let (keyboard, page) = (try XCTUnwrap(keyboard), try XCTUnwrap(frame.writing))
        let top = bar?.maxY ?? window.minY
        XCTAssertLessThanOrEqual(page.composer[1], keyboard.minY + 1, "\(name): the composer", file: file, line: line)
        for id in ["composer.send", "composer.keyboard"] {
            let place = button(id).frame
            XCTAssertTrue(
                place.minY >= top - 1 && place.maxY <= keyboard.minY + 1, "\(name): \(id) at \(place)", file: file,
                line: line)
            XCTAssertTrue(button(id).isHittable, "\(name): \(id) takes no tap", file: file, line: line)
        }
        let place = field.frame
        let seen = min(place.maxY, keyboard.minY) - max(place.minY, top)
        // A line of the body text at the largest size is some 62 points high, at the usual one 20.
        XCTAssertGreaterThanOrEqual(
            seen, isLargest ? 62 : 43.99, "\(name): the field at \(place)", file: file, line: line)
        try note(name, "field", "\(place)", "seen \(seen)", "keyboard \(keyboard)", "composer \(page.composer)")
    }
}
