import XCTest

/// Pass 32: the card of a person, what can be done to them, and reports. Each test starts by itself on a server of its
/// own, and its end compares what that was asked to do.
final class PersonWalk: WalkCase {
    private typealias Deed = Walk.Deed
    private typealias Reported = Walk.Reported
    private let desk = Walk.Place.desk

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    // The ways to a card

    /// The author's picture and name; what lies beside them opens nothing, and a long press there is the message's.
    @MainActor
    private func ways(_ walk: Walk) async throws {
        for (spot, word, name) in [(Walk.Spot.picture, "nils", "nils"), (.name, "sam", "Sam Okafor")] {
            try await walk.openCard(spot, of: desk.line(word), name)
            // The audit goes through other text sizes: what was free under the name stays so.
            if spot == .name { try await walk.shoot("ways-01-author") }
            try await walk.closeCard()
        }
        for spot in [Walk.Spot.text, .underName] {
            try await walk.touchPlace(try walk.point(spot, of: desk.line("sam")), "\(spot)")
            try await walk.expectNoCard(after: "a tap on the text (\(spot))")
        }
        for spot in [Walk.Spot.picture, .name] {
            try await walk.openMenu(desk.line("leo"), at: try walk.point(spot, of: desk.line("leo")))
            try await walk.closeMenu()
            try await walk.expectNoCard(after: "a long press on the \(spot)")
        }
    }

    /// An `@name` within the first line, who has reacted, and the title of a direct message. A chip and a link that
    /// leaves the app come before the author.
    @MainActor
    func testOtherWays() async throws {
        let blocks = Walk.Place.blocks
        let (walk, server) = try await Walk.inCrew(self, blocks)
        let (link, reactions, mentions) = (
            "row.\(blocks.id("spoiler-link"))", blocks.id("reactions"), blocks.id("mentions")
        )
        try await walk.bring(blocks.line("spoiler-link"), to: 40...500)
        try await walk.touch(walk.link(in: link, to: "/handbook"), "a link")
        try await walk.need("a link does not leave the app") { walk.app.state != .runningForeground }
        try await walk.needPage(server, "/handbook")
        walk.app.activate()
        try await walk.need("the room is gone after the browser") { walk.element(link).exists }
        try await walk.expectNoCard(after: "a link")

        // By links: far above.
        try walk.openLink(to: "path=channel/\(blocks.name)?msg=\(reactions)", of: server)
        try await walk.need("the message with reactions does not come") {
            (try? walk.frame.line("m:\(reactions)")) != nil
        }
        try await walk.needPageRest()
        try await walk.touch(walk.chip(reactions, "🚀"), "a reaction")
        try await walk.needReaction(reactions, "🚀", 2, mine: true)
        try await walk.expectNoCard(after: "a chip")
        try await walk.openWho(blocks.line("reactions"))
        let ines = walk.element("sheet.reacted").buttons.matching(NSPredicate(format: "label CONTAINS 'Duarte'"))
            .firstMatch
        try await walk.need(ines, "a person who has reacted")
        try await walk.touch(ines, "a person who has reacted")
        try await walk.needCard("Inês Duarte")
        XCTAssertFalse(walk.element("sheet.reacted").exists, "who reacted lies under the card")
        try await walk.closeCard()

        try walk.openLink(to: "path=channel/\(blocks.name)?msg=\(mentions)", of: server)
        try await walk.need("the message with names does not come") {
            (try? walk.frame.line("m:\(mentions)")) != nil
        }
        try await walk.needPageRest()
        try await walk.touch(walk.link(in: "row.\(mentions)", to: "person:priya"), "a mention")
        try await walk.needCard("Priya Raman")
        try await walk.closeCard()
        try await walk.goBack()

        try await walk.enter(.priya)
        let title = walk.button("room.title")
        try await walk.need(title, "room.title, as a button")
        try await walk.touch(title, "room.title")
        try await walk.needCard("Priya Raman")
        try await walk.shoot("ways-02-title", audited: true)
        try await walk.closeCard()
        try await walk.goBack()
        // A room has none.
        try await walk.enter(desk)
        XCTAssertFalse(walk.button("room.title").exists, "the title of a channel is a button")
        try await walk.expectDeeds(server, [])
    }

    // The card

