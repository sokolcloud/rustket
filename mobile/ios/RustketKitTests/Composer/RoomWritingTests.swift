import RustketCore
import XCTest

@testable import RustketKit

/// A room's page and its writing, in a whole app over fakes.
@MainActor
final class RoomWritingTests: WritingAppTestCase {
    /// another user in the same workspace.
    func testTheTextsOfAnotherUserGo() async throws {
        let (model, _) = try await open()
        let composer = model.writing.composer
        composer.typed("for my eyes", base: 0)
        a.set(Records.state(3, id: a.id, phase: .signedIn, connection: .online, user: "bob"))
        try a.publish()
        try await waitUntil("gone") { composer.text.isEmpty }
        a.set(list(4, "general", "random"))
        try a.publish()
        try await quietWindow(0.05)
        let (again, _) = try await open()
        XCTAssertTrue(again.writing.composer.text.isEmpty)
    }

    /// a text waits for its turn while its room ends.
    func testARoomThatEndsGivesAWaitingTextBack() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        composer.typed("hello", base: 0)
        composer.send("hello", base: composer.version)
        room.set(Records.changed(room.snapshot(), rows: [sending("other")]))
        try await quietWindow(0.1)
        XCTAssertEqual(composer.state, .taking)
        XCTAssertEqual(room.count("send"), 0)
        try room.end(.gone)
        try await waitUntil("back") { composer.state != .taking }
        XCTAssertTrue(composer.text == "hello")
        XCTAssertEqual(composer.error, L10n.mobile_room_closed_gone)
    }

    /// what failed while nobody looked is said when the room is in front again.
    func testAFailureIsSaidOnceTheRoomIsInFrontAgain() async throws {
        let (model, room) = try await open()
        model.writing.composer.send("hello", base: 0)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        app.scene(.inactive)
        let before = model.writing.said?.id
        try room.settle("own-1", Self.failure)
        try await quietWindow(0.1)
        XCTAssertEqual(model.writing.said?.id, before)
        app.scene(.active)
        try await waitUntil("said") { model.writing.said?.id != before }
    }

    // The ring of a retry

    /// Between the ring and what the rows say then its buttons are not there again, not for a moment.
    func testTheRingStaysUntilTheRowsShowWhatBecameOfTheRetry() async throws {
        let (model, room) = try await open(failed("old"))
        model.draw(in: Records.setting())
        func isFailed() -> Bool {
            guard case .message(let row)? = model.view.item(TimelineLines.id(ofMessage: "old")) else { return false }
            return row.face(startsGroup: true).failed != nil
        }
        func hasButtons() -> Bool { isFailed() && !model.writing.isRetrying("old") }
        try await waitUntil("the row") { hasButtons() }
        let gate = Gate()
        room.onRetry { _ in await gate.pass() }
        model.writing.retry("old")
        XCTAssertFalse(hasButtons())
        gate.open()
        var looks = 0
        try await waitUntil("it is on its way") {
            looks += hasButtons() ? 1 : 0
            return !isFailed()
        }
        XCTAssertEqual(looks, 0, "the buttons are back before it")
        // It fails again, also before anybody has drawn that it was on its way.
        try room.settle("old", Self.failure)
        try await waitUntil("the buttons") { hasButtons() }
        model.writing.retry("old")
        try await waitUntil("tried") { room.snapshot().onItsWay == ["old"] }
        try room.settle("old", Self.failure)
        try await waitUntil("the buttons again") { hasButtons() }
        // A retry that was not taken ends without another timeline.
        room.onRetry { _ in throw FfiError.NotConnected }
        model.writing.retry("old")
        XCTAssertFalse(hasButtons())
        try await waitUntil("refused") { hasButtons() }
        XCTAssertEqual(try said(), SendFailure.text(FfiError.NotConnected, send: .allowed, isGone: false))
        XCTAssertEqual(log.taken(), ["retry refused: notConnected"])
    }

    // The question before readable text

    private static let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))

    private func become(_ header: RoomHeader, _ room: FakeRoom) throws {
        try room.publish(Records.changed(room.snapshot(), header: header))
    }

    /// Open, with a failed row and a text in the field, when its encryption is switched off.
    private func asked() async throws -> (writing: RoomWriting, room: FakeRoom) {
        let (model, room) = try await open(failed("old"))
        model.writing.composer.typed("half a thought", base: 0)
        try become(Self.asks, room)
        try await quietWindow(0.05)
        return (model.writing, room)
    }

    func testTheYesSendsNothingAndTheTextStays() async throws {
        let (writing, room) = try await asked()
        let composer = writing.composer
        composer.send("half a thought", base: composer.version)
        writing.retry("old")
        XCTAssertFalse(writing.isRetrying("old"))
        try await quietWindow(0.05)
        XCTAssertTrue(composer.text == "half a thought")
        XCTAssertNil(composer.error)
        let gate = Gate()
        room.onAgree { await gate.pass() }
        for _ in 0..<3 { writing.agree(.roomOff) }
        XCTAssertTrue(writing.isAgreeing)
        try await waitUntil("asked") { room.count("agree") == 1 }
        composer.send("half a thought", base: composer.version)
        XCTAssertTrue(composer.text == "half a thought", "no answer yet")
        gate.open()
        try await waitUntil("agreed") { !writing.isAgreeing }
        XCTAssertEqual(room.count("agree"), 1)
        XCTAssertEqual(ComposerLine.of(room.snapshot().header), .field)
        // One that comes late asks nothing.
        writing.agree(.roomOff)
        try await waitUntil("answered") { !writing.isAgreeing }
        XCTAssertEqual(room.count("agree"), 1)
        XCTAssertTrue(composer.text == "half a thought")
        XCTAssertEqual([room.count("send"), room.count("retry old")], [0, 0])
        XCTAssertNil(app.messages.current)
        composer.send("half a thought", base: composer.version)
        try await waitUntil("sent") { composer.sent == 1 }
        try room.settle("own-1")
    }

    func testAYesThatIsRefusedIsTold() async throws {
        let ends: [(FfiError, LocalizedText, String)] = [
            (.Refused(refusal: .encryptionChanged), L10n.mobile_refusal_encryption_changed, "refused"),
            (.Server(reason: "their words"), L10n.mobile_error_server_generic, "server"),
        ]
        let (writing, room) = try await asked()
        for (error, sentence, name) in ends {
            room.onAgree { throw error }
            writing.agree(.roomOff)
            try await waitUntil("answered") { !writing.isAgreeing }
            XCTAssertEqual(try said(), sentence)
            XCTAssertEqual(log.taken(), ["unencrypted writing refused: \(name)"])
        }
        XCTAssertTrue(writing.composer.text == "half a thought")
    }

    /// The room is asked directly before the call: that of another reason, or one that is encrypted again, gets no yes.
    func testAYesToAQuestionThatDoesNotStandMakesNoCall() async throws {
        let (writing, room) = try await asked()
        writing.agree(.serverOff)
        try await waitUntil("answered") { !writing.isAgreeing }
        for header in [
            Records.header(encrypted: true), Records.header(send: .readOnly), Records.header(),
            Records.header(send: .askUnencrypted(why: .serverOff, keyLocked: false), encrypted: true),
            Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false), encrypted: true),
        ] {
            // Nobody here has heard of it yet.
            room.set(Records.changed(room.snapshot(), header: header))
            writing.agree(.roomOff)
            try await waitUntil("answered") { !writing.isAgreeing }
        }
        XCTAssertEqual(room.count("agree"), 0)
        XCTAssertNil(app.messages.current)
    }

    func testAYesWhoseRoomIsLeftOrEndsSaysNothing() async throws {
        let errors: [FfiError] = [.UnknownRoom, .Refused(refusal: .encryptionChanged), .NotSignedIn]
        for (number, error) in errors.enumerated() {
            let (model, room) = try await open()
            try become(Self.asks, room)
            let gate = Gate()
            room.onAgree {
                await gate.pass()
                throw error
            }
            model.writing.agree(.roomOff)
            try await waitUntil("asked") { room.count("agree") == 1 }
            if number < 2 { leave() } else { a.move(to: .signedOut(reason: .forceLogout)) }
            gate.open()
            try await waitUntil("answered") { !model.writing.isAgreeing }
            try await quietWindow(0.05)
            XCTAssertNil(app.messages.current)
        }
        // Left in the turn of the tap.
        XCTAssertEqual(log.lines, [])
    }

    /// The question comes while a text is on its way to its call.
    func testATextAtItsCallComesBackUnderTheQuestion() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        composer.typed("hello", base: 0)
        composer.send("hello", base: composer.version)
        room.set(Records.changed(room.snapshot(), header: Self.asks))
        try await waitUntil("back") { composer.state == .ready }
        XCTAssertEqual(room.count("send"), 0)
        XCTAssertTrue(composer.text == "hello")
        XCTAssertNil(composer.error, "the question stands there")
    }

    /// The question comes between the look at the room and the call: the core refuses.
    func testAfterTheYesNothingAsksForIt() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        let asks = Self.asks
        room.onSend { [weak room] _ in
            guard let room, room.count("send") == 1 else { return }
            try room.publish(Records.changed(room.snapshot(), header: asks))
        }
        composer.typed("hello", base: 0)
        composer.send("hello", base: composer.version)
        try await waitUntil("back") { room.count("send") == 1 && composer.state == .ready }
        XCTAssertTrue(composer.text == "hello")
        XCTAssertNil(composer.note, "the question stands there")
        XCTAssertEqual(log.taken(), ["message not taken: encryptionRequired"])
        model.writing.agree(.roomOff)
        try await waitUntil("agreed") { !model.writing.isAgreeing }
        XCTAssertEqual(ComposerLine.of(room.snapshot().header), .field)
        XCTAssertNil(composer.note, "it was decided")
    }
}
