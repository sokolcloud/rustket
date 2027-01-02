import Foundation
import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class ComposerModelTests: XCTestCase {
    private let log = FakeLog()

    private func composer(
        _ out: FakeOut? = nil, before: @escaping @MainActor () async -> Void = {}
    ) -> ComposerModel {
        let model = ComposerModel(before: before, log: { [log] in log.write($0) })
        if let out { model.open(out) }
        return model
    }

    /// Holds each call of the room until the gate opens, then throws `error` if there is one.
    private func hold(_ out: FakeOut, _ error: FfiError? = nil) -> Gate {
        let gate = Gate()
        out.room.onSend { _ in
            await gate.pass()
            if let error { throw error }
        }
        return gate
    }

    // Android's tests

    /// `aSendTakesTheTextOnceAndARefusalKeepsIt`.
    func testASendTakesTheTextOnceAndARefusalKeepsIt() async throws {
        let out = FakeOut()
        let model = composer(out)
        let field = FakeField(model)
        let answer = hold(out)
        field.type("  hello  ")
        field.send()
        XCTAssertTrue(field.shown == "")
        XCTAssertEqual(model.state, .taking)
        // The field stays editable; a second tap while the first is under way does nothing.
        field.type("next")
        field.send()
        XCTAssertTrue(field.shown == "next")
        XCTAssertFalse(model.canSend)
        answer.open()
        try await waitUntil("taken") { model.state == .waiting }
        XCTAssertTrue(out.room.texts == ["  hello  "], "the core cuts the blanks off")
        XCTAssertEqual(model.sent, 1)
        XCTAssertTrue(model.text == "next")
        try out.room.settle("own-1")
        XCTAssertEqual(model.state, .ready)

        let refusal = hold(out, .MessageTooLong(max: 5000))
        field.type(" long")
        field.send()
        field.type("more")
        refusal.open()
        try await waitUntil("refused") { model.state == .ready }
        field.update()
        XCTAssertTrue(field.shown == "next long\nmore")
        XCTAssertEqual(model.error, L10n.room_composer_too_long(count: 5000))
        XCTAssertEqual(model.sent, 1)
        field.deleteLast()
        XCTAssertNil(model.error)
    }

    /// `aSendOnAReleasedHandleGivesTheTextBack`.
    func testASendInARoomThatWasLeftGivesTheTextBack() async throws {
        for isGone in [false, true] {
            let out = FakeOut()
            let model = composer(out)
            out.isGone = isGone
            out.room.detach()
            model.typed("hello", base: 0)
            model.send("hello", base: 0)
            try await waitUntil("back") { model.state == .ready }
            XCTAssertTrue(model.text == "hello")
            XCTAssertEqual(model.error, isGone ? L10n.mobile_room_closed_gone : L10n.room_timeline_not_sent)
        }
    }

    /// `aBlankTextOrABlockedRoomSendsNothing`, without the drafts of a saved state.
    func testABlankTextOrABlockedRoomSendsNothing() async throws {
        let out = FakeOut(Records.timeline(send: .readOnly))
        let model = composer(out)
        for blank in ["", "   \n ", "\u{3000}"] {
            model.typed(blank, base: model.version)
            XCTAssertFalse(model.canSend)
            model.send(blank, base: model.version)
            XCTAssertTrue(model.text == blank)
        }
        model.typed("hi", base: model.version)
        model.send("hi", base: model.version)
        XCTAssertTrue(model.text == "hi")
        XCTAssertEqual(model.state, .ready)
        XCTAssertNil(model.error, "the line in place of the field says it")
        try out.become(Records.header())
        model.send("hi", base: model.version)
        XCTAssertTrue(model.text == "")
        try await waitUntil("sent") { model.sent == 1 }
        XCTAssertTrue(out.room.texts == ["hi"])
    }

    /// `aRefusalsReasonStaysUntilTheTextReallyChanges`.
    func testARefusalsReasonStaysUntilTheTextReallyChanges() async throws {
        let out = FakeOut()
        out.room.limit(3)
        let model = composer(out)
        model.typed("too long", base: 0)
        model.send("too long", base: 0)
        let sending = model.version
        try await waitUntil("back") { model.state == .ready }
        let back = model.version
        let reason = L10n.room_composer_too_long(count: 3)
        // The same text, and late edits of the fields before: no change.
        model.typed("too long", base: back)
        model.typed("", base: sending)
        model.typed("too long", base: 0)
        XCTAssertEqual(model.error, reason)
        XCTAssertTrue(model.text == "too long")
        XCTAssertEqual(model.version, back)
        model.typed("too lon", base: back)
        XCTAssertNil(model.error)
        // A send clears it as well.
        model.send("too lon", base: back)
        try await waitUntil("back") { model.error == reason }
        let gate = hold(out)
        model.send("too lon", base: model.version)
        XCTAssertNil(model.error)
        gate.open()
        try await waitUntil("back") { model.error == reason }
    }

    /// `aRoomThatTakesNoMessagesSaysWhyWithItsHeader`: it became read-only while the call was under way.
    func testARoomThatTakesNoMessagesSaysWhyWithItsHeader() async throws {
        let out = FakeOut()
        let model = composer(out)
        let gate = hold(out)
        model.send("hi", base: 0)
        try await waitUntil("called") { out.room.count("send") == 1 }
        try out.become(Records.header(send: .readOnly))
        gate.open()
        try await waitUntil("back") { model.state == .ready }
        XCTAssertEqual(model.error, L10n.room_composer_block_read_only)
        XCTAssertTrue(model.text == "hi")
    }

    /// Where there is a field no line says it.
    func testARefusalForTheEncryptionIsToldOverAField() async throws {
        let out = FakeOut()
        let model = composer(out)
        let gate = hold(out, .EncryptionRequired)
        model.send("hi", base: 0)
        gate.open()
        try await waitUntil("back") { model.state == .ready }
        XCTAssertEqual(model.error, L10n.e2e_composer_unavailable)
        XCTAssertTrue(model.text == "hi")
    }

    // The line

    private static let closings: [RoomHeader] = [
        Records.header(send: .readOnly), Records.header(send: .archived), Records.header(send: .muted),
        Records.header(send: .encryptionRequired(block: .keysLoading), encrypted: true),
        Records.header(send: .encryptionRequired(block: .roomUnknown)),
        Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false)),
    ]

    func testWhereNobodyMayWriteATapMakesNoCall() async throws {
        for header in Self.closings {
            let out = FakeOut()
            try out.become(header)
            let field = FakeField(composer(out))
            field.type("hi")
            field.send()
            XCTAssertTrue(field.shown == "hi")
        }
        // Nor without an open room.
        let field = FakeField(composer())
        field.type("hi")
        field.send()
        XCTAssertTrue(field.shown == "hi")
        try await quietWindow(0.1)
    }

    /// The room changes while something is awaited before the call.
    func testTheLineIsAskedAgainDirectlyBeforeTheCall() async throws {
        // While the keys load it waits in the line (`SecretWritingTests`).
        for header in Self.closings where ComposerLine.of(header) != .held {
            let (out, gate) = (FakeOut(), Gate())
            var hasBegun = false
            let model = composer(out) {
                hasBegun = true
                await gate.pass()
            }
            let field = FakeField(model)
            field.type("hi")
            field.send()
            try await waitUntil("begun") { hasBegun }
            field.type("there")
            XCTAssertTrue(model.inFlight == Written("hi"))
            XCTAssertTrue(out.room.texts == [])
            try out.become(header)
            gate.open()
            try await waitUntil("back") { model.state == .ready }
            field.update()
            XCTAssertTrue(field.shown == "hi\nthere")
            XCTAssertNil(model.error)
            XCTAssertTrue(out.room.texts == [], "no call")
            // It is open again: the text goes out, once.
            try out.become(Records.header())
            field.send()
            try await waitUntil("sent") { model.sent == 1 }
            XCTAssertTrue(out.room.texts == ["hi\nthere"])
        }
    }

    func testARetryAsksTheLineToo() async throws {
        for header in Self.closings {
            let out = FakeOut()
            _ = try await SendCall.send("hi", on: out.room)
            try out.room.settle("own-1", .failed(error: ErrorInfo(kind: .network, reason: nil)))
            try out.become(header)
            do {
                try await SendCall.retry("own-1", on: out.room)
                XCTFail("tried again")
            } catch {
                XCTAssertTrue(ComposerLine.of(header) == .held ? error is NotYet : error is NotWritable)
            }
            XCTAssertEqual(out.room.count("retry own-1"), 0)
            try out.become(Records.header())
            try await SendCall.retry("own-1", on: out.room)
            XCTAssertEqual(out.room.snapshot().rows.last?.delivery, .sending)
        }
    }

    // One at a time

    func testTwentyTapsMakeOneCall() async throws {
        let out = FakeOut()
        let model = composer(out)
        let field = FakeField(model)
        field.type("hi")
        for _ in 0..<20 { field.send() }
        try await waitUntil("sent") { model.sent == 1 }
        for _ in 0..<20 { field.send() }
        // Also with a text while the first is on its way.
        field.type("more")
        for _ in 0..<20 { field.send() }
        XCTAssertTrue(field.shown == "more")
        XCTAssertEqual(model.state, .waiting)
        XCTAssertTrue(out.room.texts == ["hi"])
        try out.room.settle("own-1")
        field.send()
        try await waitUntil("sent") { model.sent == 2 }
        XCTAssertTrue(out.room.texts == ["hi", "more"])
    }

    func testSomethingOfTheRoomOnItsWayHoldsTheButton() async throws {
        // There from the first timeline on, as after a new start of the app.
        let out = FakeOut(Records.timeline([Records.message("old", mine: true, delivery: .sending)]))
        let model = composer(out)
        model.typed("hi", base: 0)
        XCTAssertEqual(model.state, .waiting)
        XCTAssertFalse(model.canSend)
        try out.room.settle("old", .failed(error: ErrorInfo(kind: .network, reason: nil)))
        XCTAssertTrue(model.canSend)
        out.isHeld = true
        XCTAssertEqual(model.state, .waiting)
        model.send("hi", base: 0)
        XCTAssertTrue(model.text == "hi")
        XCTAssertTrue(out.room.texts == [])
    }

    // The field and the model

    func testAKeyWithAnOldBaseTakesNoRefusedTextAway() async throws {
        let out = FakeOut()
        let model = composer(out)
        let field = FakeField(model)
        let refusal = hold(out, .MessageTooLong(max: 3))
        field.type("Hello")
        field.send()
        // The screen does not write in time.
        field.isPrompt = false
        refusal.open()
        try await waitUntil("back") { model.state == .ready }
        field.type("W")
        field.type("orld")
        XCTAssertTrue(field.shown == "World")
        XCTAssertTrue(model.text == "Hello\nWorld")
        // Nobody has seen it yet: this tap only writes.
        field.send()
        XCTAssertEqual(out.room.texts.count, 1)
        field.update()
        XCTAssertTrue(field.shown == "Hello\nWorld")
    }

    func testASendWhileAWordIsComposedOnlyWrites() async throws {
        let out = FakeOut()
        let model = composer(out)
        let field = FakeField(model)
        let refusal = hold(out, .MessageTooLong(max: 3))
        field.type("Hello")
        field.send()
        field.type("a ")
        field.compose("ni")
        refusal.open()
        try await waitUntil("back") { model.state == .ready }
        field.update()
        XCTAssertTrue(field.shown == "a ni", "it waits for the word")
        XCTAssertTrue(model.text == "Hello\na ")
        field.send()
        XCTAssertTrue(field.shown == "Hello\na ni")
        XCTAssertTrue(model.text == "Hello\na ni")
        XCTAssertTrue(out.room.texts == ["Hello"])
        out.room.onSend { _ in }
        field.send()
        try await waitUntil("sent") { model.sent == 1 }
        XCTAssertTrue(out.room.texts == ["Hello", "Hello\na ni"])
    }

    /// Whatever comes between: each sign is once in a message that went out, or once in the field.
    func testNoKeyIsLostOrDoubled() async throws {
        for seed in 0..<60 as Range<UInt64> {
            var dice = Dice(state: seed)
            let out = FakeOut()
            let model = composer(out)
            var field = FakeField(model, isPrompt: seed.isMultiple(of: 2))
            var (typed, gone): (Set<Character>, [String]) = ([], [])
            var next: UInt32 = 0x4E00
            func key() -> String {
                defer { next += 1 }
                let sign = Character(UnicodeScalar(next) ?? "?")
                typed.insert(sign)
                return String(sign)
            }
            var pending: Gate?
            for step in 0..<80 {
                switch dice.roll(11) {
                case 0...3: if field.word == nil { field.type(key()) } else { field.compose(key()) }
                case 4: field.compose(key())
                case 5: if field.word != nil { field.choose() }
                case 6, 7:
                    field.send()
                    guard model.state == .taking, pending == nil else { break }
                    pending = hold(out, dice.roll(2) == 0 ? .MessageTooLong(max: 1) : nil)
                case 8: field.update()
                // Another page, whose field takes the place of the one before in the middle of a word too.
                case 9: field = FakeField(model, isPrompt: field.isPrompt)
                default:
                    guard let gate = pending else { break }
                    let sent = model.sent
                    gate.open()
                    pending = nil
                    try await waitUntil("answered, seed \(seed), step \(step)") { model.state != .taking }
                    if model.sent > sent, let last = out.room.snapshot().rows.last {
                        gone.append(out.room.texts.last ?? "")
                        try out.room.settle(last.id)
                    }
                    field.turn()
                }
            }
            pending?.open()
            try await waitUntil("the last, seed \(seed)") { model.state != .taking }
            if out.room.snapshot().rows.count > gone.count { gone.append(out.room.texts.last ?? "") }
            if field.word != nil { field.choose() }
            field.update()
            XCTAssertTrue(field.shown == model.text, "seed \(seed)")
            let all = (gone.joined() + model.text).filter { $0 != "\n" }
            XCTAssertEqual(all.count, typed.count, "seed \(seed)")
            XCTAssertEqual(Set(all), typed, "seed \(seed)")
        }
    }

    private struct Dice {
        var state: UInt64

        /// SplitMix64.
        mutating func roll(_ sides: UInt64) -> UInt64 {
            state &+= 0x9E37_79B9_7F4A_7C15
            var z = state
            z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
            z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
            return (z ^ (z >> 31)) % sides
        }
    }

    /// The field of a page that slides away, after the new page's: neither its keys nor its "Send" count.
    func testAnOlderFieldNeitherWritesNorSends() async throws {
        let out = FakeOut()
        let model = composer(out)
        let old = FakeField(model, isPrompt: false)
        old.update()
        old.type("hello")
        let new = FakeField(model)
        old.type("!")
        old.send()
        try await quietWindow(0.05)
        XCTAssertEqual(out.room.count("send"), 0)
        XCTAssertTrue(new.shown == "hello" && model.text == "hello")
        XCTAssertEqual(model.state, .ready)
        new.send()
        try await waitUntil("sent") { model.sent == 1 }
        XCTAssertEqual(out.room.count("send"), 1)
    }

    // An end that says nothing

    func testAnEndNobodyKnowsBringsTheTextBackUnlessItIsThere() async throws {
        for error in [FfiError.Internal(reason: "secretword"), .AccountStopped] {
            let out = FakeOut(Records.timeline([Records.message("a", body: RowRecords.plain("hi"), mine: true)]))
            let model = composer(out)
            out.room.onSend { _ in throw error }
            model.send("hi", base: 0)
            try await waitUntil("back") { model.state == .ready }
            XCTAssertTrue(model.text == "hi")
            XCTAssertEqual(model.error, L10n.mobile_composer_came_back_unsure)
            // Its row was made before the call ended so.
            let room = out.room
            func ends(with row: MessageRow) async throws {
                room.onSend { [weak room] _ in
                    guard let room else { return }
                    try room.publish(Records.changed(room.snapshot(), rows: room.snapshot().rows + [row]))
                    throw error
                }
                model.typed("so *it* is", base: model.version)
                model.send("so *it* is", base: model.version)
                try await waitUntil("ended") { model.state != .taking }
            }
            // Another text, or one that another device of the person has sent.
            try await ends(with: Records.message("b", body: RowRecords.plain("other"), mine: true, delivery: .sending))
            XCTAssertTrue(model.text == "so *it* is")
            try room.settle("b")
            try await ends(with: Records.message("c", body: RowRecords.plain("so *it* is"), mine: true))
            XCTAssertTrue(model.text == "so *it* is")
            let sent = model.sent
            try await ends(
                with: Records.message("d", body: RowRecords.plain("so *it* is"), mine: true, delivery: .sending))
            XCTAssertTrue(model.text == "")
            XCTAssertNil(model.error)
            XCTAssertEqual(model.sent, sent + 1)
        }
    }

    // Leaving

    func testATextTakenInARoomThatIsLeftGoesOutAndANewOneIsNotHeldBack() async throws {
        let (old, new, gate) = (FakeOut(), FakeOut(), Gate())
        let model = composer(old) { await gate.pass() }
        model.send("hi", base: 0)
        model.open(new)
        // The old page ends after the new one has begun.
        model.leave(old)
        model.typed("next", base: model.version)
        XCTAssertEqual(model.state, .taking)
        gate.open()
        try await waitUntil("sent") { model.sent == 1 }
        XCTAssertTrue(old.room.texts == ["hi"])
        XCTAssertTrue(model.text == "next")
        XCTAssertTrue(model.canSend)
        model.leave(new)
        model.send("next", base: model.version)
        XCTAssertTrue(model.text == "next")
        XCTAssertTrue(new.room.texts == [])
    }

    func testNothingGoesOutOrComesBackOnceTheTextsAreDropped() async throws {
        // Before the call.
        let (out, gate) = (FakeOut(), Gate())
        var isThrough = false
        let model = composer(out) {
            await gate.pass()
            isThrough = true
        }
        model.send("hi", base: 0)
        model.typed("more", base: model.version)
        model.drop()
        XCTAssertNil(model.inFlight)
        gate.open()
        try await waitUntil("through") { isThrough }
        try await quietWindow(0.1)
        XCTAssertTrue(out.room.texts == [])
        XCTAssertTrue(model.text == "")
        // During it.
        let (other, late) = (FakeOut(), composer())
        late.open(other)
        let refusal = hold(other, .MessageTooLong(max: 1))
        late.send("hi", base: 0)
        try await waitUntil("called") { other.room.count("send") == 1 }
        late.drop()
        refusal.open()
        await other.tracker.idle()
        try await quietWindow(0.1)
        XCTAssertTrue(late.text == "")
        XCTAssertNil(late.error)
        XCTAssertEqual(late.state, .ready)
    }

    // What gets out

    func testNoWordIsPrintedOrLogged() async throws {
        let out = FakeOut()
        let composers = Composers(log: { [log] in log.write($0) })
        let model = composers.of("general")
        model.open(out)
        out.room.onSend { _ in throw FfiError.Internal(reason: "secretreason") }
        model.send("secretword", base: 0)
        try await waitUntil("back") { model.state == .ready }
        XCTAssertEqual(log.lines, ["message not taken: internal"])
        for value in [model, composers, ComposerLine.closed(L10n.mobile_text(text: "secretline"))] as [Any] {
            var dumped = ""
            dump(value, to: &dumped)
            for text in [dumped, "\(value)", String(reflecting: value)] {
                XCTAssertFalse(text.contains("secret"), "printed by \(type(of: value))")
            }
        }
    }
}
