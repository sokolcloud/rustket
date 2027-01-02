import XCTest

/// Pass 26: what can be done with a message: reactions, pin, star, the link, "Delete". Each test starts by itself on a
/// server of its own, and its end compares what that was asked to change.
final class ChangeWalk: WalkCase {
    private typealias Asked = Walk.Asked

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    // Reactions

    /// From the menu's first lines, by a chip and by the picker, there and back.
    @MainActor
    func testReactions() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let (own, leo) = (room.id("own"), room.id("leo"))
        try await walk.openMenu(room.line("own"))
        try await walk.shoot("react-01-menu")
        // The audit changes the text size, and the menu may go with that.
        if try walk.choices().isEmpty { try await walk.openMenu(room.line("own")) }
        try await walk.choose(quick: "😍")
        try await walk.needReaction(own, "😍", 1, mine: true)
        try await walk.needPageRest()
        try await walk.shoot("react-02-chip")
        try await walk.openMenu(room.line("own"))
        try await walk.expectMenu(
            [.thread, .quote, .reactions, .copy, .select, .link, .edit, .pin, .star, .follow, .delete], reacts: true,
            given: 1,
            "one's own")
        try await walk.closeMenu()
        try await walk.touch(walk.chip(own, "😍"), "a reaction")
        try await walk.needReaction(own, "😍", 0)

