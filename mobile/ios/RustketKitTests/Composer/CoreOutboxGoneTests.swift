import RustketCore
import XCTest

@testable import RustketKit

/// Messages that the core has and whose room is not there any more: they go nowhere, and nobody could find them here.
@MainActor
final class CoreOutboxGoneTests: CoreOutboxTestCase {
    /// The room goes from the list, which the core's own answer follows.
    private func roomGoes(_ core: Core, _ messages: [CoreMessage], after revision: UInt64) throws {
        core.messages = messages
        a.set(list(revision, "random"))
        try number(revision)
    }

    /// A start at which the core's first answer names "Walnuts" as lost.
    private func startWithLost(_ name: String?) async throws -> Core {
        let (core, gate) = (Core([lost("m1", name: name)]), Gate())
        try await start(core, gate: gate)
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        return core
    }

    /// A message of a room that was left, which failed: nobody waits for it.
    private func fail(_ text: String) async throws {
        let (model, room) = try await open()
        tap(text, model.writing.composer)
        try await waitUntil("noted") { model.writing.composer.state != .taking }
        try room.settle("own-1", Self.failure)
        try await waitUntil("failed") { isMarked() }
        leave()
    }

    /// A page has the room when the core names "Walnuts" as lost, which the page does not show. `then`: before that.
    private func openWithLost(then: (ComposerModel, FakeRoom) async throws -> Void = { _, _ in }) async throws
        -> FakeRoom
    {
        let core = Core([message("m1")])
        try await start(core)
        let (composer, room) = try await enter()
        try await isTaken()
        try await then(composer, room)
        core.messages = [lost("m1"), lost("own-1")]
        try await isTaken {
            app.scene(.background)
            app.scene(.active)
        }
        XCTAssertNil(app.messages.current)
        XCTAssertTrue(account.hasTexts())
        return room
    }

