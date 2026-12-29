import RustketCore
import XCTest

@testable import RustketKit

/// A changed edit outlives the process by the rules of a draft, in a whole app over a real folder.
@MainActor
final class KeptEditsTests: EditTestCase {
    private func discard(line: UInt = #line) throws {
        model.endEdit()
        model.answer(try XCTUnwrap(edit.question, line: line).id, yes: true)
    }

    // Over new starts

    func testAnEditSurvivesARestoreAndNeverBecomesTheSavedDraft() async throws {
        try await enter()
        field.type("Walnuts")
        try await begin()
        change("Pecans")
        XCTAssertTrue(isMarked())
        has("Pecans", false)
        try await pause()
        for text in ["Walnuts", "Pecans", "old"] { has(text) }
        try await restart()
        try await waitUntil("marked") { isMarked() }
        try await enter()
        shows("Pecans", edit: true)
        XCTAssertTrue(composer.text == "Walnuts")
        XCTAssertEqual(room.count("source m"), 0)
        XCTAssertNil(edit.error)
        try await save()
        XCTAssertEqual(edits.saves, [.init(message: "m", text: "Pecans", base: "old")])
        shows("Walnuts", edit: false)
        try await written()
        has("Pecans", false)
        has("Walnuts")
    }

    /// What the core has as the room's draft is the composer's alone.
    func testTheCoresDraftIsNeverTheEditedTextAndLeavingTheRoomKeepsAChangedEdit() async throws {
        try await enter()
        field.type("Walnuts")
        try await begin()
        change("Pecans")
        try await pause()
        let room = room!
        leaveRoom()
        try await waitUntil("detached") { room.count("detach") == 1 }
        XCTAssertTrue(room.drafts.contains("Walnuts"))
        XCTAssertEqual(room.drafts.filter { $0 != "Walnuts" }.count, 0)
        try await enter()
        shows("Pecans", edit: true)
    }

    func testARestoredEditKeepsItsBaseWhereBothFit() async throws {
        let most = KeptTexts.longest
        for (base, text, isKept) in [(most, most, true), (most + 1, 5, false), (5, most + 1, false)] {
            let edit = kept("m", String(repeating: "a", count: base), String(repeating: "b", count: text))
            let bytes = try KeptTexts(user: "alice", edits: [Chat(rid: "r1"): [edit]]).encoded()
            XCTAssertEqual(bytes != nil, isKept, "\(base), \(text)")
        }
        try await enter()
        try await begin()
        field.type(String(repeating: "b", count: most))
        try await pause()
        XCTAssertEqual(disk.names, [])
        XCTAssertTrue(isMarked())
        XCTAssertEqual(edit.text.count, most + 3)
        XCTAssertFalse(edit.isOnDisk)
    }

    func testAnUnchangedEditIsNeitherKeptNorMarked() async throws {
        try await enter()
        try await begin()
        try await pause()
        XCTAssertFalse(isMarked())
        XCTAssertEqual(disk.names, [])
        field.type("x")
        XCTAssertTrue(isMarked())
        try await pause()
        has("oldx")
        field.deleteLast()
        XCTAssertFalse(isMarked())
        try await written()
        XCTAssertEqual(disk.names, [])
    }

