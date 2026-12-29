import RustketCore
import XCTest

@testable import RustketKit

/// Rooms that are left while something of them is on its way, in a whole app over fakes.
@MainActor
final class LeftRoomsTests: WritingAppTestCase {
    func testARoomKeepsItsHandleUntilItsMessageHasSettled() async throws {
        let ends: [(Delivery, Bool, LocalizedText?)] = [
            (.sent, false, nil),
            (Self.failure, false, L10n.mobile_room_left_not_sent(room: "general (Server a)")),
            (Self.failure, true, L10n.mobile_room_left_maybe_sent(room: "general (Server a)")),
        ]
        for (number, (end, isMaybe, message)) in ends.enumerated() {
            let (model, room) = try await open()
            let gate = hold(room)
            model.writing.composer.send("hello", base: model.writing.composer.version)
            leave()
            XCTAssertNil(app.room("general"))
            detached(room, 0)
            gate.open()
            try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
            try await quietWindow(0.05)
            detached(room, 0)
            XCTAssertEqual(time.ended.count, number)
            try room.settle("own-\(number + 1)", end, maybeSent: isMaybe)
            try await waitUntil("let go of") { room.count("detach") == 1 }
            XCTAssertEqual(time.ended.count, number + 1)
            XCTAssertEqual(try message.map { _ in try said() }, message)
            XCTAssertNil(app.messages.current)
            XCTAssertTrue(room.texts == ["hello"])
        }
        // One without anything on its way is let go of at once.
        let (_, room) = try await open(failed("old"))
        leave()
        detached(room)
        XCTAssertNil(app.messages.current)
    }

    func testARefusalInALeftRoomKeepsTheTextAndIsToldOnce() async throws {
        let ends: [(FfiError, LocalizedText)] = [
            (.MessageTooLong(max: 3), L10n.mobile_room_left_not_sent(room: "general (Server a)")),
            (.Internal(reason: "x"), L10n.mobile_room_left_maybe_sent(room: "general (Server a)")),
        ]
        for (error, message) in ends {
            let (model, room) = try await open()
            let gate = hold(room, error)
            let composer = model.writing.composer
            composer.typed("hello", base: composer.version)
            composer.send("hello", base: composer.version)
            leave()
            gate.open()
            try await waitUntil("told") { app.messages.current != nil }
            XCTAssertEqual(try said(), message)
            detached(room)
            let again = try await open()
            XCTAssertTrue(again.model.writing.composer === composer)
            XCTAssertTrue(composer.text == "hello")
            composer.typed("", base: composer.version)
            leave()
        }
        XCTAssertEqual(log.lines, ["message not taken: messageTooLong", "message not taken: internal"])
    }

