import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The composer on a room's page: what goes through it, and what stands in its place. No failure names a text.
@MainActor
final class RoomComposerTests: XCTestCase {
    private var stage: RoomStage!
    private var recorder: WritingRecorder?

    override func setUp() async throws { try Ear.listen() }

    override func tearDown() async throws {
        recorder?.stop()
        recorder = nil
        (Say.said, Say.told, Say.heard) = (nil, nil, nil)
        stage?.page?.field.resignFirstResponder()
        try await stage?.close()
        stage = nil
    }

    private var page: WritingController { stage.page! }
    private var field: MessageField { page.field }
    private var texts: Texts { stage.shown.texts }
    private var reasonNotToWrite: LocalizedText { L10n.room_composer_block_read_only }

    private func rows(_ numbers: Range<Int>) -> [MessageRow] {
        numbers.map { number in
            let words = String(repeating: "some words ", count: 1 + number % 7 * 3)
            return Records.message(
                "\(number)", at: Int64(number) * 1000, body: RowRecords.plain("\(number) \(words)"),
                follows: number % 3 != 0)
        }
    }

    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    private func label(_ text: LocalizedText) -> String { texts.resolve(text) }

    private var isKeyboardUp: Bool {
        page.view.keyboardLayoutGuide.layoutFrame.height > page.view.safeAreaInsets.bottom + 100
    }

    private func openKeyboard() async throws { try await stage.openKeyboard() }

    private func write(_ text: String) { field.insertText(text) }

    private func tapSend() { page.sendButton.sendActions(for: .primaryActionTriggered) }

    private final class Told {
        var sentences: [LocalizedText] = []
        var words: [String] = []
    }

    private func listen() -> Told {
        let told = Told()
        Say.said = { told.sentences.append($0) }
        Say.told = { told.words.append($0) }
        return told
    }

    /// A text that can only be read is no element itself, but one made of its lines, without a name.
    private var isKept: Bool {
        !field.isHidden && !field.isEditable && field.accessibilityIdentifier == "composer.kept"
    }

    /// Until the page's answer to a change has had its time.
    private func settle() async throws { try await Task.sleep(for: .milliseconds(200)) }

    // A message goes out

    func testAMessageGoesOutAndTheListGoesToItsEnd() async throws {
        stage = try await RoomStage()
        let told = listen()
        let room = try await stage.open(Records.timeline(rows(0..<60)))
        XCTAssertFalse(page.sendButton.isEnabled, "nothing to send")
        try await openKeyboard()
        write("  hello  ")
        XCTAssertTrue(page.sendButton.isEnabled)
        let list = try XCTUnwrap(stage.controller?.view as? UICollectionView)
        list.contentOffset.y = list.contentSize.height / 2
        try await waitUntil("the way to the newest message") { self.part("button.newest") != nil }
        let gate = Gate()
        room.onSend { _ in await gate.pass() }
        tapSend()
        XCTAssertTrue(field.text == "")
        try await waitUntil("the ring") { self.page.composer.value.send == .waits }
        XCTAssertEqual(page.sendButton.accessibilityValue, label(L10n.mobile_room_sending))
        gate.open()
        try await waitUntil("the row") { self.stage.model?.view.lines.filter(\.isMessage).count == 61 }
        XCTAssertTrue(room.texts == ["  hello  "])
        try await waitUntil("the list's end") { self.stage.model?.reading.toNewest == nil }
        XCTAssertTrue(isKeyboardUp, "the keyboard went")
        XCTAssertTrue(field.isFirstResponder)
        XCTAssertTrue(told.words.contains(label(L10n.mobile_room_sending)), "nobody hears that it goes out")
        try await waitUntil("what it waits for") {
            self.page.sendButton.accessibilityValue == self.label(L10n.mobile_composer_waits)
        }
        try room.settle("own-1")
        try await waitUntil("the button") { self.page.composer.value.send == .on }
        XCTAssertNil(page.sendButton.accessibilityValue)
    }

