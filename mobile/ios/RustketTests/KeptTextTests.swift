import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A room in which a text waits that was typed before: its first frames, and what the page says of the text. No failure
/// names a text.
@MainActor
final class KeptTextTests: XCTestCase {
    private var stage: RoomStage!
    private var dirs: TempDirs!
    private var files: HeldFiles!
    private var watch: Watch?

    private static let text = "The shelves are here.\nThe lamps too.\nThe chairs come later."
    private static let kept = L10n.mobile_composer_kept_memory
    /// While the open room itself is not encrypted, or not yet.
    private static let keptOpen = L10n.mobile_composer_kept_until_closed

    override func setUp() async throws {
        try Ear.listen()
        dirs = try TempDirs()
        files = HeldFiles(dirs.texts)
    }

    override func tearDown() async throws {
        watch?.stop()
        watch = nil
        (Say.said, Say.told) = (nil, nil)
        stage?.page?.field.resignFirstResponder()
        try await stage?.close()
        stage = nil
        dirs.remove()
    }

    private var page: WritingController { stage.page! }
    private var field: MessageField { page.field }

    private func label(_ text: LocalizedText) -> String { stage.shown.texts.resolve(text) }

    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    /// The app starts over a file with these; an id of nil is a call that the end of the process has cut.
    private func start(
        draft: String? = nil, messages: [String?] = [], edit: String? = nil, size: UIContentSizeCategory = .large,
        clock: ModelClock = .system
    ) async throws {
        let texts = KeptTexts(
            user: "maya", drafts: draft.map { [Chat(rid: RoomStage.rid): .init(text: $0, quotes: [], at: 1)] } ?? [:],
            messages: messages.map {
                .init(chat: Chat(rid: RoomStage.rid), id: $0, text: Self.text, quotes: [], at: 1)
            },
            edits: edit.map { [Chat(rid: RoomStage.rid): [.init(message: $0, base: nil, text: Self.text, at: 1)]] }
                ?? [:])
        try texts.encoded()?.write(to: files.file("a.json"))
        stage = try await RoomStage(size: size, clock: clock, texts: files)
    }

    private var isMarked: Bool { stage.app.accounts[0].rooms.shown.row(RoomStage.rid)?.hasDraft == true }

    private func rows(_ count: Int = 30) -> [MessageRow] {
        (0..<count).map { number in
            let words = String(repeating: "some words ", count: 1 + number % 7 * 3)
            return Records.message(
                "\(number)", at: Int64(number) * 1000, body: RowRecords.plain("\(number) \(words)"),
                follows: number % 3 != 0)
        }
    }

    private final class Told {
        var all: [String] = []
    }

    private func listen() -> Told {
        let (told, texts) = (Told(), stage.shown.texts)
        Say.said = { told.all.append(texts.resolve($0)) }
        Say.told = { told.all.append($0) }
        return told
    }

    // The first frames

    /// What is on screen of the newest page, frame by frame, from its first one on.
    @MainActor
    private final class Watch: NSObject {
        struct Look {
            let length: Int
            let cursor: NSRange
            let isWriting: Bool
            /// In the tree one can write there.
            let hasField: Bool
            let isHidden: Bool
            /// On screen.
            let field: CGSize
            let composer: CGFloat
            /// How far the end of the newest message is from the composer; nil: there is no list yet.
            let away: CGFloat?
            let hole: CGFloat
        }

        private(set) var looks: [Look] = []
        private let page: () -> WritingController?
        private var link: CADisplayLink?

        init(_ page: @escaping () -> WritingController?) {
            self.page = page
            super.init()
            link = CADisplayLink(target: self, selector: #selector(tick))
            link?.add(to: .main, forMode: .common)
        }

        func stop() { link?.invalidate() }

        @objc private func tick() {
            guard let page = page(), page.viewIfLoaded?.window != nil, let frame = WritingRecorder.frame(of: page),
                let shown = page.field.layer.presentation()
            else { return }
            let hasList = page.timeline.map { !$0.view.isHidden } ?? false
            let last = frame.list.lines.filter { $0.key.hasPrefix("m:") }.map(\.value.upperBound).max()
            looks.append(
                Look(
                    length: page.field.textStorage.length, cursor: page.field.selectedRange,
                    isWriting: page.field.isFirstResponder, hasField: page.field.isEditable,
                    isHidden: page.field.isHidden, field: shown.bounds.size,
                    composer: frame.composer.upperBound - frame.composer.lowerBound,
                    away: hasList ? last.map { $0 - frame.composer.lowerBound } : nil, hole: hasList ? frame.hole : 0))
        }
    }

    private func watchFromHere() {
        let old = stage.page
        watch = Watch { [weak stage] in stage?.page.flatMap { $0 === old ? nil : $0 } }
    }

