import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// Taps on notifications, as the mock server's gateway writes them. A failure names no room.
@MainActor
final class PushTapFlowTests: WritingFlowTestCase {
    private var push = FakePush(.granted, answer: .token(FakePush.bytes()))
    private var app: AppModel { phone.app }

    override func setUp() async throws {
        try await super.setUp()
        phone.push = push
        phone.passingLog.formUnion(["push token given", "push token cleared"])
    }

    private func tap(_ userInfo: String, _ id: String = "1", at seconds: TimeInterval = 0) {
        push.tap(DeliveredPush(id: id, date: Date(timeIntervalSince1970: seconds), userInfo: userInfo))
    }

    private func message(in rid: String = quiet, _ text: String = "Leaves on the path") async throws -> String {
        try await mock.push(.message, in: rid, from: "leo", text)
    }

    private func isAt(_ rids: String...) -> Bool { app.places == rids.map { .room(rid: $0) } }

    private func reaches(_ rid: String, line: UInt = #line) async throws {
        try await waitUntil("the room, line \(line)", timeout: 30) { isAt(rid) }
        XCTAssertNil(app.roomRequest, line: line)
        XCTAssertNil(app.messages.current, line: line)
        let model = try XCTUnwrap(app.room(rid))
        model.draw(in: Records.setting())
        try await waitUntil("its page, line \(line)", timeout: 30) { model.content != .loading && !model.savedRows }
    }

    private func looked(_ count: Int) async throws {
        try await waitUntil("looked at", timeout: 30) { app.links == count && app.answered == count }
    }

    /// The server was asked for no room but those that the list has.
    private func nobodyWasAsked(for rid: String? = nil, line: UInt = #line) async throws {
        let requests = try await mock.requests()
        XCTAssertEqual(requests.filter { $0.path.hasSuffix("/rooms.info") }.count, 0, line: line)
        guard let rid else { return }
        XCTAssertEqual(requests.filter { "\($0.path)?\($0.query ?? "")".contains(rid) }.count, 0, line: line)
    }

    // 8

    func testATapBeforeTheStartOpensItsRoomOnce() async throws {
        try await start()
        let payload = try await message()
        try await stopSaved()
        // Another process, and nobody is there yet to open it.
        push = FakePush(.granted, answer: .token(FakePush.bytes()))
        phone.push = push
        tap(payload)
        try await phone.start()
        account = try XCTUnwrap(app.accounts.first)
        try await reaches(Self.quiet)
        app.setPath([], for: account.id)
        try await live()
        try await quietWindow()
        XCTAssertTrue(isAt())
        try await nobodyWasAsked()
    }

    // 9

    func testOneTapOpensOnceAndThatOnARepeatedPushAgain() async throws {
        try await start()
        let payload = try await message()
        tap(payload, at: 5)
        tap(payload, at: 5)
        try await reaches(Self.quiet)
        app.setPath([], for: account.id)
        tap(payload, at: 5)
        try await quietWindow()
        XCTAssertTrue(isAt())
        XCTAssertEqual(app.links, 1)
        // The server has sent the push once more: Apple gives it the same identifier.
        tap(payload, at: 65)
        try await reaches(Self.quiet)
        // A thread's opens it over its room.
        tap(try await mock.push(.thread, in: "demo-blocks", from: "leo", "Still wet"), "2")
        try await waitUntil("both", timeout: 30) { app.places.count == 2 }
        XCTAssertTrue(app.places.first == .room(rid: "demo-blocks"))
        guard case .chat(let chat)? = app.places.last, chat.rid == "demo-blocks" else { return XCTFail("no thread") }
        let thread = try XCTUnwrap(app.room(chat))
        try await waitUntil("its first page", timeout: 30) { thread.newest?.firstPageLoaded == true }
        XCTAssertNil(app.messages.current)
        // One that names only the message: the list.
        tap(try await mock.push(.idOnly, in: Self.quiet, from: "leo", "Did the kettle boil"), "3")
        try await looked(4)
        XCTAssertTrue(isAt())
        try await nobodyWasAsked()
    }

