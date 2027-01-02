import RustketCore
import XCTest

@testable import RustketKit

/// The field of an encrypted room, in a whole app over fakes. No failure prints a text.
@MainActor
final class SecretWritingTests: SecretTestCase {
    private func row(_ id: String, _ delivery: Delivery) -> MessageRow {
        Records.message(id, body: RowRecords.plain("words"), mine: true, delivery: delivery)
    }

    /// The rows as the room's header says it.
    private func drawsRows() {
        model.draw(
            in: TimelineSetting(
                zone: .gmt, now: { Records.noon },
                rows: {
                    RowContext($0, formats: RowRecords.formats(), texts: .english, me: "maya", now: Records.noon)
                }))
    }

    private func failedLine(_ id: String) -> FailedLine? {
        guard case .message(let row)? = model.view.item(TimelineLines.id(ofMessage: id)) else { return nil }
        return row.face(startsGroup: true).failed
    }

    // What the taps carry

    func testWhatIsTypedUnderTheClosedLockGoesOutEncryptedOnly() async throws {
        for thread in [nil, "t"] {
            try await enterSecret(thread: thread)
            XCTAssertEqual(writing.mark, FieldMark(isClosed: true, words: L10n.mobile_e2e_composer_encrypted))
            field.type("one")
            field.send()
            try await waitUntil("sent") { room.onlyEncrypted == [true] }
            try await waitUntil("its row") { !room.snapshot().onItsWay.isEmpty }
            leaveRoom()
            try await settles()
            try await waitUntil("let go of") { room.count("detach") == 1 }
        }
    }

    func testAPlainRoomAsksForNothing() async throws {
        try await enter()
        XCTAssertNil(writing.mark)
        field.type("one")
        field.send()
        try await waitUntil("sent") { room.onlyEncrypted == [false] }
        try await settles()
    }

