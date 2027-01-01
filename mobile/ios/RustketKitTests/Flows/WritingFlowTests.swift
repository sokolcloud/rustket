import RustketCore
import XCTest

@testable import RustketKit

/// Writing in a room of the mock server's scene `reading`: what goes out, what does not, and what is said of it.
@MainActor
final class WritingFlowTests: WritingFlowTestCase {
    func testAMessageGoesOutOnceWheneverTheSocketsHearOfIt() async throws {
        try await enterRoom()
        let texts = [("Morning, corner", MockServer.Echo.after), ("Tea at eleven?", .before), ("Biscuits too", .never)]
        for (number, (text, echo)) in texts.enumerated() {
            try await mock.echo(echo)
            try await mock.answer(.send, .hold)
            write(text)
            XCTAssertTrue(field.shown == "")
            try await mock.heard(number + 1, "POST", "/api/v1/chat.sendMessage")
            if echo == .before {
                // The sockets' word is the server's.
                let id = try await row(text, .sent)
                try await mock.answer(.send, .ok)
                try await quietWindow(0.2)
                let after = try await row(text, .sent)
                XCTAssertTrue(id == after)
            } else {
                let id = try await row(text, .sending)
                try await waitUntil("the send waits") { composer.state == .waiting }
                try await mock.answer(.send, .ok)
                let after = try await row(text, .sent)
                XCTAssertTrue(id == after)
            }
            try await ready()
        }
        XCTAssertEqual(composer.sent, 3)
        try await server(holds: texts.map(\.0), sent: texts.map { ($0.0, true) })
        timeEnded(3)
    }

    func testTheNextMessageWaitsForTheOneBefore() async throws {
        try await enterRoom()
        try await mock.answer(.send, .hold)
        write("First of all")
        try await row("First of all", .sending)
        type("And then")
        field.send()
        XCTAssertTrue(field.shown == "And then")
        XCTAssertFalse(composer.canSend)
        try await waitUntil("what it waits for") { composer.note == L10n.mobile_composer_waits }
        try await mock.answer(.send, .ok)
        try await row("First of all", .sent)
        try await ready()
        XCTAssertNil(composer.note)
        field.send()
        try await row("And then", .sent)
        try await server(holds: ["First of all", "And then"], sent: [("First of all", true), ("And then", true)])
    }

    func testTwoRetriesGoOutInTheOrderOfTheTaps() async throws {
        try await enterRoom()
        try await mock.answer(.send, .refused)
        var ids: [String] = []
        for text in ["Lorry is late", "Take the van"] {
            write(text)
            ids.append(try await row(text, .notSent))
            try await ready()
        }
        try await mock.answer(.send, .hold)
        room.writing.retry(ids[1])
        room.writing.retry(ids[0])
        XCTAssertTrue(room.writing.isRetrying(ids[0]))
        try await row("Take the van", .sending)
        try await arrived("Take the van")
        type("Or walk")
        field.send()
        XCTAssertTrue(field.shown == "Or walk")
        try await quietWindow(0.3)
        let count = try await mock.sent().count
        XCTAssertEqual(count, 3, "the second waits")
        try await row("Lorry is late", .notSent)
        try await mock.answer(.send, .ok)
        for text in ["Take the van", "Lorry is late"] { try await row(text, .sent) }
        try await ready()
        field.send()
        try await row("Or walk", .sent)
        try await server(
            holds: ["Take the van", "Lorry is late", "Or walk"],
            sent: [
                ("Lorry is late", false), ("Take the van", false), ("Take the van", true), ("Lorry is late", true),
                ("Or walk", true),
            ])
    }

    /// It is tried again at once, and in vain; then after a pause, or by "Send now".
    func testAnAnswerThatDoesNotComeIsWaitedForByTheCore() async throws {
        try await enterRoom()
        for (number, how) in [MockServer.Answer.cut, .error].enumerated() {
            let text = "Unsure number \(number)"
            try await mock.answer(.send, how)
            write(text)
            let id = try await row(text, .waits(.nextTry))
            try await ready()
            try await mock.answer(.send, .ok)
            room.writing.retry(id)
            let after = try await row(text, .sent)
            XCTAssertTrue(id == after)
            try await ready()
        }
        let (one, two) = ("Unsure number 0", "Unsure number 1")
        try await server(holds: [one, two], sent: [(one, false), (one, true), (two, false), (two, true)])
    }

    /// The server has it, and nobody told. The core asks for it before it would send it again.
    func testALostAnswerIsLookedUpByItself() async throws {
        try await enterRoom()
        try await mock.echo(.never)
        try await mock.answer(.send, .lost)
        write("Lost and found")
        let id = try await row("Lost and found", .sent)
        try await mock.heard(1, "GET", "/api/v1/chat.getMessage")
        try await ready()
        // A tap comes too late.
        room.writing.retry(id)
        room.writing.discard(id)
        try await quietWindow(0.3)
        XCTAssertNil(phone.app.messages.current)
        try await server(holds: ["Lost and found"], sent: [("Lost and found", true)])
    }