    // 10

    func testATapThatIsOfNobodyHereOnlyOpensTheApp() async throws {
        let other = try await MockServer.start(scene: "sign-in")
        try await start()
        let gone = try await phone.add(other.url)
        try await phone.signIn(gone, user: "maya", password: "maya-pass")
        let ofGone = try await other.push(.message, in: "demo-design", from: "leo", "Leaves on the path")
        try await phone.leave(.remove, gone, reaches: .confirm)
        app.leave.confirmed()
        try await waitUntil("removed", timeout: 30) { app.accounts.count == 1 }
        let payload = try await message()
        _ = try await read("demo-blocks")
        let long = String(repeating: "r", count: 256)
        let foreign = [
            ofGone, try PushPayload.changed(payload, [".host": "https://chat.invented.example/"]),
            try PushPayload.changed(payload, ["userId": "somebody"]),
            try PushPayload.changed(payload, ["userId": long]),
            try PushPayload.changed(payload, [".host": "javascript:alert(1)"]), "{}", "",
        ]
        for (number, info) in foreign.enumerated() {
            tap(info, "foreign-\(number)")
            try await looked(number + 1)
            XCTAssertTrue(isAt("demo-blocks"), "tap \(number)")
        }
        // The workspace is known, its room is none.
        for (number, rid) in [long, "demo-quiet\u{7}", "demo-quiet\u{85}"].enumerated() {
            tap(try PushPayload.changed(payload, [".rid": rid]), "room-\(number)")
            try await looked(foreign.count + number + 1)
            XCTAssertTrue(isAt(), "room \(number)")
            XCTAssertNil(app.roomRequest)
        }
        XCTAssertNil(app.messages.current)
        try await nobodyWasAsked(for: long)
    }

    // 11

    /// The conversation began while the app was away, and the server is slow to tell of it.
    func testARoomThatComesFiveSecondsLaterOpens() async throws {
        try await start()
        try await background()
        let rid = try await mock.add("autumn")
        let payload = try await message(in: rid)
        try await mock.answer(.rooms, .hold)
        tap(payload)
        app.scene(.active)
        try await quietWindow(5)
        XCTAssertTrue(isAt())
        XCTAssertNotNil(app.roomRequest)
        XCTAssertNil(app.messages.current)
        try await mock.answer(.rooms, .ok)
        try await reaches(rid)
        try await nobodyWasAsked()
    }

    // 12

    func testARoomThatNeverComesIsGivenUpAfterFifteenSeconds() async throws {
        try await start()
        let payload = try PushPayload.changed(try await message(), [".rid": "demo-nowhere", ".name": "nowhere"])
        let blocks = try await read("demo-blocks")
        let begin = ContinuousClock.now
        tap(payload)
        try await waitUntil("the sentence", timeout: 60) { app.messages.current != nil }
        XCTAssertGreaterThanOrEqual(ContinuousClock.now - begin, .seconds(15))
        try await said(L10n.mobile_link_room_not_found)
        XCTAssertTrue(isAt("demo-blocks"))
        XCTAssertTrue(app.room("demo-blocks") === blocks)
        XCTAssertNil(app.roomRequest)
        try await nobodyWasAsked(for: "nowhere")
        XCTAssertEqual(phone.core.count("open"), 1)
    }

    // 13

    func testARowThatIsTappedThenTakesThePlaceOfTheTap() async throws {
        try await start()
        try await background()
        let rid = try await mock.add("autumn")
        let payload = try await message(in: rid)
        try await mock.answer(.rooms, .hold)
        app.scene(.active)
        tap(payload)
        try await waitUntil("under way") { app.roomRequest != nil }
        app.open(.room(rid: Self.quiet))
        try await mock.answer(.rooms, .ok)
        try await waitRow("the new room", rid) { _ in true }
        try await quietWindow()
        XCTAssertTrue(isAt(Self.quiet))
        XCTAssertNil(app.roomRequest)
        XCTAssertNil(app.messages.current)
    }

    // 14

