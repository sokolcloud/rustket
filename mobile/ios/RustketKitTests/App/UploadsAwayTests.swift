import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// What the app does for files on their way beside the page of their room.
@MainActor
final class UploadsAwayTests: SendFilesTestCase {
    private var b: FakeAccount { core.fake("b")! }

    private func failed(_ account: FakeAccount, thread: String? = nil) async throws -> ShownMessage {
        try account.notify(.uploadFailed(rid: "general", tmid: thread))
        try await waitUntil("told") { app.messages.current != nil }
        return try XCTUnwrap(app.messages.current)
    }

    func testAMessageLeadsToTheRoomOfAnotherWorkspace() async throws {
        let message = try await failed(b)
        XCTAssertEqual(message.button, L10n.mobile_notice_show)
        XCTAssertEqual(message.text.key, "mobile.notice.in_room")
        try b.notify(.uploadFailed(rid: "general", tmid: nil))
        try b.notify(.uploadFailed(rid: "random", tmid: nil))
        app.show(message)
        try await waitUntil("there") { app.navigator.path?.server == "b" && app.places == [.room(rid: "general")] }
        // The second of the first room was not told again.
        try await waitUntil("the next") { app.messages.current != nil }
        app.messages.close(try XCTUnwrap(app.messages.current).id)
        XCTAssertNil(app.messages.current)
    }

    func testAMessageLeadsToAThread() async throws {
        let message = try await failed(a, thread: "t1")
        app.show(message)
        try await waitUntil("there") { app.places.last == .chat(Chat(rid: "general", thread: "t1")) }
        XCTAssertNil(app.messages.current)
    }

    /// It leads nowhere then, and is there for later.
    func testAMessageStaysWhileASignInIsInTheBrowser() async throws {
        let message = try await failed(a)
        let begin = Gate()
        b.onBegin { _ in
            await begin.pass()
            return Records.request()
        }
        b.show(Records.login())
        try b.publish()
        let login = app.accounts[1].login
        try await waitUntil("the form") { !login.hasFollowed }
        let run = Task { await login.begin(nil) }
        try await waitUntil("the call") { b.begun.count == 1 }
        let places = app.places
        app.show(message)
        XCTAssertEqual(app.messages.current?.id, message.id)
        XCTAssertEqual(app.places, places)
        begin.open()
        await run.value
    }

    func testNoMessageOverThePageItself() async throws {
        _ = try await open()
        try a.notify(.uploadFailed(rid: "general", tmid: nil))
        let message = try await failed(b)
        app.messages.close(message.id)
        XCTAssertNil(app.messages.current, "only the other workspace's")
    }

    func testAMessageWithoutAWay() async {
        let id = app.messages.post(L10n.app_revoke_failed)
        XCTAssertNil(app.messages.current?.button)
        app.messages.post(L10n.app_revoke_failed)
        app.messages.close(id)
        XCTAssertNotNil(app.messages.current, "only ways are not told twice")
    }

    // What the end of a process cut off

    private let cut = CutUpload(rid: "general", tmid: nil, roomName: "general", file: "a.pdf")

    /// A new process whose core has this once.
    private func restart(_ files: [CutUpload]) async throws {
        try await closeInTime(app)
        let left = FakeLog()
        prepares = { account in
            account.onCut {
                defer { left.write("asked") }
                return left.lines.isEmpty ? files : []
            }
        }
        try await start()
    }

