import RustketCore
import XCTest

@testable import RustketKit

/// What the page of a room that goes says of a message there, and what the core's word adds to it: the message is named
/// once, by whoever knows first that the room has ended. And the question before leaving, while the core says nothing.
@MainActor
final class CoreOutboxToldTests: CoreOutboxTestCase {
    private static let plain = L10n.mobile_room_closed_gone

    /// "Walnuts" as `own-1` on the open page, which failed or waits.
    private func openWith(_ delivery: Delivery) async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await open()
        tap("Walnuts", model.writing.composer)
        try await waitUntil("noted") { model.writing.composer.state != .taking }
        try room.settle("own-1", delivery)
        try await waitUntil("seen") { isMarked() }
        return (model, room)
    }

    private func isListed(_ on: Bool, _ revision: UInt64) async throws {
        a.set(on ? list(revision, "general", "random") : list(revision, "random"))
        try a.publish()
        try await waitUntil("listed") { (account.rooms.shown.row("general") != nil) == on }
    }

    private func isTold(_ text: LocalizedText, line: UInt = #line) async throws {
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), text, line: line)
    }

    private func isToldNoMore(line: UInt = #line) async throws {
        app.scene(.background)
        app.scene(.active)
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current, line: line)
    }

    private func isNothingKept() async throws {
        try await waitUntil("nothing is kept") { !account.hasTexts() && disk.names.isEmpty }
    }

    private func again() async throws {
        try await restart { try? FileManager.default.removeItem(at: files!.file("a.json")) }
        try await ready()
    }

    // A room that is out of the list

    /// The person has hidden it on another device: the core sends the message all the same.
    func testAHiddenRoomWhosePageIsOpen() async throws {
        let core = Core([message("own-1")])
        a.answerKept { try core.answer() }
        let (_, room) = try await openWith(.waiting(reason: .connection))
        try await isListed(false, 3)
        try await isTold(Self.plain)
        has("Walnuts")
        core.messages = []
        try room.settle("own-1")
        try number(1)
        try await isNothingKept()
        try await isToldNoMore()
    }

    /// The core tells of it, or whoever waits for the message.
    func testAHiddenRoomThatEndsLater() async throws {
        for isWaitedFor in [false, true] {
            let core = Core([message("own-1")])
            a.answerKept { try core.answer() }
            let (_, room) = try await openWith(isWaitedFor ? .waiting(reason: .connection) : Self.failure)
            try await isListed(false, 3)
            try await isTold(Self.plain)
            core.messages = [lost("own-1")]
            try await isTaken { try number(1) }
            if isWaitedFor {
                XCTAssertNil(app.messages.current, "its handle will tell")
                try room.end(.gone)
            }
            try await isTold(Self.left)
            try await isNothingKept()
            try await isToldNoMore()
            try await again()
        }
    }

    /// Nothing is known of the room yet.
    func testAPageThatIsStillOpening() async throws {
        let (core, gate) = (Core([message("m1")]), Gate())
        try await start(core)
        try await isTaken()
        a.onOpen { _ in await gate.pass() }
        app.open(.room(rid: "general"))
        try await isListed(false, 3)
        try await isTold(Self.plain)
        has("Walnuts")
        core.messages = [lost("m1")]
        try number(1)
        try await isTold(Self.left)
        gate.open()
        try await isToldNoMore()
    }

    /// The core has named it before the list came, and left it to the page.
    func testAnEndThatTheCoreKnowsAlready() async throws {
        let core = Core([message("own-1")])
        a.answerKept { try core.answer() }
        _ = try await openWith(Self.failure)
        core.messages = [lost("own-1")]
        try await isTaken { try number(1) }
        XCTAssertNil(app.messages.current)
        try await isListed(false, 3)
        try await isTold(Self.left)
        try await isNothingKept()
        try await isToldNoMore()
    }

    /// Its messages stay until the person is taken out of it.
    func testAnArchivedRoomThatEndsLater() async throws {
        let core = Core([message("own-1")])
        a.answerKept { try core.answer() }
        let (_, room) = try await openWith(Self.failure)
        room.set(Records.changed(room.snapshot(), header: Records.header(send: .archived)))
        try await isListed(false, 3)
        try await isTold(Self.plain)
        try await isToldNoMore()
        has("Walnuts")
        core.messages = [lost("own-1")]
        try number(1)
        try await isTold(Self.left)
        try await isNothingKept()
        try await isToldNoMore()
    }

    // A message that only the core has

    /// It waits, and its room ends before the core says anything of it.
    func testAMessageWithoutACopyGoesWithTheOpenPage() async throws {
        let core = Core([message("x")])
        a.answerKept { try core.answer() }
        try await isTaken { try number(1) }
        let (_, room) = try await open()
        try room.end(.gone)
        try await isTold(Self.left)
        core.messages = [lost("x")]
        try await isTaken { try number(2) }
        try await isToldNoMore()
    }

    /// Nobody would tell of it any more, and the core does not say it again by itself.
    func testAPageThatIsLeftBeforeTheEndOfAMessageWithoutACopy() async throws {
        let core = Core([])
        a.answerKept { try core.answer() }
        _ = try await open()
        core.messages = [lost("x")]
        try await isTaken { try number(1) }
        XCTAssertNil(app.messages.current, "its page will say it")
        leave()
        try await isTold(Self.left)
        try await isToldNoMore()
    }

    // A room that is back

    /// The core cannot say anything before that. A page has told it, or whoever waited for the message.
    func testWhatWasToldIsNotToldOfARoomThatIsBack() async throws {
        for (isLeft, endsAgain) in [(false, false), (true, false), (false, true)] {
            let core = Core(nil)
            prepares = { account in account.answerKept { try core.answer() } }
            try await restart()
            try await waitUntil("rests") { clock.waits.contains(CoreOutbox.pause) }
            let (_, room) = try await openWith(isLeft ? .waiting(reason: .connection) : Self.failure)
            if isLeft { leave() }
            try room.end(.gone)
            try await isTold(Self.left)
            try await isListed(false, 3)
            try await isListed(true, 4)
            has("Walnuts")
            if endsAgain {
                let (_, next) = try await open()
                try next.end(.gone)
                try await isTold(Self.plain)
            }
            core.messages = [lost("own-1")]
            try await isTaken { try number(1) }
            try await isNothingKept()
            try await isToldNoMore()
            _ = log.taken()
        }
    }

    /// The answers are forgotten with it, and the core names the message on.
    func testARemovalThatFailedTellsNothingAgain() async throws {
        let gate = Gate()
        try await start(Core([lost("m1")]), gate: gate)
        gate.open()
        try await isTold(Self.left)
        try await isListed(false, 3)
        try await isListed(true, 4)
        await account.removalBegins()
        try await isTaken { account.removalFailed() }
        try await isToldNoMore()
        try await isNothingKept()
    }

    // Before leaving

    /// `hasCopy`: a copy of a message, whose room is hidden. The core does not answer, or not in time, or with an error.
    private func startHidden(_ hasCopy: Bool, _ core: Core, _ gate: Gate) async throws {
        prepares = { account in
            account.answerKept {
                await gate.pass()
                return try core.answer()
            }
            account.set(Records.list(2, loaded: true))
        }
        let texts = KeptTexts(
            user: "alice", drafts: [:], messages: [.init(chat: Chat(rid: "general"), id: "m1", text: "Walnuts", at: 1)])
        try await restart { [texts] in
            let file = files!.file("a.json")
            if hasCopy {
                try texts.encoded()!.write(to: file)
            } else {
                try? FileManager.default.removeItem(at: file)
            }
        }
        try await waitUntil("read and asked") {
            a.askedForKept == 1 && account.lostTexts() != [.drafts, .messages]
        }
        try await isListed(false, 3)
    }

    /// A copy may be of what the core is about to send; nothing here and no answer warns nobody.
    func testLeavingBeforeTheCoreHasAnswered() async throws {
        for hasCopy in [true, false] {
            let (core, gate) = (Core([]), Gate())
            try await startHidden(hasCopy, core, gate)
            XCTAssertEqual(account.lostTexts(), hasCopy ? [.messages] : [])
            clock.advance(by: CoreOutbox.patience)
            try await quietWindow(0.05)
            XCTAssertEqual(account.lostTexts(), hasCopy ? [.messages] : [], "not in time")
            gate.open()
            try await isTaken()
            XCTAssertEqual(account.lostTexts(), [], "the core does not send it, and nobody could read it")
        }
    }

    /// It says that something may be there.
    func testLeavingWhileTheCoreCannotRead() async throws {
        for hasCopy in [true, false] {
            let (core, gate) = (Core(nil), Gate())
            gate.open()
            try await startHidden(hasCopy, core, gate)
            try await waitUntil("rests") { clock.waits.contains(CoreOutbox.pause) }
            XCTAssertEqual(account.lostTexts(), [.messages])
            core.messages = []
            try await isTaken { try number(1) }
            XCTAssertEqual(account.lostTexts(), [])
            _ = log.taken()
        }
    }

    /// Another error says nothing of what is there.
    func testLeavingAfterAnotherError() async throws {
        prepares = { account in account.answerKept { throw FfiError.Timeout } }
        try await restart()
        try await waitUntil("rests") { clock.waits.contains(CoreOutbox.pause) }
        XCTAssertEqual(account.lostTexts(), [])
        _ = log.taken()
    }
}
