import RustketCore
import XCTest

@testable import RustketKit

/// Drafts that outlive the process, in a whole app over a real folder.
@MainActor
final class KeptDraftsTests: KeptTextsTestCase {
    func testADraftIsThereAfterANewStart() async throws {
        let (model, room) = try await open()
        type("Walnuts", model.writing.composer)
        has("Walnuts", false)
        XCTAssertTrue(isMarked())
        try await pause()
        has("Walnuts")
        try await waitUntil("the core has it") { room.drafts == ["Walnuts"] }
        try await restart()
        // In the list before the room is opened.
        try await waitUntil("marked") { isMarked() }
        XCTAssertFalse(isMarked("random"))
        let (after, next) = try await open()
        XCTAssertTrue(after.writing.composer.text == "Walnuts")
        XCTAssertNil(after.writing.composer.note)
        XCTAssertTrue(next.drafts == ["Walnuts"])
        try await quietWindow(0.1)
        XCTAssertEqual(next.count("send"), 0)
        // Emptied: at once for the core, and no file is left.
        type("", after.writing.composer)
        XCTAssertTrue(next.drafts == ["Walnuts", ""])
        XCTAssertFalse(isMarked())
        try await pause()
        XCTAssertEqual(disk.names, [])
        XCTAssertEqual(log.lines, [])
    }

    /// Somebody who types without a pause loses no more than the last half second.
    func testTypingIsWrittenEveryHalfSecond() async throws {
        let (model, _) = try await open()
        type("one", model.writing.composer)
        clock.advance(by: .milliseconds(300))
        type("one two", model.writing.composer)
        clock.advance(by: .milliseconds(200))
        try await waitUntil("written") { disk.holds("one two") }
        XCTAssertEqual(disk.count(.write), 1)
        type("one two three", model.writing.composer)
        try await quietWindow(0.05)
        XCTAssertEqual(disk.count(.write), 1)
        clock.advance(by: TextStore.pause)
        try await waitUntil("written again") { disk.holds("one two three") }
    }

