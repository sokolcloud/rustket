import XCTest

/// Pass 36: the card of a person and the sheet of a report at the largest text, in the language with the longest words,
/// in the dark, and on a turned phone.
final class PersonGalleryWalk: WalkCase {
    private typealias Deed = Walk.Deed
    private let desk = Walk.Place.desk
    private static let sam = "Sam Okafor"

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// Upright and turned, with the sheet at rest.
    @MainActor
    private func both(_ walk: Walk, _ steps: @MainActor (String) async throws -> Void) async throws {
        try await steps("")
        try await walk.turn()
        try await walk.restingFrame(of: walk.button("sheet.close"), "sheet.close")
        try await steps("-turned")
        try await walk.turn(to: .portrait)
        try await walk.restingFrame(of: walk.button("sheet.close"), "sheet.close")
    }

    @MainActor
    private func open(_ word: String, _ name: String, _ walk: Walk) async throws {
        try await walk.bringHead(desk.line(word))
        try await walk.openCard(of: desk.line(word), name)
    }

    // The card

    /// Everything of one, from its beginning to its end; little of another; one's own.
    @MainActor
    func testCards() async throws {
        let (walk, server) = try await Walk.inCrew(self)
        try await open("priya", "Priya Raman", walk)
        try await walk.shoot("card-01-everything")
        try await walk.shootPages("card-01-everything", to: "card.report")
        try await walk.turn()
        try await walk.restingFrame(of: walk.button("sheet.close"), "sheet.close")
        try await walk.reachInSheet(walk.button("card.report"), "card.report")
        try await walk.shoot("card-02-end-turned")
        try await walk.closeCard()
        try await walk.turn(to: .portrait)
        try await walk.needPageRest()
        try await open("nils", "nils", walk)
        try await both(walk) { turned in try await walk.shoot("card-03-little\(turned)") }
        try await walk.closeCard()
        try await open("maya", Mock.person, walk)
        try await walk.shoot("card-04-own")
        try await walk.closeCard()
        try await read(walk, server)
        try await end(walk, server)
    }

    @MainActor
    private func read(_ walk: Walk, _ server: Mock.Server) async throws {
        try await walk.bringHead(desk.line("leo"))
        try await walk.mock.answer(server, on: .people, how: .cut)
        try await walk.touchPlace(try walk.point(.picture, of: desk.line("leo")), "picture")
        try await walk.need(walk.element("card.failure"), "card.failure")
        try await both(walk) { turned in try await walk.shoot("reading-01-failed\(turned)") }
        try await walk.mock.answer(server, on: .people, how: .hold)
        try await walk.reachInSheet(walk.button("card.retry"), "card.retry")
        try await walk.need("\"Retry\" stays off") { walk.button("card.retry").isEnabled }
        try await walk.touch(walk.button("card.retry"), "card.retry")
        try await walk.need(walk.element("card.ring"), "card.ring")
        try await walk.shoot("reading-02-ring", audited: true, still: false)
        try await walk.mock.answer(server, on: .people, how: .ok)
        try await walk.needCard("Leo Fischer")
        try await walk.closeCard()
        try await walk.expectDeeds(server, [])
    }

    // What can be done