    /// Everything of one, little of another, and one's own.
    @MainActor
    func testCards() async throws {
        let (walk, server) = try await Walk.inCrew(self)
        try await ways(walk)
        let time = try walk.words("mobile.card.local_time", ["time": "5:30\u{202F}PM"])
        let word: (String) throws -> String = { try walk.words($0) }
        try await walk.openCard(of: desk.line("priya"), "Priya Raman")
        let status = "\(try word("status_menu.online")), In the workshop until five"
        XCTAssertEqual(
            try walk.cardParts(),
            [
                "Priya Raman", "@priya", status, try word("room_panel.role_owner"), time,
                try word("room_panel.bio"), "Plans the rooms.\nAsk me for a key.", "card.message",
                "card.action.removeOwner", "card.action.setModerator", "card.action.setLeader", "card.action.mute",
                "card.action.remove", "card.action.ignore", "card.action.block", "card.report",
            ], "Priya's card")
        try await walk.shoot("card-01-everything")
        try await walk.reachInSheet(walk.button("card.report"), "card.report")
        try await walk.shoot("card-02-its-end")
        try await walk.closeCard()

        try await walk.openCard(of: desk.line("nils"), "nils")
        XCTAssertEqual(
            try walk.cardParts(),
            [
                "nils", "@nils", try word("room_panel.status_offline"), "card.message",
                "card.action.setOwner", "card.action.setModerator", "card.action.setLeader", "card.action.mute",
                "card.action.remove", "card.action.ignore", "card.action.block", "card.report",
            ], "the card of a person who says nothing")
        try await walk.shoot("card-03-little", audited: true)
        try await walk.closeCard()

        try await walk.openCard(of: desk.line("maya"), Mock.person)
        XCTAssertFalse(walk.button("card.message").exists, "\"Message\" to oneself")
        XCTAssertFalse(walk.button("card.report").exists, "a report of oneself")
        try walk.expectOffers(["removeOwner", "setModerator", "setLeader"], "to oneself")
        try await walk.shoot("card-04-own", audited: true)
        try await walk.closeCard()
        try await read(walk, server)
    }

    /// The ring while the answer waits, the reason when it does not come, and "Retry".
    @MainActor
    private func read(_ walk: Walk, _ server: Mock.Server) async throws {
        let (ring, failure, retry) = (
            walk.element("card.ring"), walk.element("card.failure"), walk.button("card.retry")
        )
        try await walk.mock.answer(server, on: .people, how: .cut)
        try await walk.touchPlace(try walk.point(.picture, of: desk.line("leo")), "picture")
        try await walk.need(failure, "card.failure")
        XCTAssertFalse(walk.card.staticTexts["Leo Fischer"].exists, "a name without an answer")
        try await walk.shoot("reading-01-failed")
        try await walk.mock.answer(server, on: .people, how: .hold)
        try await walk.need("\"Retry\" stays off") { retry.isEnabled }
        try await walk.touch(retry, "card.retry")
        try await walk.need("no ring after \"Retry\"") { ring.exists && !failure.exists }
        try await walk.shoot("reading-02-ring", audited: true, still: false)
        try await walk.mock.answer(server, on: .people, how: .ok)
        try await walk.needCard("Leo Fischer")
        try await walk.closeCard()

        // Refused: another try would change nothing.
        try await walk.mock.answer(server, on: .people, how: .refused)
        try await walk.touchPlace(try walk.point(.picture, of: desk.line("leo")), "picture")
        try await walk.need(failure, "card.failure")
        XCTAssertEqual(failure.label, try walk.words("admin.not_allowed"))
        XCTAssertFalse(retry.exists, "\"Retry\" of what was refused")
        try await walk.shoot("reading-03-refused", audited: true)
        // Closed while it waits: nothing comes afterwards.
        try await walk.closeCard()
        try await walk.mock.answer(server, on: .people, how: .hold)
        try await walk.touchPlace(try walk.point(.picture, of: desk.line("leo")), "picture")
        try await walk.need(ring, "card.ring")
        try await walk.closeCard()
        try await walk.mock.answer(server, on: .people, how: .ok)
        try await walk.expectNoCard(after: "the answer for a closed card")
        try await walk.expectDeeds(server, [])
    }

    // What can be done