        try await walk.openPicker(room.line("own"))
        try await walk.shoot("react-03-picker")
        // "People", the 29th: a sleeping face, which the menu does not have.
        let picked = walk.button("emoji.0.28")
        try await walk.touch(picked, "emoji.0.28")
        try await walk.needNoSheet()
        try await walk.needReaction(own, "😴", 1, mine: true)
        // Another one's is joined, and left again by the menu, which marks it.
        try await walk.touch(walk.chip(leo, "👍"), "a reaction")
        try await walk.needReaction(leo, "👍", 1)
        try await walk.openMenu(room.line("leo"))
        try await walk.choose(quick: "👍")
        try await walk.needReaction(leo, "👍", 2, mine: true)
        try await walk.openMenu(room.line("leo"))
        try await walk.choose(quick: "👍", given: true)
        try await walk.needReaction(leo, "👍", 1)
        try await walk.expectChanges(
            server,
            [
                Asked(.react, own, on: true), Asked(.react, own, on: false), Asked(.react, own, on: true),
                Asked(.react, leo, on: false), Asked(.react, leo, on: true), Asked(.react, leo, on: false),
            ])
        try await walk.expectNoSentence("reactions that worked")
    }

    /// Two quick taps are one change; a finger 10 points under a chip is none, also none of the message below it.
    @MainActor
    func testFingersOnAChip() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let leo = room.id("leo")
        let (chip, fingers) = (walk.chip(leo, "👍"), walk.fingers.count)
        chip.doubleTap()
        try await walk.needReaction(leo, "👍", 1)
        try await walk.expectChanges(server, [Asked(.react, leo, on: false)])
        XCTAssertEqual(walk.fingers.count, fingers + 2, "the fingers of two quick taps")

        // Drawn 32 points high in the middle of the 44 that take the finger; the system reaches one or two points beyond
        // them (measured: up to 23 from the middle on iOS 26.5, up to 24 on 27.3, never 26).
        let place = chip.frame
        // Beside the name of the next message, whose own 44 points begin here.
        let under = CGPoint(x: place.maxX - 4, y: place.midY + 26)
        for (point, what) in [
            (under, "under it"), (CGPoint(x: place.maxX + 60, y: place.midY), "beside the last one"),
        ] {
            let before = walk.fingers.count
            walk.tapWindow(at: point)
            try await walk.need("no finger came down") { walk.fingers.count > before }
            // What a tap does would come by now.
            try await Task.sleep(nanoseconds: 1_000_000_000)
            XCTAssertFalse(walk.button("sheet.close").exists, "a finger \(what) opens a sheet")
        }
        try await walk.needReaction(leo, "👍", 1)
        try await walk.expectChanges(server, [Asked(.react, leo, on: false)])
    }

    /// "+N" and the menu's entry open who reacted, whose heads set one's own; where one may not react a chip does so too,
    /// and a head is no button.
    @MainActor
    func testWhoReacted() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let leo = room.id("leo")
        // The server's own emoji in words and as a reaction.
        let words = { (text: String) in ["type": "PLAIN_TEXT", "value": text] }
        let own: [String: Any] = ["type": "EMOJI", "value": words("tea_time"), "shortCode": "tea_time"]
        let line: [Any] = [words("Come for "), own, words(" and bring cups")]
        let text = "Come for :tea_time: and bring cups"
        try await walk.mock.post(
            server, ["rid": room.rid, "msg": text, "md": [["type": "PARAGRAPH", "value": line]]])
        func fetched() async throws -> Int {
            try await walk.mock.requests(server).filter { $0 == "/emoji-custom/tea_time.png" }.count
        }
        let end = Date().addingTimeInterval(20)
        while try await fetched() == 0, Date() < end { try await Task.sleep(nanoseconds: 200_000_000) }
        try await walk.need("the message is not there") { walk.row("Come for").exists }
        try await walk.needPageRest()
        // Before the first picture: its audit looks at the largest text, which has them larger.
        let count = try await fetched()
        XCTAssertEqual(count, 1, "one for both places")
        try await walk.shoot("who-00-tea")
        try await walk.openWho(room.line("leo"))
        try await walk.shoot("who-01-two")
        let label = try walk.words("mobile.room.reaction", ["emoji": ":tea_time:", "count": "2"])
        let mine = try walk.words("mobile.room.reaction_mine", ["emoji": ":tea_time:", "count": "2"])
        let head = walk.app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH 'reacted.' AND label CONTAINS ':tea_time:'")
        ).firstMatch
        try await walk.touch(head, "reacted.1")
        try await walk.need("the head does not say one's own") { head.exists && head.label == mine }
        XCTAssertNotEqual(label, mine)
        try await walk.shoot("who-02-joined")
        try await walk.closeSheet()
        try await walk.needReaction(leo, ":tea_time:", 2, mine: true)
        try await walk.goBack()

        let rules = Walk.Place.rules
        try await walk.enter(rules)
        try await walk.touch(walk.chip(rules.id("leo"), "👀"), "a reaction")
        try await walk.needSheet(.who)
        XCTAssertTrue(walk.element("reacted.0").exists, "no head")
        XCTAssertFalse(walk.button("reacted.0").exists, "a head is a button where one may not react")
        try await walk.shoot("who-03-read-only")
        try await walk.closeSheet()
        try await walk.goBack()

        let blocks = Walk.Place.blocks
        try await walk.enter(blocks)
        let many = blocks.id("reactions-many")
        try await walk.bring(blocks.line("reactions-many"), to: -200...60)
        try await walk.touch(walk.button("row.\(many).reaction.more"), "row.reaction.more")
        try await walk.needSheet(.who)
        try await walk.shoot("who-04-many")
        try await walk.closeSheet()
        try await walk.expectChanges(server, [Asked(.react, leo, on: true)])
    }

    // Pin, star, link, delete

    /// The menu is the only sign of a pin and a star.
    @MainActor
    func testPinStarAndLink() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let (sam, line) = (room.id("sam"), room.line("sam"))
        let first: [Walk.Choice] = [.thread, .quote, .copy, .select, .link]
        func now(_ pin: Walk.Choice, _ star: Walk.Choice, then choice: Walk.Choice) async throws {
            try await walk.openMenu(line)
            try await walk.expectMenu(
                first + [.edit, pin, star, .unread, .follow, .report, .reportUser, .delete], reacts: true,
                "before \(choice)")
            try await walk.choose(choice)
        }
        try await now(.pin, .star, then: .pin)
        try await walk.expectChanges(server, [Asked(.pinMessage, sam)])
        try await now(.unpin, .star, then: .star)
        try await walk.expectChanges(server, [Asked(.pinMessage, sam), Asked(.starMessage, sam)])
        try await now(.unpin, .unstar, then: .unpin)
        let three = [Asked(.pinMessage, sam), Asked(.starMessage, sam), Asked(.unPinMessage, sam)]
        try await walk.expectChanges(server, three)
        try await now(.pin, .unstar, then: .unstar)
        let all = three + [Asked(.unStarMessage, sam)]
        try await walk.expectChanges(server, all)
        try await walk.expectNoSentence("a pin and a star that worked")

        let asked = Date()
        try await now(.pin, .star, then: .link)
        try await walk.needSentence(try walk.words("room_timeline.link_copied"), "the link", since: asked)
        try await walk.shoot("link-01-copied", audited: true)
        try await walk.closeMessage()
        try await walk.openField()
        let link = try await walk.paste()
        XCTAssertTrue(link == "\(server.address)/channel/\(room.name)?msg=\(sam)", "another link on the pasteboard")
        try await walk.emptyField()
        try await walk.expectChanges(server, all)
    }

    /// In the middle of the messages. "Cancel" does nothing; after the yes the row goes, and what stands above it stays.
    @MainActor
    func testDelete() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        for number in 1...14 {
            try await walk.mock.message(server, in: room.rid, from: number % 2 == 0 ? "leo" : "sam", "Shelf \(number)")
        }
        let (line, id) = (room.line("starred"), room.id("starred"))
        try await walk.bring(line, to: 150...300)
        let mark = try await walk.needPageRest()
        try await walk.askToDelete(line)
        try await walk.shoot("delete-01-question", audited: true)
        try await walk.answer("room_timeline.cancel")
        try await walk.needNoAlert()
        try await walk.needPageRest()
        XCTAssertTrue(walk.element("row.\(id)").exists, "\"Cancel\" deletes")
        try await walk.expectChanges(server, [])
        walk.expectStill(try walk.seen(since: mark), after: "a question was answered with \"Cancel\"")

        try await walk.askToDelete(line)
        let lines = try (walk.frame.lines ?? []).map(\.id)
        try await walk.confirmDelete()
        try await walk.need("the deleted message stays") { !walk.element("row.\(id)").exists }
        try await walk.needPageRest()
        let below = Set(lines.drop { $0 != line })
        walk.expectStill(try walk.seen(since: mark), after: "a message was deleted", changed: below)
        try await walk.shoot("delete-02-gone")
        try await walk.expectChanges(server, [Asked(.delete, id)])
        try await walk.expectNoSentence("a deletion that worked")
        // Last: the audit changes the text size, and that the place of the list.
        try await walk.askToDelete(room.line("file"))
        try walk.auditAlone("delete-01-question")
        try await walk.answer("room_timeline.cancel")
        try await walk.needNoAlert()
        try await walk.expectChanges(server, [Asked(.delete, id)])
    }

    // Under way

    /// The server lets the answers wait: a ring at each row, no line moves, the chip takes no tap, and all goes with the
    /// answers.
    @MainActor
    func testUnderWay() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let (leo, quote, sam) = (room.id("leo"), room.id("quote"), room.id("sam"))
        try await walk.mock.answer(server, on: .change, how: .hold)
        // What was changed is told only with the answer.
        let mark = try await walk.needPageRest()
        let began = Date()
        try await walk.touch(walk.chip(leo, "👍"), "a reaction")
        try await walk.needRing(at: leo)
        XCTAssertGreaterThanOrEqual(Date().timeIntervalSince(began), 0.5, "the ring comes at once")
        // Without a header, and at the end.
        try await walk.change(room.line("quote"), .star)
        try await walk.needRing(at: quote)
        try await walk.change(room.line("sam"), .star)
        try await walk.needRing(at: sam)
        try await walk.needPageRest()
        for _ in 1...2 { try await walk.touch(walk.chip(leo, "👍"), "a reaction") }
        walk.expectStill(try walk.seen(since: mark), after: "three rings came")
        try await walk.shoot("ring-01-three", audited: true, still: false)
        try walk.auditAlone("ring-01-three")
        let isHeld = try await walk.isUnderWay("ring-01-three", since: began) {
            [leo, quote, sam].allSatisfy { walk.hasRing(at: $0) }
        }
        let asked = [Asked(.react, leo, on: false), Asked(.starMessage, quote), Asked(.starMessage, sam)]
        guard isHeld else { return try await walk.expectChanges(server, asked) }
        try await walk.needReaction(leo, "👍", 2, mine: true)

        let end = try await walk.needPageRest()
        try await walk.mock.answer(server, on: .change, how: .ok)
        for id in [leo, quote, sam] { try await walk.needNoRing(at: id) }
        try await walk.needReaction(leo, "👍", 1)
        try await walk.needPageRest()
        walk.expectStill(try walk.seen(since: end), after: "the rings went")
        try await walk.expectChanges(server, asked)
        try await walk.expectNoSentence("changes that took long")
    }

    // The ends

    /// Every end that is not "done" has its sentence. That it may have been done is said only where nobody knows it, and
    /// nothing is asked twice.
    @MainActor
    func testFailures() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        let (leo, own, sam) = (room.id("leo"), room.id("own"), room.id("sam"))
        let maybe = "mobile.action.maybe_done"
        // Before the deed that brings the next sentence.
        var asked = Date()
        func says(_ choice: Walk.Choice, _ why: String, _ what: String) async throws {
            try await walk.needSentence(try walk.failure(choice, why), what, since: asked)
            try await walk.shoot("failed-\(what)", audited: true)
            try await walk.closeMessage()
            try await walk.needPageRest()
        }
        try await walk.mock.answer(server, on: .change, how: .lost)
        asked = Date()
        try await walk.change(room.line("sam"), .star)
        try await says(.star, maybe, "lost")
        try await walk.mock.answer(server, on: .change, how: .refused)
        asked = Date()
        try await walk.change(room.line("sam"), .pin)
        try await says(.pin, "admin.not_allowed", "refused")
        try await walk.mock.answer(server, on: .change, how: .error)
        asked = Date()
        try await walk.touch(walk.chip(leo, "👍"), "a reaction")
        let taken = try walk.words(
            "mobile.report.failed_why",
            ["failed": walk.words("mobile.room.remove_reaction"), "why": walk.words(maybe)])
        try await walk.needSentence(taken, "error", since: asked)
        try await walk.closeMessage()
        try await walk.needReaction(leo, "👍", 2, mine: true)
        try await walk.mock.answer(server, on: .change, how: .cut)
        try await walk.askToDelete(room.line("own"))
        asked = Date()
        try await walk.confirmDelete()
        try await says(.delete, maybe, "cut")
        XCTAssertTrue(walk.element("row.\(own)").exists, "a message goes that was not deleted")
        // One request, and then as usual.
        try await walk.mock.answer(server, on: .change, how: .limit)
        asked = Date()
        try await walk.change(room.line("own"), .star)
        let said = try await walk.needMessage("limit: no message", since: asked)
        let why = try walk.beginning("mobile.error.rate_limited_seconds")
        let limited = try walk.words(
            "mobile.report.failed_why", ["failed": walk.words("room_timeline.act_star"), "why": why])
        XCTAssertTrue(said.hasPrefix(limited), "limit: \(said)")
        try await walk.closeMessage()

        let all = [
            Asked(.starMessage, sam), Asked(.pinMessage, sam, done: false), Asked(.react, leo, on: false, done: false),
            Asked(.delete, own, done: false), Asked(.starMessage, own, done: false),
        ]
        try await walk.expectChanges(server, all)
        try await walk.mock.port(server, open: false)
        try await walk.needCountdown(atLeast: 1)
        asked = Date()
        try await walk.change(room.line("own"), .star)
        try await says(.star, "mobile.invite.not_connected", "no-connection")
        try await walk.mock.port(server, open: true)
        try await walk.needLiveRoom()
        try await walk.expectChanges(server, all)
    }

    // What may be done where

    /// Every message of the six rooms: the menu has what the room allows and nothing that it forbids. By the letters:
    /// h reply in thread, q quote, w who reacted, c copy text, t select text, l link, e edit, p and P pin, s and S star,
    /// u unread, f and F follow, o and O report the message and its author, d delete; r: the reactions over them.
    @MainActor
    func testRights() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading("changes")
        let rooms: [(Walk.Place, [(String, String)])] = [
            (
                .workshop,
                [
                    ("leo", "r hqwctlepsufoOd"), ("own", "r hqctlepsfd"), ("quote", "r hqctlepsfd"),
                    ("pinned", "r hqctlePsufoOd"),
                    ("starred", "r hqctlepSufoOd"), ("file", "r hqlgepsfd"), ("sam", "r hqctlepsufoOd"),
                ]
            ),
            (
                .kitchen,
                [
                    ("leo", "r hqwctlsufoO"), ("own", "r hqwctlesfd"), ("parent", "r hqctlesFd"),
                    ("priya", "r hqctlsufoO"), ("own-last", "r hqctlesfd"),
                ]
            ),
            (
                .cellar,
                [
                    ("own-older", "r hqctlsf"), ("leo-old", "r hqctlsufoO"), ("own-old", "r hqctlsf"),
                    ("priya", "r hqctlsufoO"),
                    ("own", "r hqctlesfd"),
                ]
            ),
            (.bulletin, [("leo", "r wctlsufoO"), ("own", "r ctlsfd"), ("priya", "r ctlsufoO")]),
            (.rules, [("leo", "wctlsufoO"), ("own", "ctlsfd"), ("priya", "ctlsufoO")]),
            (.leo, [("leo", "r hqctlsufoO"), ("own", "r hqwctlesfd"), ("leo-last", "r hqctlsufoO")]),
        ]
        let letters: [Character: Walk.Choice] = [
            "q": .quote, "w": .reactions, "c": .copy, "t": .select, "l": .link, "e": .edit, "p": .pin, "P": .unpin,
            "s": .star, "S": .unstar, "u": .unread, "h": .thread, "f": .follow, "F": .unfollow,
            "o": .report, "O": .reportUser, "d": .delete, "g": .share,
        ]
        for (room, messages) in rooms {
            try await walk.enter(room)
            for (word, may) in messages {
                try await walk.openMenu(room.line(word))
                try await walk.expectMenu(
                    may.compactMap { letters[$0] }, reacts: may.hasPrefix("r "),
                    given: room.rid == Walk.Place.workshop.rid && word == "leo" ? 1 : 0, room.id(word))
                try await walk.closeMenu()
            }
            try await walk.goBack()
        }
        try await walk.expectChanges(server, [])
    }

    // By ear

    /// VoiceOver has the row's own actions and, as the last one, "More…", which opens all of the menu as a sheet. That
    /// it does so, and what an entry there does, is held by `MessageMenuTests`: XCTest cannot do an action.
    @MainActor
    func testActionsByEar() async throws {
        #if compiler(>=6.4)
            guard #available(iOS 27, *) else { throw XCTSkip("XCTest moves VoiceOver only since iOS 27") }
            let room = Walk.Place.workshop
            let (walk, server) = try await Walk.inTalk(self, room)
            let keys = [Walk.Choice.quote, .copy, .select, .more].map(\.rawValue)
            let actions = try await walk.byEar {
                try await walk.hear(room.id("sam"))
                var actions: [String] = []
                for _ in keys { actions.append(try await walk.nextAction()) }
                return actions
            }
            XCTAssertEqual(actions, try keys.map { try walk.words($0) }, "the actions that VoiceOver has")
            try await walk.expectChanges(server, [])
        #else
            throw XCTSkip("XCTest moves VoiceOver only since Xcode 27")
        #endif
    }
}
