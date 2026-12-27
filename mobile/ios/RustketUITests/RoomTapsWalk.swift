import XCTest

/// Pass 15: a room without its server and one that goes, and what a tap in a message does. Each test from a fresh
/// start on a server of its own.
final class RoomTapsWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// The server goes away under the messages: they stay, the page above fails, and "Retry" brings it.
    @MainActor
    func testLostNetwork() async throws {
        let (walk, server) = try await Walk.inLongRoom(self)
        try await walk.bring(Walk.message(380), to: 60...300)
        var mark = try await walk.needRest()
        try await walk.loseServer(server)
        try await walk.needCountdown(atLeast: 1)
        try await walk.needRest()
        walk.expectStill(try walk.seen(since: mark), after: "the server went away")
        try await walk.shoot("lost-01-strip", audited: true, still: false)

        let retry = walk.button("timeline.retry")
        try await walk.needFailedTop()
        try await walk.shoot("lost-02-failed", still: false)
        try await walk.reachTop()
        // While much of a pause is left, or the page would come with the connection and not by the tap.
        try await walk.needCountdown(atLeast: 12)
        mark = try await walk.needRest()
        let old = Walk.message(351)
        let before = try walk.frame
        XCTAssertNotNil(before.line(old), "the oldest message is not on screen")
        try await walk.mock.refuse(server, false)
        retry.tap()
        try await walk.need("\"Retry\" brings nothing") { (try? walk.frame.line(Walk.message(350))) != nil }
        // At once: the pause goes on.
        XCTAssertTrue(walk.hasStrip, "the page came with the connection, not by the tap")
        try await walk.needRest()
        let moving = Set((before.lines ?? []).map(\.id).filter { !$0.hasPrefix("m:") })
        walk.expectStill(try walk.seen(since: mark), after: "\"Retry\"", bottoms: [old], changed: moving)
        try await walk.needLiveRoom()
        try await walk.shoot("lost-03-page")
        // The first unread message is far above.
        try await walk.expectOnlyRead(server, [])
    }

    /// Of a room that was never open nothing is saved: without the server its first page fails, and "Retry" brings
    /// it.
    @MainActor
    func testFailedOpening() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.loseServer(server)
        try await walk.needStillRooms()
        try await walk.openRoom("demo-quiet", "quiet-corner")
        let retry = walk.button("timeline.retry")
        try await walk.need(retry, "timeline.retry")
        try await walk.shoot("failed-01-opening", still: false)
        try await walk.needCountdown(atLeast: 12)
        try await walk.mock.refuse(server, false)
        retry.tap()
        try await walk.need("\"Retry\" opens nothing") {
            (try? walk.frame.line("m:demo-quiet-h005")) != nil
        }
        XCTAssertTrue(walk.hasStrip, "the room was opened with the connection, not by the tap")
        try await walk.needLiveRoom()
        try await walk.needRest()
        try walk.expectAtBottom("m:demo-quiet-h005")
        try await walk.shoot("failed-02-open")
        // It was read before.
        try await walk.expectOnlyRead(server, [])
    }

    /// A link to a message of this server leads to it in the app, and back to the room as it was.
    @MainActor
    func testLink() async throws {
        let (walk, _) = try await atLinks()
        try walk.link(in: "row.demo-blocks-links", to: "/channel/release-planning?msg=demo-long-h200").tap()
        try await walk.needPlace("release-planning")
        try await walk.need("the message of the link is not there") {
            (try? walk.frame.line(Walk.message(200))) != nil
        }
        XCTAssertEqual(walk.app.state, .runningForeground, "a link to a message leaves the app")
        walk.app.navigationBars.buttons.firstMatch.tap()
        try await walk.needPlace("formatting")
        try await walk.need("the room is not as it was") { walk.element("row.demo-blocks-links").exists }
    }

    /// A link that no app takes is answered with a sentence: the simulator has no mail.
    @MainActor
    func testRefusedLink() async throws {
        let (walk, server) = try await atLinks()
        try await walk.shoot("links-01")
        try await walk.bring("m:demo-blocks-links", to: 40...300)
        try walk.link(in: "row.demo-blocks-links", to: "team@example.com").tap()
        try await walk.expectMessage("mobile.room.no_app_for_link")
        XCTAssertEqual(walk.app.state, .runningForeground, "a link without an app leaves the app")
        try await walk.shoot("links-02-no-app", audited: true)
        // It was read before.
        try await walk.expectOnlyRead(server, [])
    }

    @MainActor
    private func atLinks() async throws -> (Walk, Mock.Server) {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.openRoom("demo-blocks", "formatting")
        try await walk.bring("m:demo-blocks-links", to: 40...300)
        return (walk, server)
    }

    /// The room goes while it is read: its messages stay until the page has slid away, and a sentence says why.
    @MainActor
    func testGone() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading()
        try await walk.openRoom("demo-quiet", "quiet-corner")
        let mark = try await walk.needRest()
        try await walk.mock.remove(server, "demo-quiet")
        try await walk.expectMessage("mobile.room.closed_gone")
        try await walk.need("the page stays") {
            walk.element("rooms.title").exists && !walk.element("room.title").exists
        }
        let seen = try walk.seen(since: mark)
        let all = seen[0].messages.map(\.id)
        let changed = seen.filter { $0.lines != nil }.first { $0.messages.map(\.id) != all }
        XCTAssertNil(changed, "frame \(changed?.number ?? 0) of the page has not all messages")
        // The page may be let go before it tells that it left: how long it stayed is a hosted test's to say.
        XCTAssertNotNil(
            seen.first { $0.lines != nil && $0.free != seen[0].free }, "the sentence came after the messages had gone")
        XCTAssertFalse(walk.element("room.demo-quiet").exists, "the list still has the room")
        try await walk.shoot("gone-01", audited: true)
        // It was read before.
        try await walk.expectOnlyRead(server, [])
    }

    /// Started without the server: the saved messages, and that they are saved; then the server's, with no empty
    /// frame between.
    @MainActor
    func testOfflineStart() async throws {
        let walk = try Walk(self)
        let state = Walk.freshState()
        let server = try await walk.enterReading(state: state)
        try await walk.openRoom("demo-quiet", "quiet-corner")
        try await walk.needRest()
        try await walk.goBack()
        try await walk.openRoom("demo-long", "release-planning")
        try await walk.needRest()
        try await walk.endInBackground(server)
        try await walk.mock.refuse(server, true)
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        try await walk.needStillRooms()
        try await walk.openRoom("demo-long", "release-planning")
        try await walk.needRest()
        try walk.expectAtBottom(Walk.message(400))
        try await walk.needCountdown(atLeast: 6)
        try walk.expectSaved(1, updating: false)
        XCTAssertFalse(walk.element("room.opening").exists, "a ring over the saved messages")
        let mark = try await walk.needRest()
        try await walk.shoot("offline-01-saved", still: false)

        let asked = try await walk.mock.requests(server).filter { $0.hasSuffix("rooms.history") }.count
        try await walk.mock.refuse(server, false)
        try await walk.needLiveRoom()
        try await walk.needHistory(server, more: asked)
        try await walk.needRest()
        try walk.expectAtBottom(Walk.message(400))
        let empty = try walk.seen(since: mark).first { $0.messages.isEmpty }
        XCTAssertNil(empty, "a frame without messages")
        try await walk.shoot("offline-02-back")

        // The rooms are the server's, the messages of another one saved: nobody knows since when.
        try await walk.goBack()
        try await walk.loseServer(server)
        try await walk.needStillRooms()
        try await walk.openRoom("demo-quiet", "quiet-corner")
        try await walk.needRest()
        try walk.expectAtBottom("m:demo-quiet-h005")
        let saved = try walk.words("mobile.cache.saved")
        XCTAssertEqual(walk.strip.dropFirst().first, saved, "no line about the saved messages")
        try await walk.shoot("offline-03-saved-room", still: false)
        // Of the one that is unread the first such message is far above.
        try await walk.expectOnlyRead(server, [])
    }

    /// What a spoiler and an ignored author's message hold is nowhere before the tap, and the tapped row stays.
    @MainActor
    func testHidden() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        // Below the last message there is room to open it: at the end the list would have to follow.
        let filler = Array(repeating: "Something else", count: 24).joined(separator: "\n")
        try await walk.mock.message(server, in: "demo-blocks", from: "leo", filler)
        try await walk.openRoom("demo-blocks", "formatting")
        try await walk.needRest()
        try await uncover(
            walk, "demo-blocks-ignored", covered: ["You only see this when you ask for it"],
            says: "room_timeline.message_ignored", at: { CGPoint(x: 90, y: $0.maxY - 24) })
        try await tapLinkBesideSpoiler(walk, server)
        try await uncover(
            walk, "demo-blocks-spoiler-link", covered: [Self.besideLink], says: "mobile.room.spoiler",
            at: { CGPoint(x: $0.maxX - 8, y: $0.maxY - 6) })
        try await uncover(
            walk, "demo-blocks-spoiler",
            covered: ["the gardener", "The key lies under the mat", "The lamp is broken"],
            says: "mobile.room.spoiler", at: { CGPoint(x: $0.maxX - 8, y: $0.maxY - 6) })
        // By the message that the walk sent, which stood on screen when the room was opened.
        try await walk.expectOnlyRead(server, ["demo-blocks"])
    }

    private static let besideLink = "under the blue chair"

    /// The link leads out, and what is covered beside it stays covered.
    @MainActor
    private func tapLinkBesideSpoiler(_ walk: Walk, _ server: Mock.Server) async throws {
        let row = "row.demo-blocks-spoiler-link"
        try await walk.bring("m:demo-blocks-spoiler-link", to: 40...500)
        let mark = try await walk.needRest()
        try walk.link(in: row, to: "/handbook").tap()
        try await walk.need("a tap on the link beside a spoiler does not leave the app") {
            walk.app.state != .runningForeground
        }
        try await walk.needPage(server, "/handbook")
        walk.app.activate()
        try await walk.need("the room is gone after the browser") {
            walk.app.state == .runningForeground && walk.element(row).exists
        }
        try await walk.needRest()
        XCTAssertFalse(walk.app.debugDescription.contains(Self.besideLink), "the link opens the spoiler")
        walk.expectStill(try walk.seen(since: mark), after: "a link beside a spoiler")
    }

    @MainActor
    private func uncover(
        _ walk: Walk, _ id: String, covered words: [String], says key: String, at place: (CGRect) -> CGPoint
    ) async throws {
        let line = "m:\(id)"
        let word = id.split(separator: "-").last ?? ""
        try await walk.bring(line, to: 40...500)
        let tree = walk.app.debugDescription
        for covered in words { XCTAssertFalse(tree.contains(covered), "\(id) tells what it covers") }
        try await walk.shoot("hidden-\(word)-01")
        try await walk.bring(line, to: 40...500)
        let mark = try await walk.needRest()
        let row = walk.element("row.\(id)")
        XCTAssertTrue(row.label.contains(try walk.words(key)), "\(id) does not say that a tap opens it")
        XCTAssertGreaterThanOrEqual(row.frame.height, 43.5, "\(id) is too low for a finger")
        let point = place(row.frame)
        func tap() {
            walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: point.x, dy: point.y)).tap()
        }
        func isOpen() -> Bool { words.allSatisfy(row.label.contains) }
        let before = walk.fingers.count
        tap()
        do {
            try await walk.need("\(id) stays covered", isOpen)
        } catch let stuck as Walk.Stuck {
            // Only for the record: the first tap came and did nothing, and that is the failure.
            if walk.fingers.count > before {
                tap()
                let isAnswered = try await walk.wait(10, isOpen)
                try walk.note(id, "second tap", isAnswered ? "answered" : "not answered")
            }
            throw stuck
        }
        try await walk.needRest()
        let seen = try walk.seen(since: mark)
        let below = Set((seen[0].lines ?? []).map(\.id).drop { $0 != line }.dropFirst())
        walk.expectStill(seen, after: "\(id) was opened", tops: [line], changed: below)
        try await walk.shoot("hidden-\(word)-02")
    }

    override func tearDown() { Walk.end() }
}
