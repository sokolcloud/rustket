import RustketCore
import XCTest

@testable import RustketKit

/// The page of the list of threads among the others of a whole app over fakes.
@MainActor
final class ThreadListPagesTests: ThreadTestCase {
    private static let list = HomePlace.threads(rid: "general")

    private func enterList(
        from room: Page, _ ids: String..., line: UInt = #line
    ) async throws -> (model: ThreadListModel, list: FakeThreadList) {
        let before = room.room.threadLists.count
        app.openThreads(of: room.model)
        XCTAssertTrue(app.places.suffix(2) == [.chat(Self.general), Self.list], line: line)
        let model = try XCTUnwrap(app.threads(of: "general"), line: line)
        model.draw(in: Records.setting())
        try await waitUntil("the list, line \(line)") { room.room.threadLists.count == before + 1 }
        let list = room.room.threadLists[before]
        try list.publish(list.next(ids.map { Records.threadRow($0) }))
        try await waitUntil("its rows, line \(line)") { model.footer != .loading }
        return (model, list)
    }

    private func isAt(places: HomePlace..., line: UInt = #line) { XCTAssertTrue(app.places == places, line: line) }

    func testRoomThenListThenThreadAndBackTheSameWay() async throws {
        let room = try await enterRoom()
        let (model, list) = try await enterList(from: room, "p", "q")
        // The room under it is open, and nobody sees it.
        try await waitUntil("hidden") { !room.room.isShown }
        XCTAssertNil(app.chatInFront)
        try await publish([parent, second, question, Records.message("new", at: 50)], in: room)
        room.list.toEnd()
        room.list.lay()
        XCTAssertFalse(room.room.calls.contains("shown new"))
        // A second tap that comes late.
        app.openThreads(of: room.model)
        isAt(places: .chat(Self.general), Self.list)
        model.type("plan")
        model.choose(.following)
        try await waitUntil("the search") { room.room.threadLists.count == 2 }
        let search = room.room.threadLists[1]
        try search.publish(search.next([Records.threadRow("p")]))
        try await waitUntil("its rows") { model.rows.map(\.id) == ["p"] }
        app.openThread("p", from: model)
        isAt(places: .chat(Self.general), Self.list, .chat(Self.thread))
        let thread = try await page(Self.thread, [first, second])
        XCTAssertEqual(thread.seen, ["p", "r1", "r2"])
        // A room from the thread, and back.
        app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: "random")])
        back()
        XCTAssertTrue(app.room(Self.thread) === thread.model)
        back()
        isAt(places: .chat(Self.general), Self.list)
        XCTAssertTrue(app.threads(of: "general") === model)
        XCTAssertTrue(model.words == "plan")
        XCTAssertEqual(model.filter, .following)
        XCTAssertEqual(model.rows.map(\.id), ["p"])
        XCTAssertEqual([list.count("detach"), search.count("detach"), thread.detached], [1, 0, 1])
        XCTAssertFalse(room.room.isShown)
        back()
        XCTAssertEqual(search.count("detach"), 1)
        XCTAssertNil(app.threads(of: "general"))
        try await waitUntil("shown") { room.room.isShown }
        XCTAssertEqual(messages(), [])
    }

    func testAnotherWayToAThreadTakesThePlaceOfTheList() async throws {
        let room = try await enterRoom()
        let (model, list) = try await enterList(from: room, "p", "q")
        app.openThread("p", from: model)
        let thread = try await page(Self.thread, [first, second])
        // To the thread itself: it stays over the list.
        app.goes(to: FoundElsewhere(message: "r1", atMs: 20, thread: "p"), from: Self.thread, of: "a")
        isAt(places: .chat(Self.general), Self.list, .chat(Self.thread))
        app.goes(to: FoundElsewhere(message: "q", atMs: 40, thread: "q"), from: Self.thread, of: "a")
        isAt(places: .chat(Self.general), .chat(Chat(rid: "general", thread: "q")))
        XCTAssertEqual([list.count("detach"), thread.detached], [1, 1])
        XCTAssertTrue(app.room(Self.general) === room.model)
        // A tap on the list that is gone comes too late.
        app.openThread("p", from: model)
        isAt(places: .chat(Self.general), .chat(Chat(rid: "general", thread: "q")))
    }

    func testALateListAfterEachWayToLeaveIsLetGoOf() async throws {
        let ways: [(String, @MainActor () async throws -> Void)] = [
            ("back", { self.back() }), ("the rooms", { self.leave() }),
            ("another workspace", { self.app.select("b") }),
            (
                "the room's end",
                {
                    try XCTUnwrap(self.a.opened.last).end(.gone)
                    try await waitUntil("closed") { self.app.places.isEmpty }
                    XCTAssertEqual(self.messages(), [L10n.mobile_room_closed_gone])
                }
            ),
            (
                "a link to the room",
                { self.app.navigator.path = HomePath(server: "a", places: [.chat(Self.general)]) }
            ),
        ]
        for (what, act) in ways {
            app.select("a")
            let room = try await enterRoom()
            let gate = Gate()
            room.room.onThreadList { _ in await gate.pass() }
            app.openThreads(of: room.model)
            try await waitUntil("asked before \(what)") { room.room.calls.contains("threads all") }
            try await act()
            gate.open()
            try await waitUntil("let go of after \(what)") { room.room.threadLists.first?.count("detach") == 1 }
            XCTAssertNil(app.threads(of: "general"), what)
            XCTAssertEqual(messages(), [], what)
            leave()
        }
        _ = log.taken()
    }

    func testARoomThatEndsUnderListAndThreadSaysItOnce() async throws {
        for isListFirst in [false, true] {
            let room = try await enterRoom()
            let (model, list) = try await enterList(from: room, "p")
            app.openThread("p", from: model)
            let thread = try await page(Self.thread, [first, second])
            if isListFirst { try list.end(.gone) }
            try room.room.end(.gone)
            try thread.room.end(.gone)
            if !isListFirst { try list.end(.gone) }
            try await waitUntil("closed") { app.places.isEmpty }
            try await quietWindow(0.02)
            XCTAssertEqual([room.detached, list.count("detach"), thread.detached], [1, 1, 1])
            XCTAssertEqual(messages(), [L10n.mobile_room_closed_gone])
        }
    }

    /// The core lets go of the list alone: whatever was opened from it stays.
    func testAListThatEndsUnderAThreadGoesWithoutAWord() async throws {
        let room = try await enterRoom()
        let (model, list) = try await enterList(from: room, "p")
        app.openThread("p", from: model)
        let thread = try await page(Self.thread, [first, second])
        try list.end(.gone)
        try await waitUntil("gone") { app.places.count == 2 }
        isAt(Self.general, Self.thread)
        XCTAssertTrue(app.room(Self.thread) === thread.model)
        XCTAssertEqual(messages(), [])
    }

    func testASignOutUnderListAndThread() async throws {
        let room = try await enterRoom()
        let (model, list) = try await enterList(from: room, "p")
        app.openThread("p", from: model)
        let thread = try await page(Self.thread, [first, second])
        for one in [room.room, thread.room] { try one.end(.signedOut) }
        try list.end(.signedOut)
        a.set(Records.state(99, id: "a", phase: .signedOut(reason: nil), connection: .offline))
        try a.observer?.onState(state: a.state())
        try await waitUntil("signed out") { app.places.isEmpty }
        try await quietWindow(0.02)
        XCTAssertNil(app.threads(of: "general"))
        XCTAssertEqual([room.detached, list.count("detach"), thread.detached], [1, 1, 1])
        XCTAssertEqual(messages(), [])
    }

    func testAThreadThatDoesNotOpenLeavesTheList() async throws {
        let room = try await enterRoom()
        let (model, _) = try await enterList(from: room, "p")
        a.onOpenChat { chat in if chat.thread != nil { throw FfiError.Timeout } }
        app.openThread("p", from: model)
        try await waitUntil("closed") { app.places.count == 2 }
        isAt(places: .chat(Self.general), Self.list)
        XCTAssertEqual(messages(), [Sentences.inRoom(FfiError.Timeout)])
        a.onOpenChat(nil)
        _ = log.taken()
    }

    /// Words, a filter and a row are something the person does here: what was looked for from outside does not take the
    /// page.
    func testWhoeverGoesOnInTheListKeepsIt() async throws {
        let room = try await enterRoom()
        let (model, _) = try await enterList(from: room, "p")
        var request = RoomRequest(server: "a", rid: "elsewhere", path: nil)
        request.isUnderPage = true
        for (what, act) in [
            ("words", { model.type("plan") }), ("a filter", { model.choose(.following) }),
            (
                "a row",
                {
                    XCTAssertEqual(model.rows.map(\.id), ["p"])
                    self.app.openThread("p", from: model)
                }
            ),
        ] as [(String, @MainActor () -> Void)] {
            if what == "a row" {
                try await waitUntil("the search") { room.room.threadLists.count == 2 }
                let list = room.room.threadLists[1]
                try list.publish(list.next([Records.threadRow("p")]))
                try await waitUntil("its rows") { model.rows.count == 1 }
            }
            app.roomRequest = request
            act()
            XCTAssertNil(app.roomRequest, what)
        }
        isAt(places: .chat(Self.general), Self.list, .chat(Self.thread))
    }

    /// The list was closed and opened anew: a tap on the old one, which slides away, comes too late.
    func testATapOnAnOlderListOfTheRoomDoesNothing() async throws {
        let room = try await enterRoom()
        let (old, _) = try await enterList(from: room, "p")
        back()
        let (model, _) = try await enterList(from: room, "p")
        XCTAssertFalse(old === model)
        XCTAssertEqual(old.rows.map(\.id), ["p"])
        app.openThread("p", from: old)
        isAt(places: .chat(Self.general), Self.list)
        app.openThread("p", from: model)
        isAt(places: .chat(Self.general), Self.list, .chat(Self.thread))
    }

    // The bell

    func testTheBellOfTheRowAndOfThePageAreOneCall() async throws {
        let room = try await enterRoom()
        let (model, list) = try await enterList(from: room, "p")
        let gate = Gate()
        list.onFollow { _ in
            await gate.pass()
            throw FfiError.NotConnected
        }
        model.ring(.follow, of: "p")
        app.openThread("p", from: model)
        let thread = try await page(Self.thread, [first, second])
        XCTAssertEqual(thread.model.bell?.isBusy, true)
        thread.model.ring(.follow)
        try await waitUntil("called") { list.calls == ["follow p"] }
        XCTAssertFalse(thread.room.calls.contains("follow p"))
        back()
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        // On the page where it was asked for no room is named.
        let sentence = ChangeFailure.text(.follow(true), FfiError.NotConnected, send: .allowed)
        XCTAssertEqual(messages(), [sentence])
        model.ring(.follow, of: "p")
        back()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(messages(), [L10n.mobile_notice_in_room(room: Self.named, text: sentence)])
        try await waitUntil("let go of") { list.count("detach") == 1 }
        _ = log.taken()
    }

    // The button and what waits

    func testTheButtonOfTheRoom() async throws {
        let room = try await enterRoom()
        XCTAssertNotNil(room.model.threadsButton)
        XCTAssertNil(room.model.threadsButton?.mark)
        let thread = try await enterThread(from: room)
        XCTAssertNil(thread.model.threadsButton)
        app.openThreads(of: thread.model)
        isAt(Self.general, Self.thread)
        type("Walnuts", thread.composer)
        XCTAssertEqual(room.model.threadsButton?.mark, .draft)
        type("", thread.composer)
        XCTAssertNil(room.model.threadsButton?.mark)
        back()
        let now = room.room.snapshot()
        try room.room.publish(Records.changed(now, header: Records.header(threads: false)))
        try await waitUntil("no button") { room.model.threadsButton == nil }
        app.openThreads(of: room.model)
        isAt(Self.general)
    }

    func testATextLeftInAThreadIsFoundFromTheList() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room, "q", [])
        type("Walnuts", thread.composer)
        back()
        let (model, _) = try await enterList(from: room, "p", "q")
        XCTAssertEqual(model.rows.map(\.id), ["q", "p"])
        XCTAssertTrue(model.rows[0].waits == Texts.english.resolve(L10n.mobile_thread_unsent(text: "Walnuts")))
        XCTAssertEqual(model.rows[0].mark, .draft)
        // The page of the thread comes over the finger, whose end nobody tells.
        model.touch(true)
        app.openThread("q", from: model)
        let again = try await page(Chat(rid: "general", thread: "q"), [])
        XCTAssertTrue(again.composer.text == "Walnuts")
        type("Pecans", again.composer)
        XCTAssertTrue(model.rows[0].waits == Texts.english.resolve(L10n.mobile_thread_unsent(text: "Pecans")))
        type("", again.composer)
        back()
        XCTAssertEqual(model.rows.map(\.id), ["p", "q"])
        XCTAssertNil(model.rows[1].waits)
        XCTAssertNil(model.rows[1].mark)
    }

    /// iOS need not tell the end of a touch that the background has broken off.
    func testAFingerOnTheListAsTheAppGoesAwayDoesNotHoldIt() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        tap("Pecans", thread.composer)
        try await waitUntil("a row") { thread.room.snapshot().onItsWay.count == 1 }
        let own = try XCTUnwrap(thread.room.snapshot().onItsWay.first)
        back()
        let (model, _) = try await enterList(from: room, "q", "p")
        XCTAssertEqual(model.rows.map(\.id), ["q", "p"])
        model.touch(true)
        app.scene(.inactive)
        try await FakeLife.returns("the background") { [app] in await app!.scene(.background)?.value }
        app.scene(.active)
        try thread.room.settle(own, Self.failure)
        try await waitUntil("it stands first") { model.rows.map(\.id) == ["p", "q"] }
        XCTAssertEqual(model.rows[0].mark, .notSent)
        _ = (messages(), log.taken())
    }

    /// The newest first, from the disk, without an answer of the network.
    func testWhatWaitsAfterANewStart() async throws {
        let room = try await enterRoom()
        for (id, text) in [("p", "Pecans"), ("q", "Walnuts")] {
            let thread = try await enterThread(from: room, id)
            type(text, thread.composer)
            try await quietWindow(0.01)
            back()
        }
        type("Of the room", room.composer)
        try await pause()
        try await restart()
        try await ready()
        a.onOpened { $0.onThreadList { _ in throw FfiError.NotConnected } }
        let next = try await enterRoom()
        XCTAssertEqual(next.model.threadsButton?.mark, .draft)
        app.openThreads(of: next.model)
        let model = try XCTUnwrap(app.threads(of: "general"))
        model.draw(in: Records.setting())
        XCTAssertEqual(model.rows.map(\.id), ["q", "p"])
        try await waitUntil("failed") { model.footer.isFailure }
        XCTAssertEqual(model.rows.map(\.id), ["q", "p"])
        a.onOpened(nil)
        _ = log.taken()
    }

    /// A message goes before the draft that was typed after it, and leaves once it is sent.
    func testAMessageThatWaitsAndIsSentMeanwhile() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        tap("Pecans", thread.composer)
        try await waitUntil("a row") { thread.room.snapshot().onItsWay.count == 1 }
        let own = try XCTUnwrap(thread.room.snapshot().onItsWay.first)
        try thread.room.settle(own, Self.failure)
        try await waitUntil("failed") { thread.model.newest?.rows.last?.isFailed == true }
        type("Walnuts", thread.composer)
        app.goes(to: FoundElsewhere(message: "q", atMs: 40, thread: nil), from: Self.thread, of: "a")
        let (model, _) = try await enterList(from: room, "q", "p")
        XCTAssertEqual(model.rows.map(\.id), ["p", "q"])
        XCTAssertTrue(model.rows[0].waits == Texts.english.resolve(L10n.mobile_thread_unsent(text: "Pecans")))
        XCTAssertEqual(model.rows[0].mark, .notSent)
        _ = messages()
        app.openThread("p", from: model)
        let row = Records.message(own, body: RowRecords.plain("Pecans"), mine: true)
        let again = try await page(Self.thread, [first, second, row])
        XCTAssertTrue(model.rows[0].waits == Texts.english.resolve(L10n.mobile_thread_unsent(text: "Walnuts")))
        type("", again.composer)
        XCTAssertEqual(model.rows.map(\.id), ["q", "p"])
    }
}