    /// A role given and taken; muted, after a question that was refused first, and unmuted.
    @MainActor
    func testRolesMuteAndEnds() async throws {
        let (walk, server) = try await Walk.inCrew(self)
        let (sam, rid) = (["user": "Sam Okafor"], desk.rid)
        try await walk.openCard(of: desk.line("sam"), "Sam Okafor")
        try await walk.act("setModerator", server)
        try await walk.needSaid(try walk.words("room_panel.done_set_moderator", sam), "a role was given")
        try await walk.expectSaidInSight("a role was given")
        try await walk.shoot("deed-01-role")
        XCTAssertTrue(try walk.cardParts().contains(try walk.words("room_panel.role_moderator")), "no mark of the role")
        try await walk.act("removeModerator", server)
        try await walk.needSaid(try walk.words("room_panel.done_unset_moderator", sam), "a role was taken")
        var deeds = [Deed(.addModerator, "sam", in: rid), Deed(.removeModerator, "sam", in: rid)]
        try await walk.expectDeeds(server, deeds)

        let question = try walk.words("room_panel.confirm_mute", ["user": "Sam Okafor", "room": desk.name])
        try await walk.act("mute", server)
        try await walk.needQuestion(question, "mute")
        try await walk.shoot("deed-02-question", audited: true)
        try await walk.answer("room_panel.cancel")
        try await walk.needNoAlert()
        try await walk.expectDeeds(server, deeds)
        try await walk.act("mute", server)
        try await walk.needQuestion(question, "mute")
        try await walk.agree(to: "room_panel.mute_user", server)
        try await walk.needSaid(try walk.words("room_panel.done_muted", sam), "muted")
        try await walk.act("unmute", server)
        try await walk.needSaid(try walk.words("room_panel.done_unmuted", sam), "unmuted")
        deeds += [Deed(.muteUser, "sam", in: rid), Deed(.unmuteUser, "sam", in: rid)]
        try await walk.expectDeeds(server, deeds)
        try await walk.closeCard()
        try await walk.expectNoSentence("what the card has told")
        try await end(walk, server, after: deeds)
    }

    /// Ignored: the rows of the person are covered under the card. Removed: nothing but blocking is left on the card,
    /// also on the next one.
    @MainActor
    func testIgnoreRemoveAndBlock() async throws {
        let (walk, server) = try await Walk.inCrew(self)
        let (leo, ignored) = (walk.element("row.\(desk.id("leo"))"), try walk.words("room_timeline.message_ignored"))
        XCTAssertFalse(leo.label.contains(ignored), "ignored from the start")
        try await walk.openCard(of: desk.line("leo"), "Leo Fischer")
        try await walk.act("ignore", server)
        try await walk.needSaid(try walk.words("room_panel.done_ignored", ["user": "Leo Fischer"]), "ignored")
        try walk.expectOffers(
            ["setOwner", "setModerator", "removeLeader", "mute", "remove", "unignore", "block"], "to one who is ignored"
        )
        try await walk.closeCard()
        try await walk.need("the row of an ignored person is as before") { leo.label.contains(ignored) }
        try await walk.shoot("deed-03-ignored")
        // A covered row has the same head.
        try await walk.openCard(.name, of: desk.line("leo"), "Leo Fischer")
        try await walk.act("unignore", server)
        try await walk.needSaid(try walk.words("room_panel.done_unignored", ["user": "Leo Fischer"]), "not ignored")
        try await walk.closeCard()
        try await walk.need("the row stays covered") { !leo.label.contains(ignored) }

        try await walk.openCard(of: desk.line("nils"), "nils")
        try await walk.act("remove", server)
        try await walk.needQuestion(
            try walk.words("room_panel.confirm_remove", ["user": "nils", "room": desk.name]), "remove")
        try await walk.agree(to: "room_panel.remove_from_room", server)
        try await walk.needSaid(try walk.words("room_panel.done_removed", ["user": "nils"]), "removed")
        try walk.expectOffers(["block"], "to one who was removed")
        try await walk.shoot("deed-04-removed")
        try await walk.closeCard()
        try await walk.needPageRest()
        try await walk.reach(desk.line("nils"), least: 40)
        try await walk.openCard(of: desk.line("nils"), "nils")
        // The core knows only the roles of a card's person, so it offers all: the server says that nobody is there.
        try await walk.act("setLeader", server)
        try await walk.needSaid(try walk.words("mobile.refusal.not_in_room"), "somebody who is not in the room")
        try walk.expectOffers(["block"], "to one who turned out not to be there")
        try await walk.shoot("deed-05-not-there", audited: true)
        try await walk.closeCard()
        let deeds = [
            Deed(.ignoreUser, "leo", in: desk.rid, on: true), Deed(.ignoreUser, "leo", in: desk.rid, on: false),
            Deed(.kick, "nils", in: desk.rid), Deed(.addLeader, "nils", in: desk.rid, done: false),
        ]
        try await walk.expectDeeds(server, deeds)
        try await walk.goBack()
        try await block(walk, server, after: deeds)
    }

