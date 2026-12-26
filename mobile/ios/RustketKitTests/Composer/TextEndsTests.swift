import RustketCore
import XCTest

@testable import RustketKit

/// The four ends for what was typed, each read as bytes: the person signs out, the server ends the session, the
/// workspace is removed, the app closes.
@MainActor
final class TextEndsTests: KeptTextsTestCase {
    /// A draft in "general" with a message at its call.
    private func typed() async throws -> (room: FakeRoom, composer: ComposerModel, gate: Gate) {
        let (model, room) = try await open()
        let gate = hold(room)
        let composer = model.writing.composer
        tap("Hazelnuts", composer)
        type("Walnuts", composer)
        try await waitUntil("called") { room.count("send") == 1 }
        has("Hazelnuts")
        return (room, composer, gate)
    }

    private func signIn(_ user: String, _ revision: UInt64) async throws {
        a.set(Records.state(revision, phase: .signedIn, connection: .online, user: user))
        try a.publish()
        try await waitUntil("signed in") { account.state.me?.userId == user }
    }

    // The person signs out

    func testASignOutLeavesNothing() async throws {
        // With the last key not written yet, and with a write that waits at a gate.
        for isHeld in [false, true] {
            let (_, composer, gate) = try await typed()
            let write = isHeld ? disk.hold(.write) : nil
            type("Walnuts, almonds", composer)
            has("almonds", false)
            if isHeld {
                let before = disk.count(.write)
                app.scene(.inactive)
                app.scene(.active)
                try await waitUntil("at the gate") { disk.count(.write) == before + 1 }
            }
            let end = FakeLife.Outcome { await self.account.signOut() }
            if let write {
                try await quietWindow(0.05)
                XCTAssertFalse(a.calls.contains("logout"), "the disk first")
                write.open()
            }
            try await waitUntil("signed out") { end.value != nil }
            XCTAssertEqual(disk.names, [])
            XCTAssertTrue(composer.text == "")
            gate.open()
            // The state that follows brings nothing back, nor does the background.
            try a.publish()
            app.scene(.inactive)
            app.scene(.active)
            try await quietWindow(0.1)
            XCTAssertEqual(disk.names, [])
            // Whoever signs in next finds nothing, and what they type is kept.
            try await signIn("alice", 20)
            let after = try await open().model.writing.composer
            XCTAssertTrue(after.text == "")
            type("Pecans", after)
            try await waitUntil("marked") { isMarked() }
            try await pause()
            has("Pecans")
            has("Walnuts", false)
            try await restart()
            type("", try await open().model.writing.composer)
            leave()
        }
    }