    /// In every frame with the text: the field has the size that it keeps, the cursor is at the end, nobody writes, and
    /// the newest message ends right above.
    private func check(_ what: String, line: UInt = #line) throws {
        let looks = try XCTUnwrap(watch?.looks, line: line)
        let length = Self.text.utf16.count
        let end = try XCTUnwrap(looks.last, line: line)
        let full = looks.filter { $0.length > 0 }
        XCTAssertGreaterThan(full.count, 5, what, line: line)
        XCTAssertTrue(end.hasField && !end.isHidden, "\(what): the field", line: line)
        XCTAssertGreaterThan(end.field.height, 60, "\(what): three lines", line: line)
        for (index, look) in full.enumerated() {
            guard look.length == length, look.cursor == NSRange(location: length, length: 0), !look.isWriting,
                !look.isHidden, abs(look.field.height - end.field.height) < 0.5,
                abs(look.field.width - end.field.width) < 0.5, abs(look.composer - end.composer) < 0.5
            else {
                return XCTFail(
                    "\(what): frame \(index) with the text: field \(look.field) for \(end.field), composer "
                        + "\(look.composer) for \(end.composer), cursor \(look.cursor), hidden \(look.isHidden)",
                    line: line)
            }
        }
        let withList = looks.filter { $0.away != nil }
        XCTAssertFalse(withList.isEmpty, "\(what): no list", line: line)
        XCTAssertLessThanOrEqual(withList.compactMap(\.away).map(abs).max() ?? 0, 1, "\(what): its end", line: line)
        XCTAssertLessThanOrEqual(withList.map(\.hole).max() ?? 0, 1, "\(what): an empty place", line: line)
    }

    private func settle() async throws {
        let count = watch?.looks.count ?? 0
        try await waitUntil("frames at rest") { (self.watch?.looks.count ?? 0) > count + 20 }
    }

    private static let sizes: [UIContentSizeCategory] = [.large, .accessibilityLarge]

    /// The core needs a moment to open the room: until then nobody knows whether one may write there.
    func testTheTextIsThereFromTheFirstFrame() async throws {
        for size in Self.sizes {
            try await start(draft: Self.text, size: size)
            try await waitUntil("the mark") { self.isMarked }
            let gate = Gate()
            stage.account.onOpen { _ in await gate.pass() }
            stage.account.opens(with: Records.timeline(rows()))
            watchFromHere()
            stage.app.open(.room(rid: RoomStage.rid))
            try await waitUntil("the first frames") { (self.watch?.looks.count ?? 0) > 10 }
            XCTAssertEqual(watch?.looks.first?.length, Self.text.utf16.count, "the first frame is without the text")
            XCTAssertFalse(field.isEditable)
            XCTAssertEqual(field.layer.borderWidth, 1, "not the look of the field")
            XCTAssertNil(part("composer.send"))
            gate.open()
            try await waitUntil("the list") { self.stage.controller.map { !$0.view.isHidden } ?? false }
            try await settle()
            try check("\(size.rawValue)")
            try await end()
        }
    }

    /// Nothing can be attached to an edit: no place is kept for that. The bar over the field comes with the room.
    func testTheTextOfAnEditKeepsItsPlaceFromTheFirstFrame() async throws {
        for size in Self.sizes {
            try await start(edit: "29", size: size)
            let gate = Gate()
            stage.account.onOpen { _ in await gate.pass() }
            stage.account.opens(with: Records.timeline(rows()))
            watchFromHere()
            stage.app.open(.room(rid: RoomStage.rid))
            try await waitUntil("the first frames") { (self.watch?.looks.count ?? 0) > 10 }
            XCTAssertEqual(watch?.looks.first?.length, Self.text.utf16.count, "the first frame is without the text")
            gate.open()
            try await waitUntil("the list") { self.stage.controller.map { !$0.view.isHidden } ?? false }
            try await settle()
            XCTAssertTrue(try XCTUnwrap(stage.model).writing.edit.isOpen)
            let fields = try XCTUnwrap(watch?.looks).map(\.field)
            let last = try XCTUnwrap(fields.last)
            XCTAssertGreaterThan(last.height, 60, "three lines")
            for (number, field) in fields.enumerated()
            where abs(field.width - last.width) >= 0.5 || abs(field.height - last.height) >= 0.5 {
                XCTFail("\(size.rawValue): frame \(number): the field \(field) for \(last)")
                break
            }
            try await end()
        }
    }

    /// The disk answers later than the page is there.
    func testTheTextComesAMomentAfterThePage() async throws {
        for size in Self.sizes {
            let disk = files.hold(.read)
            try await start(draft: Self.text, size: size)
            stage.account.opens(with: Records.timeline(rows()))
            watchFromHere()
            stage.app.open(.room(rid: RoomStage.rid))
            try await waitUntil("the list") { self.stage.controller.map { !$0.view.isHidden } ?? false }
            try await settle()
            XCTAssertEqual(watch?.looks.last?.length, 0)
            disk.open()
            try await waitUntil("the text") { self.field.textStorage.length > 0 }
            try await settle()
            try check("\(size.rawValue)")
            try await end()
        }
    }

    private func end() async throws {
        watch?.stop()
        watch = nil
        try await stage.close()
        stage = nil
        files = HeldFiles(dirs.texts)
    }

    // The line

    private func goToTheEnd() async throws {
        let list = try XCTUnwrap(stage.controller?.view as? UICollectionView)
        // Lines that come on screen get their own heights.
        for _ in 1...6 {
            list.contentOffset.y = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
            try await stage.frames(5)
        }
    }