    /// In a direct message: the room says why nothing can be written, and is as before when it is taken back.
    @MainActor
    private func block(_ walk: Walk, _ server: Mock.Server, after before: [Deed]) async throws {
        let room = Walk.Place.leo
        let leo = ["user": "Leo Fischer"]
        try await walk.enter(room)
        try await walk.touch(walk.button("room.title"), "room.title")
        try await walk.needCard("Leo Fischer")
        try walk.expectOffers(["block"], "in a direct message")
        try await walk.act("block", server)
        try await walk.needQuestion(try walk.words("moderation.confirm_block", leo), "block")
        try await walk.shoot("block-01-question", audited: true)
        try await walk.agree(to: "moderation.block", server)
        try await walk.needSaid(try walk.words("moderation.done_blocked", leo), "blocked")
        try walk.expectOffers(["unblock"], "to one who is blocked")
        try await walk.closeCard()
        let bottom = walk.element("room.bottom")
        try await walk.need("the room does not say that the person is blocked") {
            bottom.exists && (try? bottom.label.contains(walk.words("room_composer.block.you_blocked"))) == true
        }
        try await walk.shoot("block-02-room")
        try await walk.touch(walk.button("room.title"), "room.title")
        try await walk.needCard("Leo Fischer")
        try await walk.act("unblock", server)
        try await walk.needSaid(try walk.words("moderation.done_unblocked", leo), "unblocked")
        try await walk.closeCard()
        try await walk.need(walk.field, "composer.field")
        try await walk.expectDeeds(
            server,
            before + [
                Deed(.blockUser, "leo", in: room.rid, on: true), Deed(.blockUser, "leo", in: room.rid, on: false),
            ])
    }

    /// Refused, half done, held: each end stands on the card, in sight, and nothing is asked twice.
    @MainActor
    private func end(_ walk: Walk, _ server: Mock.Server, after before: [Deed]) async throws {
        let (sam, rid) = ("Sam Okafor", desk.rid)
        try await walk.openCard(of: desk.line("sam"), sam)
        try await walk.mock.answer(server, on: .member, how: .refused)
        try await walk.act("setOwner", server)
        try await walk.needQuestion(
            try walk.words("mobile.member.confirm_owner", ["user": sam, "room": desk.name]), "make an owner")
        try await walk.agree(to: "room_panel.set_owner", server)
        try await walk.needSaid(try walk.words("admin.not_allowed"), "refused")
        try await walk.expectSaidInSight("refused")
        try await walk.shoot("ends-01-refused")

        try await walk.mock.answer(server, on: .member, how: .hold)
        // The last one: what it says stands far above.
        try await walk.act("ignore", server)
        try await walk.expectUnderWay("ignore")
        try await walk.shoot("ends-02-under-way", audited: true, still: false)
        try await walk.mock.answer(server, on: .member, how: .ok)
        try await walk.needSaid(try walk.words("room_panel.done_ignored", ["user": sam]), "let go")
        try await walk.expectSaidInSight("let go")
        try await walk.act("unignore", server)
        try await walk.needSaid(try walk.words("room_panel.done_unignored", ["user": sam]), "taken back")

        // The first half collapses the messages, the second one is refused.
        try await walk.mock.answer(server, on: .block, how: .refused)
        try await walk.act("block", server)
        try await walk.needQuestion(try walk.words("mobile.block.confirm_here", ["user": sam]), "block")
        try await walk.agree(to: "moderation.block", server)
        try await walk.needSaid(
            try walk.words("mobile.block.half", ["user": sam, "why": walk.words("admin.not_allowed")]), "half done")
        try await walk.expectSaidInSight("half done")
        try await walk.shoot("ends-03-half")
        try walk.expectOffers(
            ["setOwner", "setModerator", "setLeader", "mute", "remove", "unignore", "block"], "after half a block")
        try await walk.closeCard()
        let row = walk.element("row.\(desk.id("sam"))")
        let ignored = try walk.words("room_timeline.message_ignored")
        try await walk.need("the messages are not collapsed") { row.label.contains(ignored) }
        // The empty direct message that was made for the block.
        try await walk.expectDeeds(
            server,
            before + [
                Deed(.addOwner, "sam", in: rid, done: false), Deed(.ignoreUser, "sam", in: rid, on: true),
                Deed(.ignoreUser, "sam", in: rid, on: false), Deed(.ignoreUser, "sam", in: rid, on: true),
                Deed(.create, "sam", in: "demo-dm-sam"),
                Deed(.blockUser, "sam", in: "demo-dm-sam", on: true, done: false),
            ])
    }

