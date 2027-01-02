import RustketCore
import XCTest

@testable import RustketKit

/// A room that is encrypted, or becomes so, in a whole app over fakes. No failure prints a text.
@MainActor
class SecretTestCase: EditTestCase {
    static let secret = Records.header(encrypted: true)
    static let loading = Records.header(send: .encryptionRequired(block: .keysLoading), encrypted: true)
    static let waiting = Records.header(send: .encryptionRequired(block: .waitingKeys), encrypted: true)
    static let agreed = Records.header(sending: .agreed)
    static let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))

    var writing: RoomWriting { model.writing }
    var versions: UInt64 = 5000

    func enterSecret(thread: String? = nil) async throws {
        try await enter(thread: thread)
        try await become(Self.secret)
        XCTAssertEqual(writing.line, .field)
    }

    /// `isDrawn`: the page shows it, too.
    func become(_ header: RoomHeader, _ rows: [MessageRow]? = nil) async throws {
        versions = max(versions, room.snapshot().version) + 1
        let now = room.snapshot()
        try room.publish(
            Records.timeline(rows ?? now.rows, version: versions, thread: now.thread, header: header))
        try await waitUntil("drawn") { (model.newest?.version ?? 0) >= versions && model.header == header }
    }

    /// A window in which nothing may change.
    func pass(_ ms: Int) async throws {
        later(ms)
        try await quietWindow(0.02)
    }

    /// The test waits for what changes then.
    func later(_ ms: Int) { clock.advance(by: .milliseconds(ms)) }

    /// The server has the message that is on its way.
    func settles() async throws {
        try await waitUntil("its row") { room.snapshot().onItsWay.count == 1 }
        try room.settle(try XCTUnwrap(room.snapshot().onItsWay.first))
    }
}