    private func encryptTheListsRow(_ on: Bool, _ revision: UInt64) throws {
        let rooms = [Records.row(RoomStage.rid, marks: on ? [.encrypted] : []), Records.row("random")]
        stage.account.set(
            RoomListSnapshot(
                revision: revision, filter: "", loaded: true,
                sections: [RoomSection(id: "all", kind: nil, title: .verbatim(text: "All"), rooms: rooms, folded: nil)])
        )
        try stage.account.publish()
    }

    /// A full disk: over the field, and behind the reason where nobody can write. It goes when the disk takes the text.
    func testADiskThatRefusesIsTold() async throws {
        try await start()
        let told = listen()
        let room = try await stage.open(Records.timeline(rows()))
        let kept = label(Self.keptOpen)
        files.refuseWrites(CocoaError(.fileWriteOutOfSpace))
        field.insertText("so and so")
        try await waitUntil("the line") { self.part("composer.line")?.label == kept }
        XCTAssertNotNil(part("composer.field"))
        try await waitUntil("told") { !told.all.isEmpty }
        let count = files.count(.write)
        field.insertText(" and more")
        try await waitUntil("another try") { self.files.count(.write) > count }
        try await stage.frames(10)
        XCTAssertEqual(part("composer.line")?.label, kept)
        XCTAssertEqual(told.all, [kept], "it is one note")
        try await stage.publish(Records.timeline(rows(), version: 5, send: .readOnly), in: room)
        try await waitUntil("the reason") { self.part("room.bottom") != nil }
        XCTAssertEqual(part("room.bottom")?.label.contains(kept), true)
        files.refuseWrites(nil)
        stage.app.scene(.inactive)
        stage.app.scene(.active)
        try await waitUntil("no note") { self.part("room.bottom")?.label.contains(kept) == false }
        XCTAssertTrue(files.holds("so and so and more"))
    }

    /// The list knows of the encryption before the open room does.
    func testATextThatIsOnlyInMemorySaysSoOverTheField() async throws {
        try await start()
        let told = listen()
        try await stage.open(Records.timeline(rows()))
        field.insertText(Self.text)
        try encryptTheListsRow(true, 20)
        try await waitUntil("the line") { self.part("composer.line")?.label == self.label(Self.keptOpen) }
        XCTAssertNotNil(part("composer.field"))
        try await waitUntil("told") { told.all == [self.label(Self.keptOpen)] }
        field.insertText(" So")
        try await stage.frames(60)
        XCTAssertEqual(told.all.count, 1, "said again")
        field.selectAll(nil)
        field.deleteBackward()
        try await waitUntil("no line") { self.part("composer.line") == nil }
    }

    /// Of the largest text on a turned phone the row leaves no room for it; the keyboard stays.
    func testTheLineGivesWayToTheField() async throws {
        try await start(size: .accessibilityExtraExtraExtraLarge)
        try await stage.open(Records.timeline(rows()))
        try await stage.turn(.landscapeRight)
        try await stage.openKeyboard()
        field.insertText("so and so")
        try encryptTheListsRow(true, 20)
        try await waitUntil("it is known") { self.page.composer.value.line != nil }
        try await stage.frames(20)
        XCTAssertFalse(page.place.lineFits)
        XCTAssertTrue(field.isFirstResponder)
        for view in [field, page.sendButton, page.hideButton] as [UIView] {
            let place = view.convert(view.bounds, to: page.view)
            XCTAssertFalse(view.isHidden)
            XCTAssertLessThanOrEqual(place.maxY, page.view.keyboardLayoutGuide.layoutFrame.minY + 1)
            XCTAssertGreaterThanOrEqual(place.minY, page.view.safeAreaInsets.top - 1)
        }
    }

