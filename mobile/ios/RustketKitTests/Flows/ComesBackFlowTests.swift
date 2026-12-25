import RustketCore
import XCTest

@testable import RustketKit

/// Links from outside to a message, for an app that is coming back: iOS tells `.inactive` first, and the core, which
/// asks for nothing while it is suspended, goes on only at `.active`.
@MainActor
final class ComesBackFlowTests: TimelineFlowTestCase {
    private static let message = "demo-long-h200"

    private var link: String {
        "rocketchat://room?host=\(mock.url)&path=channel%2Frelease-planning%3Fmsg%3D\(Self.message)"
    }

    private func arrives(line: UInt = #line) async throws {
        try await waitUntil("the room", timeout: 30) { phone.app.places == [.room(rid: "demo-long")] }
        let room = try XCTUnwrap(phone.app.room("demo-long"), "no such room")
        room.draw(in: Records.setting())
        try await waitUntil("its lines", timeout: 30) { room.content == .lines && !room.savedRows }
        let list = ScreenList(room)
        try await list.stand()
        try await waitUntil("the way to the message", timeout: 20) {
            list.lay()
            return room.reading.target != nil
        }
        try await list.go()
        XCTAssertTrue(list.shown.contains(Self.message), line: line)
    }

    /// It comes a second before `.active`.
    func testALinkBeforeTheAppIsActive() async throws {
        try await start()
        await phone.app.scene(.background)?.value
        phone.app.scene(.inactive)
        phone.app.handleLink(link)
        try await quietWindow(1)
        phone.app.scene(.active)
        try await arrives()
    }

    func testALinkBeforeTheAppIsActiveIntoTheRoomOnTop() async throws {
        try await start()
        _ = try await read("demo-long")
        await phone.app.scene(.background)?.value
        phone.app.scene(.inactive)
        phone.app.handleLink(link)
        try await quietWindow(1)
        phone.app.scene(.active)
        try await arrives()
    }

    func testALinkThatWaitedInTheBackground() async throws {
        try await start()
        try await mock.answer(.message, .hold)
        phone.app.handleLink(link)
        try await mock.heard(1, "GET", "/api/v1/chat.getMessage")
        await phone.app.scene(.background)?.value
        try await mock.answer(.message, .ok)
        try await quietWindow(0.5)
        phone.app.scene(.inactive)
        try await quietWindow(1)
        phone.app.scene(.active)
        try await arrives()
    }

    func testALinkRightBeforeTheAppIsActive() async throws {
        try await start()
        await phone.app.scene(.background)?.value
        phone.app.scene(.inactive)
        phone.app.handleLink(link)
        phone.app.scene(.active)
        try await arrives()
    }
}