    /// The question, an action under way, done and failed, and the longest sentence: a block that is half done.
    @MainActor
    private func end(_ walk: Walk, _ server: Mock.Server) async throws {
        let (sam, rid) = (["user": Self.sam], desk.rid)
        try await open("sam", Self.sam, walk)
        try await walk.act("remove", server)
        try await walk.needQuestion(
            try walk.words("room_panel.confirm_remove", ["user": Self.sam, "room": desk.name]), "remove")
        try await walk.need("\"Remove\" stays off") {
            walk.app.alerts.buttons.allElementsBoundByIndex.allSatisfy(\.isEnabled)
        }
        try await both(walk) { turned in try await walk.shoot("ends-01-question\(turned)") }
        try await walk.touchAnswer("room_panel.cancel")

        try await walk.mock.answer(server, on: .member, how: .hold)
        let sent = Date()
        try await walk.act("setModerator", server)
        try await walk.expectUnderWay("setModerator")
        try await both(walk) { turned in
            try await walk.shoot("ends-02-under-way\(turned)", audited: true, still: false)
        }
        let busy = try walk.words("mobile.details.busy")
        let isHeld = try await walk.isUnderWay("ends-02-under-way", since: sent) {
            (try? walk.action("setModerator").snapshot())?.value as? String == busy
        }
        try await walk.mock.answer(server, on: .member, how: .ok)
        if isHeld {
            try await walk.needSaid(try walk.words("room_panel.done_set_moderator", sam), "done")
            try await walk.expectSaidInSight("done")
            try await walk.shoot("ends-03-done")
        }

        try await walk.mock.answer(server, on: .member, how: .refused)
        try await walk.act("mute", server)
        try await walk.agree(to: "room_panel.mute_user", server)
        try await walk.needSaid(try walk.words("admin.not_allowed"), "refused")
        try await walk.expectSaidInSight("refused")
        try await walk.shoot("ends-04-refused")
        try await walk.mock.answer(server, on: .member, how: .ok)
        try await walk.mock.answer(server, on: .block, how: .refused)
        try await walk.act("block", server)
        try await walk.agree(to: "moderation.block", server)
        let half = ["user": Self.sam, "why": try walk.words("admin.not_allowed")]
        try await walk.needSaid(try walk.words("mobile.block.half", half), "half done")
        try await both(walk) { turned in
            try await walk.expectSaidBegins("half done\(turned)")
            try await walk.shoot("ends-05-half\(turned)")
        }
        try await walk.closeCard()
        try await walk.expectDeeds(
            server,
            [
                Deed(.addModerator, "sam", in: rid), Deed(.muteUser, "sam", in: rid, done: false),
                Deed(.ignoreUser, "sam", in: rid, on: true), Deed(.create, "sam", in: "demo-dm-sam"),
                Deed(.blockUser, "sam", in: "demo-dm-sam", on: true, done: false),
            ])
    }

    // Reports

    /// Empty, with an answer that was lost, near its limit and on its way.
    @MainActor
    func testReport() async throws {
        let (walk, server) = try await Walk.inCrew(self)
        let long = String(repeating: "Дверь опять оставили открытой. ", count: 70).prefix(1_943) + "!"
        let id = try await walk.mock.message(server, in: desk.rid, from: "leo", String(long))
        try await walk.need("the long message does not come") { (try? walk.frame.line("m:\(id)")) != nil }
        try await walk.needPageRest()
        try await walk.change("m:\(id)", .copy)
        try await walk.needPageRest()
        // By a link: the long message is many screens high.
        try walk.openLink(to: "path=channel/\(desk.name)?msg=\(desk.id("nils"))", of: server)
        try await walk.need("the message before it does not come") {
            (try? walk.frame.line(desk.line("nils"))) != nil
        }
        try await walk.needPageRest()
        try await open("nils", "nils", walk)
        // Nearer than at the end of the menu, whose way pass 32 has.
        try await walk.reachInSheet(walk.button("card.report"), "card.report")
        try await walk.touch(walk.button("card.report"), "card.report")
        try await walk.needReport(try walk.words("moderation.report_user_title", ["user": "nils"]))
        try await both(walk) { turned in try await walk.shoot("report-01-empty\(turned)") }
        try await walk.openReportField()
        walk.reportField.typeText("Дверь.")
        try await walk.mock.answer(server, on: .report, how: .lost)
        try await walk.sendReport(server)
        try await walk.needReportSaid(try walk.words("mobile.report.maybe_sent"), "lost")
        XCTAssertTrue(walk.reported == "Дверь.", "the text is not as it was after a failure")
        try await both(walk) { turned in
            // Turned, the sentence is higher than what is free.
            if !turned.isEmpty { try await walk.reachInSheet(walk.button("report.send"), "report.send") }
            try await walk.shoot("report-02-lost\(turned)")
        }

        try await walk.reachInSheet(walk.reportField, "report.field")
        try await walk.openReportField()
        try await walk.pasteIntoReport { walk.reported.count > 100 }
        // The system puts a blank before what it pastes.
        let length = walk.reported.count
        XCTAssertTrue((1_949...1_951).contains(length), "\(length) characters")
        try await walk.needLeft(2_000 - length)
        try await walk.shoot("report-03-near-the-limit")
        try await walk.mock.answer(server, on: .report, how: .hold)
        try await walk.sendReport(server)
        try await walk.need("\"Cancel\" is on while a report is on its way") {
            !walk.button("sheet.close").isEnabled
        }
        try await walk.shoot("report-04-sending", audited: true, still: false)
        try await walk.mock.answer(server, on: .report, how: .ok)
        try await walk.needNoReport()
        try await walk.expectReports(server, [.person("nils", 6), .person("nils", length)])
    }
}