    /// The server has not answered yet, and a state of the session that ends still comes.
    func testNothingIsWrittenWhileTheServerIsTold() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        let answer = Gate()
        a.onLogout { [a] in
            await answer.pass()
            a?.move(to: .signedOut(reason: nil))
        }
        let end = FakeLife.Outcome { await self.account.signOut() }
        try await waitUntil("told") { a.calls.last == "logout" }
        a.set(Records.state(3, phase: .signedIn, connection: .online, user: "alice"))
        try a.publish()
        try await waitUntil("the state") { account.state.revision == 3 }
        leave()
        type("Pecans", try await open().model.writing.composer)
        app.scene(.inactive)
        app.scene(.active)
        try await quietWindow(0.05)
        XCTAssertEqual(disk.names, [])
        answer.open()
        try await waitUntil("signed out") { end.value != nil }
        XCTAssertEqual(disk.names, [])
    }

    /// The disk does not hold up a sign-out for longer than a second.
    func testASignOutDoesNotWaitForeverForTheDisk() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        let gate = disk.hold(.delete)
        let end = FakeLife.Outcome { await self.account.signOut() }
        try await waitUntil("at the gate") { disk.calls.last == .delete && !clock.waits.isEmpty }
        XCTAssertFalse(a.calls.contains("logout"))
        try await waitUntil("signed out") {
            clock.advance(by: TextStore.patience)
            return end.value != nil
        }
        gate.open()
        try await waitUntil("deleted") { disk.names.isEmpty }
    }

    func testADeletionThatFailedIsMadeUpFor() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        func rights(_ rights: Int) throws {
            try FileManager.default.setAttributes([.posixPermissions: rights], ofItemAtPath: disk.folder.path)
        }
        try rights(0o500)
        await account.signOut()
        XCTAssertEqual(log.taken().count, 1)
        try rights(0o700)
        has("Walnuts")
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("deleted") { disk.names.isEmpty }
    }

    func testASignOutThatIsRefusedKeepsWhatIsTypedAfterwards() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        a.onLogout { throw FfiError.Timeout }
        await account.signOut()
        XCTAssertEqual(disk.names, [])
        leave()
        type("Pecans", try await open().model.writing.composer)
        try await pause()
        has("Pecans")
        _ = app.messages.current.map { app.messages.close($0.id) }
    }

    // The server ends the session

    func testTheSamePersonFindsEverythingAgain() async throws {
        let (room, composer, gate) = try await typed()
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { app.places.isEmpty }
        XCTAssertTrue(composer.text == "")
        try await written()
        has("Walnuts")
        has("Hazelnuts")
        // Too late: it stays what it was.
        gate.open()
        try await quietWindow(0.05)
        has("Hazelnuts")
        for isNewStart in [false, true] {
            if isNewStart { try await restart() } else { try await signIn("alice", 20) }
            try await waitUntil("marked") { isMarked() }
            let (after, next) = try await open()
            try await waitUntil("settled") { after.writing.composer.error != nil }
            // The message was never known to the core by its id here, so nobody can ask for it.
            XCTAssertTrue(after.writing.composer.text == "Hazelnuts\nWalnuts")
            XCTAssertEqual(after.writing.composer.error, L10n.mobile_composer_came_back_unsure)
            XCTAssertEqual(next.count("send"), 0)
            if !isNewStart {
                // As it was before, for the new start.
                try await end()
                let texts = KeptTexts(
                    user: "alice", drafts: ["general": .init(text: "Walnuts", at: 1)],
                    messages: [.init(rid: "general", text: "Hazelnuts", at: 1)])
                try texts.encoded()!.write(to: files!.file("a.json"))
                try await start()
            }
        }
        XCTAssertEqual(room.count("send"), 1)
    }

    func testAnotherPersonFindsNothing() async throws {
        for isKnownFirst in [true, false] {
            let (_, composer, gate) = try await typed()
            if isKnownFirst {
                a.move(to: .signedOut(reason: .forceLogout))
                try a.publish()
                try await waitUntil("signed out") { app.places.isEmpty }
                try await written()
                has("Walnuts")
            }
            try await signIn("bob", 20)
            try await waitUntil("deleted") { !disk.holds("nuts") && disk.names.isEmpty }
            XCTAssertTrue(composer.text == "")
            gate.open()
            XCTAssertFalse(isMarked())
            let after = try await open().model.writing.composer
            XCTAssertTrue(after.text == "")
            type("Pecans", after)
            try await pause()
            has("Pecans")
            has("bob")
            has("nuts", false)
            type("", after)
            try await pause()
            try await restart()
        }
    }

    func testAnotherPersonAfterANewStartFindsNothing() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        try await end()
        try Data("x".utf8).write(to: files!.file("a.broken"))
        try await start(user: "bob")
        try await waitUntil("deleted") { disk.names.isEmpty }
        XCTAssertFalse(isMarked())
        let after = try await open()
        XCTAssertTrue(after.model.writing.composer.text == "")
    }

    // The workspace is removed

    private func remove() async throws {
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("answered") { app.removing.isEmpty && app.leave.ask == nil }
    }

    func testARemovalDeletesOnlyOnceItHasSucceeded() async throws {
        let (_, composer, gate) = try await typed()
        let answer = Gate()
        core.onRemove {
            await answer.pass()
            throw FfiError.Timeout
        }
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        XCTAssertEqual(app.leave.ask?.losses, [.texts])
        app.leave.confirmed()
        try await waitUntil("asked") { core.removals.count == 1 }
        // What was typed is on the disk before the core is asked.
        has("Walnuts")
        type("Walnuts, pecans", composer)
        try await pause()
        has("pecans", false)
        answer.open()
        try await waitUntil("refused") { app.removing.isEmpty }
        try await waitUntil("written again") { disk.holds("pecans") }
        _ = app.messages.current.map { app.messages.close($0.id) }
        XCTAssertEqual(log.taken().count, 1)
        core.onRemove {}
        try await remove()
        try await waitUntil("removed") { app.accounts.count == 1 && disk.names.isEmpty }
        gate.open()
        app.scene(.inactive)
        try await quietWindow(0.1)
        XCTAssertEqual(disk.names, [])
    }

    /// The process ended before the file was gone.
    func testAStartDeletesWhatNobodyKnows() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        for name in ["x.json", "x.broken"] { try Data("Pecans".utf8).write(to: disk.file(name)) }
        try await restart()
        try await waitUntil("swept") { !disk.holds("Pecans") }
        XCTAssertEqual(disk.names, ["a.json"])
    }

    // The app closes

    func testTheEndOfTheAppWritesAndDeletesNothing() async throws {
        let (_, composer, gate) = try await typed()
        let write = disk.hold(.write)
        type("Walnuts, almonds", composer)
        let end = FakeLife.Outcome { await self.app.close() }
        gate.open()
        try await quietWindow(0.05)
        XCTAssertNil(end.value, "the disk is waited for")
        write.open()
        try await waitUntil("closed") { end.value != nil }
        has("Walnuts, almonds")
        has("Hazelnuts")
    }
}
