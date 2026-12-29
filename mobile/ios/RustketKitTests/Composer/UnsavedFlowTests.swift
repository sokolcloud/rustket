import RustketCore
import XCTest

@testable import RustketKit

/// The short message of a disk that refuses, in a whole app: when it comes, and when it must not.
@MainActor
final class UnsavedFlowTests: KeptTextsTestCase {
    private let full = CocoaError(.fileWriteOutOfSpace)
    private let unsaved = L10n.mobile_composer_unsaved

    private func enter(_ rid: String, over: Bool = false) async throws -> (model: RoomModel, room: FakeRoom) {
        let before = a.opened.count
        if over {
            app.navigator.path = HomePath(server: "a", places: app.places + [.room(rid: rid)])
        } else {
            app.open(.room(rid: rid))
        }
        let model = try XCTUnwrap(app.room(rid))
        try await waitUntil("open") { model.phase == .open && a.opened.count == before + 1 }
        let room = try XCTUnwrap(a.opened.last)
        try room.publish(Records.timeline([], rid: rid, version: 2 + UInt64(before) * 100))
        try await waitUntil("its header") { model.writing.composer.state == .ready }
        return (model, room)
    }

    private func draw(_ model: RoomModel) async throws {
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.header != nil }
    }

    private func messages() -> [LocalizedText] {
        var all: [LocalizedText] = []
        while let next = app.messages.current {
            all.append(next.text)
            app.messages.close(next.id)
        }
        return all
    }

    /// The person has just agreed to lose the drafts and is signed out.
    func testASignOutTellsNothingOfTheDisk() async throws {
        let (first, _) = try await enter("general")
        type("Walnuts", first.writing.composer)
        try await pause()
        has("Walnuts")
        leave()
        disk.refuseWrites(full)
        let (second, _) = try await enter("random")
        type("Pecans", second.writing.composer)
        try await draw(second)
        try await pause()
        XCTAssertEqual(second.composerNote?.kind, .kept)
        leave()
        try await written()
        XCTAssertEqual(messages(), [], "before the sign-out: the field has said it, the other one is on the disk")
        app.open(.account)
        app.leave.ask(.signOut, serverId: "a")
        try await waitUntil("asked") { app.leave.ask?.step == .warning }
        XCTAssertEqual(app.leave.ask?.losses, [.drafts])
        app.leave.goOn()
        try await waitUntil("asked again or gone") { a.calls.contains("logout") }
        try a.publish()
        try await waitUntil("signed out") { app.screen == .login(id: "a") }
        try await quietWindow(0.05)
        XCTAssertEqual(disk.names, [])
        XCTAssertEqual(messages(), [], "after the sign-out")
    }

    /// The disk is full only while the app goes to the background.
    func testTheDiskHasItByTheReturn() async throws {
        let (model, room) = try await enter("general")
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try room.settle("own-1", .waiting(reason: .connection))
        try await waitUntil("ready") { model.writing.composer.state == .ready }
        try await written()
        XCTAssertEqual(messages(), [])
        // The next one: sent, waits, and the disk is full when the app goes.
        disk.refuseWrites(full)
        tap("Almonds", model.writing.composer)
        try await waitUntil("two rows") { room.count("send") == 2 && room.snapshot().onItsWay.count == 1 }
        app.scene(.inactive)
        try await app.scene(.background)?.value
        try room.settle("own-2", .waiting(reason: .earlier))
        try await quietWindow(0.05)
        disk.refuseWrites(nil)
        app.scene(.active)
        try await written()
        has("Almonds")
        XCTAssertEqual(messages(), [], "at the return the disk has everything")
    }

    /// The file has the text as a draft: after a new start it is in the field again.
    func testATextThatTheFileHasAsADraft() async throws {
        let (model, room) = try await enter("general")
        type("Walnuts", model.writing.composer)
        try await pause()
        has("Walnuts")
        disk.refuseWrites(full)
        let composer = model.writing.composer
        composer.send("Walnuts", base: composer.version)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try room.settle("own-1", .waiting(reason: .connection))
        try await quietWindow(0.05)
        try await written()
        let told = messages()
        try await restart()
        try await waitUntil("marked") { isMarked() }
        let after = try await enter("general").model.writing.composer
        XCTAssertTrue(after.text == "Walnuts", "it is not at risk")
        XCTAssertEqual(told, [])
    }

    /// Over the field stands why the message came back, not that it goes with the app.
    func testAnErrorHidesThatItIsNotSaved() async throws {
        let (model, room) = try await enter("general")
        try await draw(model)
        room.limit(3)
        disk.refuseWrites(full)
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("back") {
            model.writing.composer.text == "Hazelnuts" && model.writing.composer.error != nil
        }
        try await written()
        XCTAssertNotNil(model.writing.composer.keptNote)
        XCTAssertEqual(model.composerNote?.kind, .error)
        leave()
        try await written()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [unsaved], "no field has said it")
        _ = log.taken()
    }

    /// The room is covered: nobody sees the note over its field.
    func testACoveredRoomHasAnUnsavedDraft() async throws {
        let (model, _) = try await enter("general")
        type("Walnuts", model.writing.composer)
        _ = try await enter("random", over: true)
        disk.refuseWrites(full)
        try await pause()
        try await quietWindow(0.05)
        let meanwhile = messages()
        app.select("b")
        try await written()
        XCTAssertEqual(meanwhile + messages(), [unsaved])
    }

    /// Another workspace has a room of the same id on top.
    func testTheRoomOfAnotherWorkspaceLiesOverIt() async throws {
        let (model, _) = try await enter("general")
        type("Walnuts", model.writing.composer)
        app.select("b")
        app.open(.room(rid: "general"))
        XCTAssertEqual(app.places, [.room(rid: "general")])
        disk.refuseWrites(full)
        try await written()
        XCTAssertEqual(messages(), [unsaved])
    }

    /// The message was written before its call, and comes back while the disk refuses: a new start has it.
    func testAMessageThatComesBackFromTheFile() async throws {
        let (model, room) = try await enter("general")
        let composer = model.writing.composer
        let gate = hold(room, .Refused(refusal: .messageGone))
        tap("Hazelnuts", composer)
        try await waitUntil("called") { room.count("send") == 1 }
        has("Hazelnuts")
        disk.refuseWrites(full)
        gate.open()
        try await waitUntil("back") { composer.text == "Hazelnuts" }
        try await written()
        XCTAssertNil(composer.keptNote)
        leave()
        try await written()
        XCTAssertEqual(messages(), [])
        try await restart()
        try await waitUntil("marked") { isMarked() }
        let after = try await open(lacks: true).model.writing.composer
        try await waitUntil("in the field") { after.text == "Hazelnuts" }
        _ = log.taken()
    }

    /// The message of the first workspace was closed, the one of the second stands there, and the first signs out.
    func testTheMessageOfAnotherWorkspaceStays() async throws {
        disk.refuseWrites(full)
        for id in ["a", "b"] {
            app.select(id)
            let fake = try XCTUnwrap(core.fake(id))
            app.open(.room(rid: "general"))
            let model = try XCTUnwrap(app.room("general"))
            try await waitUntil("open") { model.phase == .open && fake.opened.count == 1 }
            let room = try XCTUnwrap(fake.opened.last)
            try room.publish(Records.timeline([], version: 2))
            try await waitUntil("its header") { model.writing.composer.state == .ready }
            tap("Hazelnuts", model.writing.composer)
            try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
            try room.settle("own-1", .waiting(reason: .connection))
            try await waitUntil("told") { app.messages.current?.text == unsaved }
            if id == "a" { app.messages.close(app.messages.current!.id) }
        }
        await account.signOut()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [unsaved])
        XCTAssertEqual(app.accounts[1].lostTexts(), [.messages])
        _ = log.taken()
    }

    /// The disk was full at the tap and has room by now: nobody has tried again.
    func testTheDiskIsTriedBeforeItIsTold() async throws {
        let (model, room) = try await enter("general")
        disk.refuseWrites(full)
        tap("Hazelnuts", model.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try await written()
        disk.refuseWrites(nil)
        try room.settle("own-1", .waiting(reason: .connection))
        try await quietWindow(0.05)
        let told = messages()
        try await written()
        has("Hazelnuts")
        XCTAssertEqual(told, [], "the disk takes it")
    }

    /// A room that is not in the list any more: nobody could read the text.
    func testADraftOfARoomThatIsGone() async throws {
        let (model, _) = try await enter("random")
        type("Walnuts", model.writing.composer)
        try await pause()
        type("Walnuts, pecans", model.writing.composer)
        a.set(list(9, "general"))
        try a.publish()
        try await waitUntil("closed") { app.places.isEmpty }
        XCTAssertEqual(messages(), [L10n.mobile_room_closed_gone])
        XCTAssertEqual(account.lostTexts(), [])
        disk.refuseWrites(full)
        try await written()
        try await quietWindow(0.05)
        XCTAssertEqual(messages(), [])
    }
}