    func testAnEditWithoutABaseSaysAtOnceThatItReplacesWhateverIsThere() async throws {
        try await restart {
            try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): [kept("m", nil, "Pecans")]]))
        }
        try await waitUntil("read") { isMarked() }
        try await enter()
        shows("Pecans", edit: true)
        XCTAssertEqual(error(), Texts.english.resolve(L10n.mobile_composer_edit_changed))
        try await save()
        XCTAssertEqual(edits.saves, [.init(message: "m", text: "Pecans", base: nil)])
        shows("", edit: false)
    }

    func testWhoeverLeavesTheAppHasItOnTheDiskWithItsWord() async throws {
        try await enter()
        try await begin()
        field.type(" ")
        field.compose("Pecan")
        app.scene(.inactive)
        try await waitUntil("written") { disk.holds("old Pecan") }
        app.scene(.active)
        field.choose("Pecans")
        let task = try XCTUnwrap(app.scene(.background))
        await task.value
        has("old Pecans")
    }

    // A file that is read late

    func testAnEditFromBeforeStandsInFrontOfWhatWasTypedSince() async throws {
        let table: [(message: String, types: String, shows: String, then: String?)] = [
            ("m", "", "Pecans", nil), ("m", "Walnuts", "Pecans\noldWalnuts", nil), ("n", "", "old", "Pecans"),
            ("n", "Walnuts", "oldWalnuts", "Pecans"),
        ]
        for (number, one) in table.enumerated() {
            try await end()
            try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): [kept("m", "first", "Pecans")]]))
            let gate = disk.hold(.read)
            try await start()
            try await enter()
            try await begin(one.message)
            field.type(one.types)
            gate.open()
            try await waitUntil("read \(number)") { isMarked() }
            shows(one.shows, edit: true)
            try await written()
            has("Pecans")
            if let then = one.then {
                if edit.isChanged { try discard() } else { model.endEdit() }
                shows(then, edit: true)
                XCTAssertEqual(edit.message, "m")
            }
            try await save()
            XCTAssertTrue(edits.saves.last?.base == "first", "number \(number)")
            shows("", edit: false)
            try await written()
            XCTAssertEqual(disk.names, [], "number \(number)")
            field.ends()
        }
    }

    // Who has it

    func testTheSamePersonFindsItAgainAndAnotherOneNothing() async throws {
        for (user, finds) in [("alice", true), ("bob", false)] {
            if model != nil { leaveRoom() }
            try await enter()
            if !edit.isOpen { try await begin() }
            change("Pecans")
            let (old, gate, count) = (edit, edits.hold(), edits.saves.count)
            field.send()
            try await saves(count + 1)
            a.move(to: .signedOut(reason: .forceLogout))
            try a.publish()
            try await waitUntil("signed out") { app.places.isEmpty }
            XCTAssertFalse(old.isOpen)
            shows("", edit: false)
            gate.open()
            a.set(Records.state(user == "alice" ? 20 : 40, phase: .signedIn, connection: .online, user: user))
            try a.publish()
            try await waitUntil("signed in") { app.account("a")?.state.phase == .signedIn }
            try await written()
            has("Pecans", finds)
            try await waitUntil("marked") { isMarked() == finds }
            field.ends()
            try await enter()
            shows(finds ? "Pecans" : "", edit: finds)
        }
        XCTAssertNil(told())
    }

    /// The file cannot be read yet when the session ends: both edits are there afterwards, the newer one open.
    func testASessionThatEndsBeforeTheFileIsReadLosesNoEdit() async throws {
        try await end()
        try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): [kept("m", "first", "Pecans")]]))
        let gate = disk.hold(.read)
        try await start()
        try await enter()
        try await begin("n")
        field.type("x")
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { app.places.isEmpty && account.state.me == nil }
        field.ends()
        a.set(Records.state(20, phase: .signedIn, connection: .online, user: "alice"))
        try a.publish()
        try await waitUntil("signed in") { account.state.me != nil }
        gate.open()
        try await waitUntil("read") { isMarked() }
        try await enter()
        shows("oldx", edit: true)
        try discard()
        shows("Pecans", edit: true)
    }

    func testTheQuestionAtTheSignOutCountsItAsADraft() async throws {
        try await enter()
        XCTAssertEqual(account.lostTexts(), [])
        try await begin()
        XCTAssertEqual(account.lostTexts(), [])
        change("Pecans")
        XCTAssertEqual(account.lostTexts(), [.drafts])
        try await pause()
        leaveRoom()
        XCTAssertEqual(account.lostTexts(), [.drafts])
        try await restart()
        try await waitUntil("read") { isMarked() }
        XCTAssertEqual(account.lostTexts(), [.drafts])
    }

    func testTheEditOfAMissingRoomGoesAfterThirtyDays() async throws {
        let day: Int64 = 24 * 3600 * 1000
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let texts = KeptTexts(
            user: "alice",
            edits: [
                Chat(rid: "general"): [kept("m", "a", "Walnuts", at: now - 90 * day)],
                Chat(rid: "gone"): [kept("m", "a", "Pecans", at: now - 31 * day)],
                Chat(rid: "lately"): [kept("m", "a", "Almonds", at: now - 29 * day)],
            ])
        try await restart { try put(texts) }
        try await waitUntil("read") { isMarked() }
        a.set(list(4, "general", "random"))
        try a.publish()
        try await waitUntil("gone") { !disk.holds("Pecans") }
        has("Walnuts")
        has("Almonds")
    }

    // The disk

    func testAFullDiskIsSaidOverTheField() async throws {
        try await enter()
        try await begin()
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        change("Pecans")
        XCTAssertNil(model.composerNote)
        try await pause()
        XCTAssertEqual(
            model.composerNote, ComposerNote(kind: .kept, text: L10n.mobile_composer_kept_until_closed))
        // Nowhere else, as long as that is seen.
        XCTAssertNil(told())
        leaveRoom()
        app.scene(.inactive)
        try await written()
        XCTAssertNil(told())
        app.scene(.active)
        disk.refuseWrites(nil)
        app.scene(.inactive)
        app.scene(.active)
        try await waitUntil("written") { disk.holds("Pecans") }
        try await enter()
        // The model hears of the write a moment after the disk has it.
        try await waitUntil("told no more") { model.composerNote == nil }
        // Of one that was left before the disk refused no field has told.
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        field.type("!")
        leaveRoom()
        try await pause()
        XCTAssertNotNil(told())
        _ = log.taken()
    }

    func testTheNoteOfAnOpenEditIsItsOwn() async throws {
        try await enter()
        composer.restore(Written("Walnuts"))
        try encrypted(10)
        try await waitUntil("known") { composer.isInMemoryOnly }
        XCTAssertNotNil(model.composerNote)
        try encrypted(11, "general", false)
        try await begin()
        XCTAssertTrue(edit.isOpen)
        edits.fail(FfiError.Timeout)
        change("new")
        try await save()
        XCTAssertEqual(
            model.composerNote, ComposerNote(kind: .error, text: L10n.mobile_composer_edit_maybe_saved))
    }

    // Encrypted rooms

    func testOfARoomThatIsEncryptedNothingLiesOnTheDisk() async throws {
        for byList in [true, false] {
            try await enter()
            try await begin()
            change("Pecans")
            try await pause()
            has("Pecans")
            // A write that waits when the news comes has nothing of the room either.
            change("Hazelnuts")
            let gate = disk.hold(.write)
            app.scene(.inactive)
            app.scene(.active)
            try await waitUntil("at the gate") { disk.calls.last == .write }
            if byList { try encrypted(10) } else { try await publish(encrypted: true) }
            try await waitUntil("known") { edit.keptNote == L10n.mobile_composer_kept_memory }
            gate.open()
            try await written()
            XCTAssertEqual(disk.names, [])
            shows("Hazelnuts", edit: true)
            XCTAssertTrue(isMarked())
            field.type("!")
            try await pause()
            XCTAssertEqual(disk.names, [])
            leaveRoom()
            try await enter()
            shows("Hazelnuts!", edit: true)
            field.ends()
            try await restart()
        }
    }

    /// No write works, but a deletion does.
    func testAFullDiskKeepsNothingOfARoomThatIsEncrypted() async throws {
        try await enter()
        try await begin()
        change("Pecans")
        try await pause()
        disk.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        try encrypted(10)
        try await waitUntil("gone") { disk.names.isEmpty }
        shows("Pecans", edit: true)
        _ = log.taken()
    }

    /// Encrypted while the app was away.
    func testTheFileIsReadAndTheRoomIsEncryptedByNow() async throws {
        try await end()
        try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): [kept("m", "old", "Pecans")]]))
        let gate = disk.hold(.read)
        try await start()
        try encrypted(10)
        try await waitUntil("the list") { account.rooms.shown.row("general")?.encrypted == true }
        gate.open()
        try await waitUntil("read") { isMarked() }
        try await written()
        XCTAssertEqual(disk.names, [])
        try await enter()
        shows("Pecans", edit: true)
        XCTAssertEqual(edit.keptNote, L10n.mobile_composer_kept_memory)
    }

    func testWhileTheEncryptionIsNotKnownNothingNewIsWritten() async throws {
        try await enter()
        try await begin()
        change("Pecans")
        try await pause()
        try await publish(send: .encryptionRequired(block: .roomUnknown))
        field.type(" Hazelnuts")
        try await pause()
        has("Pecans")
        has("Hazelnuts", false)
        try await publish()
        try await waitUntil("written") { disk.holds("Pecans Hazelnuts") }
    }

    /// Of two, the other one stays.
    func testAnEditThatEndsWhileTheEncryptionIsNotKnownLeavesTheFile() async throws {
        let two = [kept("m", "old", "Pecans"), kept("n", "other", "Walnuts")]
        try await restart { try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): two])) }
        try await waitUntil("read") { isMarked() }
        try await enter()
        shows("Pecans", edit: true)
        try await publish(send: .encryptionRequired(block: .roomUnknown))
        try discard()
        shows("Walnuts", edit: true)
        try await written()
        has("Pecans", false)
        has("Walnuts")
    }

    // How it leaves the disk

    func testAnEditThatHasEndedLeavesTheDiskWithoutAPause() async throws {
        try await enter()
        try await begin()
        change("Pecans")
        try await pause()
        has("Pecans")
        try await save()
        try await waitUntil("gone") { !disk.holds("Pecans") }
    }

    func testAWordAtTheEndOfAFieldGetsToTheDisk() async throws {
        try await enter()
        try await begin()
        field.compose("Pecans")
        clock.advance(by: TextStore.pause)
        try await waitUntil("written") { disk.holds("Pecans") }
        try await quietWindow(0.05)
        field.compose("Walnuts")
        field.ends()
        clock.advance(by: TextStore.pause)
        try await waitUntil("written again") { disk.holds("Walnuts") }
    }

    func testANewEditOfAMissingRoomStaysBesideAnOldOne() async throws {
        let day: Int64 = 24 * 3600 * 1000
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let two = [kept("m", "a", "Pecans", at: now - 31 * day), kept("n", "a", "Walnuts", at: now - day)]
        let other = [kept("m", "a", "Almonds", at: now - 31 * day)]
        let here = [kept("m", "a", "Pistachios")]
        try await restart {
            try put(
                KeptTexts(
                    user: "alice",
                    edits: [Chat(rid: "both"): two, Chat(rid: "gone"): other, Chat(rid: "general"): here]))
        }
        try await waitUntil("read") { isMarked() }
        a.set(list(4, "general", "random"))
        try a.publish()
        try await waitUntil("gone") { !disk.holds("Almonds") }
        has("Walnuts")
    }

    /// Thirty days are counted from its own last change.
    func testAnEditKeepsItsTimeWhenAnotherTextIsChanged() async throws {
        let two = [kept("m", "old", "Pecans", at: 7), kept("n", "other", "Walnuts", at: 8)]
        try await restart { try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): two])) }
        try await waitUntil("read") { isMarked() }
        try await enter()
        field.type("!")
        try await pause()
        has("Pecans!")
        let texts = try KeptTexts(decoding: Data(contentsOf: files!.file("a.json")))
        XCTAssertEqual(texts.edits[Chat(rid: "general")]?.last?.at, 8)
    }

    // The end of the session

    func testAfterTheEndOfTheSessionNoWaitingEditIsShown() async throws {
        let two = [kept("m", "old", "Pecans"), kept("n", "other", "Walnuts")]
        try await restart { try put(KeptTexts(user: "alice", edits: [Chat(rid: "general"): two])) }
        try await waitUntil("read") { isMarked() }
        try await enter()
        let edit = edit
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { account.state.me == nil }
        try await quietWindow(0.05)
        XCTAssertFalse(edit.isOpen)
    }

    func testAnEditOfASessionThatHasEndedCounts() async throws {
        try await enter()
        try await begin()
        change("Pecans")
        try await pause()
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { account.state.me == nil }
        XCTAssertFalse(account.lostTexts().isEmpty)
    }
}
