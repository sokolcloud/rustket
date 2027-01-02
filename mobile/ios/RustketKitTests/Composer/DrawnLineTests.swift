import RustketCore
import XCTest

@testable import RustketKit

/// The line as a page draws it: what the encryption changes by itself waits for a second.
@MainActor
final class DrawnLineTests: XCTestCase {
    private let clock = ManualClock()
    private var changes = 0

    private static let allowed = Records.header(encrypted: true)
    private static let loading = Records.header(send: .encryptionRequired(block: .keysLoading), encrypted: true)
    private static let waiting = Records.header(send: .encryptionRequired(block: .waitingKeys), encrypted: true)
    private static let locked = Records.header(send: .encryptionRequired(block: .locked), encrypted: true)
    private static let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))
    /// The server would take readable text there.
    private static func without(keyLocked: Bool) -> RoomHeader {
        Records.header(
            send: .askUnencrypted(why: .noKey, keyLocked: keyLocked), encrypted: true, sending: .notEncrypted)
    }
    private static let waits = ComposerLine.closed(L10n.e2e_composer_waiting)

    private func line(_ headers: RoomHeader..., isOnline: Bool = true) -> DrawnLine {
        let line = DrawnLine(clock: clock.model, isOnline: isOnline)
        for header in headers { line.follow(header) }
        line.changed = { [weak self] in self?.changes += 1 }
        return line
    }

    /// A window in which nothing may change.
    private func pass(_ ms: Int) async throws {
        later(ms)
        try await quietWindow(0.02)
    }

    /// The test waits for what changes then.
    private func later(_ ms: Int) { clock.advance(by: .milliseconds(ms)) }

    func testAFieldStaysWhileTheKeysLoad() async throws {
        let line = line(Self.allowed)
        XCTAssertEqual(line.line, .field)
        line.follow(Self.loading)
        XCTAssertEqual(line.line, .held)
        try await pass(999)
        XCTAssertFalse(line.isLong)
        later(1)
        try await waitUntil("the change") { line.isLong }
        XCTAssertEqual(line.line, .held)
        line.follow(Self.allowed)
        XCTAssertEqual(line.line, .field)
        XCTAssertFalse(line.isLong)
        // The next time has its own second.
        line.follow(Self.loading)
        XCTAssertFalse(line.isLong)
    }

    /// Before that the strip over the rooms tells of the connection.
    func testTheSecondCountsFromTheConnection() async throws {
        let line = line(Self.allowed, Self.loading, isOnline: false)
        try await pass(5000)
        XCTAssertFalse(line.isLong)
        line.online(true)
        line.online(true)
        try await pass(999)
        XCTAssertFalse(line.isLong)
        line.follow(Self.loading)
        later(1)
        try await waitUntil("the change") { line.isLong }
        line.online(false)
        XCTAssertFalse(line.isLong)
        try await pass(5000)
        XCTAssertFalse(line.isLong)
        line.online(true)
        later(1000)
        try await waitUntil("the change") { line.isLong }
    }

    func testAFieldThatIsBackInTimeNeverClosed() async throws {
        let line = line(Self.allowed)
        line.follow(Self.waiting)
        XCTAssertEqual(line.line, .held)
        try await pass(300)
        line.follow(Self.allowed)
        XCTAssertEqual(line.line, .field)
        try await pass(2000)
        XCTAssertEqual(line.line, .field)
        XCTAssertFalse(line.isLong)
    }

    func testAFieldThatIsNotBackCloses() async throws {
        let line = line(Self.allowed)
        line.follow(Self.waiting)
        try await pass(600)
        // By another sentence it gets no later.
        line.follow(Self.locked)
        try await pass(399)
        XCTAssertEqual(line.line, .held)
        later(1)
        try await waitUntil("the change") { line.line != .held }
        XCTAssertEqual(line.line, .closed(L10n.e2e_composer_locked))
        XCTAssertEqual(changes, 2)
        try await pass(200)
        line.follow(Self.allowed)
        XCTAssertEqual(line.line, .field)
    }

    /// Of a field that is held already, too.
    func testAHeldFieldWaitsBeforeItCloses() async throws {
        let line = line(Self.allowed, Self.loading)
        later(1000)
        try await waitUntil("the change") { line.isLong }
        line.follow(Self.waiting)
        XCTAssertEqual(line.line, .held)
        XCTAssertTrue(line.isLong, "its sentence stays as long")
        later(1000)
        try await waitUntil("the change") { line.line != .held }
        XCTAssertEqual(line.line, Self.waits)
        XCTAssertFalse(line.isLong)
    }

    func testARightThatIsGoneClosesAtOnce() async {
        for send in [SendAvailability.muted, .readOnly, .archived, .notJoined, .youBlocked, .blockedByPartner] {
            for first in [Self.allowed, Self.loading, Self.waiting] {
                let line = line(Self.allowed, first)
                line.follow(Records.header(send: send, encrypted: true))
                XCTAssertEqual(line.line, ComposerLine.of(Records.header(send: send)), "\(send)")
            }
        }
        let asked = line(Self.allowed, Self.asks)
        XCTAssertEqual(asked.line, .question(.roomOff))
    }

    /// A room that was closed when the app went away is so when it is back.
    func testKeysThatLoadOpenNothing() async throws {
        let (withoutKey, withoutPassword) = (Self.without(keyLocked: false), Self.without(keyLocked: true))
        for (first, stays) in [
            (Self.waiting, true), (Self.asks, false), (Self.locked, false), (withoutKey, true),
            (withoutPassword, false),
        ] {
            let line = line(first)
            let before = line.line
            XCTAssertEqual(before, ComposerLine.of(first), "at once")
            line.follow(Self.loading)
            XCTAssertEqual(line.line, stays ? before : .held)
            if stays {
                try await pass(2000)
                XCTAssertFalse(line.isLong)
            } else {
                later(2000)
                try await waitUntil("the change") { line.isLong }
            }
            line.follow(Self.allowed)
            XCTAssertEqual(line.line, .field)
        }
        // A page that opens then has a field.
        XCTAssertEqual(line(Self.loading).line, .held)
    }

    /// The question is of a room that is not encrypted: while nothing says otherwise it stands.
    func testAQuestionStaysWhileTheRoomIsNotEncrypted() async {
        let line = line(Self.asks)
        line.follow(Records.header(send: .encryptionRequired(block: .keysLoading)))
        XCTAssertEqual(line.line, .question(.roomOff))
        line.follow(Self.loading)
        XCTAssertEqual(line.line, .held)
    }

    /// The connection changes just when the second is over, before whoever waits for that has its turn.
    func testALineThatClosesWithTheConnectionIsTold() async {
        let line = line(Self.allowed)
        line.follow(Self.waiting)
        XCTAssertEqual(changes, 1)
        clock.advance(by: .seconds(1))
        line.online(false)
        XCTAssertEqual(line.line, Self.waits)
        XCTAssertEqual(changes, 2)
    }

    func testItPrintsNothing() async {
        var printed = ""
        dump(line(Records.header("secretname")), to: &printed)
        XCTAssertFalse(printed.contains("secretname"))
    }
}
