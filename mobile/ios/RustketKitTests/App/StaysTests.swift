import RustketCore
import XCTest

@testable import RustketKit

/// Nobody is taken out of a room, nor is a link that is under way, by what another workspace brings.
@MainActor
final class StaysTests: WritingAppTestCase {
    private func link(_ outcome: LinkOutcome) {
        core.onLink { _ in outcome }
        app.handleLink("rocketchat://x")
    }

    private func slowAdd() async throws -> Gate {
        let gate = Gate()
        let new = FakeAccount("new")
        core.servers.onAdd { _ in
            await gate.pass()
            return new
        }
        app.openAddServer()
        app.addServer.setAddress("https://chat.example.com")
        app.addServer.probe()
        try await waitUntil("found") { if case .found = app.addServer.phase { true } else { false } }
        app.addServer.add()
        try await waitUntil("adding") { core.servers.added.count == 1 }
        return gate
    }

    func testASignInThatEndsWhileThePersonWrites() async throws {
        let (model, _) = try await open(Records.message("m1", at: 1000, body: RowRecords.plain("words")))
        let composer = model.writing.composer
        composer.typed("half a wor", base: composer.version)
        let b = try XCTUnwrap(core.fake("b"))
        try b.notify(.loginProgress(outcome: .signedIn))
        try await quietWindow(0.1)
        XCTAssertEqual(app.selectedAccount?.id, "a")
        XCTAssertEqual(app.places, [.room(rid: "general")])
        XCTAssertEqual(app.messages.current?.text.key, "mobile.notice.workspace_ready")
    }

    func testAnAddThatEndsAfterALinkHasOpenedItsRoom() async throws {
        let gate = try await slowAdd()
        link(.openRoom(serverId: "a", rid: "general", path: nil, messageId: nil))
        try await waitUntil("the room") { app.places == [.room(rid: "general")] }
        let model = try XCTUnwrap(app.room("general"))
        try await waitUntil("open") { model.phase == .open }
        model.writing.composer.typed("half a wor", base: model.writing.composer.version)
        gate.open()
        try await waitUntil("added") { app.accounts.count == 3 }
        XCTAssertEqual(app.places, [.room(rid: "general")])
        XCTAssertEqual(app.selectedAccount?.id, "a")
        XCTAssertEqual(app.messages.current?.text.key, "mobile.notice.workspace_ready")
    }

    func testAnAddThatEndsWhileALinkWaits() async throws {
        let b = try XCTUnwrap(core.fake("b"))
        b.set(RoomListSnapshot(revision: 5, filter: "", loaded: false, sections: []))
        try b.publish()
        try await waitUntil("no list") { !app.accounts[1].rooms.latest.loaded }
        let gate = try await slowAdd()
        link(.openRoom(serverId: "b", rid: "general", path: nil, messageId: nil))
        try await waitUntil("waits") { app.roomRequest != nil }
        gate.open()
        try await waitUntil("added") { app.accounts.count == 3 }
        XCTAssertEqual(app.roomRequest?.server, "b")
        XCTAssertEqual(app.messages.current?.text.key, "mobile.notice.workspace_ready")
    }

    /// The server is asked for the room of a link, which is not in the list.
    func testASignInThatEndsWhileTheRoomOfALinkIsAskedFor() async throws {
        let gate = Gate()
        a.onTarget { _ in
            await gate.pass()
            return Records.timeline([], rid: "outside", version: 2)
        }
        link(.openRoom(serverId: "a", rid: "outside", path: nil, messageId: nil))
        try await waitUntil("calm") { app.roomRequest != nil && !clock.waits.isEmpty }
        clock.advance(by: .seconds(1))
        try await waitUntil("asked") { a.targets.count == 1 }
        XCTAssertNil(app.roomRequest)
        try XCTUnwrap(core.fake("b")).notify(.loginProgress(outcome: .signedIn))
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text.key, "mobile.notice.workspace_ready")
        XCTAssertEqual(app.selectedAccount?.id, "a")
        gate.open()
        try await waitUntil("the room") { app.places == [.room(rid: "outside")] }
    }

    func testAnOlderSignInLinkAfterANewerRoom() async throws {
        let gate = Gate()
        let b = try XCTUnwrap(core.fake("b"))
        b.set(Records.state(9, id: "b"))
        try b.publish()
        try await waitUntil("out") { app.accounts[1].state.revision == 9 }
        core.onLink { link in
            guard link.hasSuffix("1") else {
                return .openRoom(serverId: "a", rid: "general", path: nil, messageId: nil)
            }
            await gate.pass()
            return .authError(serverId: "b", reason: "denied")
        }
        app.handleLink("rocketchat://1")
        try await waitUntil("first") { core.links.count == 1 }
        app.handleLink("rocketchat://2")
        try await waitUntil("the room") { app.places == [.room(rid: "general")] }
        gate.open()
        try await waitUntil("both") { app.browser.linksUnderWay == 0 }
        XCTAssertEqual(app.places, [.room(rid: "general")])
        XCTAssertEqual(app.messages.current?.text.key, "mobile.link.auth_error")
    }

    func testTheRoomOfAnotherWorkspaceIsNamedWithIt() async throws {
        let (model, room) = try await open(Records.message("m1", at: 1000, body: RowRecords.plain("words")))
        let hold = hold(room, .MessageTooLong(max: 3))
        let composer = model.writing.composer
        composer.typed("for a", base: composer.version)
        composer.send("for a", base: composer.version)
        try await waitUntil("sending") { room.count("send") == 1 }
        core.onLink { _ in .openRoom(serverId: "b", rid: "general", path: nil, messageId: nil) }
        app.handleLink("rocketchat://x")
        try await waitUntil("b") { app.selectedAccount?.id == "b" && app.room("general")?.phase == .open }
        hold.open()
        try await waitUntil("said") { app.messages.current != nil }
        let account = try XCTUnwrap(app.accounts.first { $0.id == "a" })
        XCTAssertEqual(
            app.messages.current?.text, L10n.mobile_room_left_not_sent(room: "Lounge (\(app.label(account)))"))
    }

    /// The page "Select text…": the time of a message stands while it is there.
    func testThePageOfAText() async throws {
        let (model, _) = try await open(Records.message("m1", at: 1000, body: RowRecords.plain("words")))
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.view.lines.contains { $0.id == "m:m1" } }
        XCTAssertFalse(app.isRoomCovered)
        model.selectText("m1")
        XCTAssertNotNil(model.selecting)
        XCTAssertTrue(app.isRoomCovered)
        model.closeOver()
        XCTAssertFalse(app.isRoomCovered)
        model.isUnderSystem = true
        XCTAssertTrue(app.isRoomCovered, "photos or files are chosen")
        XCTAssertFalse(app.mayAskForNotifications)
        model.isUnderSystem = false
        XCTAssertFalse(app.isRoomCovered)
        model.selectText("m1")
        app.select("b")
        XCTAssertFalse(app.isRoomCovered, "the page has gone with its room")
    }
}