    func testAHalfWrittenTextIsThereOnReturn() async throws {
        try await enterRoom()
        type("Did the kettle bo")
        tap(try await mock.push(.message, in: "demo-short", from: "leo", "Anything new?"))
        try await reaches("demo-short")
        // Back by the notification of the room itself.
        tap(try await message(), "2")
        try await reaches(Self.quiet)
        try await openRoomAgain()
        XCTAssertTrue(field.shown == "Did the kettle bo")
        try await nobodyWasAsked()
    }

    private func openRoomAgain() async throws {
        room = try XCTUnwrap(app.room(Self.quiet))
        field = FakeField(room.writing.composer)
        field.update()
    }

    // 16

    /// The lines of the app and of the core over all of it.
    func testNoLineHoldsAnythingOfANotification() async throws {
        let before = try await CoreLog.shared?.settled().count ?? 0
        try await start()
        phone.expectedLog = ["notification dropped: a sign-in is in the browser"]
        let texts = ["Leaves on the path", "Still wet", "Anything new?"]
        let payloads = [
            try await message(), try await mock.push(.thread, in: "demo-blocks", from: "leo", texts[1]),
            try await mock.push(.test), try await message(in: "demo-short", texts[2]),
        ]
        for (number, info) in payloads.enumerated() {
            _ = await push.arrive(info)
            tap(info, "Notification-7Hq-\(number)")
            try await looked(number + 1)
        }
        try await reaches("demo-short")
        let nowhere = try PushPayload.changed(
            payloads[0], [".rid": "Room-9Zq", ".senderName": "Name-9Zq", "userId": "User-9Zq"])
        _ = await push.arrive(nowhere)
        tap(nowhere, "Notification-7Hq-n")
        tap(try PushPayload.changed(payloads[0], [".rid": "Room-9Zq"]), "Notification-7Hq-m")
        try await looked(6)
        try await waitUntil("given up", timeout: 60) { app.messages.current != nil }
        phone.closeMessages()
        // Dropped with a line.
        let second = try await MockServer.start(scene: "services")
        let other = try await phone.add(second.url)
        await other.login.begin(nil)
        XCTAssertTrue(app.isInBrowser)
        tap(payloads[0], "Notification-7Hq-d")
        phone.window.finish(.closed)
        try await waitUntil("not in the browser", timeout: 30) { !app.isInBrowser }
        // Read and taken away, the number set, and a sign-out that no server confirms.
        push.shelf = [DeliveredPush(id: "Notification-7Hq-s", date: .now, userInfo: nowhere)]
        app.push.check()
        try await waitUntil("gone", timeout: 30) { push.shelf.isEmpty && !push.badges.isEmpty }
        let user = try XCTUnwrap(account.state.me?.userId)
        let token = FakePush.hex()
        try await mock.port(open: false)
        try await mock.kill()
        await account.signOut()
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_push_may_still_come)
        phone.closeMessages()
        phone.expectedLog.append(PushShelfFlowTests.unconfirmed)
        var printed = phone.log.lines.joined(separator: "\n")
        let seen = SeenRoom(server: account.id, chat: Chat(rid: Self.quiet), showsAll: true)
        for value in [app, app.push, app.navigator, PushAccount(account), PushOrigin(nowhere), seen] as [Any] {
            printed += "\n\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        let secrets =
            texts + payloads + ["7Hq", "9Zq", user, String(token.prefix(8)), "Leo Fischer", mock.url]
            + ["quiet-corner", "standup", "formatting", Self.quiet, "demo-short", "demo-blocks"]
        for (number, secret) in secrets.enumerated() {
            XCTAssertFalse(printed.contains(secret), "our own: secret \(number)")
        }
        // The core names a room that is open by its id, and the server by its address.
        let core = try await CoreLog.shared?.settled().dropFirst(before).joined(separator: "\n") ?? ""
        for (number, secret) in secrets.enumerated()
        where secret != mock.url && !secret.hasPrefix("demo-") {
            XCTAssertFalse(core.contains(secret), "the core's: secret \(number)")
        }
    }
}