    // "Message"

    /// To somebody with a direct message and to one without; the way back leads to the room with the card.
    @MainActor
    private func write(_ walk: Walk, _ server: Mock.Server) async throws {
        try await walk.openCard(of: desk.line("priya"), "Priya Raman")
        try await walk.touch(walk.button("card.message"), "card.message")
        try await walk.needPlace("Priya Raman")
        try await walk.needPageRest()
        XCTAssertFalse(walk.button("sheet.close").exists, "the card lies over the direct message")
        try await walk.expectDeeds(server, [])
        try await walk.goToPageBelow(desk.name)
        try await walk.needPageRest()
        try await walk.expectNoCard(after: "the way back")

        try await walk.openCard(of: desk.line("nils"), "nils")
        try await walk.touch(walk.button("card.message"), "card.message")
        try await walk.needPlace("nils")
        try await walk.needComposer()
        try await walk.shoot("message-01-new")
        try await walk.expectDeeds(server, [Deed(.create, "nils", in: "demo-dm-nils")])
        try await walk.goToPageBelow(desk.name)
        try await walk.goBack()
        try await walk.needPageRest()
        try await walk.expectDeeds(server, [Deed(.create, "nils", in: "demo-dm-nils")])
    }

    // Reports

    private static let words = "This is not about the key at all."

    /// Of a message: a drag that takes nothing away and "Cancel", then written with the keys, refused, held and sent.
    @MainActor
    func testReports() async throws {
        let (walk, server) = try await Walk.inCrew(self)
        let (sam, title) = (desk.id("sam"), try walk.words("room_timeline.report_title"))
        let (text, close) = (Self.words, walk.button("sheet.close"))
        try await walk.change(desk.line("sam"), .report)
        try await walk.needReport(title)
        XCTAssertEqual(close.label, try walk.words("room_timeline.cancel"))
        try await walk.shoot("report-01-empty")
        try await walk.writeReport("Not this one")
        try await walk.pullSheetDown()
        XCTAssertTrue(walk.element("report.sheet").exists, "a drag takes away what was written")
        XCTAssertTrue(walk.reported == "Not this one", "the text is not as it was before the drag")
        try await walk.touch(close, "sheet.close")
        try await walk.needNoReport()
        try await walk.expectReports(server, [])

        try await walk.change(desk.line("sam"), .report)
        try await walk.needReport(title)
        try await walk.writeReport(text)
        try await walk.mock.answer(server, on: .report, how: .refused)
        try await walk.sendReport(server)
        let refused = try walk.words(
            "mobile.report.failed_why",
            ["failed": walk.words("room_timeline.report_failed"), "why": walk.words("admin.not_allowed")])
        try await walk.needReportSaid(refused, "refused")
        XCTAssertTrue(walk.reported == text, "the text is not as it was after a refusal")
        try await walk.shoot("report-02-refused")

        try await walk.mock.answer(server, on: .report, how: .hold)
        try await walk.sendReport(server)
        try await walk.need("\"Report\" does not say that it is being sent") {
            (try? walk.button("report.send").label.contains(walk.words("mobile.report.sending"))) == true
        }
        XCTAssertFalse(close.isEnabled, "\"Cancel\" is on while a report is on its way")
        try await walk.pullSheetDown()
        XCTAssertTrue(walk.element("report.sheet").exists, "a drag closes a report that is on its way")
        try await walk.shoot("report-03-sending", audited: true, still: false)
        XCTAssertTrue(walk.reported == text, "the text is not as it was while it is sent")
        let asked = Date()
        try await walk.mock.answer(server, on: .report, how: .ok)
        try await walk.needNoReport()
        try await walk.needSentence(try walk.words("room_timeline.reported"), "sent", since: asked)
        try await walk.closeMessage()
        let reports: [Walk.Reported] = [.message(sam, text.count, done: false), .message(sam, text.count)]
        try await walk.expectReports(server, reports)
        try await reportPeople(walk, server, after: reports)
        try await walk.expectDeeds(server, [])
    }