    private func isToldNoMore(line: UInt = #line) async throws {
        app.scene(.background)
        app.scene(.active)
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current, line: line)
    }

    /// However old the message is: without the core's word it would go unsaid with the list.
    func testTheEndOfTheRoomIsToldOnce() async throws {
        let core = Core([message("m1"), message("m2")])
        try await start(core, other: "Hazelnuts")
        try await isTaken()
        try await isTaken { try number(1) }
        XCTAssertNil(app.messages.current)
        try roomGoes(core, [lost("m1"), lost("m2")], after: 4)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), Self.left)
        try await waitUntil("nothing is kept") { !account.hasTexts() && disk.names.isEmpty }
        try await isToldNoMore()
    }

    /// The core never had the name.
    func testARoomWithoutAName() async throws {
        _ = try await startWithLost(nil)
        XCTAssertEqual(try said(), L10n.mobile_room_left_gone_unnamed)
        try await waitUntil("nothing is kept") { !account.hasTexts() && disk.names.isEmpty }
    }

    /// Out of the list alone says nothing: the person may have hidden the room.
    func testARoomThatIsOnlyOutOfTheList() async throws {
        for messages in [[], [message("own-1")]] {
            let core = Core(messages)
            a.answerKept { try core.answer() }
            try await fail("Walnuts")
            try await waitUntil("asked") { a.askedForKept == 2 }
            try roomGoes(core, messages, after: 3)
            try await isToldNoMore()
            has("Walnuts")
            try await restart { try FileManager.default.removeItem(at: files!.file("a.json")) }
            try await ready()
        }
    }

    /// A page says it, or whoever waits for a message of a room that was left.
    func testWhatWasToldIsNotToldAgain() async throws {
        for isLeft in [false, true] {
            let core = Core([lost("own-1")])
            a.answerKept { try core.answer() }
            let (model, room) = try await open()
            tap("Walnuts", model.writing.composer)
            try await waitUntil("noted") { model.writing.composer.state != .taking }
            if isLeft { leave() }
            XCTAssertEqual(a.askedForKept, 1, "somebody hears of it here")
            try room.end(.gone)
            try await waitUntil("nothing is kept") { a.askedForKept > 1 && !account.hasTexts() && disk.names.isEmpty }
            XCTAssertEqual(try said(), Self.left)
            try await isToldNoMore()
            try await restart()
            try await ready()
        }
    }

    /// The core names it before the page has heard of the end.
    func testAnOpenPageSaysItItself() async throws {
        let room = try await openWithLost()
        try room.end(.gone)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), Self.left)
        try await isToldNoMore()
        try await waitUntil("nothing is kept") { !account.hasTexts() && disk.names.isEmpty }
    }

    /// A message has failed on the open page. The list and the room both tell of the end, in either order. The list alone
    /// does not know that it is one: then the core's word names the message.
    func testAMessageThatGoesWithTheOpenPageIsNamed() async throws {
        for isListFirst in [true, false] {
            let core = Core([message("own-1")])
            a.answerKept { try core.answer() }
            let (model, room) = try await open()
            tap("Walnuts", model.writing.composer)
            try await waitUntil("noted") { model.writing.composer.state != .taking }
            try room.settle("own-1", Self.failure)
            try await waitUntil("failed") { isMarked() }
            core.messages = [lost("own-1")]
            a.set(list(3, "random"))
            if isListFirst {
                let answers = holdAnswers(core)
                try number(1)
                try await waitUntil("closed") { app.messages.current != nil }
                XCTAssertEqual(try said(), L10n.mobile_room_closed_gone)
                answers.open()
            } else {
                try room.end(.gone)
            }
            try await waitUntil("told") { app.messages.current != nil }
            XCTAssertEqual(try said(), Self.left)
            if isListFirst { try room.end(.gone) } else { try number(1) }
            try await waitUntil("nothing is kept") { !account.hasTexts() && disk.names.isEmpty }
            try await isToldNoMore()
            try await restart()
            try await ready()
        }
    }

    /// One that has arrived by the last timeline, which has not come here, does not go with the room; nor does any with
    /// one that is only archived.
    func testAPageThatTakesNoMessageWithIt() async throws {
        for isArchived in [true, false] {
            let (model, room) = try await open()
            tap("Walnuts", model.writing.composer)
            try await waitUntil("noted") { model.writing.composer.state != .taking }
            if isArchived {
                try room.settle("own-1", Self.failure)
                try await waitUntil("failed") { isMarked() }
                room.set(Records.changed(room.snapshot(), header: Records.header(send: .archived)))
            } else {
                room.set(Records.changed(room.snapshot(), rows: [Records.message("own-1", mine: true)]))
            }
            a.set(list(3, "random"))
            if isArchived { try a.publish() } else { try room.end(.gone) }
            try await waitUntil("told") { app.messages.current != nil }
            XCTAssertEqual(try said(), L10n.mobile_room_closed_gone)
            if isArchived {
                XCTAssertTrue(disk.holds("Walnuts"))
            } else {
                try await waitUntil("it is not kept") { !disk.holds("Walnuts") }
            }
            try await restart { try? FileManager.default.removeItem(at: files!.file("a.json")) }
            try await ready()
        }
    }

    /// Nobody would tell of it any more.
    func testAPageThatIsLeftBeforeItHearsOfTheEnd() async throws {
        _ = try await openWithLost()
        leave()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), Self.left)
        try await waitUntil("nothing is kept") { !account.hasTexts() && disk.names.isEmpty }
        try await isToldNoMore()
    }

    /// Another message is on its way when the room is left: whoever waits for that one tells of the end, for both.
    func testARoomThatWasLeftSaysItForAll() async throws {
        let room = try await openWithLost { composer, room in
            tap("Pecans", composer)
            try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
            leave()
        }
        detached(room, 0)
        try room.end(.gone)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), Self.left)
        try await isToldNoMore()
        try await waitUntil("nothing is kept") { !account.hasTexts() && disk.names.isEmpty }
    }

    /// The person was let in again, and the room ends a second time.
    func testARoomThatCameBackIsToldAgain() async throws {
        let core = try await startWithLost("Lounge")
        XCTAssertEqual(try said(), Self.left)
        for (revision, isBack) in [(UInt64(3), false), (4, true)] {
            a.set(isBack ? list(revision, "general", "random") : list(revision, "random"))
            try a.publish()
            try await waitUntil("listed") { (account.rooms.shown.row("general") != nil) == isBack }
        }
        core.messages = [lost("own-1")]
        try await fail("Hazelnuts")
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), Self.left)
    }

    // Without an app

    /// Composers over a store, which have told once that "general" is gone. `loses`: another message goes with it.
    private func toldOnce(
        isListed: Bool = true
    ) async throws -> (composers: Composers, told: () -> Int, loses: (String) throws -> Void) {
        let (store, number) = try await store()
        let composers = Composers(clock: clock.model, store: store, log: { _ in })
        var told = 0
        composers.onRoomGone = { _ in told += 1 }
        if isListed { composers.take(list(1, "random")) }
        store.coreHas([lost("m1")], of: [number])
        XCTAssertEqual(told, 1)
        let loses = { [self] (id: String) in
            let number = try XCTUnwrap(
                store.took(Chat(rid: "general"), Written(text: "Pecans", quotes: []), rest: .none))
            store.noted(number, id, isWatched: false)
            store.coreHas([lost(id)], of: [number])
            XCTAssertNil(store.number(Chat(rid: "general"), id: id))
        }
        try loses("m2")
        XCTAssertEqual(told, 1)
        return (composers, { told }, loses)
    }

    /// Whoever is here then has not heard of it.
    func testANewSessionIsToldAnew() async throws {
        for isSignOut in [false, true] {
            let (composers, told, loses) = try await toldOnce()
            if isSignOut { composers.signedOut() } else { composers.sessionEnded() }
            composers.entered()
            composers.signedIn("alice")
            await composers.idle()
            try loses("m3")
            XCTAssertEqual(told(), 2)
            composers.close()
            await composers.idle()
        }
    }

    /// A search shows it before the whole list does, or it is in the first list of all.
    func testARoomThatCameBackByAnotherListIsToldAgain() async throws {
        for isSearch in [true, false] {
            let (composers, told, loses) = try await toldOnce(isListed: isSearch)
            if isSearch {
                composers.take(
                    RoomListSnapshot(revision: 2, filter: "gen", loaded: true, sections: list(2, "general").sections))
            }
            composers.take(list(3, "general", "random"))
            composers.take(list(4, "random"))
            try loses("m3")
            XCTAssertEqual(told(), 2)
            composers.close()
            await composers.idle()
        }
    }

    /// Its handle is told of the end, and tells what became of the message.
    func testAMessageThatIsWatchedStays() async throws {
        let (store, number) = try await store()
        var told = 0
        store.wentWithRoom = { _ in told += 1 }
        let other = try XCTUnwrap(store.took(Chat(rid: "general"), Written(text: "Hazelnuts", quotes: []), rest: .none))
        store.noted(other, "m2", isWatched: true)
        store.coreHas([lost("m2"), lost("m1")], of: [number, other])
        XCTAssertNil(store.number(Chat(rid: "general"), id: "m1"))
        XCTAssertEqual(store.number(Chat(rid: "general"), id: "m2"), other)
        XCTAssertEqual(told, 1)
        store.unwatched(Chat(rid: "general"))
        store.coreHas([lost("m2")], of: [other])
        XCTAssertNil(store.number(Chat(rid: "general"), id: "m2"))
        XCTAssertEqual(told, 2)
        await store.idle()
    }
}