    func testTheFilesThatWereCutOffAreNamedOnce() async throws {
        try await restart([cut])
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_uploads_cut_file(file: "a.pdf", room: "general"))
        app.scene(.background)
        app.scene(.active)
        XCTAssertEqual(a.calls.filter { $0 == "cut" }.count, 1)
        a.onCut { [cut] in [cut, cut] }
        try a.notify(.uploadsCut)
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(try said(), L10n.mobile_uploads_cut(count: 2, rooms: "general"))
    }

    func testTheyAreNamedOnlyInFront() async throws {
        try await waitUntil("asked at the start") { a.calls.contains("cut") }
        app.scene(.background)
        a.onCut { [cut] in [cut] }
        try a.notify(.uploadsCut)
        let gone = a.calls.filter { $0 == "cut" }.count
        try await quietWindow(0.2)
        XCTAssertEqual(a.calls.filter { $0 == "cut" }.count, gone)
        XCTAssertNil(app.messages.current)
        app.scene(.active)
        try await waitUntil("told") { app.messages.current != nil }
    }

    func testAnErrorIsAskedAgain() async throws {
        a.onCut { throw FfiError.Storage(failure: .other) }
        try a.notify(.uploadsCut)
        try await waitUntil("asked") { log.lines.contains("cut uploads not named: storage") }
        a.onCut { [cut] in [cut] }
        app.scene(.background)
        app.scene(.active)
        try await waitUntil("told") { app.messages.current != nil }
    }

    // Before a sign-out

    func testTheQuestionCountsFiles() async throws {
        let (model, room) = try await open()
        XCTAssertEqual(account.lostTexts(), [])
        try await choose("a", in: model.sheet)
        XCTAssertEqual(account.lostTexts(), [.files], "one that stands in the sheet")
        tap(model.sheet)
        try await sent(model.sheet)
        XCTAssertEqual(account.lostTexts(), [.files], "one that waits")
        try room.upload("upload-1", Self.network)
        XCTAssertEqual(account.lostTexts(), [.files], "one that failed")
        try room.publish(uploads: [])
        try await waitUntil("none") { account.lostTexts() == [] }
    }

    func testWhatIsNamedBeforeALeaving() async {
        func texts(_ losses: Set<LeaveLoss>) -> LocalizedText? {
            LeaveAsk(id: 1, serverId: "a", leave: .signOut, step: .warning, losses: losses).sentences(server: "a").first
        }
        let (drafts, messages, files) = (L10n.mobile_leave_drafts, L10n.mobile_leave_messages, L10n.mobile_leave_files)
        let expected: [(Set<LeaveLoss>, LocalizedText?)] = [
            ([], nil), ([.files], files), ([.files, .drafts], L10n.mobile_leave_two(first: drafts, second: files)),
            ([.files, .messages], L10n.mobile_leave_two(first: messages, second: files)),
            ([.files, .messages, .drafts], L10n.mobile_leave_three(first: drafts, second: messages, third: files)),
        ]
        for (losses, what) in expected {
            XCTAssertEqual(texts(losses), what.map { L10n.mobile_leave_unsent(what: $0) })
        }
    }

    // In the pocket

    func testTheAppKnowsOfUploadsOnAnyAccount() async throws {
        XCTAssertFalse(app.hasUploads)
        await app.uploadsAreOver()
        b.set(uploads: 2)
        try b.publish()
        try await waitUntil("known") { app.hasUploads }
        XCTAssertEqual(app.uploadsActive, 2)
        let over = FakeLog()
        let wait = Task { [app] in
            await app!.uploadsAreOver()
            over.write("over")
        }
        b.set(uploads: 1)
        try b.publish()
        try await waitUntil("one") { app.accounts[1].state.uploadsActive == 1 }
        XCTAssertEqual(over.lines, [])
        b.set(uploads: 0)
        try b.publish()
        try await FakeLife.returns("over") { await wait.value }
        XCTAssertFalse(app.hasUploads)
    }

    func testNobodyWaitsForUploadsForEver() async throws {
        b.set(uploads: 1)
        try b.publish()
        try await waitUntil("known") { app.hasUploads }
        let app = app!
        let stopped = Task { await app.uploadsAreOver() }
        let closed = Task { await app.uploadsAreOver() }
        try await waitUntil("both wait") { app.uploadWaits.count == 2 }
        stopped.cancel()
        try await FakeLife.returns("the stopped one") { await stopped.value }
        try await closeInTime(app)
        try await FakeLife.returns("the other") { await closed.value }
        self.app = nil
    }
}
