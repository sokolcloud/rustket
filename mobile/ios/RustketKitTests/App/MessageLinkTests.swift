import RustketCore
import XCTest

@testable import RustketKit

/// Links and quotes in messages, and links from outside to a room that the list lacks.
@MainActor
final class MessageLinkTests: XCTestCase {
    private let log = FakeLog()
    private let clock = ManualClock()
    private let a = FakeAccount("a")
    private let b = FakeAccount("b")
    private var core: FakeCore!
    private var app: AppModel!
    private var revision: UInt64 = 10

    override func setUp() async throws {
        for account in [a, b] {
            account.set(Records.state(2, id: account.id, phase: .signedIn, connection: .online, user: "alice"))
            account.set(list(2, ["general", "random"]))
        }
        core = FakeCore([a, b])
        let log = log
        app = AppModel(core: core, clock: clock.model, log: { log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") }
        // The server has the rooms "outside" and "far", and calls the first one "guests".
        for account in [a, b] {
            account.onTarget { room in
                guard room == .id("outside") || room == .name("guests") || room == .id("far") else {
                    throw FfiError.UnknownRoom
                }
                return Records.timeline(rid: room == .id("far") ? "far" : "outside", send: .notJoined)
            }
        }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
        XCTAssertEqual(log.lines, [])
        // Whatever happened, no room stays open that no page shows.
        for account in [a, b] {
            XCTAssertTrue(account.opened.allSatisfy { $0.count("detach") == 1 })
        }
    }

    private func list(_ revision: UInt64, _ rids: [String]) -> RoomListSnapshot {
        let rows = rids.map { Records.row($0, name: "Name of \($0)", roomName: "own-\($0)") }
        let section = RoomSection(id: "channels", kind: nil, title: .verbatim(text: "x"), rooms: rows, folded: nil)
        return RoomListSnapshot(revision: revision, filter: "", loaded: true, sections: [section])
    }

    private func publish(_ rids: String...) async throws {
        revision += 1
        let list = list(revision, rids)
        a.set(list)
        try a.observer?.onRoomList(list: list)
        try await waitUntil("the list") { app.accounts[0].rooms.latest.revision == list.revision }
    }

    private func enter(_ rid: String = "general") async throws -> RoomModel {
        app.open(.room(rid: rid))
        let model = try XCTUnwrap(app.room(rid))
        try await waitUntil("open") { model.phase == .open }
        return model
    }

    private func fake(_ rid: String) throws -> FakeRoom {
        try XCTUnwrap(a.opened.last { $0.rid() == rid })
    }

    private func count(_ call: String, in rid: String) -> Int {
        a.opened.last { $0.rid() == rid }?.count(call) ?? 0
    }

    private func leads(to target: RoomTarget?, message: String = "m1") {
        a.onLink { _ in target.map { LinkTarget(target: $0, messageId: message) } }
    }

    private static let link = "https://a.example.com/channel/x?msg=m1"

    private func rooms(_ rids: String...) -> [HomePlace] { rids.map { .room(rid: $0) } }

    // Where a tap leads

    func testALinkThatIsNoMessageOfTheServerIsForTheBrowser() async throws {
        let general = try await enter()
        var answer = await app.follow(link: "https://example.com", in: general)
        XCTAssertTrue(answer)
        // The core names no person; one would be made a direct message with.
        for target in [RoomTarget.user(username: "leo"), .users(usernames: ["leo", "ann"])] {
            leads(to: target)
            answer = await app.follow(link: Self.link, in: general)
            XCTAssertTrue(answer)
        }
        XCTAssertEqual(a.links.count, 3)
        XCTAssertEqual(a.targets, [])
        XCTAssertEqual(app.places, rooms("general"))
        XCTAssertFalse(app.isOnTheWay)
        XCTAssertNil(app.messages.current)
    }

    /// The browser would come up, or a sentence, for a person who has gone.
    func testAnAnswerInTheBackgroundIsNotForTheBrowser() async throws {
        let general = try await enter()
        let gate = Gate()
        a.onLink { _ in
            await gate.pass()
            return nil
        }
        let answer = Task { await app.follow(link: "https://example.com", in: general) }
        try await waitUntil("the question") { a.links.count == 1 }
        await app.scene(.background)?.value
        gate.open()
        let isForBrowser = await answer.value
        XCTAssertFalse(isForBrowser)
        XCTAssertNil(app.messages.current)
        app.scene(.active)
        let again = await app.follow(link: "https://example.com", in: general)
        XCTAssertTrue(again)
    }

    func testWhatWasTappedBeforeTheBackgroundIsGivenUp() async throws {
        for fails in [false, true] {
            let general = try await enter()
            let gate = Gate()
            a.onTarget { _ in
                await gate.pass()
                if fails { throw FfiError.Timeout }
                return Records.timeline(rid: "outside", send: .notJoined)
            }
            leads(to: .room(rid: "outside"))
            let tap = Task { await app.follow(link: Self.link, in: general) }
            try await waitUntil("asked") { a.targets.count == (fails ? 2 : 1) }
            await app.scene(.background)?.value
            XCTAssertFalse(app.isOnTheWay)
            gate.open()
            _ = await tap.value
            XCTAssertEqual(log.taken(), fails ? ["room of a link not opened: timeout"] : [])
            app.scene(.active)
            try await quietWindow(0.05)
            XCTAssertEqual(app.places, rooms("general"))
            XCTAssertNil(app.messages.current)
            if !fails { XCTAssertEqual(try fake("outside").calls, ["detach"]) }
        }
    }

    func testAMessageThatIsLookedForInTheBackgroundIsGivenUp() async throws {
        for fails in [false, true] {
            let general = try await enter()
            let gate = Gate()
            try fake("general").onReveal { _ in
                await gate.pass()
                if fails { throw FfiError.Timeout }
                return .shown
            }
            leads(to: .room(rid: "general"))
            _ = await app.follow(link: Self.link, in: general)
            try await waitUntil("asked") { self.count("reveal m1", in: "general") == (fails ? 2 : 1) }
            await app.scene(.background)?.value
            gate.open()
            app.scene(.active)
            try await quietWindow(0.05)
            XCTAssertFalse(app.isOnTheWay)
            XCTAssertNil(app.messages.current)
        }
    }

    /// It cannot be tapped again here: the room is asked for once more.
    func testALinkFromOutsideWaitsForThePerson() async throws {
        let gate = Gate()
        a.onTarget { _ in
            await gate.pass()
            return Records.timeline(rid: "outside", send: .notJoined)
        }
        try await handOver(rid: "outside", message: "m7")
        try await moment()
        await app.scene(.background)?.value
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(app.places, [])
        app.scene(.active)
        try await moment(2)
        try await waitUntil("the room") { app.places == rooms("outside") }
    }

    /// What the core is asked while it is suspended fails. Also when the person is back before it is suspended.
    func testALinkFromOutsideIsFollowedOnceTheCoreGoesOn() async throws {
        let suspend = Gate()
        core.life.hold(.suspend, at: suspend)
        let move = app.scene(.background)
        try await waitUntil("suspending") { core.life.calls.last == "suspend" }
        app.scene(.inactive)
        try await handOver(rid: "random", message: "m7")
        app.scene(.active)
        app.followRequest()
        try await quietWindow(0.05)
        XCTAssertEqual(app.places, [])
        suspend.open()
        await move?.value
        try await waitUntil("looked for") { self.count("reveal m7", in: "random") == 1 }
        XCTAssertEqual(app.places, rooms("random"))
        XCTAssertEqual(core.life.calls.last, "resume")
        // And into the room that is there now.
        await app.scene(.background)?.value
        app.scene(.inactive)
        try await handOver(rid: "random", message: "m8")
        try await quietWindow(0.05)
        XCTAssertEqual(count("reveal m8", in: "random"), 0)
        app.scene(.active)
        try await waitUntil("looked for there") { self.count("reveal m8", in: "random") == 1 }
        XCTAssertEqual(a.opened.count, 1)
        XCTAssertTrue(app.roomRequest == nil)
    }

    /// Control Center, or a question of the system: the core is not suspended.
    func testALinkFromOutsideIsFollowedInAnInactiveApp() async throws {
        app.scene(.inactive)
        try await handOver(rid: "random", message: "m7")
        try await waitUntil("looked for") { self.count("reveal m7", in: "random") == 1 }
        app.scene(.active)
        try await quietWindow(0.05)
        XCTAssertEqual(count("reveal m7", in: "random"), 1)
        XCTAssertEqual(app.places, rooms("random"))
    }

    /// The app is started by the link: at once in front, or in the background first. The core begins suspended.
    func testALinkThatStartsTheApp() async throws {
        for phases in [[.active], [.inactive, .active], [.background, .inactive, .active]] as [[SceneTracker.Phase]] {
            for failure in [nil, FfiError.Internal(reason: "x")] {
                try await closeInTime(app)
                let start = Gate()
                (core, revision) = (FakeCore([a, b]), revision + 1)
                core.life.hold(.start, at: start)
                if let failure { core.life.failNext(.start, with: failure) }
                core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: "m7") }
                let (log, opened) = (log, a.opened.count)
                app = AppModel(core: core, clock: clock.model, log: { log.write($0) })
                app.launch()
                app.handleLink("rocketchat://x")
                for phase in phases.dropLast() { app.scene(phase) }
                start.open()
                if failure != nil {
                    try await waitUntil("failed") { if case .failed = app.lifecycle.state { true } else { false } }
                    XCTAssertEqual(log.taken(), ["start failed: internal"])
                    app.lifecycle.retryStart()
                }
                try await waitUntil("the answer") { core.links.count == 1 && app.browser.linksUnderWay == 0 }
                try await quietWindow(0.05)
                XCTAssertEqual(app.places, [], "the core is suspended")
                app.scene(.active)
                try await waitUntil("looked for") { self.count("reveal m7", in: "random") == 1 }
                try await quietWindow(0.05)
                XCTAssertEqual(count("reveal m7", in: "random"), 1)
                XCTAssertEqual(a.opened.count, opened + 1)
            }
        }
    }

