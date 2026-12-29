import RustketCore
import XCTest

@testable import RustketKit

/// A thread of the core over its room.
@MainActor
final class ThreadFlowTests: WritingFlowTestCase {
    private func core() throws -> any AccountCalls { try phone.core.account(account.id) }

    func testAThreadHasItsOwnHandleItsOwnTextAndItsOwnMessages() async throws {
        try await enterRoom()
        write("The parent")
        let parent = try await row("The parent", .sent)
        try await ready()
        let room = Chat(rid: Self.quiet)
        let chat = Chat(rid: Self.quiet, thread: parent)
        phone.app.navigator.path = HomePath(server: account.id, places: [.chat(room), .chat(chat)])
        let model = try XCTUnwrap(phone.app.room(chat))
        try await waitUntil("open", timeout: 30) { model.phase == .open }
        let handle = try await core().openRoom(chat, observer: RoomFeed().relay)
        XCTAssertTrue(handle.chat == chat)
        handle.detach()

        model.writing.composer.typed("Half a reply", base: model.writing.composer.version)
        await account.saveTexts().value
        XCTAssertTrue(try XCTUnwrap(phone.app.room(room)).writing.composer.text.isEmpty)
        XCTAssertTrue(phone.texts.holds("Half a reply"))

        try await mock.port(open: false)
        try await mock.kill()
        try await waitUntil("no connection", timeout: 30) { account.state.connection != .online }
        model.writing.composer.send("Half a reply", base: model.writing.composer.version)
        try await waitUntil("its call is over", timeout: 30) { model.writing.composer.state != .taking }
        var kept: [CoreMessage] = []
        for _ in 0..<100 where kept.isEmpty {
            kept = try await core().keptMessages()
            if kept.isEmpty { try await Task.sleep(nanoseconds: 100_000_000) }
        }
        XCTAssertEqual(kept.count, 1)
        XCTAssertTrue(kept.first?.chat == chat)
        phone.app.setPath([], for: account.id)
        try await mock.port(open: true)
        try await arrived("Half a reply")
        try await waitUntil("nothing is kept", timeout: 30) { account.lostTexts().isEmpty }
    }
}