    /// Two taps, the first of them under the lock: each counts for what was there.
    func testEachOfTwoTapsInTheLineHasItsOwn() async throws {
        try await enterSecret()
        try await become(Self.secret, [row("a", Self.failure), row("b", Self.failure)])
        let gate = Gate()
        room.onRetry { _ in await gate.pass() }
        writing.retry("a")
        try await waitUntil("at its call") { room.count("retry a") == 1 }
        writing.retry("b")
        try await become(Self.agreed)
        // The room changes while both are on their way.
        gate.open()
        try await waitUntil("both refused") { room.onlyEncryptedRetries == [true, true] && !writing.isRetrying("b") }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_composer_less_secret)
        XCTAssertNotNil(room.snapshot().unsent("a"))
        XCTAssertNotNil(room.snapshot().unsent("b"))
        writing.retry("a")
        try await waitUntil("a new tap") { room.onlyEncryptedRetries == [true, true, false] }
        try await waitUntil("it goes") { room.snapshot().onItsWay == ["a"] }
        try room.settle("a")
    }

    /// Under an edit, too, whose own field has no closed lock.
    func testARetryUnderAnEditCarriesTheLockOfTheRoom() async throws {
        try await enter()
        try await begin()
        try await become(Self.secret, [own, row("a", Self.failure)])
        XCTAssertNil(writing.mark)
        XCTAssertFalse(writing.button.onlyEncrypted)
        writing.retry("a")
        try await waitUntil("tried") { room.onlyEncryptedRetries == [true] }
        try await waitUntil("on its way") { room.snapshot().onItsWay == ["a"] }
        try room.settle("a")
    }

    func testATextThatWouldGoOutReadableIsBackInTheField() async throws {
        try await enterSecret()
        let gate = Gate()
        room.onSend { _ in await gate.pass() }
        field.type("one")
        field.send()
        try await waitUntil("at its call") { room.count("send") == 1 }
        field.type("two")
        try await become(Self.agreed)
        gate.open()
        try await waitUntil("back") { composer.state == .ready }
        shows("one\ntwo", edit: false)
        XCTAssertEqual(composer.error, L10n.mobile_composer_less_secret)
        XCTAssertNil(writing.mark)
        // The next tap is made without the lock.
        field.send()
        try await waitUntil("sent") { room.onlyEncrypted == [true, false] }
        try await settles()
    }

    /// The page has gone meanwhile: the text is the draft, of the room and of a thread.
    func testSoItIsWhenThePageHasGone() async throws {
        for thread in [nil, "t"] {
            try await enterSecret(thread: thread)
            let gate = Gate()
            let now = room!
            room.onSend { _ in
                await gate.pass()
                try now.publish(Records.changed(now.snapshot(), header: Records.header(sending: .agreed)))
            }
            field.type("one")
            field.send()
            try await waitUntil("at its call") { now.count("send") == 1 }
            let left = composer
            leaveRoom()
            gate.open()
            try await waitUntil("back") { !left.text.isEmpty }
            XCTAssertEqual(now.onlyEncrypted, [true])
            XCTAssertEqual(left.error, L10n.mobile_composer_less_secret)
            try await waitUntil("told") { app.messages.current != nil }
            _ = told()
            try await enter(thread: thread)
            XCTAssertTrue(field.text == "one")
            change("")
            leaveRoom()
        }
    }

    /// The core has another message on its way, of which the page has not heard yet: the text waits for its turn.
    func testATextThatWaitsInTheLineKeepsItsLock() async throws {
        try await enterSecret()
        versions += 1
        field.type("one")
        field.send()
        // Before its call, which comes in a later turn.
        room.set(Records.timeline([own, row("x", .sending)], version: versions, header: Self.secret))
        try await waitUntil("in the line") { room.snapshot().onItsWay == ["x"] && composer.state != .ready }
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("send"), 0)
        try await become(Self.agreed, [own, row("x", .sent)])
        try await waitUntil("refused") { room.onlyEncrypted == [true] && composer.state == .ready }
        XCTAssertEqual(composer.error, L10n.mobile_composer_less_secret)
        shows("one", edit: false)
    }

    /// While the older pages with a quote are loaded the room changes.
    func testATextThatWaitsForOlderPagesKeepsItsLock() async throws {
        try await enter()
        XCTAssertEqual(composer.choose(Quote(id: "old", atMs: 1, words: nil)), .added)
        let gate = Gate()
        room.onOlder { [room = room!] in
            await gate.pass()
            let now = room.snapshot()
            let old = Records.message("old", at: 1, body: RowRecords.plain("old"))
            try room.publish(
                Records.timeline([old] + now.rows, version: now.version + 1, from: 1, header: Self.agreed))
            return true
        }
        versions = 9000
        try room.publish(
            Records.timeline([own], more: true, version: versions, from: 10, header: Self.secret))
        try await waitUntil("drawn") { model.newest?.version == versions && writing.button.onlyEncrypted }
        field.type("one")
        field.send()
        XCTAssertEqual(composer.state, .loading)
        gate.open()
        try await waitUntil("refused") { room.onlyEncrypted == [true] && composer.state == .ready }
        XCTAssertEqual(composer.error, L10n.mobile_composer_less_secret)
        shows("one", edit: false)
        XCTAssertEqual(composer.quotes.map(\.id), ["old"])
    }

    // Held

    func testAHeldFieldTakesLettersAndSendsNothing() async throws {
        try await enterSecret()
        field.type("one")
        let version = field.version
        try await become(Self.loading, [row("a", Self.failure)])
        XCTAssertEqual(writing.line, .held)
        XCTAssertEqual(writing.mark?.isClosed, true)
        field.type(" two")
        field.compose("ni")
        XCTAssertEqual(field.version, version, "nothing is written into it")
        XCTAssertTrue(field.shown == "one twoni")
        field.choose("")
        field.send()
        writing.retry("a")
        try await quietWindow(0.05)
        XCTAssertEqual([room.count("send"), room.count("retry a")], [0, 0])
        XCTAssertFalse(writing.isRetrying("a"))
        XCTAssertNil(composer.error)
        try await become(Self.secret)
        XCTAssertTrue(field.shown == "one two")
        field.send()
        try await waitUntil("sent") { room.onlyEncrypted == [true] }
        try await settles()
    }

    /// The core can be ahead of the page: what the person sees counts.
    func testATapOnAHeldPageDoesNothingAlsoWhereTheCoreWouldTakeIt() async throws {
        try await enterSecret()
        field.type("one")
        try await become(Self.loading, [own, row("a", Self.failure)])
        room.set(Records.changed(room.snapshot(), header: Self.secret))
        field.send()
        writing.retry("a")
        try await quietWindow(0.05)
        XCTAssertEqual([room.count("send"), room.count("retry a")], [0, 0])
        shows("one", edit: false)
    }

    /// What goes before is on its way still when the keys go: the text waits for them in the line, and goes by the tap that
    /// it had.
    func testATextWhoseTurnComesWhileTheKeysLoadGoesOnceTheyAreThere() async throws {
        try await enterSecret()
        versions += 1
        field.type("one")
        field.send()
        room.set(Records.timeline([own, row("x", .sending)], version: versions, header: Self.secret))
        try await waitUntil("in the line") { room.snapshot().onItsWay == ["x"] && composer.state != .ready }
        try await become(Self.loading, [own, row("x", .sent)])
        try await quietWindow(0.05)
        XCTAssertEqual(composer.state, .taking)
        XCTAssertEqual(room.count("send"), 0)
        field.type("two")
        try await become(Self.secret)
        try await waitUntil("sent") { room.onlyEncrypted == [true] }
        try await settles()
        shows("two", edit: false)
        XCTAssertNil(composer.error)
    }

    func testARetryWhoseTurnComesWhileTheKeysLoadGoesOnceTheyAreThere() async throws {
        try await enterSecret()
        try await become(Self.secret, [row("a", Self.failure), row("x", .sending)])
        writing.retry("a")
        try await become(Self.loading, [row("a", Self.failure), row("x", .sent)])
        try await quietWindow(0.05)
        XCTAssertTrue(writing.isRetrying("a"))
        XCTAssertEqual(room.count("retry a"), 0)
        try await become(Self.secret)
        try await waitUntil("tried") { room.onlyEncryptedRetries == [true] }
        try await waitUntil("on its way") { room.snapshot().onItsWay == ["a"] }
        try room.settle("a")
        XCTAssertNil(app.messages.current)
    }

    /// As without a network: both say after a while that they did not go, while the keys still load.
    func testWhatWaitsTooLongForTheKeysSaysSo() async throws {
        try await enterSecret()
        try await become(Self.secret, [row("a", Self.failure), row("x", .sending)])
        writing.retry("a")
        try await become(Self.loading, [row("a", Self.failure), row("x", .sent)])
        try await pass(94_000)
        XCTAssertTrue(writing.isRetrying("a"))
        later(1000)
        try await waitUntil("the change") { !writing.isRetrying("a") }
        XCTAssertEqual(writing.line, .held)
        XCTAssertEqual(app.messages.current?.text, L10n.room_timeline_not_sent)
        _ = told()

        try await become(Self.secret)
        field.type("one")
        field.send()
        versions += 1
        room.set(
            Records.timeline([row("a", Self.failure), row("y", .sending)], version: versions, header: Self.secret))
        try await waitUntil("in the line") { room.snapshot().onItsWay == ["y"] && composer.state != .ready }
        try await become(Self.loading, [row("a", Self.failure), row("y", .sent)])
        later(96_000)
        try await waitUntil("the change") { composer.state == .ready }
        shows("one", edit: false)
        XCTAssertEqual(composer.error, L10n.room_timeline_not_sent)
        try await become(Self.secret)
        try await quietWindow(0.05)
        XCTAssertEqual([room.count("send"), room.count("retry a")], [0, 0])
    }

    /// The keys do not come: the line that closes says why, and the text stands beside it.
    func testATextThatWaitsForKeysThatDoNotComeIsBack() async throws {
        try await enterSecret()
        versions += 1
        field.type("one")
        field.send()
        room.set(Records.timeline([own, row("x", .sending)], version: versions, header: Self.secret))
        try await waitUntil("in the line") { room.snapshot().onItsWay == ["x"] && composer.state != .ready }
        try await become(Self.loading, [own, row("x", .sent)])
        try await become(Self.waiting)
        try await waitUntil("back") { composer.state == .ready }
        shows("one", edit: false)
        XCTAssertEqual(room.count("send"), 0)
        later(1000)
        try await waitUntil("the change") { writing.line != .held }
        XCTAssertEqual(writing.line, .closed(L10n.e2e_composer_waiting))
    }

    /// Its turn comes late: the core is not asked.
    func testACallWhoseTurnComesWhileTheKeysLoad() async {
        let out = FakeOut(Records.timeline([row("a", Self.failure)], header: Self.loading))
        var refused = 0
        do {
            _ = try await SendCall.send(Written(text: "one", quotes: [], onlyEncrypted: true), as: nil, on: out.room)
        } catch { refused += 1 }
        do { _ = try await SendCall.retry("a", onlyEncrypted: true, on: out.room) } catch { refused += 1 }
        XCTAssertEqual(refused, 2)
        XCTAssertEqual(out.room.onlyEncrypted + out.room.onlyEncryptedRetries, [])
    }

    /// Joined again, the stricter tap counts.
    func testATextThatComesBackKeepsTheLock() async {
        for (taken, since) in [(true, false), (false, true), (false, false)] {
            let back = Written.back(
                Written(text: "one", quotes: [], onlyEncrypted: taken),
                Written(text: "two", quotes: [], onlyEncrypted: since))
            XCTAssertEqual(back.onlyEncrypted, taken || since)
        }
    }

    func testAnEditAndAQuoteStandWhileTheKeysLoad() async throws {
        try await enter()
        XCTAssertNotNil(model.quote("q", atMs: 30))
        try await begin()
        change("new")
        try await become(Self.loading)
        XCTAssertTrue(edit.isOpen)
        XCTAssertFalse(model.canSaveEdit)
        XCTAssertNil(writing.mark)
        field.send()
        saveEdit()
        try await quietWindow(0.05)
        XCTAssertEqual(edits.saves.count, 0)
        XCTAssertNil(edit.question)
        XCTAssertNil(edit.error)
        shows("new", edit: true)
        XCTAssertEqual(composer.quotes.map(\.id), ["q"])
        try await become(Records.header())
        XCTAssertTrue(model.canSaveEdit)
        try await save()
    }

    /// A new message could be written there, but the edit not saved: "Save" is off, and over the field stands why.
    func testAnEditUnderWhichTheRoomIsEncryptedSaysWhyItCannotBeSaved() async throws {
        try await enter()
        try await begin()
        change("new")
        field.rested()
        let why = ComposerNote(kind: .refused, text: L10n.mobile_refusal_encrypted)
        for header in [Self.secret, Self.loading, Self.waiting, Self.secret] {
            try await become(header)
            try await pass(header == Self.waiting ? 500 : 2000)
            XCTAssertFalse(model.canSaveEdit)
            XCTAssertEqual(model.composerNote, why)
            field.tap()
            saveEdit()
            try await quietWindow(0.05)
            XCTAssertEqual(edits.saves.count, 0)
            XCTAssertNil(edit.error)
            XCTAssertNil(app.messages.current)
            shows("new", edit: true)
        }
        // A blank one asks for no deletion either.
        change("")
        saveEdit()
        XCTAssertNil(edit.question)
        change("new")
        var ear = NoteEar()
        for _ in 0..<2 { ear.next(model.composerNote, isBusy: false, isKeptNowhere: true) }
        XCTAssertEqual(ear.tell(), L10n.mobile_refusal_encrypted)
        ear.next(model.composerNote, isBusy: false, isKeptNowhere: true)
        XCTAssertNil(ear.tell())
        try await become(Self.agreed)
        XCTAssertTrue(model.canSaveEdit)
        try await save()
    }

    /// The tap came before the room was encrypted, and the call after.
    func testASaveOnItsWayIntoAnEncryptedRoomSaysWhy() async {
        XCTAssertEqual(
            ChangeFailure.why(FfiError.EncryptionRequired, send: .allowed), L10n.mobile_refusal_encrypted)
        XCTAssertEqual(
            ChangeFailure.why(FfiError.EncryptionRequired, send: .encryptionRequired(block: .locked)),
            L10n.e2e_composer_locked)
    }

    /// The core can be ahead of the page.
    func testASaveThatTheCoreWouldRefuseIsNotAsked() async throws {
        try await enter()
        try await begin()
        change("new")
        field.rested()
        room.set(Records.changed(room.snapshot(), header: Self.loading))
        field.tap()
        try await quietWindow(0.05)
        XCTAssertEqual(edits.saves.count, 0)
        XCTAssertFalse(edit.isSaving)
        XCTAssertNil(edit.error)
    }

    func testAMessageWaitsForItsQuotesAlsoWhileTheKeysLoad() async throws {
        try await enter()
        XCTAssertEqual(composer.choose(Quote(id: "old", atMs: 1, words: nil)), .added)
        let gate = Gate()
        versions = 9000
        room.onOlder { [room = room!] in
            await gate.pass()
            let now = room.snapshot()
            let old = Records.message("old", at: 1, body: RowRecords.plain("old"))
            try room.publish(
                Records.timeline([old] + now.rows, version: now.version + 1, from: 1, header: Self.loading))
            return true
        }
        try room.publish(Records.timeline([own], more: true, version: versions, from: 10, header: Self.secret))
        try await waitUntil("drawn") { model.newest?.version == versions && writing.button.onlyEncrypted }
        field.type("one")
        field.send()
        gate.open()
        try await waitUntil("held") { writing.line == .held }
        try await quietWindow(0.05)
        XCTAssertEqual(composer.state, .loading)
        XCTAssertEqual(room.count("send"), 0)
        try await become(Self.secret)
        try await waitUntil("sent") { room.onlyEncrypted == [true] }
        try await settles()
    }

    func testThatTheKeysLoadIsSaidAfterASecondOnce() async throws {
        try await enterSecret()
        field.type("one")
        try await become(Self.loading)
        XCTAssertNotEqual(model.composerNote?.kind, .keys)
        later(1000)
        try await waitUntil("the change") { model.composerNote?.kind == .keys }
        XCTAssertEqual(model.composerNote, ComposerNote(kind: .keys, text: L10n.e2e_account_state_loading))
        XCTAssertNil(model.note(behind: L10n.e2e_composer_waiting), "it is the field's")
        var ear = NoteEar()
        for _ in 0..<3 { ear.next(model.composerNote, isBusy: false, isKeptNowhere: composer.isKeptNowhere) }
        XCTAssertEqual(ear.tell(), L10n.e2e_account_state_loading)
        ear.next(model.composerNote, isBusy: false, isKeptNowhere: composer.isKeptNowhere)
        XCTAssertNil(ear.tell())
        try await become(Self.secret)
        XCTAssertNotEqual(model.composerNote?.kind, .keys)
    }

    private func connection(_ now: Connection, _ revision: UInt64) async throws {
        a.set(Records.state(revision, id: a.id, phase: .signedIn, connection: now, user: "alice"))
        try a.publish()
        try await waitUntil("the account has heard") { app.account(a.id)?.state.connection == now }
    }

    /// The account of the page tells of the connection.
    func testOfflineTheConnectionSpeaks() async throws {
        try await enterSecret()
        try await connection(.connecting, 900)
        try await become(Self.loading)
        try await pass(3000)
        XCTAssertNil(model.composerNote)
        try await connection(.online, 901)
        try await pass(999)
        XCTAssertNil(model.composerNote)
        later(1)
        try await waitUntil("the change") { model.composerNote?.kind == .keys }
    }

    /// The wish for the keyboard stays with a field that is back in time.
    func testAFieldThatIsBackInTimeLosesNothing() async throws {
        try await enterSecret()
        writing.asksForField()
        field.type("one")
        try await become(Self.waiting)
        XCTAssertEqual(writing.line, .held)
        XCTAssertNil(model.composerNote, "nothing stands over a field that only waits")
        try await pass(300)
        XCTAssertTrue(writing.wantsField)
        try await become(Self.secret)
        XCTAssertEqual(writing.line, .field)
        XCTAssertTrue(writing.wantsField)
        try await become(Self.waiting)
        later(1200)
        try await waitUntil("the change") { writing.line != .held }
        XCTAssertEqual(writing.line, .closed(L10n.e2e_composer_waiting))
        XCTAssertEqual(model.composerNote?.kind, .kept)
        XCTAssertFalse(writing.wantsField)
    }

    /// What stood there when the field began to wait stays: no lock comes for a second over a room that is readable.
    func testAReadableRoomThatClosesShowsNoClosedLock() async throws {
        let unknown = Records.header(send: .encryptionRequired(block: .roomUnknown))
        for (first, isClosed) in [(Self.agreed, false), (Records.header(), false), (Self.secret, true)] {
            try await enter()
            try await become(first)
            try await become(unknown)
            XCTAssertEqual(writing.line, .held)
            XCTAssertEqual(writing.mark?.isClosed == true, isClosed)
            XCTAssertEqual(writing.button.onlyEncrypted, isClosed)
            // The keys load: now it is an encrypted one.
            try await become(Self.loading)
            XCTAssertEqual(writing.mark?.isClosed, true)
            leaveRoom()
        }
    }

    /// A text that was typed in secret comes back by no undo once the field is another's.
    func testWhatWasTypedInSecretIsForgottenWithItsMark() async throws {
        // The room is readable, and nothing stands there.
        try await enterSecret()
        field.type("one")
        change("")
        let before = field.forgotten
        XCTAssertEqual(before, 0, "the field is a secret one still")
        try await become(Self.agreed)
        XCTAssertEqual(field.forgotten, 1)
        // The same with the question before it.
        try await become(Self.secret)
        try await become(Self.asks)
        XCTAssertEqual(field.forgotten, 1, "nobody has said yes yet")
        try await become(Self.agreed)
        XCTAssertEqual(field.forgotten, 2)
        // A text that stands there is a secret until it goes.
        try await become(Self.secret)
        field.type("two")
        try await become(Self.agreed)
        field.type("three")
        XCTAssertEqual(field.forgotten, 2)
        change("")
        XCTAssertEqual(field.forgotten, 3)
        field.type("four")
        change("")
        XCTAssertEqual(field.forgotten, 3)
    }

    /// A copy of a message that the server has not given back yet goes to no other device.
    func testACopyOfAMessageThatIsNotSentStaysHere() async throws {
        try await enterSecret()
        drawsRows()
        field.type("one")
        field.send()
        try await waitUntil("on its way") { room.snapshot().onItsWay.count == 1 }
        let id = try XCTUnwrap(room.snapshot().onItsWay.first)
        try await waitUntil("drawn") { model.copy(id) != nil }
        XCTAssertEqual(model.copy(id)?.staysHere, true, "on its way")
        for delivery in [Self.failure, .waiting(reason: .encryption)] {
            try await become(Self.secret, [own, row(id, delivery)])
            XCTAssertEqual(model.copy(id)?.staysHere, true)
            XCTAssertEqual(model.copy(own.id)?.staysHere, false, "it was sent readable")
        }
        // The room is not encrypted any more, and another one has failed there.
        try await become(Self.agreed, [own, row(id, Self.failure), row("plain", Self.failure)])
        XCTAssertEqual(model.copy(id)?.staysHere, true)
        XCTAssertEqual(model.copy("plain")?.staysHere, false)
        model.selectText(id)
        guard case .text(let text)? = model.over?.kind else { return XCTFail("no page") }
        XCTAssertTrue(text.staysHere)
    }

    // The lock turns

    func testALockThatOpensBesideATextRestsTheButtonAndIsToldOnce() async throws {
        try await enterSecret()
        field.type("one")
        field.rested()
        XCTAssertNil(writing.restsUntil)
        let before = writing.said?.id
        try await become(Self.agreed)
        XCTAssertNotNil(writing.restsUntil)
        XCTAssertNotEqual(writing.said?.id, before)
        XCTAssertEqual(
            writing.said?.words(.english),
            Texts.english.resolve(L10n.room_composer_placeholder_room_readable(room: "Lounge")))
        let told = writing.said?.id
        field.tap()
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("send"), 0, "it rests")
        try await become(Self.agreed, [own])
        XCTAssertEqual(writing.said?.id, told)
        field.send()
        try await waitUntil("sent") { room.onlyEncrypted == [false] }
        try await settles()
    }

    /// Of a yes the field that comes back speaks, too.
    func testALockThatOpensByAnAnswerIsToldToo() async throws {
        try await enterSecret()
        field.type("one")
        try await become(Self.asks)
        let before = writing.said?.id
        writing.agree(.roomOff)
        try await waitUntil("agreed") { writing.line == .field }
        XCTAssertNotEqual(writing.said?.id, before)
        XCTAssertNotNil(writing.restsUntil)
    }

    func testAnEmptyFieldTurnsWithoutAWord() async throws {
        try await enterSecret()
        field.rested()
        let before = writing.said?.id
        try await become(Self.agreed)
        XCTAssertNil(writing.restsUntil)
        XCTAssertEqual(writing.said?.id, before)
    }

    // "Send now"

    /// It sends unencrypted, and comes perhaps where another button was.
    func testSendNowOfARowThatWaitsForTheKeyRests() async throws {
        try await enterSecret()
        drawsRows()
        let waits = row("a", .waiting(reason: .roomKey))
        try await become(Self.secret, [waits])
        XCTAssertEqual(failedLine("a")?.actions.map(\.kind), [.discard])
        writing.retry("a")
        try await become(Self.agreed)
        let plain = Texts.english.resolve(L10n.cache_waiting_key_plain)
        try await waitUntil("drawn anew") { failedLine("a")?.text == plain }
        XCTAssertEqual(failedLine("a")?.actions.map(\.kind), [.retry, .discard])
        writing.retry("a")
        clock.advance(by: FieldTap.rest - .milliseconds(1))
        writing.retry("a")
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("retry a"), 0)
        clock.advance(by: .milliseconds(1))
        writing.retry("a")
        try await waitUntil("sent") { room.onlyEncryptedRetries == [false] }
        try await waitUntil("on its way") { room.snapshot().onItsWay == ["a"] }
        try room.settle("a")
        XCTAssertNil(app.messages.current)
    }

    /// The row waited for the connection as it was drawn.
    func testSendNowThatBecameAnotherOneDoesNothing() async throws {
        try await enter()
        try await become(Self.agreed, [row("a", .waiting(reason: .connection))])
        clock.advance(by: FieldTap.rest)
        room.set(Records.changed(room.snapshot(), rows: [row("a", .waiting(reason: .roomKey))]))
        writing.retry("a")
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("retry a"), 0)
    }

    func testASealedRowNeverGoesOutReadable() async throws {
        try await enterSecret()
        try await become(
            Self.agreed, [row("a", .failed(error: ErrorInfo(kind: .encryptionRequired, reason: nil)))])
        XCTAssertEqual(failedLine("a")?.reason, Texts.english.resolve(L10n.mobile_e2e_only_encrypted))
        XCTAssertEqual(failedLine("a")?.actions.map(\.kind), [.discard])
    }

    /// The server had refused it. Only the core's answer to a retry says that it is sealed: then "Retry" goes.
    func testARefusedRowThatIsSealedLosesItsRetry() async throws {
        try await enterSecret()
        drawsRows()
        try await become(Self.agreed, [row("a", Self.failure), row("b", Self.failure)])
        XCTAssertEqual(failedLine("a")?.actions.map(\.kind), [.retry, .discard])
        room.onRetry { _ in throw FfiError.EncryptionRequired }
        writing.retry("a")
        try await waitUntil("without a button") { failedLine("a")?.actions.map(\.kind) == [.discard] }
        XCTAssertEqual(failedLine("a")?.reason, Texts.english.resolve(L10n.mobile_e2e_only_encrypted))
        XCTAssertEqual(failedLine("b")?.actions.map(\.kind), [.retry, .discard])
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_e2e_only_encrypted)
        // Encrypted again it goes.
        try await become(Self.secret)
        XCTAssertEqual(failedLine("a")?.reason, failedLine("b")?.reason, "the server's refusal is the reason again")
        XCTAssertEqual(failedLine("a")?.actions.map(\.kind), [.retry, .discard])
    }

    // The table

    func testATapAsTheTableSaysIt() async throws {
        for (number, one) in try EncryptionTable.read().tap.enumerated() {
            let out = FakeOut(
                Records.timeline(
                    [row("a", Self.failure)],
                    header: one.now == .encrypted ? Self.secret : Self.agreed))
            let isClosed = one.lock == .closed
            var refused: (any Error)?
            do {
                switch one.tapped {
                case .send:
                    let message = Written(text: "one", quotes: [], onlyEncrypted: isClosed)
                    _ = try await SendCall.send(message, as: nil, on: out.room)
                case .retry: _ = try await SendCall.retry("a", onlyEncrypted: isClosed, on: out.room)
                }
            } catch { refused = error }
            XCTAssertEqual(refused == nil, one.then == .sent, one.name)
            XCTAssertEqual(
                refused.flatMap { SendFailure.lessSecret($0, onlyEncrypted: isClosed) }?.key, one.words, one.name)
            XCTAssertEqual(out.room.onlyEncrypted + out.room.onlyEncryptedRetries, [isClosed], "case \(number)")
        }
    }
}