    /// One that comes under the terms is dropped (`LinkTests`); one right after them is followed, once.
    func testALinkRightAfterTheTermsWereAccepted() async throws {
        try await closeInTime(app)
        core = FakeCore([a, b], pending: true)
        core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: "m7") }
        let log = log
        app = AppModel(core: core, clock: clock.model, log: { log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.lifecycle.state == .started }
        XCTAssertFalse(app.lifecycle.isResumed)
        app.terms.accept()
        try await waitUntil("accepted") { !app.terms.state.pending }
        app.handleLink("rocketchat://x")
        try await waitUntil("looked for") { self.count("reveal m7", in: "random") == 1 }
        XCTAssertEqual(core.life.calls.last, "resume")
        try await quietWindow(0.05)
        XCTAssertEqual(count("reveal m7", in: "random"), 1)
    }

    func testEachWayHasItsNumber() async throws {
        let general = try await enter()
        leads(to: .room(rid: "general"))
        var numbers = [app.wayNumber]
        for _ in 0..<2 {
            _ = await app.follow(link: Self.link, in: general)
            numbers.append(app.wayNumber)
            try await waitUntil("there") { !app.isOnTheWay }
            XCTAssertEqual(app.wayNumber, numbers.last)
        }
        await app.follow(quote: "m1", of: "m2", in: general)
        numbers.append(app.wayNumber)
        XCTAssertEqual(Set(numbers).count, 4)
    }

    func testAMessageOfThisRoom() async throws {
        let general = try await enter()
        leads(to: .room(rid: "general"))
        let answer = await app.follow(link: Self.link, in: general)
        XCTAssertFalse(answer)
        XCTAssertTrue(app.isOnTheWay)
        let room = try fake("general")
        try await waitUntil("looked for") { room.count("reveal m1") == 1 }
        XCTAssertEqual(app.places, rooms("general"))
        XCTAssertEqual(a.targets, [])
        XCTAssertEqual(a.opened.count, 1)
        try await waitUntil("there") { !app.isOnTheWay }
    }

    func testAMessageOfAnotherRoomAndTheWayBack() async throws {
        let general = try await enter()
        leads(to: .room(rid: "random"))
        _ = await app.follow(link: Self.link, in: general)
        XCTAssertEqual(app.places, rooms("general", "random"))
        XCTAssertEqual(a.targets, [])
        let random = try XCTUnwrap(app.room("random"))
        try await waitUntil("looked for") { count("reveal m1", in: "random") == 1 }
        // A room that lies under this one is gone back to.
        leads(to: .room(rid: "general"), message: "m2")
        _ = await app.follow(link: Self.link, in: random)
        XCTAssertEqual(app.places, rooms("general"))
        XCTAssertTrue(app.room("general") === general)
        try await waitUntil("looked for there") { count("reveal m2", in: "general") == 1 }
        XCTAssertEqual(a.opened.count, 2)
        XCTAssertEqual(try fake("random").calls.last, "detach")
        // From a page that slides away nothing is followed.
        let answer = await app.follow(link: Self.link, in: random)
        XCTAssertFalse(answer)
        XCTAssertEqual(app.places, rooms("general"))
    }

    func testAQuote() async throws {
        let general = try await enter()
        let room = try fake("general")
        await app.follow(quote: "q1", of: "m1", in: general)
        try await waitUntil("looked for here") { room.count("reveal q1") == 1 }
        XCTAssertEqual(room.calls.filter { $0.hasSuffix("q1") }, ["quote q1", "locate q1", "reveal q1"])
        // A failed question asks here too.
        room.onQuote { _ in throw FfiError.InvalidArgument(reason: "x") }
        room.onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
        await app.follow(quote: "q2", of: "m1", in: general)
        try await waitUntil("said") { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_show_quote_not_found)
        XCTAssertEqual(log.taken(), ["quote not followed: invalidArgument", "message not located: refused"])
        room.onQuote { _ in LinkTarget(target: .room(rid: "random"), messageId: "q3") }
        await app.follow(quote: "q3", of: "m1", in: general)
        XCTAssertEqual(app.places, rooms("general", "random"))
        try await waitUntil("looked for there") { count("reveal q3", in: "random") == 1 }
    }

    func testAMissingMessageOfALinkIsSaid() async throws {
        let general = try await enter()
        try fake("general").onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
        leads(to: .room(rid: "general"))
        _ = await app.follow(link: Self.link, in: general)
        try await waitUntil("said") { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_show_not_found)
        XCTAssertEqual(log.taken(), ["message not located: refused"])
    }

    // A room that the list lacks

    private func follow(_ target: RoomTarget, in room: RoomModel) -> Task<Bool, Never> {
        leads(to: target)
        return Task { await app.follow(link: Self.link, in: room) }
    }

    func testARoomOutsideTheListOpensOnceTheServerHasGivenIt() async throws {
        let general = try await enter()
        let gate = Gate()
        a.onTarget { _ in
            await gate.pass()
            return Records.timeline(rid: "outside", send: .notJoined)
        }
        let tap = follow(.name(name: "guests"), in: general)
        try await waitUntil("asked") { a.targets == [.name("guests")] }
        XCTAssertTrue(app.isOnTheWay)
        XCTAssertEqual(app.places, rooms("general"))
        gate.open()
        let answer = await tap.value
        XCTAssertFalse(answer)
        XCTAssertEqual(app.places, rooms("general", "outside"))
        let model = try XCTUnwrap(app.room("outside"))
        XCTAssertEqual(model.phase, .open)
        XCTAssertEqual(a.asked, ["general"])
        XCTAssertEqual(a.opened.count, 2)
        let room = try fake("outside")
        try await waitUntil("looked for") { room.count("reveal m1") == 1 }
        // The list's silence is not its end.
        try await publish("general")
        try await publish("general", "random")
        XCTAssertEqual(app.places, rooms("general", "outside"))
        XCTAssertNil(app.messages.current)
        XCTAssertTrue(app.room("outside") === model)
        // The room's own is.
        try room.end(.gone)
        try await waitUntil("closed") { app.places == rooms("general") }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_room_closed_gone)
    }

    func testOnceTheListHasHadItItIsAnOrdinaryRoom() async throws {
        let general = try await enter()
        _ = await follow(.room(rid: "outside"), in: general).value
        let model = app.room("outside")
        try await publish("general", "outside")
        XCTAssertTrue(app.room("outside") === model)
        XCTAssertEqual(a.opened.count, 2)
        try await publish("general")
        XCTAssertEqual(app.places, rooms("general"))
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_room_closed_gone)
        // Nothing is left of it: opened from the list and left elsewhere, it goes at once.
        try await publish("general", "outside")
        app.setPath([], for: "a")
        app.open(.room(rid: "outside"))
        try await publish("general")
        XCTAssertEqual(app.places, [])
        try await waitUntil("let go of") { a.opened.count == 3 && a.opened.allSatisfy { $0.count("detach") == 1 } }
    }

    /// By a name nobody knows that the room is open already.
    func testARoomIsNeverOpenTwice() async throws {
        let general = try await enter()
        _ = await follow(.room(rid: "outside"), in: general).value
        let outside = try XCTUnwrap(app.room("outside"))
        _ = await follow(.name(name: "guests"), in: outside).value
        XCTAssertEqual(app.places, rooms("general", "outside"))
        XCTAssertTrue(app.room("outside") === outside)
        XCTAssertEqual(a.opened.map { $0.rid() }, ["general", "outside", "outside"])
        XCTAssertEqual(a.opened.map { $0.count("detach") }, [0, 0, 1])
    }

    func testWhyARoomDidNotOpenIsSaid() async throws {
        let general = try await enter()
        let failures: [(FfiError, LocalizedText?, log: [String])] = [
            (.UnknownRoom, L10n.mobile_link_room_not_found, []),
            (
                .Timeout, L10n.mobile_room_open_failed(error: Sentences.inRoom(FfiError.Timeout)),
                ["room of a link not opened: timeout"]
            ),
            (.Cancelled, nil, ["room of a link not opened: cancelled"]),
        ]
        for (error, sentence, lines) in failures {
            a.onTarget { _ in throw error }
            let answer = await follow(.name(name: "leads"), in: general).value
            XCTAssertFalse(answer)
            XCTAssertEqual(app.messages.current?.text, sentence)
            XCTAssertEqual(app.places, rooms("general"))
            XCTAssertFalse(app.isOnTheWay)
            XCTAssertEqual(log.taken(), lines)
            if let id = app.messages.current?.id { app.messages.close(id) }
        }
    }

    func testOfTwoTapsTheNewerCounts() async throws {
        let general = try await enter()
        let (first, second) = (Gate(), Gate())
        a.onTarget { room in
            await (room == .id("outside") ? first : second).pass()
            return Records.timeline(rid: room == .id("outside") ? "outside" : "far", send: .notJoined)
        }
        let older = follow(.room(rid: "outside"), in: general)
        try await waitUntil("the older") { a.targets.count == 1 }
        let newer = follow(.room(rid: "far"), in: general)
        try await waitUntil("the newer") { a.targets.count == 2 }
        second.open()
        _ = await newer.value
        XCTAssertEqual(app.places, rooms("general", "far"))
        first.open()
        let answer = await older.value
        XCTAssertFalse(answer)
        XCTAssertEqual(app.places, rooms("general", "far"))
        XCTAssertEqual(try fake("outside").calls, ["detach"])
        XCTAssertEqual(try fake("far").count("detach"), 0)
        XCTAssertNil(app.messages.current)
    }

    /// The core looks at the links at once, and may answer the older one last.
    func testTheAnswerToAnOlderTapIsNotFollowed() async throws {
        let general = try await enter()
        let gate = Gate()
        a.onLink { link in
            if link == "1" { await gate.pass() }
            return LinkTarget(target: .room(rid: link == "1" ? "random" : "general"), messageId: "m" + link)
        }
        let older = Task { await app.follow(link: "1", in: general) }
        try await waitUntil("the older") { a.links == ["1"] }
        _ = await app.follow(link: "2", in: general)
        let room = try fake("general")
        try await waitUntil("the newer") { room.count("reveal m2") == 1 }
        gate.open()
        let answer = await older.value
        XCTAssertFalse(answer)
        XCTAssertEqual(app.places, rooms("general"))
    }

    func testWhoeverLeavesIsNotTakenAnywhere() async throws {
        let ways: [(String, @MainActor (AppModel) -> Void)] = [
            ("back", { $0.setPath([], for: "a") }), ("another workspace", { $0.select("b") }),
            ("add a workspace", { $0.openAddServer() }),
            ("closed", { $0.leaveGoneRoom("general", of: "a", hasEnded: true) }),
        ]
        for (what, leave) in ways {
            app.select("a")
            let general = try await enter()
            let gate = Gate()
            a.onTarget { _ in
                await gate.pass()
                return Records.timeline(rid: "outside", send: .notJoined)
            }
            let count = a.targets.count
            let tap = follow(.room(rid: "outside"), in: general)
            try await waitUntil("asked") { a.targets.count == count + 1 }
            leave(app)
            XCTAssertFalse(app.isOnTheWay, what)
            let path = app.navigator.path
            gate.open()
            let answer = await tap.value
            XCTAssertFalse(answer, what)
            XCTAssertEqual(app.navigator.path, path, what)
            XCTAssertEqual(try fake("outside").calls, ["detach"], what)
        }
    }

    // From outside

    private func handOver(rid: String? = nil, path: String? = nil, message: String? = nil, to server: String = "a")
        async throws
    {
        let before = core.links.count
        core.onLink { _ in .openRoom(serverId: server, rid: rid, path: path, messageId: message) }
        app.handleLink("rocketchat://x")
        try await waitUntil("the answer") { core.links.count == before + 1 && app.browser.linksUnderWay == 0 }
    }

    /// The list is given a moment before the server is asked.
    private func moment(_ count: Int = 1) async throws {
        try await waitUntil("asked") {
            clock.advance(by: .seconds(1))
            return a.targets.count == count
        }
    }

    func testALinkFromOutsideGoesOnToItsMessage() async throws {
        try await handOver(rid: "random", message: "m7")
        XCTAssertEqual(app.places, rooms("random"))
        try await waitUntil("looked for") { count("reveal m7", in: "random") == 1 }
        XCTAssertEqual(a.targets, [])
        try await handOver(rid: "random", message: "m8")
        try await waitUntil("looked for") { count("reveal m8", in: "random") == 1 }
        XCTAssertEqual(app.places, rooms("random"))
    }

    func testALinkFromOutsideToARoomThatTheListLacks() async throws {
        app.open(.account)
        try await handOver(rid: "outside", message: "m7")
        try await moment()
        XCTAssertEqual(a.targets, [.id("outside")])
        try await waitUntil("opened") { app.places == rooms("outside") }
        try await waitUntil("looked for") { count("reveal m7", in: "outside") == 1 }
        app.setPath([], for: "a")
        try await handOver(path: "channel/guests")
        try await moment(2)
        XCTAssertEqual(a.targets.last, .name("guests"))
        try await waitUntil("opened") { app.places == rooms("outside") }
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(try fake("outside").calls, [])
    }

    /// A person's name is no room to ask for: the core would begin a direct message.
    func testAPersonIsNeverAskedFor() async throws {
        try await handOver(path: "direct/leo")
        try await waitUntil("told") {
            clock.advance(by: .seconds(1))
            return app.messages.current != nil
        }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_link_room_not_found)
        XCTAssertEqual(a.targets, [])
        XCTAssertNil(AskedRoom(.user(username: "leo")))
        XCTAssertNil(AskedRoom(.users(usernames: ["leo"])))
    }

    func testOfTwoLinksFromOutsideTheNewerCounts() async throws {
        let gate = Gate()
        a.onTarget { room in
            if room == .id("outside") { await gate.pass() }
            return Records.timeline(rid: room == .id("outside") ? "outside" : "far", send: .notJoined)
        }
        try await handOver(rid: "outside")
        try await moment()
        XCTAssertTrue(app.isOnTheWay)
        try await handOver(rid: "far")
        try await moment(2)
        try await waitUntil("the newer") { app.places == rooms("far") }
        gate.open()
        try await waitUntil("the older is let go of") { a.opened.contains { $0.calls == ["detach"] } }
        XCTAssertEqual(app.places, rooms("far"))
        XCTAssertEqual(a.opened.count, 2)
    }

    func testARowThatIsTappedMeanwhileWins() async throws {
        let gate = Gate()
        a.onTarget { _ in
            await gate.pass()
            return Records.timeline(rid: "outside", send: .notJoined)
        }
        try await handOver(rid: "outside", message: "m7")
        try await moment()
        _ = try await enter()
        XCTAssertFalse(app.isOnTheWay)
        gate.open()
        try await waitUntil("let go of") { a.opened.contains { $0.rid() == "outside" && $0.count("detach") == 1 } }
        XCTAssertEqual(app.places, rooms("general"))
    }

    /// Its end was on the way already when its page was made.
    func testAPreviewThatHasEndedLeavesNoModel() async throws {
        let general = try await enter()
        let feed = RoomFeed()
        let ended = FakeRoom("outside", observer: feed.relay)
        try ended.publish(Records.timeline(rid: "outside", send: .notJoined))
        try ended.end(.gone)
        try await quietWindow(0.05)
        app.openRooms.bring(OpenedRoom(calls: ended, feed: feed)) {
            app.navigator.path = HomePath(server: "a", places: rooms("general", "outside"))
        }
        XCTAssertEqual(app.places, rooms("general"))
        XCTAssertEqual(ended.count("detach"), 1)
        XCTAssertNil(app.room("outside"))
        // The room is there again.
        _ = await follow(.room(rid: "outside"), in: general).value
        XCTAssertEqual(app.places, rooms("general", "outside"))
        XCTAssertEqual(app.room("outside")?.phase, .open)
    }

    func testALinkFromOutsideToTheRoomOnTopLeavesThePage() async throws {
        let general = try await enter()
        _ = await follow(.room(rid: "outside"), in: general).value
        let outside = try XCTUnwrap(app.room("outside"))
        try await handOver(rid: "outside", message: "m2")
        XCTAssertEqual(app.places, rooms("general", "outside"))
        XCTAssertTrue(app.room("outside") === outside)
        try await waitUntil("looked for") { count("reveal m2", in: "outside") == 1 }
        // Without a message there is nothing to do.
        try await handOver(rid: "outside")
        XCTAssertTrue(app.room("outside") === outside)
        XCTAssertTrue(app.roomRequest == nil)
        app.setPath(rooms("general"), for: "a")
        try await handOver(rid: "unknown", path: "channel/own-general", message: "m3")
        XCTAssertTrue(app.room("general") === general)
        try await waitUntil("looked for by its name") { count("reveal m3", in: "general") == 1 }
        // Not under a sheet: the page is left for it.
        general.reading.listChanged(
            ListOnScreen(isInKeyWindow: true, hasAppeared: true, isInTransition: false, isPresentedOver: true))
        try await handOver(rid: "general", message: "m4")
        XCTAssertEqual(app.places, rooms("general"))
        XCTAssertFalse(app.room("general") === general)
        // Nor under the menu of a message, which goes with its list.
        let anew = try XCTUnwrap(app.room("general"))
        anew.reading.menu(isOpen: true)
        try await handOver(rid: "general", message: "m5")
        XCTAssertEqual(app.places, rooms("general"))
        let last = try XCTUnwrap(app.room("general"))
        XCTAssertFalse(last === anew)
        try await waitUntil("looked for under no menu") { count("reveal m5", in: "general") == 1 }
        // Its end is told, and the page stays again.
        last.reading.menu(isOpen: true)
        last.reading.menu(isOpen: false)
        try await handOver(rid: "general")
        XCTAssertTrue(app.room("general") === last)
        // Nor another room under this one.
        _ = await follow(.room(rid: "random"), in: try XCTUnwrap(app.room("general"))).value
        try await handOver(rid: "general")
        XCTAssertEqual(app.places, rooms("general"))
    }

    /// The end of the app is no failure of the room: `tearDown` looks at the log.
    func testTheAppClosesWhileARoomIsAskedFor() async throws {
        let general = try await enter()
        let gate = Gate()
        a.onTarget { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        let tap = follow(.room(rid: "outside"), in: general)
        try await waitUntil("asked") { a.targets.count == 1 }
        let app = app!
        let end = Task { await app.close() }
        try await waitUntil("closing") { app.closed }
        gate.open()
        _ = await tap.value
        await end.value
        XCTAssertNil(app.messages.current)
    }

    func testNothingOfALinkIsPrinted() async throws {
        let general = try await enter()
        _ = await follow(.room(rid: "outside"), in: general).value
        let request = RoomRequest(server: "s-7Hq", rid: "rid-7Hq", path: "channel/x-7Hq", message: "m-7Hq")
        var text = ""
        for value in [app!, app.way, request, AskedRoom.name("x-7Hq")] as [Any] {
            text += "\(value)" + String(reflecting: value)
            dump(value, to: &text)
        }
        for word in ["7Hq", "outside", "general", "m1"] { XCTAssertFalse(text.contains(word)) }
    }
}