    /// Encrypted while somebody writes, who may not write any more: one announcement with both sentences.
    /// The text stands under them.
    func testARoomThatIsEncryptedMeanwhile() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await start(size: size)
            let told = listen()
            let room = try await stage.open(Records.timeline(rows()))
            field.insertText("so and so")
            let encrypted = Records.header(send: .muted, encrypted: true)
            try await stage.publish(Records.timeline(rows()).with(header: encrypted), in: room)
            let (why, kept) = (label(L10n.room_composer_block_muted), label(Self.kept))
            try await waitUntil("told") { !told.all.isEmpty }
            XCTAssertEqual(told.all, ["\(why) \(kept)"])
            // At the largest text these are the list's last lines, below the newest message.
            if size != .large { try await goToTheEnd() }
            let last = size == .large ? "room.bottom" : "room.note"
            try await waitUntil("the line") { self.part(last)?.label.contains(kept) == true }
            XCTAssertEqual(part("room.bottom")?.label.contains(why), true)
            XCTAssertNil(part("composer.line"))
            XCTAssertEqual(field.accessibilityIdentifier, "composer.kept")
            XCTAssertFalse(field.isHidden)
            try await stage.frames(60)
            XCTAssertEqual(told.all.count, 1, "said again")
            let line = try XCTUnwrap(part(last)).object.accessibilityFrame
            XCTAssertGreaterThanOrEqual(field.convert(field.bounds, to: nil).minY, line.maxY - 1)
            try await end()
        }
    }

    /// The page hears of the encryption later than the composer, as on a slow phone: the lines of the timeline that says
    /// so take longer than the note waits, or the wait ends just before the page is drawn.
    func testAReasonThatComesLateIsToldWithTheNote() async throws {
        for (lines, main) in [(1.5, 0), (0.5, 0.8)] {
            try await start()
            let told = listen()
            let room = try await stage.open(Records.timeline(rows()))
            makeLines(in: lines)
            field.insertText("so and so")
            // Drawn with the slow clock.
            try await Task.sleep(for: .seconds(lines + 0.5))
            try room.publish(Records.timeline(rows()).with(header: Records.header(send: .muted, encrypted: true)))
            try await waitUntil("the note") {
                self.part("composer.line") != nil || self.stage.model?.header?.encryption.encrypted == true
            }
            // It waits to be told now.
            try await stage.frames(3)
            block(main)
            try await waitUntil("told") { !told.all.isEmpty }
            // Longer than a note waits.
            try await Task.sleep(for: Self.moment)
            XCTAssertEqual(
                told.all, ["\(label(L10n.room_composer_block_muted)) \(label(Self.kept))"],
                "lines after \(lines) s")
            try await end()
        }
    }

    private func makeLines(in seconds: TimeInterval) {
        let texts = stage.shown.texts
        let formats = RoomFormats(texts.language, zone: RowClock.zone, phone: RowClock.region).rows
        let slow: @Sendable () -> Date = {
            Thread.sleep(forTimeInterval: seconds)
            return .now
        }
        stage.model?.draw(
            in: TimelineSetting(zone: RowClock.zone, now: slow) {
                RowContext($0, formats: formats, texts: texts, me: "maya", now: .now)
            })
    }

    /// The main thread does nothing else for so long.
    private func block(_ seconds: TimeInterval) { Thread.sleep(forTimeInterval: seconds) }

    /// A draft of an earlier start, and a message that was cut off by its end, in a room where nobody can write now.
    func testATextFromTheStoreInAClosedRoom() async throws {
        try await start(draft: "Pecans", messages: [nil])
        try await waitUntil("the mark") { self.isMarked }
        let told = listen()
        stage.account.opens(with: Records.timeline(rows(), send: .readOnly))
        stage.app.open(.room(rid: RoomStage.rid))
        let unsure = label(L10n.mobile_composer_came_back_unsure)
        try await waitUntil("the line") { self.part("room.bottom")?.label.contains(unsure) == true }
        XCTAssertEqual(part("room.bottom")?.label.contains(label(L10n.room_composer_block_read_only)), true)
        XCTAssertTrue(field.text == "\(Self.text)\nPecans")
        XCTAssertFalse(field.isEditable || field.isHidden)
        XCTAssertEqual(field.layer.borderWidth, 0, "still the look of the field")
        XCTAssertEqual(field.accessibilityIdentifier, "composer.kept")
        XCTAssertEqual(told.all, [unsure])
    }

    /// Nobody can be asked without a connection. Once there is one, the message is back with its sentence.
    func testAMessageFromBeforeThatIsNotConfirmed() async throws {
        try await start(messages: ["m1"])
        try await waitUntil("the mark") { self.isMarked }
        let told = listen()
        try stage.connect(.offline)
        let room = try await stage.open()
        room.onLocate { _ in throw FfiError.Refused(refusal: .messageGone) }
        try await stage.publish(Records.timeline(rows(), version: 5), in: room)
        let waits = label(L10n.mobile_composer_unsent_waiting)
        try await waitUntil("the line") { self.part("composer.line")?.label == waits }
        try await waitUntil("told") { told.all.contains(waits) }
        XCTAssertTrue(field.text.isEmpty)
        try stage.connect(.online)
        let back = label(L10n.mobile_composer_came_back)
        try await waitUntil("it is back") { self.part("composer.line")?.label == back }
        XCTAssertTrue(field.text == Self.text)
        XCTAssertEqual(told.all.filter { [waits, back].contains($0) }, [waits, back])
        XCTAssertEqual(room.count("send"), 0)
    }

    /// The server answers with an error each time: one sentence, and a composer that keeps its height.
    func testAServerThatFailsAgainAndAgain() async throws {
        let clock = ManualClock()
        try await start(messages: ["m1"], clock: clock.model)
        try await waitUntil("the mark") { self.isMarked }
        let told = listen()
        let gates = (0..<3).map { _ in Gate() }
        watchFromHere()
        let room = try await stage.open()
        room.onLocate { [weak room] _ in
            await gates[(room?.count("locate m1") ?? 1) - 1].pass()
            throw FfiError.Server(reason: "x")
        }
        try await stage.publish(Records.timeline(rows(), version: 5), in: room)
        let waits = label(L10n.mobile_composer_unsent_waiting)
        try await waitUntil("asked") { room.count("locate m1") == 1 }
        gates[0].open()
        try await waitUntil("told") { told.all == [waits] }
        let start = watch?.looks.count ?? 0
        for number in 1...2 {
            clock.advance(by: .seconds(30))
            try await waitUntil("asked again") { room.count("locate m1") == number + 1 }
            try await settle()
            XCTAssertEqual(part("composer.line")?.label, waits)
            gates[number].open()
            try await waitUntil("no answer") { !clock.waits.isEmpty }
            try await settle()
        }
        try await Task.sleep(for: Self.moment)
        XCTAssertEqual(told.all, [waits])
        let heights = Set((watch?.looks.dropFirst(start) ?? []).map(\.composer))
        XCTAssertEqual(heights.count, 1, "the composer jumps: \(heights)")
    }

    /// Encrypted while somebody writes, then not any more: the question stands in the field's place, the text is still
    /// off the disk, and eye and ear learn it, also when the room is opened again.
    func testTheQuestionOverATextThatIsOnlyInMemory() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await start(size: size)
            let room = try await stage.open(Records.timeline(rows()))
            field.insertText("so and so")
            try await stage.publish(Records.timeline(rows()).with(header: Records.header(encrypted: true)), in: room)
            try await waitUntil("in memory") { self.stage.model?.composerNote?.kind == .kept }
            let asks = Records.timeline(rows()).with(
                header: Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false)))
            // At the largest text the question leaves the list no room.
            try room.publish(asks)
            let (why, kept) = (label(L10n.e2e_ask_room_off), label(L10n.mobile_composer_kept_until_closed))
            /// Both, and nothing between them.
            func isAsked() -> Bool {
                guard let said = part("composer.question")?.label else { return false }
                return said.hasPrefix(why) && said.hasSuffix(kept) && said.count <= why.count + kept.count + 2
            }
            try await waitUntil("the question") { isAsked() }
            stage.app.setPath([], for: "a")
            try await waitUntil("no page") { self.stage.page == nil }
            let told = listen()
            stage.account.opens(with: asks)
            try await stage.open()
            try await waitUntil("the question again") { isAsked() }
            try await waitUntil("told") { told.all.contains(kept) }
            XCTAssertEqual(told.all.count { $0.contains(kept) }, 1)
            XCTAssertNotNil(part("composer.agree"))
            XCTAssertFalse(files.holds("so and so"))
            try await end()
        }
    }

    /// What was typed is on screen beside the question with the note as it is without it, and the note has the rest.
    func testTheNoteLeavesTheTextUnderTheQuestion() async throws {
        let table: [(TextLanguage, UIContentSizeCategory, Bool)] = [
            (.en, .accessibilityExtraExtraLarge, false), (.ru, .accessibilityExtraLarge, false),
            (.en, .accessibilityLarge, true),
        ]
        for (language, size, isTurned) in table {
            let what = "\(language), \(size.rawValue), turned \(isTurned)"
            stage = try await RoomStage(language, size: size, texts: files)
            let room = try await stage.open(Records.timeline(rows()))
            if isTurned { try await stage.turn(.landscapeRight) }
            field.insertText("so and so")
            var version: UInt64 = 20
            func give(_ header: RoomHeader) throws {
                version += 1
                try room.publish(Records.timeline(rows(), version: version).with(header: header))
            }
            func ask(note: Bool) async throws -> (text: CGRect, words: CGFloat) {
                try give(Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false)))
                try await waitUntil("\(what): the question, note \(note)") {
                    let line = self.page.composer.value.line
                    return line?.id == "composer.question" && (line?.more != nil) == note
                        && self.part("composer.question") != nil
                }
                try await stage.frames(20)
                XCTAssertFalse(field.isHidden, "\(what), note \(note): what was typed is not there")
                let place = field.convert(field.bounds, to: nil)
                XCTAssertTrue(stage.window.bounds.contains(place), "\(what), note \(note)")
                XCTAssertGreaterThanOrEqual(place.minY, page.view.safeAreaInsets.top - 1, "\(what), note \(note)")
                let words = try XCTUnwrap(part("composer.question")).object.accessibilityFrame
                let line = try XCTUnwrap(page.composer.subviews.first { $0 is HostedLine })
                XCTAssertLessThanOrEqual(place.maxY, words.minY + 1, "\(what), note \(note)")
                return (place, line.bounds.height)
            }
            let without = try await ask(note: false)
            try give(Records.header(encrypted: true))
            try await waitUntil("in memory") { self.stage.model?.composerNote?.kind == .kept }
            let with = try await ask(note: true)
            XCTAssertEqual(with.text.height, without.text.height, accuracy: 0.5, what)
            XCTAssertGreaterThanOrEqual(with.words, without.words, "\(what): the question's own words are cut")
            try await end()
        }
    }

    /// Why nobody can write stands where it does without the note, whatever the note is, or, where there is room for both,
    /// right above the note.
    func testTheReasonStandsWhereItDoesWithoutTheNote() async throws {
        let table: [(TextLanguage, UIContentSizeCategory, Bool)] = [
            (.en, .accessibilityExtraExtraExtraLarge, false), (.ru, .accessibilityExtraExtraLarge, true),
            (.ru, .accessibilityExtraLarge, true),
        ]
        for (language, size, isTurned) in table {
            for kind in [ComposerNote.Kind.kept, .error] {
                let what = "\(language), \(size.rawValue), turned \(isTurned), \(kind)"
                func place(note: Bool) async throws -> (reason: ClosedRange<CGFloat>, isAllThere: Bool) {
                    try await openClosed(language, size, isTurned: isTurned, note: note ? kind : nil, like: kind)
                    let frame = try stage.now()
                    let place = try XCTUnwrap(frame.lines["end"], "\(what), note \(note): it is not there")
                    XCTAssertGreaterThanOrEqual(place.lowerBound, frame.free.lowerBound - 1, "\(what), note \(note)")
                    XCTAssertLessThanOrEqual(place.upperBound, frame.free.upperBound + 1, "\(what), note \(note)")
                    let last = try XCTUnwrap(frame.lines[note ? "end.note" : "end"], "\(what), note \(note)")
                    XCTAssertEqual(last.lowerBound, note ? place.upperBound : place.lowerBound, accuracy: 1, what)
                    try await end()
                    return (place, abs(last.upperBound - frame.free.upperBound) <= 1)
                }
                let (without, with) = (try await place(note: false), try await place(note: true))
                XCTAssertTrue(without.isAllThere, "\(what): too much for this test")
                guard !with.isAllThere else { continue }
                XCTAssertEqual(with.reason.lowerBound, without.reason.lowerBound, accuracy: 1, what)
                XCTAssertEqual(with.reason.upperBound, without.reason.upperBound, accuracy: 1, what)
            }
        }
    }

    /// A closed room in which a text stands, with the note of this kind or without; `like`: closed as with that one.
    @discardableResult
    private func openClosed(
        _ language: TextLanguage, _ size: UIContentSizeCategory, isTurned: Bool, note: ComposerNote.Kind?,
        like kind: ComposerNote.Kind
    ) async throws -> (room: FakeRoom, header: RoomHeader) {
        // Without the text of the time before.
        dirs.remove()
        dirs = try TempDirs()
        files = HeldFiles(dirs.texts)
        stage = try await RoomStage(language, size: size, texts: files)
        // The newest one is short.
        let room = try await stage.open(Records.timeline(rows(29)))
        if isTurned { try await stage.turn(.landscapeRight) }
        room.onSend { _ in throw FfiError.MessageTooLong(max: 5) }
        field.insertText("so and so")
        if note == .error {
            page.sendButton.sendActions(for: .primaryActionTriggered)
            try await waitUntil("an error") { self.stage.model?.composerNote?.kind == .error }
        }
        let header =
            kind == .kept
            ? Records.header(encrypted: true, sending: .notEncrypted) : Records.header(send: .readOnly)
        try await stage.publish(Records.timeline(rows(29), version: 20).with(header: header), in: room)
        if kind == .kept, note == nil { stage.model?.writing.composer.isInMemoryOnly = false }
        try await waitUntil("closed") { !self.field.isEditable && self.stage.model?.composerNote?.kind == note }
        try await stage.frames(60)
        return (room, header)
    }

    /// The list goes on from there: with a new message, another text size, another height below it and a turn. Whoever
    /// reads further up keeps the place while the note comes and goes, and whoever reads the reason keeps that.
    func testTheListGoesOnAboveTheNote() async throws {
        let (room, header) = try await openClosed(
            .en, .accessibilityExtraExtraExtraLarge, isTurned: false, note: .kept, like: .kept)
        let controller = try XCTUnwrap(stage.controller)
        let list = try XCTUnwrap(controller.view as? UICollectionView)
        let composer = try XCTUnwrap(stage.model?.writing.composer)
        func expectNewest(_ what: String, _ id: Int, at wanted: String? = nil) async throws {
            try await stage.frames(60)
            let frame = try stage.now()
            let ends = ["end.note", "end", "m:\(id)"].filter {
                abs((frame.lines[$0]?.upperBound ?? 0) - frame.free.upperBound) <= 1.5
            }
            XCTAssertFalse(ends.isEmpty, "\(what): no line ends where the free area does")
            if let wanted { XCTAssertEqual(ends, [wanted], what) }
            XCTAssertGreaterThan(frame.lines["m:\(id)"]?.upperBound ?? 0, frame.free.lowerBound, what)
            XCTAssertTrue(controller.followsNewest, "\(what): not followed")
            XCTAssertNil(part("button.newest"), what)
        }
        try await expectNewest("closed", 28, at: "end")
        try await stage.publish(Records.timeline(rows(31), version: 21).with(header: header), in: room)
        try await expectNewest("a message", 30, at: "end")
        for isThere in [false, true] {
            composer.isInMemoryOnly = isThere
            try await expectNewest("note \(isThere)", 30, at: "end")
        }
        page.additionalSafeAreaInsets.bottom = 30
        try await expectNewest("higher", 30)
        page.additionalSafeAreaInsets.bottom = 0
        try await expectNewest("as high as before", 30, at: "end")
        for size in [UIContentSizeCategory.accessibilityMedium, .accessibilityExtraExtraExtraLarge] {
            stage.window.traitOverrides.preferredContentSizeCategory = size
            try await stage.frames(60)
            try await expectNewest(size.rawValue, 30)
        }
        for to in [UIInterfaceOrientationMask.landscapeRight, .portrait] {
            try await stage.turn(to)
            try await stage.frames(60)
            try await expectNewest("turned \(to == .landscapeRight)", 30, at: to == .portrait ? "end" : nil)
        }
        // Somewhere else.
        for (what, id) in [("further up", "m:15"), ("the reason", "end")] {
            composer.isInMemoryOnly = false
            try await stage.frames(20)
            if id == "end" {
                // There it leaves the newest message no room.
                try await stage.turn(.landscapeRight)
                try await stage.frames(60)
                try await goToTheEnd()
                XCTAssertFalse(controller.followsNewest, "the reason is too low for this test")
            } else {
                list.contentOffset.y = list.contentSize.height / 2
                try await stage.frames(20)
            }
            let id = id == "end" ? id : try XCTUnwrap(stage.now().lines.keys.first { $0.hasPrefix("m:") })
            let before = try XCTUnwrap(stage.now().lines[id]).lowerBound
            for isThere in [true, false] {
                composer.isInMemoryOnly = isThere
                try await stage.frames(30)
                let now = try XCTUnwrap(stage.now().lines[id], "\(what), note \(isThere): it is gone").lowerBound
                XCTAssertEqual(now, before, accuracy: 1, "\(what), note \(isThere)")
            }
        }
    }

    // By ear

    /// Longer than a note waits before it is told.
    private static let moment = Duration.milliseconds(700)

    /// The room is closed for writing while a message is at its call, which is then refused; or that is known first.
    func testTheReasonIsSaidOnce() async throws {
        let why = L10n.room_composer_block_read_only
        for (size, isClosedFirst) in [
            (UIContentSizeCategory.large, true), (.accessibilityExtraExtraExtraLarge, true), (.large, false),
        ] {
            try await start(size: size)
            let told = listen()
            let room = try await stage.open(Records.timeline(rows()))
            let gate = Gate()
            room.onSend { _ in
                await gate.pass()
                throw FfiError.Refused(refusal: .roomNotWritable)
            }
            field.insertText("so and so")
            page.sendButton.sendActions(for: .primaryActionTriggered)
            try await waitUntil("at the call") { room.texts.count == 1 }
            let closed = Records.timeline(rows()).with(header: Records.header(send: .readOnly))
            if isClosedFirst { try await stage.publish(closed, in: room) } else { room.set(closed) }
            if isClosedFirst { try await waitUntil("told") { !told.all.isEmpty } }
            gate.open()
            try await waitUntil("back") { self.field.textStorage.length > 0 && self.stage.model?.composerNote != nil }
            try await waitUntil("told") { !told.all.isEmpty }
            if !isClosedFirst { try await stage.publish(closed, in: room) }
            try await waitUntil("closed") { self.part("room.bottom") != nil }
            try await stage.frames(30)
            XCTAssertEqual(told.all, [label(why)], "\(size.rawValue), closed first \(isClosedFirst)")
            let seen = Ear.elements(stage.window).map { $0.label.components(separatedBy: label(why)).count - 1 }
            XCTAssertEqual(seen.reduce(0, +), 1, "\(size.rawValue): on screen")
            try await end()
        }
    }

    /// An error takes the note's place before the page is seen again.
    func testANoteThatHasGoneIsNotSaid() async throws {
        try await start()
        let told = listen()
        let room = try await stage.open(Records.timeline(rows()))
        let gate = Gate()
        room.onSend { _ in
            await gate.pass()
            throw FfiError.MessageTooLong(max: 5)
        }
        field.insertText("so and so")
        page.sendButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("at the call") { room.texts.count == 1 }
        field.insertText("more")
        // Until then nothing is told, however long the steps take.
        stage.shown.phase = .inactive
        try await stage.frames(10)
        try encryptTheListsRow(true, 20)
        try await waitUntil("the note") { self.part("composer.line")?.label == self.label(Self.keptOpen) }
        gate.open()
        let error = label(L10n.room_composer_too_long(count: 5))
        try await waitUntil("the error") { self.part("composer.line")?.label == error }
        XCTAssertEqual(told.all, [])
        stage.shown.phase = .active
        try await Task.sleep(for: Self.moment)
        XCTAssertEqual(told.all, [error], "and not the note")
    }

    /// Whoever comes back to the page hears what became of the message, if that still stands there. Of a room under
    /// another one the short message tells by its name.
    func testAnErrorIsSaidWhenThePageIsSeen() async throws {
        for (isCovered, isTypedOver) in [(false, false), (true, false), (true, true)] {
            try await start()
            let told = listen()
            let room = try await stage.open(Records.timeline(rows()))
            let gate = Gate()
            room.onSend { _ in
                await gate.pass()
                throw FfiError.MessageTooLong(max: 5)
            }
            field.insertText("so and so")
            page.sendButton.sendActions(for: .primaryActionTriggered)
            try await waitUntil("at the call") { room.texts.count == 1 }
            let composer = try XCTUnwrap(stage.model).writing.composer
            if isCovered {
                stage.app.navigator.path = HomePath(server: "a", places: stage.app.places + [.room(rid: "random")])
                try await waitUntil("over it") { self.stage.model?.rid == "random" && self.stage.page != nil }
                try await stage.frames(30)
            } else {
                stage.shown.phase = .inactive
                try await stage.frames(10)
            }
            gate.open()
            try await waitUntil("the error") { composer.error != nil }
            let error = label(L10n.room_composer_too_long(count: 5))
            let short = label(L10n.mobile_room_left_not_sent(room: "Lounge"))
            if isCovered { try await waitUntil("the short message") { told.all == [short] } }
            try await Task.sleep(for: Self.moment)
            let before = isCovered ? [short] : []
            XCTAssertEqual(told.all, before, "said where nobody sees it")
            if isTypedOver { composer.typed("else", base: composer.version) }
            if isCovered {
                stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: RoomStage.rid)])
                try await waitUntil("back") { self.stage.model?.rid == RoomStage.rid && self.stage.page != nil }
                try await stage.frames(30)
            } else {
                stage.shown.phase = .active
            }
            if !isTypedOver { try await waitUntil("told") { told.all.count > before.count } }
            try await Task.sleep(for: Self.moment)
            XCTAssertEqual(told.all, before + (isTypedOver ? [] : [error]), "covered \(isCovered)")
            try await end()
        }
    }

    /// A page does not come and a message comes back while nobody sees the room: one announcement tells of both.
    func testTwoFailuresAreToldTogether() async throws {
        for isCovered in [false, true] {
            try await start()
            let told = listen()
            let failure = ErrorInfo(kind: .network, reason: nil)
            func timeline(_ version: UInt64, loading: Bool = false, error: ErrorInfo? = nil) -> TimelineSnapshot {
                Records.timeline(rows(), more: true, loading: loading, loaded: true, error: error, version: version)
            }
            let room = try await stage.open(timeline(2))
            let gate = Gate()
            room.onSend { _ in
                await gate.pass()
                throw FfiError.MessageTooLong(max: 5)
            }
            field.insertText("so and so")
            page.sendButton.sendActions(for: .primaryActionTriggered)
            try await waitUntil("at the call") { room.texts.count == 1 }
            let model = try XCTUnwrap(stage.model)
            if isCovered {
                stage.app.navigator.path = HomePath(server: "a", places: stage.app.places + [.room(rid: "random")])
                try await waitUntil("over it") { self.stage.model?.rid == "random" && self.stage.page != nil }
                try await stage.frames(30)
            } else {
                stage.shown.phase = .inactive
                try await stage.frames(10)
            }
            try room.publish(timeline(4, loading: true))
            try await waitUntil("the ring") { model.top == .loading }
            try room.publish(timeline(6, error: failure))
            try await waitUntil("no page") { model.failures == 1 }
            gate.open()
            try await waitUntil("the error") { model.writing.composer.error != nil }
            let before = isCovered ? [label(L10n.mobile_room_left_not_sent(room: "Lounge"))] : []
            if isCovered { try await waitUntil("the short message") { told.all == before } }
            try await Task.sleep(for: Self.moment)
            XCTAssertEqual(told.all, before, "said where nobody sees it")
            if isCovered {
                stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: RoomStage.rid)])
            } else {
                stage.shown.phase = .active
            }
            try await waitUntil("told") { told.all.count > before.count }
            try await Task.sleep(for: Self.moment)
            let both = [Sentences.inRoom(failure), L10n.room_composer_too_long(count: 5)].map(label)
            XCTAssertEqual(told.all, before + [both.joined(separator: " ")], "covered \(isCovered)")
            try await end()
        }
    }

    /// The app is not in front when the note comes, or not any more when it would be told.
    func testANoteIsSaidWhenThePageIsSeen() async throws {
        try await start()
        try await stage.open(Records.timeline(rows()))
        let (told, kept) = (listen(), label(Self.keptOpen))
        try encryptTheListsRow(true, 20)
        /// The page has heard of it.
        func appears(_ phase: ScenePhase) async throws {
            stage.shown.phase = phase
            try await stage.frames(10)
        }
        /// Only what must not come is bounded by a time.
        func expectNothingMore(_ what: String, line: UInt = #line) async throws {
            let count = told.all.count
            try await Task.sleep(for: Self.moment)
            XCTAssertEqual(told.all.count, count, what, line: line)
        }
        // It goes again while nobody looks; another one stays; and of the next it is known.
        for (number, count) in [0, 1, 1].enumerated() {
            try await appears(.inactive)
            field.insertText("a")
            try await waitUntil("the note") { self.part("composer.line")?.label == kept }
            func empties() async throws {
                field.deleteBackward()
                try await waitUntil("no note") { self.part("composer.line") == nil }
            }
            if number == 0 { try await empties() }
            try await expectNothingMore("nobody looks, \(number)")
            try await appears(.active)
            if number == 1 { try await waitUntil("told") { !told.all.isEmpty } }
            try await expectNothingMore("seen again, \(number)")
            XCTAssertEqual(told.all, Array(repeating: kept, count: count))
            if number == 1 { try await empties() }
        }
    }

    /// What a text waits for goes with its only letter and comes with the next one: once for each message.
    func testTheFirstLetterComesAndGoes() async throws {
        try await start()
        let room = try await stage.open(Records.timeline(rows()))
        let told = listen()
        let gate = Gate()
        room.onSend { _ in await gate.pass() }
        field.insertText("so and so")
        page.sendButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("at the call") { room.texts.count == 1 }
        for number in 0..<2 {
            field.insertText("a")
            try await waitUntil("the line") { self.part("composer.line") != nil }
            try await waitUntil("told") { !told.all.isEmpty }
            // What must not come: the same once more.
            if number > 0 { try await Task.sleep(for: Self.moment) }
            field.deleteBackward()
            try await waitUntil("no line") { self.part("composer.line") == nil }
        }
        XCTAssertEqual(told.all, [label(L10n.mobile_composer_waits)])
        gate.open()
    }
}