    /// Of the author from the menu, and of a person from their card, with what is left near the limit.
    @MainActor
    private func reportPeople(_ walk: Walk, _ server: Mock.Server, after before: [Walk.Reported]) async throws {
        let title = { try walk.words("moderation.report_user_title", ["user": $0]) }
        try await walk.change(desk.line("tomas"), .reportUser)
        try await walk.needReport(try title("tomas"))
        try await walk.writeReport(Self.words)
        let asked = Date()
        try await walk.sendReport(server)
        try await walk.needNoReport()
        try await walk.needSentence(try walk.words("moderation.user_reported"), "sent", since: asked)
        try await walk.closeMessage()

        // 1,950 characters come to the pasteboard by the app itself.
        let long = String(repeating: "The door was left open once more. ", count: 60).prefix(1_949) + "!"
        let id = try await walk.mock.message(server, in: desk.rid, from: "leo", String(long))
        try await walk.need("the long message does not come") { (try? walk.frame.line("m:\(id)")) != nil }
        try await walk.needPageRest()
        try await walk.change("m:\(id)", .copy)
        try await walk.needPageRest()
        try await walk.reach(desk.line("nils"), least: 40)
        try await walk.bring(desk.line("nils"), to: 60...400)
        try await walk.openCard(of: desk.line("nils"), "nils")
        let report = walk.button("card.report")
        try await walk.reachInSheet(report, "card.report")
        try await walk.touch(report, "card.report")
        try await walk.needReport(try title("nils"))
        XCTAssertFalse(walk.card.exists, "the card lies under the report")
        try await walk.openReportField()
        try await walk.pasteIntoReport { !walk.reported.isEmpty }
        XCTAssertEqual(walk.reported.unicodeScalars.count, 1_950, "what was pasted")
        try await walk.needLeft(50)
        try await walk.shoot("report-04-near-the-limit")
        // The keys go on to the limit, and what has no room does not come.
        walk.reportField.typeText(String(repeating: "a", count: 53))
        try await walk.needLeft(0)
        XCTAssertEqual(walk.reported.unicodeScalars.count, 2_000, "a text beyond the limit")
        walk.reportField.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 12))
        try await walk.needLeft(12)
        try await walk.sendReport(server)
        try await walk.needNoReport()
        try await walk.expectReports(server, before + [.person("tomas", Self.words.count), .person("nils", 1_988)])
    }

    // What takes them away

    /// A link into another room takes a card and a report with it. The background takes neither, with what was written.
    /// (That the tap on a notification does so is not walked here: the pass has no permission for them.)
    @MainActor
    func testMessageAndTakenAway() async throws {
        let (walk, server) = try await Walk.inCrew(self)
        try await write(walk, server)
        try await walk.enter(desk)
        try await walk.needPageRest()
        try await walk.openCard(of: desk.line("ines"), "Inês Duarte")
        try walk.openLink(to: "path=channel/standup", of: server)
        try await walk.needPlace("standup")
        try await walk.need("the card lies over another room") { !walk.button("sheet.close").exists }
        // A link from outside puts its page in the place of the one that showed.
        try await walk.goBack()
        try await walk.enter(desk)
        try await walk.needPageRest()
        try await walk.expectNoCard(after: "the way back")

        try await walk.change(desk.line("ines"), .report)
        try await walk.needReport(try walk.words("room_timeline.report_title"))
        try await walk.writeReport(Self.words)
        try await walk.leaveApp(server)
        walk.app.activate()
        try await walk.need(walk.reportField, "report.field")
        XCTAssertTrue(walk.reported == Self.words, "the text is not as it was after the background")
        try await walk.shoot("away-01-back")
        try walk.openLink(to: "path=channel/standup", of: server)
        try await walk.needPlace("standup")
        try await walk.need("the report lies over another room") { !walk.button("sheet.close").exists }
        try await walk.expectReports(server, [])
        try await walk.expectNoSentence("a report that was not sent")
    }
}