    func testWithoutAConnectionMessagesWaitAndGoOutInTheirOrder() async throws {
        try await enterRoom()
        try await mock.port(open: false)
        try await waitUntil("away", timeout: 30) { account.state.connection != .online }
        write("Down the well")
        let id = try await row("Down the well", .waits(.connection))
        // It holds up nothing.
        try await ready()
        write("After the bucket")
        try await row("After the bucket", .waits(.connection))
        try await ready()
        // "Send now" has nowhere to go: it waits on, and no ring stays.
        room.writing.retry(id)
        try await waitUntil("answered", timeout: 30) { !room.writing.isRetrying(id) && composer.state == .ready }
        try await row("Down the well", .waits(nil))
        phone.app.messages.close(phone.app.messages.current?.id ?? -1)
        let count = try await mock.sent().count
        XCTAssertEqual(count, 0)
        try await mock.port(open: true)
        account.reconnect()
        for text in ["Down the well", "After the bucket"] { try await row(text, .sent) }
        try await ready()
        XCTAssertNil(phone.app.messages.current)
        try await server(
            holds: ["Down the well", "After the bucket"],
            sent: [("Down the well", true), ("After the bucket", true)])
    }

    /// Nobody looks at the room, and its text is kept until the server has it.
    func testWhatWaitsGoesOutFromALeftRoom() async throws {
        try await enterRoom()
        try await mock.port(open: false)
        try await waitUntil("away", timeout: 30) { account.state.connection != .online }
        write("Up the ladder")
        try await row("Up the ladder", .waits(.connection))
        for _ in 0..<2 {
            leave()
            try await openRoom()
        }
        leave()
        try await quietWindow(0.2)
        XCTAssertNil(phone.app.messages.current)
        XCTAssertEqual(phone.core.count("detach"), 2, "one handle is enough")
        XCTAssertFalse(time.isRunning)
        try await mock.port(open: true)
        account.reconnect()
        try await waitUntil("let go of", timeout: 60) { phone.core.count("detach") == 3 }
        XCTAssertNil(phone.app.messages.current)
        try await server(holds: ["Up the ladder"], sent: [("Up the ladder", true)])
        XCTAssertEqual(account.lostTexts(), [])
    }

    func testARefusalByTheServer() async throws {
        try await enterRoom()
        for (number, how) in [MockServer.Answer.limit, .refused].enumerated() {
            let text = "Turned away \(number)"
            try await mock.answer(.send, how)
            write(text)
            // A limit ends by itself, and what is refused for good needs the person.
            let id = try await row(text, how == .limit ? .waits(nil) : .notSent)
            try await mock.answer(.send, .ok)
            room.writing.retry(id)
            try await row(text, .sent)
            try await ready()
        }
        let (one, two) = ("Turned away 0", "Turned away 1")
        try await server(holds: [one, two], sent: [(one, false), (one, true), (two, false), (two, true)])
    }

    /// "Send now" while a "Retry" is under way: it waits for its turn like any other.
    func testSendNowWaitsForItsTurn() async throws {
        try await enterRoom()
        try await mock.answer(.send, .refused)
        write("Never arrived")
        let first = try await row("Never arrived", .notSent)
        try await ready()
        try await mock.answer(.send, .cut)
        write("Not yet there")
        let second = try await row("Not yet there", .waits(.nextTry))
        try await ready()
        try await mock.answer(.send, .hold)
        room.writing.retry(first)
        room.writing.retry(second)
        try await row("Never arrived", .sending)
        XCTAssertTrue(room.writing.isRetrying(second))
        try await mock.answer(.send, .ok)
        for text in ["Never arrived", "Not yet there"] { try await row(text, .sent) }
        try await ready()
        XCTAssertNil(phone.app.messages.current)
        try await server(
            holds: ["Never arrived", "Not yet there"],
            sent: [
                ("Never arrived", false), ("Not yet there", false), ("Never arrived", true), ("Not yet there", true),
            ])
    }

    func testATextThatIsTooLongComesBack() async throws {
        try await enterRoom()
        try await mock.longest(20)
        let long = "Rather more than twenty letters"
        // The setting comes by the sockets: until then the server refuses it, and the row fails.
        while composer.error == nil {
            if field.shown.isEmpty { type(long) }
            field.send()
            try await ready()
        }
        XCTAssertEqual(composer.error, L10n.room_composer_too_long(count: 20))
        field.update()
        XCTAssertTrue(field.shown == long)
        // Typed on before the screen has written it back.
        field.isPrompt = false
        field.send()
        type("Briefly")
        try await waitUntil("back") { composer.state == .ready }
        field.type(".")
        field.update()
        XCTAssertTrue(field.shown == long + "\nBriefly.")
        XCTAssertTrue(composer.text == field.shown)
        let stored = try await mock.history(Self.quiet)
        XCTAssertFalse(stored.contains { $0.msg == long })
        phone.expectedLog = phone.log.lines
        XCTAssertEqual(Set(phone.expectedLog), ["message not taken: messageTooLong"])
    }

