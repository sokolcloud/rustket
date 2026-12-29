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

    /// What is typed is on its way to the disk, which does not answer before the gate is open. The app is in front.
    private func heldWrite() async throws -> Gate {
        let gate = disk.hold(.write)
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("at the gate") { disk.calls.last == .write }
        return gate
    }

    private func signIn(_ user: String, _ revision: UInt64) async throws {
        a.set(Records.state(revision, phase: .signedIn, connection: .online, user: user))
        try a.publish()
        try await waitUntil("signed in") { account.state.me?.userId == user }
    }

    private func sessionEnds() async throws {
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { app.places.isEmpty && account.state.me == nil }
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
        try disk.opens(false)
        await account.signOut()
        XCTAssertEqual(log.taken().count, 1)
        try disk.opens(true)
        has("Walnuts")
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("deleted") { disk.names.isEmpty }
    }

    func testADeletionThatFailedIsMadeUpForWhenSomebodySignsIn() async throws {
        for user in ["alice", "bob"] {
            type("Walnuts", try await open().model.writing.composer)
            try await pause()
            try disk.opens(false)
            await account.signOut()
            XCTAssertEqual(log.taken().count, 1)
            try disk.opens(true)
            has("Walnuts")
            try await signIn(user, 30)
            try await waitUntil("deleted") { disk.names.isEmpty }
            try await restart()
        }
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

    /// The write from before the sign-out takes along what is typed after it, and the deletion comes behind that write.
    func testWhatIsTypedAfterARefusedSignOutWhileTheDiskIsSlow() async throws {
        type("Walnuts", try await open().model.writing.composer)
        let gate = try await heldWrite()
        a.onLogout { throw FfiError.Timeout }
        let end = FakeLife.Outcome { await self.account.signOut() }
        try await waitUntil("refused") {
            clock.advance(by: TextStore.patience)
            return end.value != nil
        }
        leave()
        type("Pecans", try await open().model.writing.composer)
        gate.open()
        try await written()
        has("Walnuts", false)
        has("Pecans")
        _ = app.messages.current.map { app.messages.close($0.id) }
        _ = log.taken()
    }

    // The server ends the session

    /// Written, emptied while the disk has not answered; the same person is back before it does.
    func testADraftThatWasEmptiedDuringAWriteStaysAway() async throws {
        let composer = try await open().model.writing.composer
        type("Walnuts", composer)
        let gate = disk.hold(.wrote)
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("the bytes") { disk.holds("Walnuts") }
        type("", composer)
        try await sessionEnds()
        try await signIn("alice", 20)
        gate.open()
        try await written()
        try await pause()
        XCTAssertFalse(isMarked())
        has("Walnuts", false)
        // And no write follows another without end.
        let count = disk.count(.write)
        for _ in 1...3 {
            app.scene(.inactive)
            app.scene(.active)
            try await pause()
        }
        XCTAssertEqual(disk.count(.write), count)
        try await restart()
        let after = try await open().model.writing.composer
        try await quietWindow(0.05)
        XCTAssertTrue(after.text == "", "after a new start")
    }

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
            let (after, next) = try await open(lacks: true)
            try await waitUntil("settled") { after.writing.composer.error != nil }
            // One of an older file has no id, so nobody can ask for it.
            XCTAssertTrue(after.writing.composer.text == "Hazelnuts\nWalnuts")
            XCTAssertEqual(
                after.writing.composer.error,
                isNewStart ? L10n.mobile_composer_came_back_unsure : L10n.mobile_composer_came_back)
            XCTAssertEqual(next.count("send"), 0)
            if !isNewStart {
                // As it was before, for the new start.
                try await end()
                let texts = KeptTexts(
                    user: "alice", drafts: [Chat(rid: "general"): .init(text: "Walnuts", at: 1)],
                    messages: [.init(chat: Chat(rid: "general"), text: "Hazelnuts", at: 1)])
                try texts.encoded()!.write(to: files!.file("a.json"))
                try await start()
            }
        }
        XCTAssertEqual(room.count("send"), 1)
    }

    /// The file cannot be read yet; two sessions of the same person end meanwhile.
    func testTwoSessionsThatEndBeforeTheFileIsRead() async throws {
        type("Walnuts", try await open().model.writing.composer)
        try await pause()
        try await end()
        let gate = disk.hold(.read)
        try await start()
        for (number, text) in ["Pecans", "Almonds"].enumerated() {
            type(text, try await open().model.writing.composer)
            try await sessionEnds()
            XCTAssertTrue(account.hasTexts())
            try await signIn("alice", UInt64(20 + number * 10))
        }
        gate.open()
        try await waitUntil("read") { isMarked() }
        let composer = try await open().model.writing.composer
        XCTAssertTrue(composer.text == "Walnuts\nPecans\nAlmonds")
        try await written()
        has("Walnuts\\nPecans\\nAlmonds")
    }

    /// The draft that was on the disk is a message when the session ends.
    func testASessionThatEndsInARoomThatIsNotKnown() async throws {
        let (model, room) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        let write = disk.hold(.write)
        model.writing.composer.send("Walnuts", base: model.writing.composer.version)
        try await waitUntil("at the gate") { disk.calls.last == .write }
        model.draw(in: Records.setting())
        try room.publish(
            Records.timeline(
                typing: L10n.mobile_text(text: "x"), version: 50, send: .encryptionRequired(block: .roomUnknown)))
        try await waitUntil("told") { model.typing != nil }
        try await sessionEnds()
        write.open()
        try await written()
        has("Walnuts")
        try await restart()
        let after = try await open(lacks: true).model.writing.composer
        try await waitUntil("back") { after.text == "Walnuts" }
        XCTAssertEqual(after.error, L10n.mobile_composer_came_back)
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
        try await start(user: "bob")
        try await waitUntil("deleted") { disk.names.isEmpty }
        XCTAssertFalse(isMarked())
        let after = try await open()
        XCTAssertTrue(after.model.writing.composer.text == "")
    }

    /// Also one that the server's end of a session has left behind, which nobody holds up any more.
    func testADeletionForAnotherPersonThatFailedIsMadeUpFor() async throws {
        type("Walnuts", try await open().model.writing.composer)
        try await pause()
        try await sessionEnds()
        try await written()
        has("Walnuts")
        try disk.opens(false)
        try await signIn("bob", 20)
        try await waitUntil("refused") { !log.taken().isEmpty }
        type("Pecans", try await open().model.writing.composer)
        try await pause()
        has("Walnuts")
        try disk.opens(true)
        app.scene(.active)
        try await waitUntil("deleted") { !disk.holds("Walnuts") }
        try await waitUntil("written") { disk.holds("Pecans") }
        app.scene(.active)
        try await quietWindow(0.05)
        has("Pecans")
        _ = log.taken()
    }

    /// A write waits when the app is in front again: what it brings is not what had to go.
    func testADeletionThatIsMadeUpForBehindAWrite() async throws {
        type("Walnuts", try await open().model.writing.composer)
        try await pause()
        try await sessionEnds()
        try await written()
        try disk.opens(false)
        try await signIn("bob", 20)
        try await waitUntil("refused") { !log.taken().isEmpty }
        let composer = try await open().model.writing.composer
        try disk.opens(true)
        let count = disk.count(.delete)
        type("Pecans", composer)
        let gate = try await heldWrite()
        gate.open()
        try await written()
        has("Walnuts", false)
        has("Pecans")
        XCTAssertEqual(disk.count(.delete), count, "it is theirs by now")
        _ = log.taken()
    }

    /// The write from before takes along what the next person has typed, and the deletion comes behind that write.
    func testWhatTheNextPersonTypesWhileTheDiskIsSlow() async throws {
        type("Walnuts", try await open().model.writing.composer)
        let write = try await heldWrite()
        let delete = disk.hold(.delete)
        try await sessionEnds()
        try await signIn("bob", 20)
        type("Pecans", try await open().model.writing.composer)
        write.open()
        try await waitUntil("at the deletion") { disk.calls.last == .delete }
        has("Pecans")
        // He leaves the app, whose time lasts until his text is there again.
        let task = try XCTUnwrap(app.scene(.background))
        let end = FakeLife.Outcome { await task.value }
        try await waitUntil("suspended") { core.life.calls.last == "suspend" }
        try await quietWindow(0.05)
        XCTAssertNil(end.value, "the background waits for the disk")
        let again = disk.hold(.write)
        delete.open()
        try await waitUntil("written again") { disk.calls.last == .write }
        try await quietWindow(0.05)
        XCTAssertNil(end.value, "and for this write")
        again.open()
        try await waitUntil("over") { end.value != nil }
        has("Walnuts", false)
        has("Pecans")
        try await self.end()
        try await start(user: "bob")
        let after = try await open().model.writing.composer
        try await waitUntil("there") { after.text == "Pecans" }
    }

    func testADeletionWithNothingTypedSinceWritesNothing() async throws {
        type("Walnuts", try await open().model.writing.composer)
        let gate = try await heldWrite()
        try await sessionEnds()
        try await signIn("bob", 20)
        gate.open()
        try await written()
        XCTAssertEqual(disk.calls.last, .delete)
        XCTAssertEqual(disk.count(.write), 1)
        XCTAssertEqual(disk.names, [])
    }

    /// Nothing was typed since: nobody writes over the file.
    func testADeletionForAnotherPersonIsMadeUpForWithoutAWrite() async throws {
        type("Walnuts", try await open().model.writing.composer)
        try await pause()
        try await sessionEnds()
        try await written()
        try disk.opens(false)
        try await signIn("bob", 20)
        try await waitUntil("refused") { !log.taken().isEmpty }
        try disk.opens(true)
        app.scene(.active)
        try await waitUntil("deleted") { disk.names.isEmpty }
    }

    // What is told before

    /// The core has not said who is there, or that nobody is.
    func testAQuestionBeforeThePersonIsKnownTellsOfTheFile() async throws {
        for kind in [Leave.signOut, .remove] {
            type("Walnuts", try await open().model.writing.composer)
            try await pause()
            try await end()
            try await start(user: nil)
            app.leave.ask(kind, serverId: "a")
            try await waitUntil("asked, or gone") {
                [.warning, .confirm].contains(app.leave.ask?.step) || a.calls.contains("logout")
            }
            XCTAssertEqual(app.leave.ask?.losses, [.drafts, .messages])
            XCTAssertFalse(isMarked())
            has("Walnuts")
            app.leave.cancel()
            try await restart()
            type("", try await open().model.writing.composer)
            try await pause()
            leave()
        }
    }

    func testTheQuestionKnowsDraftsFromMessages() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        XCTAssertEqual(account.lostTexts(), [])
        type("Pecans", composer)
        XCTAssertEqual(account.lostTexts(), [.drafts])
        tap("Walnuts", composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        XCTAssertEqual(account.lostTexts(), [], "it is on its way")
        try room.settle("own-1", Self.failure)
        try await waitUntil("failed") { account.lostTexts() == [.messages] }
        // One that would go out by itself goes with the sign-out as well.
        try room.settle("own-1", .sending)
        try await waitUntil("on its way") { account.lostTexts().isEmpty }
        try room.settle("own-1", .waiting(reason: .connection))
        try await waitUntil("waits") { account.lostTexts() == [.messages] }
        type("Pecans", composer)
        XCTAssertEqual(account.lostTexts(), [.drafts, .messages])
        try await pause()
        // Read again, the message is one from before.
        try await restart()
        try await waitUntil("read") { isMarked() }
        XCTAssertEqual(account.lostTexts(), [.drafts, .messages])
        _ = log.taken()
    }

    func testWithoutAFileNothingIsSaidBeforeThePersonIsKnown() async throws {
        try await end()
        let gate = disk.hold(.look)
        try await start(user: nil)
        XCTAssertTrue(account.hasTexts(), "in doubt it is said")
        gate.open()
        try await waitUntil("answered") { !account.hasTexts() }
        // The folder is asked once for each workspace.
        try a.publish()
        app.scene(.active)
        try await quietWindow(0.05)
        XCTAssertEqual(disk.count(.look), app.accounts.count)
        app.leave.ask(.signOut, serverId: "a")
        try await waitUntil("signed out") { a.calls.contains("logout") }
        XCTAssertNil(app.leave.ask)
    }

    func testARemovalAfterTheServerHasEndedTheSessionTellsOfWhatIsKept() async throws {
        let (_, _, gate) = try await typed()
        try await sessionEnds()
        try await written()
        has("Walnuts")
        XCTAssertTrue(account.hasTexts())
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        XCTAssertEqual(app.leave.ask?.losses, [.drafts, .messages])
        app.leave.confirmed()
        try await waitUntil("removed") { app.accounts.count == 1 && disk.names.isEmpty }
        gate.open()
    }

    func testAfterASessionWithoutATextNothingIsSaid() async throws {
        try await sessionEnds()
        XCTAssertFalse(account.hasTexts())
        try await signIn("alice", 20)
        type("Walnuts", try await open().model.writing.composer)
        await account.signOut()
        XCTAssertFalse(account.hasTexts(), "after the own sign-out")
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
        try await pause()
        let answer = Gate()
        core.onRemove {
            await answer.pass()
            throw FfiError.Timeout
        }
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        XCTAssertEqual(app.leave.ask?.losses, [.drafts], "a message on its way is none")
        app.leave.confirmed()
        try await waitUntil("asked") { core.removals.count == 1 }
        // While the core is asked the file stays, and nothing more is written.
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

    func testWhatWasTypedJustNowIsOnTheDiskBeforeTheCoreRemoves() async throws {
        let answer = Gate()
        core.onRemove {
            await answer.pass()
            throw FfiError.Timeout
        }
        type("Walnuts", try await open().model.writing.composer)
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        has("Walnuts", false)
        app.leave.confirmed()
        try await waitUntil("asked") { core.removals.count == 1 }
        has("Walnuts")
        answer.open()
        try await waitUntil("refused") { app.removing.isEmpty }
        _ = app.messages.current.map { app.messages.close($0.id) }
        _ = log.taken()
    }

    /// The sign-out before the removal shows in the middle of it: what was typed is neither written nor deleted for that.
    func testTheSignOutOfARemovalTouchesNothing() async throws {
        type("Walnuts", try await open().model.writing.composer)
        try await pause()
        let (a, answer) = (a!, Gate())
        core.onRemove {
            await answer.pass()
            throw FfiError.Timeout
        }
        a.onLogout {
            a.move(to: .signedOut(reason: nil))
            try a.publish()
        }
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("asked") { core.removals.count == 1 && account.state.me == nil }
        let (writes, deletions) = (disk.count(.write), disk.count(.delete))
        try await pause()
        XCTAssertEqual([disk.count(.write), disk.count(.delete)], [writes, deletions])
        has("Walnuts")
        answer.open()
        try await waitUntil("refused") { app.removing.isEmpty }
        XCTAssertEqual(app.screen, .login(id: "a"))
        XCTAssertEqual(app.messages.current?.text, Sentences.told(FfiError.Timeout))
        _ = app.messages.current.map { app.messages.close($0.id) }
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(log.taken().count, 1)
        try await written()
        has("Walnuts")
        XCTAssertEqual(disk.count(.delete), deletions)
        core.onRemove {}
        try await remove()
        try await waitUntil("removed") { app.accounts.count == 1 && disk.names.isEmpty }
        XCTAssertEqual(disk.count(.delete), deletions + 1)
    }

    /// The process ended before the file was gone.
    func testAStartDeletesWhatNobodyKnows() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        try Data("Pecans".utf8).write(to: disk.file("x.json"))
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
