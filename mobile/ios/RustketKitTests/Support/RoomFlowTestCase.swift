import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// A flow over the rooms of one workspace of the mock server.
@MainActor
class RoomFlowTestCase: FlowTestCase {
    /// Of the scene `rooms`.
    static let roomCount = 18

    var mock: MockServer!
    var account: AccountModel!

    var rooms: RoomListModel { account.rooms }

    /// Signed in to the scene as its user, with the first load running or done.
    func enter(_ scene: String, _ answer: MockServer.Answer = .ok) async throws {
        mock = try await MockServer.start(scene: scene)
        try await phone.start()
        try await phone.acceptTerms()
        account = try await phone.add(mock.url)
        try await mock.answer(.rooms, answer)
        try await signIn()
    }

    func signIn() async throws { try await phone.signIn(account, user: "maya", password: "any") }

    /// The rooms are there and the session is live.
    func live() async throws {
        try await waitUntil("the list loaded", timeout: 30) { rooms.shown.loaded }
        try await online()
    }

    func online() async throws {
        try await waitUntil("online", timeout: 30) {
            account.state.connection == .online && account.state.sync == .idle
        }
    }

    func waitRow(_ what: String, _ rid: String, _ holds: (RoomRow) -> Bool) async throws {
        try await waitUntil(what, timeout: 30) { rooms.shown.row(rid).map(holds) ?? false }
    }

    func preview(_ row: RoomRow) -> String? { row.preview.map { Texts.english.resolve($0.text) } }

    var headers: [SectionHeader] {
        rooms.shown.items.compactMap { if case .header(let header) = $0 { header } else { nil } }
    }

    /// All rooms that a list has shown are saved, and these messages.
    func needSaved(_ messages: [String] = []) async throws {
        let rooms = phone.core.lists.flatMap(\.sections).flatMap(\.rooms).map(\.rid)
        try await phone.needSaved(rooms: Set(rooms), messages: messages)
    }

    /// Ends the app by way of the background with all that saved; `phone.start()` finds it.
    func stopSaved(_ messages: [String] = []) async throws {
        try await needSaved(messages)
        try await background()
        account = nil
        try await phone.stop()
    }

    func background() async throws {
        try await FakeLife.returns("the background") { await self.phone.app.scene(.background)?.value }
        try await mock.waitForSockets("none live") { $0.live == 0 }
    }

    /// No room was marked as read, whatever was opened.
    func nothingWasRead(line: UInt = #line) async throws {
        let paths = Set(try await mock.requests().map(\.path))
        XCTAssertTrue(paths.contains("/api/v1/rooms.get"), line: line)
        for path in paths where !path.hasPrefix("/avatar/") {
            XCTAssertFalse(path.localizedCaseInsensitiveContains("read"), path, line: line)
        }
        let reads = try await mock.reads()
        XCTAssertEqual(reads.count, 0, line: line)
    }

    /// Neither the log nor a printed model has anything of the rooms of `lists` and of the newest list, or one
    /// of `secrets`. Never what was found in the failure, only its place.
    func check(
        _ step: String, _ secrets: [String] = [], lists: [RoomListSnapshot] = [], line: UInt = #line
    ) {
        let app = phone.app!
        var printed = phone.log.lines.joined(separator: "\n")
        let models: [Any] =
            [app, app.navigator, app.lifecycle, app.messages, app.leave, app.roomPrefs, app.way, app.readRule]
            + app.accounts.flatMap { [$0, $0.rooms, $0.strip, $0.said, $0.login] as [Any] }
            + [rooms.shown, rooms.shown.items, app.places, rooms.place("demo-design"), account.said.key(account.state)]
            + [phone.pictures as Any, app.roomRequest as Any, rooms.outcome as Any]
            + app.places.map { if case .chat(let chat) = $0 { app.room(chat) as Any } else { $0 as Any } }
        for model in models {
            printed += "\(model)" + String(reflecting: model)
            dump(model, to: &printed)
        }
        for (number, row) in (lists + [rooms.latest]).flatMap(\.sections).flatMap(\.rooms).enumerated() {
            let parts = [row.rid, row.name, row.roomName, row.avatarUrl, preview(row)]
            for (part, text) in parts.enumerated() {
                guard let text, !text.isEmpty else { continue }
                XCTAssertFalse(printed.contains(text), "\(step): row \(number), part \(part)", line: line)
            }
        }
        for (number, secret) in secrets.enumerated() {
            XCTAssertFalse(printed.contains(secret), "\(step): secret \(number)", line: line)
        }
        XCTAssertFalse(printed.contains("/avatar/"), step, line: line)
    }
}