    func testACommandComesBackAndAPathGoesOut() async throws {
        try await enterRoom()
        phone.expectedLog = ["message not taken: refused"]
        write("/me waves")
        try await ready()
        XCTAssertTrue(field.shown == "/me waves")
        XCTAssertEqual(composer.error, L10n.mobile_refusal_command_not_sent)
        let none = try await mock.sent().count
        XCTAssertEqual(none, 0)
        composer.typed("", base: composer.version)
        field = FakeField(composer)
        write("/etc/hosts")
        try await row("/etc/hosts", .sent)
        try await server(holds: ["/etc/hosts"], sent: [("/etc/hosts", true)])
    }

    // Where nobody may write

    func testRoomsWithoutAField() async throws {
        try await start()
        let rooms: [(String, LocalizedText)] = [
            ("demo-notices", L10n.room_composer_block_read_only),
            ("demo-secret", L10n.mobile_room_no_encrypted_writing),
            ("demo-outside", L10n.room_composer_block_not_subscribed),
        ]
        for (rid, sentence) in rooms {
            if rid == "demo-outside" {
                phone.app.handleLink("rocketchat://room?host=\(mock.url)&path=channel%2Fguests")
                try await waitUntil("the room", timeout: 30) { phone.app.places == [.room(rid: rid)] }
                room = try XCTUnwrap(phone.app.room(rid))
                room.draw(in: Records.setting())
            } else {
                room = try await read(rid)
            }
            try await waitUntil("its sentence", timeout: 30) { ComposerLine.of(room.header) == .closed(sentence) }
            field = FakeField(composer)
            write("Forced in here")
            XCTAssertTrue(field.shown == "Forced in here")
            XCTAssertEqual(composer.state, .ready)
            leave()
        }
        try await quietWindow(0.3)
        let count = try await mock.sent().count
        XCTAssertEqual(count, 0)
    }

    /// With a text in the field and a failed row, each way there and back.
    func testARoomThatClosesWhileATextStandsThere() async throws {
        try await enterRoom()
        try await mock.answer(.send, .refused)
        write("Left lying about")
        let id = try await row("Left lying about", .notSent)
        try await ready()
        type("Half a thought")
        let states: [(MockServer.RoomState, LocalizedText)] = [
            (.ro, L10n.room_composer_block_read_only), (.muted, L10n.room_composer_block_muted),
            (.encrypted, L10n.mobile_room_no_encrypted_writing),
        ]
        for (state, sentence) in states {
            try await mock.state(Self.quiet, state, true)
            try await waitUntil("closed", timeout: 30) { ComposerLine.of(room.header) == .closed(sentence) }
            field.send()
            XCTAssertTrue(field.shown == "Half a thought")
            XCTAssertTrue(composer.text == "Half a thought")
            try await waitUntil("the row without it", timeout: 30) { !offers(.retry, id) }
            room.writing.retry(id)
            XCTAssertFalse(room.writing.isRetrying(id))
            XCTAssertTrue(offers(.discard, id))
            try await mock.state(Self.quiet, state, false)
            if state == .encrypted {
                try await question()
                XCTAssertFalse(offers(.retry, id))
                room.writing.agree(.roomOff)
            }
            try await waitUntil("open", timeout: 30) { ComposerLine.of(room.header) == .field }
            try await waitUntil("the row with it", timeout: 30) { offers(.retry, id) }
        }
        // An archived room leaves the list, and its page goes. The text waits.
        try await mock.state(Self.quiet, .archived, true)
        try await waitUntil("back at the list", timeout: 30) { phone.app.places.isEmpty }
        try await said(L10n.mobile_room_closed_gone)
        try await mock.state(Self.quiet, .archived, false)
        try await waitRow("in the list", Self.quiet) { _ in true }
        try await openRoom()
        XCTAssertTrue(field.shown == "Half a thought")
        try await mock.answer(.send, .ok)
        field.send()
        try await row("Half a thought", .sent)
        try await server(
            holds: ["Half a thought"], sent: [("Left lying about", false), ("Half a thought", true)])
    }

    private func question() async throws {
        try await waitUntil("the question", timeout: 30) { ComposerLine.of(room.header) == .question(.roomOff) }
    }