    /// At the end already the list goes nowhere, and VoiceOver stays in the field.
    func testVoiceOverStaysInTheField() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(Records.timeline(rows(0..<30)))
        var heard = 0
        Say.heard = { _ in heard += 1 }
        write("hello")
        tapSend()
        try await waitUntil("the row") { self.stage.model?.writing.composer.sent == 1 }
        try room.settle("own-1")
        try await settle()
        XCTAssertEqual(heard, 0)
    }

    /// From an older place the list goes to its end, and VoiceOver goes there only by the button.
    func testVoiceOverStaysInTheFieldFromAnOlderPlace() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(Records.timeline(rows(0..<60)))
        let list = try XCTUnwrap(stage.controller?.view as? UICollectionView)
        func goBack() async throws {
            list.contentOffset.y = list.contentSize.height / 2
            try await waitUntil("the way to the newest message") { self.part("button.newest") != nil }
        }
        var heard = 0
        Say.heard = { _ in heard += 1 }
        write("hello")
        try await goBack()
        tapSend()
        try await waitUntil("the row") { self.stage.model?.view.lines.filter(\.isMessage).count == 61 }
        try await waitUntil("the list's end") { self.stage.model?.reading.toNewest == nil }
        try room.settle("own-1")
        try await settle()
        XCTAssertEqual(heard, 0, "VoiceOver was taken out of the field")
        try await goBack()
        try XCTUnwrap(part("button.newest")).activate()
        try await waitUntil("the list's end") { self.stage.model?.reading.toNewest == nil }
        try await settle()
        XCTAssertEqual(heard, 1)
    }

    /// The keyboard covers all of the list, and the message is sent from an older place: the list goes to its end as
    /// soon as there is one.
    func testASendWhileTheListHasNoRoom() async throws {
        stage = try await RoomStage(size: .accessibilityExtraExtraExtraLarge)
        let room = try await stage.open(Records.timeline(rows(0..<60)))
        try await stage.turn(.landscapeRight)
        let list = try XCTUnwrap(stage.controller?.view as? UICollectionView)
        list.contentOffset.y = list.contentSize.height / 2
        try await waitUntil("an older place") { self.stage.model?.reading.toNewest != nil }
        var heard = 0
        Say.heard = { _ in heard += 1 }
        try await openKeyboard()
        try await waitUntil("no room for the list") { self.stage.controller?.isCovered == true }
        write("hello")
        tapSend()
        try await waitUntil("the row") { self.stage.model?.view.lines.filter(\.isMessage).count == 61 }
        try room.settle("own-1")
        XCTAssertNotNil(stage.model?.reading.toNewest)
        field.resignFirstResponder()
        try await waitUntil("the list") { self.stage.controller?.isCovered == false }
        try await waitUntil("the list's end") { self.stage.model?.reading.toNewest == nil }
        XCTAssertEqual(heard, 0)
    }

    func testARefusalBringsTheTextBackWithWhy() async throws {
        stage = try await RoomStage()
        let told = listen()
        let room = try await stage.open(Records.timeline(rows(0..<30)))
        room.onSend { _ in throw FfiError.MessageTooLong(max: 5000) }
        try await openKeyboard()
        for number in 1...2 {
            write("hello")
            tapSend()
            try await waitUntil("the refusal") { self.stage.model?.writing.composer.failures == number }
            XCTAssertTrue(field.text == "hello", "it is not back in the same turn")
            // A second tap is for nobody (`FieldTap`), nor its key.
            tapSend()
            try await waitUntil("it rests") { !self.page.sendButton.isEnabled && !self.field.maySend }
            tapSend()
            XCTAssertEqual(room.texts.count, number)
            try await waitUntil("it is on by itself") { self.page.sendButton.isEnabled }
            try await waitUntil("why") { self.part("composer.line") != nil }
            let sentence = L10n.room_composer_too_long(count: 5000)
            XCTAssertEqual(part("composer.line")?.label, label(sentence))
            try await waitUntil("it is told") { told.sentences.count == number }
            XCTAssertEqual(told.sentences.last, sentence)
            XCTAssertTrue(isKeyboardUp, "there is room for the line")
            field.selectAll(nil)
            field.deleteBackward()
            try await waitUntil("the line goes with the text") { self.part("composer.line") == nil }
        }
    }

    /// Of the largest text on a turned phone the row leaves no room: the keyboard goes for the reason, once.
    func testAnErrorWithoutRoomClosesTheKeyboard() async throws {
        stage = try await RoomStage(size: .accessibilityExtraExtraExtraLarge)
        let told = listen()
        let room = try await stage.open(Records.timeline(rows(0..<30)))
        try await stage.turn(.landscapeRight)
        room.onSend { _ in throw FfiError.MessageTooLong(max: 5000) }
        try await openKeyboard()
        write("hello")
        tapSend()
        try await waitUntil("the refusal") { told.sentences.count == 1 }
        try await waitUntil("no keyboard") { !self.isKeyboardUp }
        XCTAssertTrue(field.text == "hello")
        try await waitUntil("why") { self.part("composer.line") != nil }
        try await openKeyboard()
        XCTAssertFalse(page.place.lineFits)
        try await settle()
        XCTAssertTrue(field.isFirstResponder, "closed again for the same error")
        // What the text waits for is no reason.
        let gate = Gate()
        room.onSend { _ in await gate.pass() }
        try await waitUntil("it takes a tap") { self.page.sendButton.isEnabled }
        tapSend()
        write("more")
        try await waitUntil("the wait") { self.page.composer.value.line?.kind == .waiting }
        try await settle()
        XCTAssertFalse(page.place.lineFits)
        XCTAssertTrue(field.isFirstResponder, "closed for a wait")
        gate.open()
        try await settle()
    }

    func testWhatHadNoRoomIsToldOnceEachTime() async throws {
        stage = try await RoomStage()
        let told = listen()
        try await stage.open(Records.timeline(rows(0..<30)))
        field.write(String(repeating: "a", count: FieldRules.most), version: 1_000_000)
        let sentence = L10n.room_composer_cannot_send_too_long
        func type() {
            let end = NSRange(location: field.textStorage.length, length: 0)
            if field.textView(field, shouldChangeTextIn: end, replacementText: "b") { write("b") }
        }
        type()
        XCTAssertEqual(told.sentences, [sentence])
        XCTAssertEqual(part("composer.line")?.label, label(sentence))
        try await settle()
        XCTAssertNotNil(part("composer.line"), "it goes by itself")
        type()
        XCTAssertEqual(told.sentences, [sentence, sentence])
        field.selectedRange = NSRange(location: field.textStorage.length, length: 0)
        field.deleteBackward()
        XCTAssertNil(part("composer.line"))
    }

    func testAPasteThatBroughtNothingIsToldUntilSomethingIsTyped() async throws {
        stage = try await RoomStage()
        let told = listen()
        try await stage.open(Records.timeline(rows(0..<30)))
        let sentence = L10n.mobile_composer_paste_failed
        func paste(_ text: String) { field.paste(itemProviders: [NSItemProvider(object: text as NSString)]) }
        for next in [{ self.write("b") }, { paste("more") }] {
            told.sentences = []
            paste("")
            try await waitUntil("it is told") { told.sentences == [sentence] }
            XCTAssertEqual(part("composer.line")?.label, label(sentence))
            try await settle()
            XCTAssertNotNil(part("composer.line"), "it goes by itself")
            next()
            try await waitUntil("it goes") { self.part("composer.line") == nil }
            XCTAssertEqual(told.sentences, [sentence])
        }
    }

    // The page and its list

    func testTheFirstMessageOfAnEmptyRoom() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(Records.timeline())
        try await waitUntil("no messages") { self.part("timeline.state") != nil }
        let first = page
        try await openKeyboard()
        write("so and")
        let over = try XCTUnwrap(part("timeline.state")).object.accessibilityFrame
        XCTAssertLessThan(over.maxY, page.composer.convert(page.composer.bounds, to: nil).minY)
        XCTAssertEqual(room.count("visible"), 1, "an empty room is read too")
        try await stage.publish(Records.timeline(rows(0..<1), reading: .firstUnread, first: "0"), in: room)
        XCTAssertTrue(page === first, "another page")
        XCTAssertTrue(page.timeline != nil)
        XCTAssertTrue(field.isFirstResponder && isKeyboardUp, "the keyboard went")
        XCTAssertTrue(field.text == "so and")
        try await waitUntil("it is read") { room.calls.contains("shown 0") }
        try await stage.publish(Records.timeline(version: 5), in: room)
        try await waitUntil("no list") { self.page.timeline == nil }
        XCTAssertTrue(page === first)
        XCTAssertTrue(field.isFirstResponder)
    }

    /// Nothing is known of the room yet when the test asks: the stage waits for the field, as a person has to.
    func testTheKeyboardOfARoomThatOpensLate() async throws {
        stage = try await RoomStage()
        let gate = Gate()
        defer { gate.open() }
        stage.account.opens(with: Records.timeline())
        stage.account.onOpen { _ in await gate.pass() }
        stage.app.open(.room(rid: RoomStage.rid))
        try await waitUntil("a page without a field") {
            self.stage.page.map { $0.view.window != nil && $0.field.isHidden } ?? false
        }
        Task {
            try await settle()
            gate.open()
        }
        try await openKeyboard()
        try await settle()
        XCTAssertTrue(field.isFirstResponder && isKeyboardUp, "the keyboard went")
    }

    /// What stands in place of the messages lies over the page, and a finger on the field finds the field.
    func testWhatStandsInPlaceOfTheMessagesTakesNoTouchOfTheComposer() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline())
        try await settle()
        for isOpen in [false, true] {
            if isOpen { try await openKeyboard() }
            try await settle()
            for view in [field, page.sendButton] as [UIView] {
                let point = view.convert(CGPoint(x: view.bounds.midX, y: view.bounds.midY), to: nil)
                let hit = try XCTUnwrap(stage.window.hitTest(point, with: nil))
                XCTAssertTrue(hit.isDescendant(of: page.composer), "keyboard \(isOpen): \(type(of: hit))")
            }
        }
    }

    /// In every frame the newest message ends where the composer begins, as on the trial's page.
    func testTheListFollowsTheKeyboard() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline(rows(0..<60)))
        try stage.connect(.offline)
        try await waitUntil("the strip") { self.part("strip.0") != nil }
        try await stage.frames(20)
        let recorder = WritingRecorder(page)
        self.recorder = recorder
        recorder.start()
        try await openKeyboard()
        field.resignFirstResponder()
        try await waitUntil("no keyboard") { !self.isKeyboardUp && !self.page.isUnderWay }
        // As many as the machine draws.
        XCTAssertTrue(recorder.frames.contains(where: \.isUnderWay))
        let ways = recorder.frames.map { frame in
            frame.list.lines[TimelineLines.id(ofMessage: "59")].map { $0.upperBound - frame.composer.lowerBound }
        }
        XCTAssertFalse(ways.contains(nil), "it is not on screen")
        XCTAssertLessThanOrEqual(ways.compactMap { $0 }.map(abs).max() ?? 0, 1)
        XCTAssertLessThanOrEqual(recorder.frames.map(\.hole).max() ?? 0, 1)
    }

    func testANewPageShowsWhatWasTyped() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline(rows(0..<30)))
        write("so and so")
        let old = field
        stage.app.setPath([], for: "a")
        try await stage.open(Records.timeline(rows(0..<30)))
        try await waitUntil("a new page") { self.stage.page.map { $0.field !== old } ?? false }
        XCTAssertTrue(field.text == "so and so")
        // The page that slides away has nothing to say any more.
        old.insertText(" on")
        XCTAssertTrue(field.text == "so and so")
        XCTAssertTrue(stage.model?.writing.composer.text == "so and so")
        write("!")
        XCTAssertTrue(stage.model?.writing.composer.text == "so and so!")
    }

    /// For how long the field was seen on its way with the keyboard, however few frames there were.
    private func way() async throws -> CFTimeInterval {
        var seen: [(place: CGFloat, time: CFTimeInterval)] = []
        let page = page
        let look = { [weak page] in
            guard let field = page?.field, let window = field.window, let layer = field.layer.presentation() else {
                return
            }
            let place = layer.convert(layer.bounds, to: window.layer.presentation()).minY
            seen.append((place, CACurrentMediaTime()))
        }
        look()
        let link = Frames(look)
        try await openKeyboard()
        try await settle()
        link.stop()
        let (first, last) = (try XCTUnwrap(seen.first).place, try XCTUnwrap(seen.last).place)
        guard abs(first - last) > 1, let start = seen.last(where: { abs($0.place - first) <= 1 }),
            let end = seen.first(where: { abs($0.place - last) <= 1 })
        else { return 0 }
        return end.time - start.time
    }

    /// The way of the field with the keyboard is there again on the page that comes after one that has slid away.
    func testTheKeyboardStillMovesAfterAPageHasGone() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline(rows(0..<30)))
        // The first one goes without the keyboard having been there.
        for isBack in [true, true, false] {
            let old = page
            stage.app.navigator.path = isBack ? nil : HomePath(server: "a", places: [.room(rid: "random")])
            try await waitUntil("the page is gone") { old.viewIfLoaded?.window == nil }
            try await Task.sleep(for: .seconds(1))
            if isBack { try await stage.open(Records.timeline(rows(0..<30))) }
            try await waitUntil("a new page") { self.stage.page.map { $0 !== old } ?? false }
            let way = try await way()
            XCTAssertGreaterThan(way, WritingTestCase.leastWay, "back: \(isBack)")
        }
    }

    // Nothing can be written

    func testARoomThatIsClosedToThePerson() async throws {
        stage = try await RoomStage()
        let timeline = Records.timeline(rows(0..<30))
        let room = try await stage.open(timeline)
        try await openKeyboard()
        write("so and so")
        try await stage.publish(timeline.with(header: Records.header(send: .readOnly)), in: room)
        try await waitUntil("why") { self.part("room.bottom") != nil }
        XCTAssertEqual(part("room.bottom")?.label, label(reasonNotToWrite))
        try await waitUntil("no keyboard") { !self.isKeyboardUp }
        XCTAssertNil(part("composer.send"))
        XCTAssertTrue(isKept)
        let kept = field.convert(field.bounds, to: nil)
        XCTAssertGreaterThanOrEqual(kept.minY, try XCTUnwrap(part("room.bottom")).object.accessibilityFrame.maxY - 1)
        // Some of it is chosen, to be copied: nobody asked for the keyboard.
        XCTAssertTrue(field.becomeFirstResponder())
        try await stage.publish(timeline.with(header: Records.header()), in: room)
        try await waitUntil("the field") { self.part("composer.field") != nil }
        XCTAssertTrue(field.text == "so and so")
        try await settle()
        XCTAssertFalse(isKeyboardUp || field.isFirstResponder)
    }

    /// Whoever writes hears that the field has gone, once each time.
    func testTheEndOfTheFieldIsSaid() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            stage = try await RoomStage(size: size)
            let told = listen()
            let timeline = Records.timeline(rows(0..<30))
            // Closed from the beginning: whoever comes finds it there.
            stage.account.opens(with: timeline.with(header: Records.header(send: .muted)))
            let room = try await stage.open()
            try await waitUntil("no field") { !self.field.isEditable }
            func publish(_ send: SendAvailability) async throws {
                try room.publish(timeline.with(header: Records.header(send: send)))
                try await waitUntil("the header") { self.stage.model?.header?.send == send }
            }
            try await settle()
            XCTAssertEqual(told.sentences, [])
            try await publish(.allowed)
            try await waitUntil("the field") { self.field.isEditable }
            try await openKeyboard()
            write("so and so")
            try await publish(.readOnly)
            try await waitUntil("it is said") { !told.sentences.isEmpty }
            XCTAssertEqual(told.sentences, [reasonNotToWrite])
            try await publish(.archived)
            try await settle()
            XCTAssertEqual(told.sentences.count, 1, "another reason for the same")
            try await publish(.allowed)
            try await waitUntil("the field") { self.field.isEditable }
            try await publish(.muted)
            try await waitUntil("it is said again") { told.sentences.count == 2 }
            XCTAssertEqual(told.sentences.last, L10n.room_composer_block_muted)
            try await publish(.allowed)
            try await waitUntil("the field") { self.field.isEditable }
            // The question is said, and nothing else.
            try await publish(.askUnencrypted(why: .roomOff, keyLocked: false))
            try await waitUntil("the question") { told.sentences.count >= 3 }
            try await settle()
            XCTAssertEqual(told.sentences.dropFirst(2), [L10n.e2e_ask_room_off])
            // Nobody has looked at the page when it was closed.
            try await publish(.allowed)
            try await waitUntil("the field") { self.field.isEditable }
            stage.shown.phase = .inactive
            try await publish(.readOnly)
            try await waitUntil("no field") { !self.field.isEditable }
            try await settle()
            XCTAssertEqual(told.sentences.count, 3)
            try await stage.close()
            stage = nil
        }
    }

    /// Reason and note are the list's last lines then, once each, and go with the session.
    func testAClosedRoomAtTheLargestText() async throws {
        stage = try await RoomStage(size: .accessibilityExtraExtraExtraLarge)
        let locked = Records.message("30", at: 30_000, body: .encrypted(reason: .locked))
        let closed = Records.timeline(rows(0..<30) + [locked]).with(header: Records.header(send: .readOnly))
        let room = try await stage.open(closed)
        func expectEnd(_ note: LocalizedText, line: UInt = #line) async throws {
            let wanted = [label(reasonNotToWrite), label(note)]
            try await waitUntil("why, and then the note", line: line) {
                // The note can lie below what is laid out.
                if let list = self.stage.controller?.view as? UICollectionView {
                    let end = list.contentSize.height + list.adjustedContentInset.bottom
                    list.contentOffset.y = end - list.bounds.height
                }
                return Ear.elements(self.stage.window).filter { ["room.bottom", "room.note"].contains($0.id) }
                    .map(\.label) == wanted
            }
            XCTAssertNil(page.composer.value.line, line: line)
            XCTAssertNil(part("composer.field"), line: line)
        }
        try await expectEnd(L10n.mobile_room_encryption_later)
        // An error is there too, in the note's place.
        try await stage.publish(closed.with(header: Records.header()), in: room)
        try await waitUntil("the field") { self.field.isEditable }
        room.onSend { _ in throw FfiError.MessageTooLong(max: 5) }
        write("so and so")
        tapSend()
        try await waitUntil("an error") { self.stage.model?.composerNote?.kind == .error }
        try await stage.publish(closed, in: room)
        try await expectEnd(L10n.room_composer_too_long(count: 5))
        XCTAssertTrue(isKept)
        try room.end(.signedOut)
        try await waitUntil("neither") { self.part("room.bottom") == nil && self.part("room.note") == nil }
        XCTAssertNotNil(part("timeline.state"))
    }

    /// Before anything is known nothing is said, and the page does not jump when it is.
    func testBeforeTheHeaderIsThere() async throws {
        stage = try await RoomStage()
        let gate = Gate()
        defer { gate.open() }
        stage.account.onOpen { _ in await gate.pass() }
        stage.app.open(.room(rid: RoomStage.rid))
        try await waitUntil("the page is laid out") {
            guard let composer = self.stage.page?.composer else { return false }
            return composer.window != nil && composer.fitted > 0 && composer.bounds.height == composer.fitted
        }
        XCTAssertNil(stage.model?.header)
        let height = page.composer.fitted
        XCTAssertNil(part("composer.field"))
        XCTAssertNil(part("composer.send"))
        XCTAssertNil(part("room.bottom"))
        gate.open()
        try await waitUntil("the field") { self.part("composer.field") != nil }
        let room = try XCTUnwrap(stage.account.opened.last)
        try await stage.publish(Records.timeline(rows(0..<30)), in: room)
        XCTAssertEqual(page.composer.fitted, height)
        try room.end(.signedOut)
        try await waitUntil("no field") { self.part("composer.field") == nil }
        XCTAssertNil(part("room.bottom"))
    }

    func testLockedMessagesAreToldOfLast() async throws {
        stage = try await RoomStage()
        let locked = Records.message("30", at: 30_000, body: .encrypted(reason: .locked))
        let room = try await stage.open(Records.timeline(rows(0..<30) + [locked]))
        try await waitUntil("the line") { self.part("composer.line") != nil }
        XCTAssertEqual(part("composer.line")?.label, label(L10n.mobile_room_encryption_later))
        room.onSend { _ in throw FfiError.MessageTooLong(max: 5000) }
        write("hello")
        tapSend()
        try await waitUntil("an error comes first") {
            self.part("composer.line")?.label == self.label(L10n.room_composer_too_long(count: 5000))
        }
        XCTAssertEqual(page.composer.value.line?.kind, .error)
        write("!")
        try await waitUntil("the line again") {
            self.part("composer.line")?.label == self.label(L10n.mobile_room_encryption_later)
        }
        // It gives way before the list does.
        let frame = stage.window.frame
        let row = LayoutRules.row
        let edges = page.view.safeAreaInsets
        stage.window.frame.size.height = edges.top + row + page.place.least + 10 + edges.bottom
        try await waitUntil("no line") { self.part("composer.line") == nil }
        XCTAssertEqual(stage.controller?.isCovered, false)
        XCTAssertNotNil(part("composer.field"))
        stage.window.frame = frame
        try await waitUntil("the line") { self.part("composer.line") != nil }
        try await stage.publish(
            Records.timeline(rows(0..<30) + [locked]).with(header: Records.header(send: .readOnly)), in: room)
        try await waitUntil("under why nothing can be written") {
            guard let label = self.part("room.bottom")?.label else { return false }
            return label.contains(self.label(self.reasonNotToWrite))
                && label.contains(self.label(L10n.mobile_room_encryption_later))
        }
    }

    // The question

    /// The time by which the question's button waits.
    private final class Hand {
        var now = ContinuousClock.now
    }

    private let hand = Hand()

    /// The question has been before the person's eyes for so long.
    private func pass(_ time: Duration) { hand.now += time }

    private var asks: RoomHeader { Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false)) }

    private func openQuestion(_ text: String = "so and so", typed: Bool = false) async throws -> FakeRoom {
        let timeline = Records.timeline(rows(0..<30))
        let room = try await stage.open(timeline)
        page.gate.now = { [hand] in hand.now }
        if typed { try await openKeyboard() }
        write(text)
        // At the largest text the question leaves the list no room.
        try room.publish(timeline.with(header: asks))
        try await waitUntil("the question") { self.part("composer.agree") != nil }
        return room
    }

    /// As VoiceOver's double tap does it.
    private func agree() throws { try XCTUnwrap(part("composer.agree"), "no button").activate() }

    func testTheQuestionInTheFieldsPlace() async throws {
        stage = try await RoomStage()
        let told = listen()
        let room = try await openQuestion()
        let heard = Ear.elements(page.composer)
        XCTAssertEqual(heard.dropFirst().map(\.id), ["composer.question", "composer.agree"])
        XCTAssertTrue(isKept)
        // Before iOS 27 it is an element itself.
        let kept = try XCTUnwrap(heard.first)
        XCTAssertTrue(["", "composer.kept"].contains(kept.id), kept.id)
        XCTAssertTrue(
            field.convert(field.bounds, to: nil).insetBy(dx: -1, dy: -1).contains(kept.object.accessibilityFrame),
            "something else is heard before the question")
        XCTAssertEqual(part("composer.question")?.label, label(L10n.e2e_ask_room_off))
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(part("composer.agree")).object.accessibilityFrame.height, 44)
        try await waitUntil("it is told") { !told.sentences.isEmpty }
        pass(QuestionGate.delay - .milliseconds(1))
        try agree()
        try await settle()
        XCTAssertEqual(room.count("agree"), 0, "a tap that was meant for something else")
        pass(QuestionGate.delay)
        let gate = Gate()
        room.onAgree { await gate.pass() }
        try agree()
        try await waitUntil("the yes") { room.count("agree") == 1 }
        try await waitUntil("the ring") { self.page.composer.value.question?.waits == true }
        try agree()
        gate.open()
        try await waitUntil("the field") { self.part("composer.field") != nil }
        XCTAssertEqual(room.count("agree"), 1)
        XCTAssertEqual(told.sentences, [L10n.e2e_ask_room_off], "once")
        XCTAssertTrue(field.text == "so and so")
        XCTAssertEqual(room.texts.count, 0, "it went out by the yes")
        try await settle()
        XCTAssertFalse(isKeyboardUp || field.isFirstResponder, "the keyboard opens unasked")
        XCTAssertEqual(
            field.accessibilityLabel, label(L10n.room_composer_placeholder_room_readable(room: "Lounge")))
    }

    func testNoYesRightAfterSomethingStoodOverTheQuestion() async throws {
        stage = try await RoomStage()
        let told = listen()
        let room = try await openQuestion()
        try await waitUntil("it is seen") { !told.sentences.isEmpty }
        pass(QuestionGate.delay)
        let sheet = UIViewController()
        let host = try XCTUnwrap(stage.window.rootViewController)
        host.present(sheet, animated: false)
        try await waitUntil("the sheet") { sheet.viewIfLoaded?.window != nil }
        pass(QuestionGate.delay)
        try agree()
        try await settle()
        XCTAssertEqual(room.count("agree"), 0, "under the sheet")
        host.dismiss(animated: false)
        try await waitUntil("no sheet") { host.presentedViewController == nil }
        try agree()
        try await settle()
        XCTAssertEqual(room.count("agree"), 0, "a tap that was meant for the sheet")
        // Another window, as the one of the sign-in.
        page.gate.look()
        pass(QuestionGate.delay)
        let other = UIWindow(windowScene: try XCTUnwrap(stage.window.windowScene))
        other.makeKeyAndVisible()
        try agree()
        stage.window.makeKeyAndVisible()
        other.leave()
        try agree()
        try await settle()
        XCTAssertEqual(room.count("agree"), 0, "a tap that was meant for the window")
        page.gate.look()
        pass(QuestionGate.delay)
        try agree()
        try await waitUntil("the yes") { room.count("agree") == 1 }
    }

    /// Every part has the height of the phone's new width, also where no field stands that tells of its own.
    func testTheQuestionOnATurnedPhone() async throws {
        for text in ["The build is green again, and the notes are in the usual place.", ""] {
            stage = try await RoomStage()
            _ = try await openQuestion(text, typed: true)
            for turn in [UIInterfaceOrientationMask.landscapeRight, .portrait] {
                let width = page.composer.bounds.width
                stage.window.windowScene?.requestGeometryUpdate(.iOS(interfaceOrientations: turn))
                try await waitUntil("the new width") { self.page.composer.bounds.width != width }
                // Already while the phone turns.
                let height = page.composer.fitted
                page.view.setNeedsLayout()
                page.view.layoutIfNeeded()
                XCTAssertEqual(page.composer.fitted, height, "the height of another width")
                try await stage.turn(turn)
                try await waitUntil("the text and the list") {
                    self.isKept == !text.isEmpty && self.stage.controller?.isCovered == false
                }
            }
            try await stage.close()
            stage = nil
        }
    }

    /// Bold text has other lines.
    func testTheQuestionInBoldText() async throws {
        stage = try await RoomStage(size: .extraExtraExtraLarge)
        stage.window.frame.size.width = 360
        _ = try await openQuestion("")
        try await waitUntil("a page at rest") { !self.page.isUnderWay }
        let before = page.composer.fitted
        stage.window.traitOverrides.legibilityWeight = .bold
        try await waitUntil("another height") { self.page.composer.fitted > before }
        let now = page.composer.fitted
        page.view.setNeedsLayout()
        page.view.layoutIfNeeded()
        XCTAssertEqual(page.composer.fitted, now)
    }

    /// The question and its answer are there before what was typed.
    func testTheQuestionAtTheLargestText() async throws {
        stage = try await RoomStage(size: .accessibilityExtraExtraExtraLarge)
        _ = try await openQuestion(String(repeating: "so and so ", count: 60))
        try await stage.turn(.landscapeRight)
        try await settle()
        for id in ["composer.question", "composer.agree"] {
            let place = try XCTUnwrap(part(id), id).object.accessibilityFrame
            XCTAssertGreaterThan(place.height, 0, id)
            XCTAssertLessThanOrEqual(place.maxY, stage.window.bounds.maxY - stage.window.safeAreaInsets.bottom + 1, id)
        }
    }

    // What the version cannot do

    func testWhatIsMissingStandsOnceAtTheStart() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(Records.timeline(rows(0..<2)))
        let missing = label(L10n.mobile_room_only_reading)
        func all() -> [Ear.Element] { Ear.elements(stage.window).filter { $0.label.contains(missing) } }
        try await waitUntil("the start") { all().count == 1 }
        XCTAssertNil(part("room.bottom"))
        try await stage.publish(Records.timeline(rows(0..<2), more: true), in: room)
        try await waitUntil("not the start") { all().isEmpty }
    }

    func testWhatIsMissingStandsInMyAccount() async throws {
        stage = try await RoomStage()
        stage.app.open(.account)
        try await waitUntil("the sentence") {
            self.part("home.missing")?.label == self.label(L10n.mobile_room_only_reading)
        }
    }
}

/// Called in every frame.
@MainActor
private final class Frames: NSObject {
    private let act: () -> Void
    private var link: CADisplayLink?

    init(_ act: @escaping () -> Void) {
        self.act = act
        super.init()
        link = CADisplayLink(target: self, selector: #selector(frame))
        link?.add(to: .main, forMode: .common)
    }

    @objc private func frame() { act() }

    func stop() { link?.invalidate() }
}