    /// Before the call, too: with a handle that is gone it would come back.
    func testSendAndAtOnceBack() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        leave()
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try room.settle("own-1")
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
        XCTAssertTrue(model.writing.composer.text == "")
    }

    // What the core sends by itself

    private func waiting(_ id: String, _ reason: WaitReason = .connection) -> MessageRow {
        Records.message(id, body: RowRecords.plain("words"), mine: true, delivery: .waiting(reason: reason))
    }

    /// The list says it of the room, and nothing else does; its text is kept until the server has it, for hours.
    func testAMessageThatWaitsIsNotToldOfAndItsRoomIsKept() async throws {
        let (model, room) = try await open(waiting("a"))
        XCTAssertEqual(model.writing.composer.state, .ready)
        leave()
        clock.advance(by: OutLine.longest * 100)
        try await quietWindow(0.1)
        detached(room, 0)
        XCTAssertFalse(time.isRunning, "the system's time is not for hours")
        // The core tries it, in vain and then not.
        try room.settle("a", .sending)
        try room.settle("a", .waiting(reason: .nextTry))
        try await quietWindow(0.1)
        detached(room, 0)
        XCTAssertNil(app.messages.current)
        try room.settle("a", .sending)
        try room.settle("a")
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
    }

    func testAMessageThatWaitedAndIsRefusedInALeftRoomIsTold() async throws {
        let (_, room) = try await open(waiting("a"))
        leave()
        try room.settle("a", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
        detached(room)
    }

    /// On its way when the room is left, and the network goes.
    func testAMessageThatComesToWaitInALeftRoom() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        try room.settle("own-1", .waiting(reason: .connection))
        try await quietWindow(0.1)
        clock.advance(by: OutLine.longest * 2)
        try await quietWindow(0.1)
        detached(room, 0)
        XCTAssertNil(app.messages.current)
        XCTAssertFalse(time.isRunning)
        try room.settle("own-1")
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
    }

    // A text that comes back beside one that waits

    /// Not with the other one, hours later.
    func testATextThatCameBackIsToldOfWhileAnotherOneWaits() async throws {
        let ends: [(FfiError, LocalizedText)] = [
            (.MessageTooLong(max: 3), L10n.mobile_room_left_not_sent(room: "general (Server a)")),
            (.Internal(reason: "x"), L10n.mobile_room_left_maybe_sent(room: "general (Server a)")),
        ]
        for (error, message) in ends {
            for isRefused in [false, true] {
                let (model, room) = try await open(waiting("a"))
                let gate = hold(room, error)
                let composer = model.writing.composer
                composer.typed("hello", base: composer.version)
                composer.send("hello", base: composer.version)
                leave()
                try await quietWindow(0.05)
                XCTAssertNil(app.messages.current)
                gate.open()
                try await waitUntil("told") { app.messages.current != nil }
                XCTAssertEqual(try said(), message)
                XCTAssertTrue(composer.text == "hello")
                clock.advance(by: OutLine.longest * 2)
                try await quietWindow(0.05)
                detached(room, 0)
                XCTAssertNil(app.messages.current, "told twice")
                // What waited is another matter.
                try room.settle("a", isRefused ? Self.failure : .sent)
                try await waitUntil("let go of") { room.count("detach") == 1 }
                XCTAssertEqual(
                    app.messages.current?.text,
                    isRefused ? L10n.mobile_room_left_not_sent(room: "general (Server a)") : nil)
                app.messages.current.map { app.messages.close($0.id) }
                composer.typed("", base: composer.version)
            }
        }
        _ = log.taken()
    }

    func testAMessageThatLoadedIsToldOfWhileAnotherOneWaits() async throws {
        let (model, room) = try await open()
        let other = Records.message(
            "a", at: 5000, body: RowRecords.plain("words"), mine: true, delivery: .waiting(reason: .connection))
        try room.publish(Records.timeline([other], more: true, version: 900, from: 1000))
        room.onOlder([], at: Gate())
        let composer = model.writing.composer
        composer.restore(Written(text: "hello", quotes: [Quote(id: "0", atMs: 0, words: nil)]))
        composer.send("hello", base: composer.version, seen: ["0"])
        XCTAssertEqual(composer.state, .loading)
        leave()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
        detached(room, 0)
        XCTAssertEqual(room.count("send"), 0)
        try room.settle("a")
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
    }

    /// Two handles, and the same message waits in both.
    func testATextThatCameBackIsToldOfOnceForTwoHandles() async throws {
        let (model, old) = try await open(waiting("a"))
        let gate = hold(old, .MessageTooLong(max: 3))
        model.writing.composer.send("hello", base: 0)
        leave()
        let (_, new) = try await open(waiting("a"))
        leave()
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
        detached(new, 0)
        for room in [old, new] { try room.settle("a") }
        try await waitUntil("let go of") { old.count("detach") == 1 && new.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
        _ = log.taken()
    }

    /// Something of the other handle is in the line still, and may come to nothing as well.
    func testATextThatCameBackWaitsForTheLineOfTheRoom() async throws {
        let (model, old) = try await open(waiting("a"), failed("x"))
        let gate = hold(old, .MessageTooLong(max: 3))
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("called") { old.count("send") == 1 }
        leave()
        let (again, new) = try await open(waiting("a"), failed("x"))
        again.writing.retry("x")
        leave()
        gate.open()
        try await waitUntil("the retry") { new.count("retry x") == 1 }
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
        try new.settle("x")
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
        detached(new, 0)
        for room in [old, new] { try room.settle("a") }
        try await waitUntil("let go of") { old.count("detach") == 1 && new.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
        _ = log.taken()
    }

    /// Hours without a network, and the room is looked at again and again.
    func testOneHandleIsKeptHoweverOftenARoomIsOpened() async throws {
        var rooms: [FakeRoom] = []
        for _ in 0..<4 {
            let (_, room) = try await open(waiting("a"))
            rooms.append(room)
            leave()
        }
        try await waitUntil("the others are let go of") { rooms.dropLast().allSatisfy { $0.count("detach") == 1 } }
        detached(rooms[3], 0)
        try rooms[3].settle("a", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
        XCTAssertEqual(rooms.map { $0.count("detach") }, [1, 1, 1, 1])
    }

    func testARoomThatEndsTakesWhatWaitedThereWithIt() async throws {
        let (_, room) = try await open(waiting("a"))
        leave()
        try room.end(.gone)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_gone(room: "general (Server a)"))
        detached(room)
    }

    func testRetriesThatWaitGoOnInALeftRoom() async throws {
        let (model, room) = try await open(failed("a"), failed("b"))
        model.writing.retry("a")
        model.writing.retry("b")
        leave()
        try await waitUntil("the first") { room.snapshot().onItsWay == ["a"] }
        try room.settle("a", Self.failure)
        try await waitUntil("the second") { room.snapshot().onItsWay == ["b"] }
        detached(room, 0)
        XCTAssertNil(app.messages.current)
        try room.settle("b")
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
        detached(room)
    }

    func testARoomThatIsOpenAgainSaysItItself() async throws {
        let (model, old) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { old.snapshot().onItsWay.count == 1 }
        leave()
        let now = old.snapshot()
        let (again, new) = try await open(try XCTUnwrap(now.rows.last), version: now.version)
        XCTAssertEqual(again.writing.composer.state, .waiting)
        XCTAssertEqual(new.calls, [])
        try old.settle("own-1", Self.failure)
        try await waitUntil("let go of") { old.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
        detached(new, 0)
    }

    /// Both handles wait for the same row.
    func testARoomThatIsLeftTwiceIsToldOnce() async throws {
        let (model, old) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { old.snapshot().onItsWay.count == 1 }
        leave()
        let now = old.snapshot()
        let (_, new) = try await open(try XCTUnwrap(now.rows.last), version: now.version)
        leave()
        new.set(Records.changed(now, rows: [Records.message("own-1", mine: true, delivery: Self.failure)]))
        try old.settle("own-1", Self.failure)
        try await waitUntil("let go of") { old.count("detach") == 1 && new.count("detach") == 1 }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
    }

    func testItIsNotWaitedForWithoutAnEnd() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        clock.advance(by: OutLine.longest - .seconds(1))
        try await quietWindow(0.1)
        detached(room, 0)
        clock.advance(by: .seconds(1))
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(try said(), L10n.mobile_room_left_maybe_sent(room: "general (Server a)"))
        XCTAssertFalse(time.isRunning)
    }

    func testAnotherWorkspaceLeavesTheRoomToo() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        app.select("b")
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        detached(room, 0)
        try room.settle("own-1", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
        detached(room)
    }

    /// The list alone does not say that the message goes with the room; whoever waits for it does.
    func testARoomThatIsGoneIsNotSaidToBeOpenedAgain() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        a.set(list(3, "random"))
        try a.publish()
        try await waitUntil("back at the list") { app.places.isEmpty }
        XCTAssertEqual(try said(), L10n.mobile_room_closed_gone)
        try room.end(.gone)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(try said(), L10n.mobile_room_left_gone(room: "general (Server a)"))
    }

    // The time

    /// at its call when the time is over.
    func testAtItsCallNobodyKnows() async throws {
        let (model, room) = try await open()
        let gate = Gate()
        room.onSend { _ in await gate.pass() }
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("called") { room.count("send") == 1 }
        leave()
        clock.advance(by: OutLine.longest)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(try said(), L10n.mobile_room_left_maybe_sent(room: "general (Server a)"))
        gate.open()
        try await waitUntil("ended") { model.writing.composer.state != .taking }
    }

    /// The time had gone by on the page.
    func testLeftAfterTheTimeWasOver() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        clock.advance(by: OutLine.longest + .seconds(1))
        try await waitUntil("over") { !time.isRunning }
        leave()
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("detach"), 0)
        clock.advance(by: OutLine.longest)
        try await waitUntil("let go of") { room.count("detach") == 1 }
    }

    /// At most `longest` after the last start.
    func testTheTimeBeginsWithEachStart() async throws {
        let (model, room) = try await open(failed("x"), failed("y"))
        model.writing.retry("x")
        model.writing.retry("y")
        try await waitUntil("the first") { room.snapshot().onItsWay == ["x"] }
        leave()
        clock.advance(by: OutLine.longest - .seconds(10))
        try room.settle("x")
        try await waitUntil("the second") { room.snapshot().onItsWay == ["y"] }
        try await quietWindow(0.05)
        clock.advance(by: OutLine.longest - .seconds(10))
        try await quietWindow(0.1)
        XCTAssertEqual(room.count("detach"), 0)
        try room.settle("y")
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
    }

    /// The time is over, and the end has not come to the line yet.
    func testToldOnceWhenTheEndComesWithTheTime() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        room.set(Records.changed(room.snapshot(), rows: [failed("own-1")]))
        clock.advance(by: OutLine.longest)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        let first = try XCTUnwrap(app.messages.current)
        app.messages.close(first.id)
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(room.count("detach"), 1)
    }

    /// the first of two left handles had a refused text.
    func testARoomThatIsLeftTwiceTellsOfTheFirstToo() async throws {
        let (model, room) = try await open(failed("x"))
        let gate = Gate()
        room.onSend { _ in
            await gate.pass()
            throw FfiError.MessageTooLong(max: 1)
        }
        let composer = model.writing.composer
        composer.typed("hello", base: 0)
        composer.send("hello", base: composer.version)
        try await waitUntil("called") { room.count("send") == 1 }
        leave()
        let (again, second) = try await open(failed("x"))
        again.writing.retry("x")
        leave()
        gate.open()
        try await waitUntil("the first") { room.count("detach") == 1 }
        try await waitUntil("the retry") { second.count("retry x") == 1 }
        try second.settle("x")
        try await waitUntil("the second") { second.count("detach") == 1 }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
    }

    /// The clock ran on while the app was asleep, and the core did not.
    func testAfterThePocketAMessageGetsItsTimeAnew() async throws {
        for isSettled in [true, false] {
            let (model, room) = try await open()
            model.writing.composer.send("hello", base: model.writing.composer.version)
            try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
            leave()
            app.scene(.background)
            clock.advance(by: .seconds(600))
            try await waitUntil("over") { !time.isRunning }
            app.scene(.active)
            try await quietWindow(0.1)
            detached(room, 0)
            XCTAssertNil(app.messages.current)
            if isSettled { try room.settle("own-1") } else { clock.advance(by: OutLine.longest) }
            try await waitUntil("let go of") { room.count("detach") == 1 }
            if isSettled {
                XCTAssertNil(app.messages.current)
            } else {
                XCTAssertEqual(try said(), L10n.mobile_room_left_maybe_sent(room: "general (Server a)"))
            }
        }
    }

    /// Its turn never came: nothing goes out hours after its tap, and the text is not lost without a word.
    func testAfterThePocketATextThatWaitedComesBack() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        composer.typed("hello", base: 0)
        composer.send("hello", base: composer.version)
        room.set(Records.changed(room.snapshot(), rows: [sending("other")]))
        try await quietWindow(0.1)
        leave()
        app.scene(.background)
        clock.advance(by: .seconds(3 * 3600))
        app.scene(.active)
        try room.settle("other")
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(room.count("send"), 0)
        XCTAssertTrue(composer.text == "hello")
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
    }

    // An end that says nothing, a page that is not there yet

    /// The call ended without a word, but its row is there, and fails afterwards.
    func testARowThatTheCallDidNotNameIsWaitedForToo() async throws {
        let (model, room) = try await open()
        let gate = Gate()
        let row = sending("own-1", "hello")
        room.onSend { [weak room] _ in
            await gate.pass()
            guard let room else { return }
            try room.publish(Records.changed(room.snapshot(), rows: [row]))
            throw FfiError.Internal(reason: "x")
        }
        model.writing.composer.send("hello", base: 0)
        leave()
        gate.open()
        try await waitUntil("ended") { model.writing.composer.state != .taking }
        XCTAssertTrue(model.writing.composer.text.isEmpty, "the row has it")
        try await quietWindow(0.05)
        detached(room, 0)
        try room.settle("own-1", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
        detached(room)
        XCTAssertEqual(log.taken(), ["message not taken: internal"])
    }

    /// A page that has no room yet shows no failed row.
    func testAFailureWhileThePageOpensAgainIsTold() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        let gate = Gate()
        a.onOpen { _ in await gate.pass() }
        app.open(.room(rid: "general"))
        try room.settle("own-1", Self.failure)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_room_left_not_sent(room: "general (Server a)"))
        leave()
        gate.open()
    }

    // The room ends after it was left

    private static let gone = L10n.mobile_room_left_gone(room: "general (Server a)")

    func testARoomThatEndsWithAMessageOnItsWay() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        a.set(list(3, "random"))
        try a.publish()
        try await quietWindow(0.05)
        try room.end(.gone)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(try said(), Self.gone)
        XCTAssertFalse(time.isRunning)
    }

    func testARoomThatEndsWithARetryThatWaits() async throws {
        let (model, room) = try await open(failed("x"), failed("y"))
        model.writing.retry("x")
        model.writing.retry("y")
        try await waitUntil("the first") { room.snapshot().onItsWay == ["x"] }
        leave()
        // That one has arrived, but nobody has heard of it yet.
        room.set(Records.changed(room.snapshot(), rows: [failed("y")]))
        try room.end(.gone)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(try said(), Self.gone)
        try await quietWindow(0.1)
        XCTAssertEqual(room.count("retry y"), 0)
    }

    func testARoomThatEndsWithATextAtItsCall() async throws {
        let (model, room) = try await open()
        let gate = hold(room, .UnknownRoom)
        let composer = model.writing.composer
        composer.typed("hello", base: 0)
        composer.send("hello", base: composer.version)
        leave()
        try room.end(.gone)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertEqual(try said(), Self.gone)
        gate.open()
        try await waitUntil("back") { composer.state != .taking }
        XCTAssertTrue(composer.text == "hello")
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(log.taken(), ["message not taken: unknownRoom"])
    }

    /// What it published last counts, also when that has not come here.
    func testARoomThatEndsWithNothingLostSaysNothing() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        room.set(Records.changed(room.snapshot(), rows: [Records.message("own-1", mine: true)]))
        try room.end(.gone)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
    }

    func testARoomThatEndsWithTheSessionSaysNothing() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        leave()
        try room.end(.signedOut)
        try await waitUntil("let go of") { room.count("detach") == 1 }
        XCTAssertNil(app.messages.current)
    }

    func testARoomThatWasLeftTwiceAndEndsIsToldOnce() async throws {
        let (model, old) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { old.snapshot().onItsWay.count == 1 }
        leave()
        let now = old.snapshot()
        let (_, new) = try await open(try XCTUnwrap(now.rows.last), version: now.version)
        leave()
        for room in [old, new] { try room.end(.gone) }
        try await waitUntil("let go of") { old.count("detach") == 1 && new.count("detach") == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual(try said(), Self.gone)
    }

    /// Whichever handle hears of it first.
    func testARoomThatIsOpenAgainAndEndsSaysItItself() async throws {
        for isOldFirst in [true, false] {
            let (model, old) = try await open()
            model.writing.composer.send("hello", base: model.writing.composer.version)
            try await waitUntil("a row") { old.snapshot().onItsWay.count == 1 }
            leave()
            let now = old.snapshot()
            let (_, new) = try await open(try XCTUnwrap(now.rows.last), version: now.version)
            for room in isOldFirst ? [old, new] : [new, old] {
                try room.end(.gone)
                try await waitUntil("let go of") { room.count("detach") == 1 }
            }
            try await waitUntil("told") { app.messages.current != nil }
            XCTAssertEqual(try said(), Self.gone)
            try await quietWindow(0.05)
            XCTAssertNil(app.messages.current)
        }
    }

    // At once

    /// One room is left and one is open, each with a message at its call.
    private func twoWait() async throws -> (rooms: [FakeRoom], composers: [ComposerModel], gates: [Gate]) {
        let (model, room) = try await open()
        let gate = hold(room)
        model.writing.composer.send("hello", base: 0)
        leave()
        app.open(.room(rid: "random"))
        let other = try XCTUnwrap(app.room("random"))
        try await waitUntil("open") { other.phase == .open }
        let second = try XCTUnwrap(a.opened.last)
        let next = hold(second)
        other.writing.composer.typed("draft", base: 0)
        other.writing.composer.send("draft", base: other.writing.composer.version)
        try await waitUntil("called") { room.count("send") == 1 && second.count("send") == 1 }
        return ([room, second], [model.writing.composer, other.writing.composer], [gate, next])
    }

    private func nothingStays(_ composers: [ComposerModel], _ rooms: [FakeRoom], line: UInt = #line) async throws {
        try await quietWindow(0.1)
        for composer in composers {
            XCTAssertTrue(composer.text == "", line: line)
            XCTAssertNil(composer.error, line: line)
        }
        for room in rooms { detached(room, line: line) }
        XCTAssertNil(app.messages.current, line: line)
        XCTAssertFalse(time.isRunning, line: line)
        XCTAssertEqual(log.lines, [], line: line)
    }

    func testASignOutLetsGoAtOnce() async throws {
        let (rooms, composers, gates) = try await twoWait()
        let answer = Gate()
        a.onLogout { [a] in
            await answer.pass()
            a?.move(to: .signedOut(reason: nil))
        }
        let account = try XCTUnwrap(app.selectedAccount)
        let end = FakeLife.Outcome { await account.signOut() }
        try await waitUntil("asked") { a.calls.last == "logout" }
        detached(rooms[0])
        XCTAssertTrue(composers.map(\.text) == ["", ""])
        answer.open()
        try await waitUntil("signed out") { end.value != nil }
        for gate in gates { gate.open() }
        try await nothingStays(composers, rooms)
    }

    func testASessionThatTheServerEndedLetsGoAtOnce() async throws {
        let (rooms, composers, gates) = try await twoWait()
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { app.places.isEmpty }
        for gate in gates { gate.open() }
        try await nothingStays(composers, rooms)
    }

    func testARemovalLetsGoAtOnceButNotOneThatFails() async throws {
        let (rooms, composers, gates) = try await twoWait()
        func remove() async throws {
            app.leave.ask(.remove, serverId: "a")
            try await waitUntil("the question") { app.leave.ask?.step == .confirm }
            app.leave.confirmed()
            try await waitUntil("asked") { app.removing.isEmpty && app.leave.ask == nil }
        }
        core.onRemove { throw FfiError.Timeout }
        try await remove()
        XCTAssertEqual(app.accounts.count, 2)
        app.messages.current.map { app.messages.close($0.id) }
        XCTAssertEqual(log.taken().count, 1)
        detached(rooms[0], 0)
        core.onRemove {}
        try await remove()
        try await waitUntil("removed") { app.accounts.count == 1 }
        for gate in gates { gate.open() }
        try await nothingStays(composers, rooms)
    }

    func testTheEndOfTheAppLetsGoAtOnce() async throws {
        let (rooms, composers, gates) = try await twoWait()
        let end = FakeLife.Outcome { await self.app.close() }
        try await waitUntil("let go of") { rooms.allSatisfy { $0.count("detach") == 1 } }
        XCTAssertNil(end.value, "the calls are waited for")
        for gate in gates { gate.open() }
        try await waitUntil("closed") { end.value != nil }
        try await nothingStays(composers, rooms)
    }
}