    /// The room is encrypted, and then it is not any more: nothing readable goes out before the person has agreed.
    func testARoomWhoseEncryptionIsSwitchedOffAsksFirst() async throws {
        try await enterRoom()
        type("Not a secret")
        for round in 0..<2 {
            try await mock.state(Self.quiet, .encrypted, true)
            try await waitUntil("encrypted", timeout: 30) {
                ComposerLine.of(room.header) == .closed(L10n.mobile_room_no_encrypted_writing)
            }
            // A yes to a question that does not stand.
            room.writing.agree(.roomOff)
            try await waitUntil("answered") { !room.writing.isAgreeing }
            XCTAssertEqual(phone.core.count("agree"), round)
            try await mock.state(Self.quiet, .encrypted, false)
            // Encryption that comes back takes the yes back.
            try await question()
            field.send()
            XCTAssertTrue(field.shown == "Not a secret")
            room.writing.agree(.roomOff)
            try await waitUntil("the field", timeout: 30) { ComposerLine.of(room.header) == .field }
            XCTAssertEqual(
                ComposerLine.placeholder(room.header),
                L10n.room_composer_placeholder_room_readable(room: "quiet-corner"))
        }
        XCTAssertTrue(field.shown == "Not a secret")
        try await quietWindow(0.3)
        let none = try await mock.sent().count
        XCTAssertEqual(none, 0, "the yes sends nothing")
        field.send()
        try await row("Not a secret", .sent)
        XCTAssertNil(phone.app.messages.current)
        try await server(holds: ["Not a secret"], sent: [("Not a secret", true)])
    }

    private func offers(_ kind: FailedAction.Kind, _ id: String) -> Bool {
        guard let item = room.view.item("m:\(id)"), case .message(let value) = item else { return false }
        for case .failed(let line) in value.face(startsGroup: true).parts {
            return line.actions.contains { $0.kind == kind && $0.isOn }
        }
        return false
    }

    /// Nothing plain goes into a room that was encrypted while the tap waited.
    func testARoomThatIsEncryptedWhileARetryWaits() async throws {
        try await enterRoom()
        try await mock.answer(.send, .refused)
        var ids: [String] = []
        for text in ["Quite public", "Not for them"] {
            write(text)
            ids.append(try await row(text, .notSent))
            try await ready()
        }
        try await mock.answer(.send, .hold)
        for id in ids { room.writing.retry(id) }
        try await row("Quite public", .sending)
        try await mock.state(Self.quiet, .encrypted, true)
        try await waitUntil("encrypted", timeout: 30) { now?.header.encryption.encrypted == true }
        XCTAssertTrue(room.writing.isRetrying(ids[1]))
        try await mock.answer(.send, .ok)
        try await row("Quite public", .sent)
        try await ready()
        try await row("Not for them", .notSent)
        XCTAssertNil(phone.app.messages.current)
        try await server(
            holds: ["Quite public"],
            sent: [("Quite public", false), ("Not for them", false), ("Quite public", true)])
    }

    // Discard, taps

    func testDiscardInEachState() async throws {
        try await enterRoom()
        try await mock.answer(.send, .refused)
        write("Thrown away")
        let id = try await row("Thrown away", .notSent)
        room.writing.discard(id)
        try await waitUntil("gone") { rows("Thrown away").isEmpty }
        try await ready()
        try await mock.answer(.send, .cut)
        write("Perhaps there")
        let maybe = try await row("Perhaps there", .waits(.nextTry))
        room.writing.discard(maybe)
        try await waitUntil("gone") { rows("Perhaps there").isEmpty }
        try await ready()
        // One on its way still arrives, and comes back as a sent one.
        try await mock.answer(.send, .hold)
        write("Too late now")
        let late = try await row("Too late now", .sending)
        try await asked("Too late now")
        room.writing.discard(late)
        try await waitUntil("gone") { rows("Too late now").isEmpty }
        try await ready()
        try await mock.answer(.send, .ok)
        let sent = try await row("Too late now", .sent)
        XCTAssertTrue(late == sent)
        room.writing.discard(sent)
        try await quietWindow(0.2)
        try await row("Too late now", .sent)
        try await server(
            holds: ["Too late now"],
            sent: [("Thrown away", false), ("Perhaps there", false), ("Too late now", true)])
        timeEnded(3)
    }

    func testBlankTextsAndTwentyTaps() async throws {
        try await enterRoom()
        for blank in ["", "  \n", "\u{3000}"] {
            field.type(blank)
            field.send()
            composer.send(blank, base: composer.version)
        }
        field = FakeField(composer)
        while !field.shown.isEmpty { field.deleteLast() }
        type("Only once")
        for _ in 0..<20 {
            field.send()
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        try await row("Only once", .sent)
        try await server(holds: ["Only once"], sent: [("Only once", true)])
    }
}