    /// With a word that is still being composed.
    func testWhoeverLeavesTheAppHasItOnTheDisk() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        composer.typed("Wal", base: 0, withWord: "Walnu")
        app.scene(.inactive)
        try await waitUntil("written") { disk.holds("Walnu") }
        XCTAssertTrue(room.drafts == ["Wal"])
        app.scene(.active)
        composer.typed("Walnuts", base: composer.version)
        let gate = disk.hold(.write)
        let task = try XCTUnwrap(app.scene(.background))
        let end = FakeLife.Outcome { await task.value }
        try await waitUntil("suspended") { core.life.calls.last == "suspend" }
        try await quietWindow(0.05)
        XCTAssertNil(end.value, "the background waits for the disk")
        gate.open()
        try await waitUntil("over") { end.value != nil }
        has("Walnuts")
    }

    func testWhatIsTypedBeforeTheFileWasReadStandsBehindIt() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        try await end()
        let gate = disk.hold(.read)
        try await start()
        let composer = try await open().model.writing.composer
        type("Pecans", composer)
        XCTAssertFalse(isMarked(), "nothing is known yet")
        XCTAssertTrue(account.hasTexts(), "but in doubt it is said")
        clock.advance(by: TextStore.pause)
        try await quietWindow(0.05)
        XCTAssertEqual(disk.count(.write), 0)
        gate.open()
        try await waitUntil("read") { isMarked() }
        XCTAssertTrue(composer.text == "Walnuts\nPecans")
        try await written()
        has("Walnuts\\nPecans")
    }

    /// The core knows a workspace's own user only later.
    func testNothingIsShownBeforeTheUserIsKnown() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        for user in ["alice", "bob"] {
            has("Walnuts")
            try await end()
            try await start(user: nil)
            let composer = try await open().model.writing.composer
            try await quietWindow(0.05)
            XCTAssertEqual(disk.count(.read), 0)
            XCTAssertTrue(composer.text == "")
            XCTAssertFalse(isMarked())
            XCTAssertTrue(account.hasTexts(), "whoever it is, a file is there")
            type("Pecans", composer)
            a.set(Records.state(3, phase: .signedIn, connection: .online, user: user))
            try a.publish()
            try await waitUntil("marked") { isMarked() }
            XCTAssertTrue(composer.text == (user == "alice" ? "Walnuts\nPecans" : "Pecans"))
            try await written()
            has("Walnuts", user == "alice")
            has("Pecans")
        }
    }

    func testABrokenFileIsDeleted() async throws {
        try await restart { try Data("{\"v\":1,\"user\":\"ali".utf8).write(to: files!.file("a.json")) }
        try await waitUntil("read") { !account.hasTexts() }
        XCTAssertEqual(disk.names, [])
        XCTAssertEqual(log.taken(), ["texts not understood: DecodingError"])
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        XCTAssertEqual(disk.names, ["a.json"])
    }

    func testAFileThatCannotBeReadIsReadLater() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        func rights(_ rights: Int) throws {
            try FileManager.default.setAttributes(
                [.posixPermissions: rights], ofItemAtPath: files!.file("a.json").path)
        }
        try await restart { try rights(0) }
        try await waitUntil("refused") { !log.lines.isEmpty }
        XCTAssertEqual(log.taken().count, 1)
        let composer = try await open().model.writing.composer
        type("Pecans", composer)
        try await pause()
        XCTAssertEqual(disk.count(.write), 0, "nothing is written over it")
        XCTAssertTrue(account.hasTexts())
        app.scene(.inactive)
        try rights(0o600)
        app.scene(.active)
        try await waitUntil("read") { composer.text == "Walnuts\nPecans" }
        try await written()
        has("Walnuts\\nPecans")
        XCTAssertEqual(log.lines, [])
    }

    /// A message that goes out meanwhile does not take the place of what nobody could read.
    func testAMessageWhileTheFileCannotBeRead() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        let path = disk.file("a.json").path
        try await restart {
            try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: path)
        }
        try await waitUntil("refused") { !log.taken().isEmpty }
        let (after, room) = try await open()
        tap("Pecans", after.writing.composer)
        try await waitUntil("a row") { room.snapshot().onItsWay.count == 1 }
        try await written()
        XCTAssertEqual(disk.count(.write), 0)
        try room.settle("own-1")
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: path)
        has("Walnuts")
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("read") { after.writing.composer.text == "Walnuts" }
        _ = log.taken()
    }

    func testATextThatIsTooLongStaysInMemory() async throws {
        let (model, _) = try await open()
        let composer = model.writing.composer
        type(String(repeating: "x", count: KeptTexts.longest), composer)
        try await pause()
        XCTAssertGreaterThan(disk.bytes.count, KeptTexts.longest)
        type(String(repeating: "x", count: KeptTexts.longest + 1), composer)
        try await pause()
        XCTAssertEqual(disk.names, [])
        XCTAssertEqual(composer.text.count, KeptTexts.longest + 1)
        XCTAssertTrue(isMarked())
    }

    /// Of a room that is missing from the whole list.
    func testTheTextsOfAMissingRoomGoAfterThirtyDays() async throws {
        let day: Int64 = 24 * 3600 * 1000
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let texts = KeptTexts(
            user: "alice",
            drafts: [
                Chat(rid: "general"): .init(text: "Walnuts", at: now - 90 * day),
                Chat(rid: "gone"): .init(text: "Pecans", at: now - 31 * day),
                Chat(rid: "lately"): .init(text: "Almonds", at: now - 29 * day),
            ], messages: [.init(chat: Chat(rid: "gone"), id: "m1", text: "Hazelnuts", at: now - 31 * day)])
        try await restart { try texts.encoded()!.write(to: files!.file("a.json")) }
        try await waitUntil("read") { isMarked() }
        // A search shows a part.
        a.set(
            RoomListSnapshot(
                revision: 3, filter: "x", loaded: true,
                sections: [RoomSection(id: "s", kind: nil, title: .verbatim(text: "x"), rooms: [], folded: nil)]))
        try a.publish()
        try await written()
        for text in ["Walnuts", "Pecans", "Almonds", "Hazelnuts"] { has(text) }
        a.set(list(4, "general", "random"))
        try a.publish()
        try await waitUntil("gone") { !disk.holds("Pecans") }
        for (text, there) in [("Walnuts", true), ("Almonds", true), ("Hazelnuts", false)] { has(text, there) }
    }

    /// The page has it; the list, as after a reload of the server's, has not.
    func testTheDraftOfAnOpenRoomStaysThoughTheListHasItNot() async throws {
        let texts = KeptTexts(user: "alice", drafts: [Chat(rid: "general"): .init(text: "Walnuts", at: 1)])
        try await restart { try texts.encoded()!.write(to: files!.file("a.json")) }
        try await waitUntil("read") { isMarked() }
        let composer = try await open().model.writing.composer
        a.set(list(10, "random"))
        try a.publish()
        try await waitUntil("the list") { account.rooms.shown.row("general") == nil }
        try await written()
        XCTAssertTrue(composer.text == "Walnuts")
        has("Walnuts")
    }

    /// The next try is made when the app is in front again, and a room that is opened meanwhile says it at once.
    func testAFullDiskIsToldUntilItTakesTheTexts() async throws {
        func drawn() async throws -> RoomModel {
            let model = try await open().model
            model.draw(in: Records.setting())
            try await waitUntil("drawn") { model.header != nil }
            return model
        }
        let model = try await drawn()
        type("Walnuts", model.writing.composer)
        try await pause()
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        type("Walnuts, pecans", model.writing.composer)
        try await pause()
        let kept = ComposerNote(kind: .kept, text: L10n.mobile_composer_kept_until_closed)
        XCTAssertEqual(model.composerNote, kept)
        leave()
        let after = try await drawn()
        XCTAssertEqual(after.composerNote, kept)
        XCTAssertEqual(log.taken().count, 1)
        app.scene(.inactive)
        try await written()
        XCTAssertEqual(after.composerNote, kept)
        disk.refuseWrites(nil)
        app.scene(.active)
        try await waitUntil("written") { disk.holds("Walnuts, pecans") && after.composerNote == nil }
    }

    // Encrypted rooms

    /// No write works, but a deletion does.
    func testAFullDiskKeepsNothingOfARoomThatIsEncrypted() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        type("Pecans", try await self.model("random").writing.composer)
        try await pause()
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        try encrypted(10)
        try await waitUntil("gone") { disk.names.isEmpty }
        try await written()
        XCTAssertTrue(model.writing.composer.text == "Walnuts")
        disk.refuseWrites(nil)
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("written") { disk.holds("Pecans") }
        has("Walnuts", false)
        _ = log.taken()
    }

    /// Another room beside "general".
    private func model(_ rid: String) async throws -> RoomModel {
        leave()
        app.open(.room(rid: rid))
        let model = try XCTUnwrap(app.room(rid))
        try await waitUntil("open") { model.phase == .open }
        return model
    }

    func testOfARoomThatIsEncryptedNothingLiesOnTheDisk() async throws {
        for byList in [true, false] {
            let (model, room) = try await open()
            let composer = model.writing.composer
            type("Walnuts", composer)
            try await pause()
            has("Walnuts")
            XCTAssertNil(composer.keptNote)
            // A write that waits when the news comes has nothing of the room either.
            type("Walnuts and pecans", composer)
            let gate = disk.hold(.write)
            app.scene(.inactive)
            app.scene(.active)
            try await waitUntil("at the gate") { disk.calls.last == .write }
            if byList {
                try encrypted(10)
            } else {
                let now = room.snapshot()
                try room.publish(Records.changed(now, header: Records.header(encrypted: true)))
            }
            try await waitUntil("known") { composer.keptNote == L10n.mobile_composer_kept_memory }
            XCTAssertTrue(composer.text == "Walnuts and pecans")
            XCTAssertTrue(isMarked())
            XCTAssertTrue(room.drafts.last == "")
            gate.open()
            try await written()
            XCTAssertEqual(disk.names, [])
            type("Walnuts, pecans, almonds", composer)
            try await pause()
            XCTAssertEqual(disk.names, [])
            XCTAssertTrue(room.drafts.last == "")
            // The next one begins anew.
            try await restart()
        }
    }

    /// Encrypted while the app was away.
    func testTheFileIsReadAndTheRoomIsEncryptedByNow() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        try await end()
        let gate = disk.hold(.read)
        try await start()
        try encrypted(10)
        try await waitUntil("the list") { account.rooms.shown.row("general")?.encrypted == true }
        gate.open()
        try await waitUntil("read") { isMarked() }
        try await written()
        XCTAssertEqual(disk.names, [])
        let (after, room) = try await open()
        XCTAssertTrue(after.writing.composer.text == "Walnuts")
        XCTAssertEqual(after.writing.composer.keptNote, L10n.mobile_composer_kept_memory)
        XCTAssertTrue(room.drafts.allSatisfy(\.isEmpty))
    }

    /// The header does not say "encrypted" yet, but no plain text may go out.
    func testWhileTheEncryptionIsNotKnownNothingNewIsWritten() async throws {
        let (model, room) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        let unknown = Records.header(send: .encryptionRequired(block: .roomUnknown))
        try room.publish(Records.changed(room.snapshot(), header: unknown))
        try await waitUntil("told") { room.drafts.last == "" }
        type("Walnuts and pecans", model.writing.composer)
        try await pause()
        has("Walnuts")
        has("pecans", false)
        XCTAssertTrue(room.drafts.last == "")
        try room.publish(Records.changed(room.snapshot(), header: Records.header()))
        try await waitUntil("written") { disk.holds("Walnuts and pecans") }
    }

    /// What was written stays, also when the room becomes unsure before the disk has answered.
    func testARoomThatIsNotKnownWhenTheDiskAnswers() async throws {
        let (model, room) = try await open()
        model.draw(in: Records.setting())
        type("Walnuts", model.writing.composer)
        let gate = disk.hold(.wrote)
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("the bytes") { disk.isWritten("Walnuts") }
        try room.publish(
            Records.timeline(
                typing: L10n.mobile_text(text: "x"), version: 50, send: .encryptionRequired(block: .roomUnknown)))
        try await waitUntil("told") { model.typing != nil }
        gate.open()
        try await written()
        XCTAssertGreaterThan(disk.count(.write), 1)
        has("Walnuts")
    }

    func testWhatIsKnownOfARoomComesAndGoes() async throws {
        let (model, room) = try await open()
        model.draw(in: Records.setting())
        let composer = model.writing.composer
        type("Walnuts", composer)
        try await pause()
        let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))
        func publish(_ header: RoomHeader) throws {
            try room.publish(Records.changed(room.snapshot(), header: header))
        }
        try publish(asks)
        try await waitUntil("told") { room.drafts.last == "" }
        type("Walnuts, pecans", composer)
        try await pause()
        has("pecans", false)
        try publish(Records.header())
        try await waitUntil("written") { disk.isWritten("Walnuts, pecans") }
        try publish(asks)
        try await waitUntil("told again") { room.drafts.last == "" }
        try await written()
        has("Walnuts, pecans")
        try publish(Records.header(send: .encryptionRequired(block: .locked), encrypted: true))
        try await waitUntil("said") { composer.keptNote != nil }
        try await written()
        XCTAssertEqual(disk.names, [])
        // Off again: nothing before the person has agreed.
        try publish(asks)
        try await quietWindow(0.05)
        try await written()
        XCTAssertEqual(disk.names, [])
        model.writing.agree(.roomOff)
        try await waitUntil("agreed") { model.header?.send == .allowed }
        // What stood there in an encrypted room stays off the disk, also in front of something new.
        type("Walnuts, pecans, almonds", composer)
        try await pause()
        try await written()
        XCTAssertEqual(disk.names, [])
        XCTAssertTrue(room.drafts.last == "")
        XCTAssertEqual(model.composerNote?.text, L10n.mobile_composer_kept_until_closed)
        // A new text is no secret.
        type("", composer)
        type("Zucchini", composer)
        try await pause()
        has("Zucchini")
        XCTAssertNil(composer.keptNote)
        clock.advance(by: CoreDraft.pause)
        try await waitUntil("the core has it") { room.drafts.last == "Zucchini" }
    }

    /// The header changes without another version, so a timeline from before cannot be told by it.
    func testALateTimelineMakesNoRoomPlainAgain() async throws {
        for isSecret in [true, false] {
            let send: SendAvailability =
                isSecret ? .encryptionRequired(block: .locked) : .askUnencrypted(why: .roomOff, keyLocked: false)
            let (model, room) = try await open(version: 2)
            model.draw(in: Records.setting())
            let composer = model.writing.composer
            type("Walnuts", composer)
            try await pause()
            try await waitUntil("the core has it") { room.drafts == ["Walnuts"] }
            type("Walnuts, pecans", composer)
            room.set(Records.timeline(version: 2, send: send, encrypted: isSecret))
            // Looks at the snapshot.
            model.writing.retry("none")
            try await waitUntil("known") { room.drafts.last == "" }
            try room.deliver(
                late: Records.marked(Records.timeline(version: 2), typing: L10n.mobile_text(text: "x")))
            try await waitUntil("drawn") { model.typing != nil }
            try await written()
            XCTAssertEqual(composer.keptNote != nil, isSecret)
            XCTAssertTrue(room.drafts.last == "")
            has("Walnuts", !isSecret)
            has("pecans", false)
            // One that says what holds now does.
            try room.publish(Records.timeline(version: 2))
            try await waitUntil("plain") { model.newest?.header.send == .allowed }
            if isSecret {
                try await pause()
                try await written()
                XCTAssertEqual(disk.names, [])
                XCTAssertEqual(model.composerNote?.text, L10n.mobile_composer_kept_until_closed)
            } else {
                try await waitUntil("written") { disk.holds("Walnuts, pecans") }
                XCTAssertNil(composer.keptNote)
            }
            type("", composer)
            try await pause()
            try await restart()
        }
    }

    func testNoTextIsPrinted() async throws {
        let (model, _) = try await open()
        type("Walnuts", model.writing.composer)
        try await pause()
        var printed = log.lines.joined()
        for value in [app!, account, model, model.writing, model.writing.composer, disk] as [Any] {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("Walnuts"))
    }
}
