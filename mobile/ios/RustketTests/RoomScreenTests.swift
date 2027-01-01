import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A room's page in the app's own stack. No message names a room.
@MainActor
final class RoomScreenTests: XCTestCase {
    /// The most that a line which stays may move, in points.
    private let most: CGFloat = 1
    private var stage: RoomStage!

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
    }

    private func rows(_ numbers: Range<Int>) -> [MessageRow] {
        numbers.map { number in
            let words = String(repeating: "some words ", count: 1 + number % 7 * 3)
            return Records.message(
                "\(number)", at: Int64(number) * 1000, body: RowRecords.plain("\(number) \(words)"),
                follows: number % 3 != 0)
        }
    }

    private func line(_ number: Int) -> String { TimelineLines.id(ofMessage: "\(number)") }

    /// How far the end of a line is from the end of what is free.
    private func end(_ id: String) throws -> CGFloat {
        let frame = try stage.now()
        return try XCTUnwrap(frame.lines[id], "the line is not on screen").upperBound - frame.free.upperBound
    }

    /// The screen below `y`, as a picture.
    private func end(from y: CGFloat) throws -> Data {
        let picture = stage.picture()
        let part = UIGraphicsImageRenderer(size: CGSize(width: picture.size.width, height: 40)).image { _ in
            picture.draw(at: CGPoint(x: 0, y: -y))
        }
        return try XCTUnwrap(part.pngData())
    }

    private func dragToTheMiddle() async throws {
        let list = try XCTUnwrap(stage.controller?.view as? UICollectionView)
        for _ in 1...6 {
            list.contentOffset.y = (list.contentSize.height - list.bounds.height) / 2
            list.layoutIfNeeded()
        }
        try await stage.frames(5)
    }

    /// The largest way that a line has moved over all frames noted.
    private func moved() throws -> CGFloat {
        let frames = try XCTUnwrap(stage.recorder).frames
        XCTAssertGreaterThan(frames.count, 5)
        var worst: CGFloat = 0
        for (one, two) in zip(frames, frames.dropFirst()) {
            for (id, place) in one.lines {
                guard let next = two.lines[id] else { continue }
                worst = max(worst, abs(next.lowerBound - place.lowerBound))
            }
        }
        return worst
    }

    // What stands in the place of the messages

    func testTheTableOfTheStates() {
        let (sentence, note) = (L10n.app_close, EncryptionNote(Records.header(body: .enterPassphrase)))
        XCTAssertNotNil(note)
        XCTAssertNil(EncryptionNote(Records.header()))
        for hasMessages in [false, true] {
            for content in [RoomContent.loading, .empty, .lines] {
                XCTAssertEqual(RoomArea(.opening, content, nil, hasMessages: hasMessages), .loading)
                XCTAssertEqual(
                    RoomArea(.failed(sentence), content, note, hasMessages: hasMessages), .failed(sentence))
                let ended = L10n.mobile_room_closed_signed_out
                XCTAssertEqual(RoomArea(.closed(ended), content, note, hasMessages: hasMessages), .closed(ended))
            }
            XCTAssertEqual(RoomArea(.open, .lines, nil, hasMessages: hasMessages), .list)
        }
        XCTAssertEqual(RoomArea(.open, .loading, nil, hasMessages: false), .loading)
        XCTAssertEqual(RoomArea(.open, .empty, nil, hasMessages: false), .empty)
        // A page whose room or thread is gone goes as it was.
        let ends = [
            L10n.mobile_room_closed_gone, L10n.mobile_thread_closed_gone, L10n.mobile_room_left_not_sent(room: "x"),
        ]
        for gone in ends.map(RoomPhase.closed) {
            XCTAssertEqual(RoomArea(gone, .lines, nil, hasMessages: true), .list)
            XCTAssertEqual(RoomArea(gone, .loading, nil, hasMessages: false), .loading)
        }
        guard let note else { return }
        for content in [RoomContent.loading, .empty, .lines] {
            XCTAssertEqual(RoomArea(.open, content, note, hasMessages: false), .locked(note))
        }
        XCTAssertEqual(RoomArea(.open, .lines, note, hasMessages: true), .list)
    }

    func testThePageShowsTheListOnlyWhereThereAreMessages() async throws {
        stage = try await RoomStage()
        let room = try await stage.open()
        XCTAssertNil(stage.controller, "a list while the room opens")
        try await stage.publish(Records.timeline(), in: room)
        XCTAssertNil(stage.controller, "a list in an empty room")
        try await stage.publish(Records.timeline(body: .waitingKeys), in: room)
        XCTAssertNil(stage.controller, "a list without anything to read")
        let locked = Records.timeline(rows(0..<30), body: .waitingKeys)
        try await stage.publish(locked, in: room)
        XCTAssertEqual(try end(line(29)), 0, accuracy: most)
        let covered = try stage.now().free
        try await stage.publish(Records.timeline(rows(0..<30)), in: room)
        try await stage.frames(5)
        XCTAssertLessThan(try stage.now().free.lowerBound, covered.lowerBound - 40, "why nothing can be read")
        XCTAssertEqual(try end(line(29)), 0, accuracy: most)
    }

    func testARoomThatFailedOpensAfterRetry() async throws {
        stage = try await RoomStage()
        stage.account.onOpen { _ in throw FfiError.Internal(reason: "none") }
        stage.app.open(.room(rid: RoomStage.rid))
        try await waitUntil("the failure") {
            let area = self.stage.model.map { RoomArea($0, self.stage.app.accounts[0].encryption) }
            guard case .failed? = area else { return false }
            return true
        }
        stage.account.onOpen { _ in }
        stage.model?.retry()
        try await waitUntil("the room is open") { self.stage.model?.phase == .open }
        try await stage.publish(Records.timeline(rows(0..<30)), in: try XCTUnwrap(stage.account.opened.last))
        XCTAssertEqual(try end(line(29)), 0, accuracy: most)
    }

    func testARoomThatIsClosed() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(Records.timeline(rows(0..<30)))
        try room.end(.signedOut)
        try await waitUntil("the messages are gone") { self.stage.controller == nil }
        XCTAssertEqual(
            stage.model.map { RoomArea($0, stage.app.accounts[0].encryption) },
            .closed(L10n.mobile_room_closed_signed_out))
    }

    func testARoomThatIsGoneTakesItsPageAway() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(Records.timeline(rows(0..<30)))
        try room.end(.gone)
        try await waitUntil("the page is gone") { self.stage.app.places.isEmpty && self.stage.controller == nil }
        XCTAssertNotNil(stage.app.messages.current)
    }

    func testThePageKeepsItsMessagesWhileItSlidesAway() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline(rows(0..<30)))
        stage.recorder?.clear()
        stage.app.setPath([], for: "a")
        XCTAssertNil(stage.model)
        try await waitUntil("the page is gone") { self.stage.controller == nil }
        let frames = try XCTUnwrap(stage.recorder).frames
        XCTAssertGreaterThan(frames.duration, 0.04, "it slid away without a frame")
        XCTAssertFalse(frames.contains { $0.lines.isEmpty })
    }

    func testALinkPutsAnotherRoomInItsPlace() async throws {
        stage = try await RoomStage()
        let first = try await stage.open(Records.timeline(rows(0..<30)))
        stage.core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil) }
        stage.app.handleLink("rocketchat://room")
        try await waitUntil("the other room") {
            self.stage.account.opened.count == 2 && self.stage.model?.phase == .open
        }
        XCTAssertEqual(first.count("detach"), 1)
        let second = try XCTUnwrap(stage.account.opened.last)
        try await stage.publish(Records.timeline(rows(50..<90), rid: "random"), in: second)
        try await stage.frames(30)
        XCTAssertEqual(try end(line(89)), 0, accuracy: most)
        XCTAssertNil(try stage.now().lines[line(29)])
    }

    // What lies over the list

    func testSavedRowsUnderTheStrip() async throws {
        stage = try await RoomStage()
        let saved = Records.timeline(rows(0..<40), loading: true, loaded: false, saved: true)
        try await stage.open(saved)
        XCTAssertEqual(try end(line(39)), 0, accuracy: most)
        try await dragToTheMiddle()
        let before = try stage.now().free
        stage.recorder?.clear()
        try stage.connect(.offline, saved: SavedData(atMs: 1_000_000))
        try await waitUntil("the strip", timeout: 5) { self.stage.app.accounts[0].strip.isShown }
        try await stage.frames(20)
        XCTAssertGreaterThan(try stage.now().free.lowerBound, before.lowerBound + 20, "the strip covers nothing")
        try stage.connect(.online)
        try await waitUntil("no strip", timeout: 5) { !self.stage.app.accounts[0].strip.isShown }
        try await stage.frames(20)
        XCTAssertEqual(try stage.now().free, before)
        XCTAssertLessThanOrEqual(try moved(), most)
    }

    func testTypingMovesNoRow() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            stage = try await RoomStage(size: size)
            let timeline = Records.timeline(rows(0..<30))
            let room = try await stage.open(timeline)
            let free = try stage.now().free
            stage.recorder?.clear()
            for typing in [
                L10n.mobile_text(text: "Leo is typing"), L10n.mobile_text(text: String(repeating: "Leo\n", count: 99)),
                nil,
            ] {
                try await stage.publish(timeline.with(typing: typing), in: room)
                XCTAssertEqual(try stage.now().free, free)
            }
            XCTAssertLessThanOrEqual(try moved(), most)
            try await stage.close()
            stage = nil
        }
    }

    func testAShortMessageCoversNoNewestRow() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline(rows(0..<30)))
        let free = try stage.now().free
        let below = try end(from: free.upperBound + 28)
        stage.app.messages.post(L10n.mobile_room_no_app_for_link)
        try await waitUntil("the message") { ((try? self.stage.now().free.upperBound) ?? 0) < free.upperBound - 40 }
        try await stage.frames(10)
        XCTAssertEqual(try end(line(29)), 0, accuracy: most)
        XCTAssertEqual(try end(from: free.upperBound + 28), below, "it lies over the line at the end")
        stage.app.messages.close(try XCTUnwrap(stage.app.messages.current).id)
        try await waitUntil("no message") { (try? self.stage.now().free) == free }
        try await stage.frames(10)
        XCTAssertEqual(try end(line(29)), 0, accuracy: most)
    }

    func testTheLineAtTheEndIsPartOfTheListAtLargeText() async throws {
        stage = try await RoomStage()
        let locked = Records.timeline(rows(0..<30)).with(header: Records.header().with(send: .readOnly))
        try await stage.open(locked)
        XCTAssertEqual(try end(line(29)), 0, accuracy: most)
        XCTAssertNil(try stage.now().lines["end"])
        let below = try stage.now().free.upperBound
        for turned in [false, true] {
            if turned { try await stage.turn(.landscapeRight) }
            stage.window.traitOverrides.preferredContentSizeCategory = .accessibilityExtraLarge
            try await stage.frames(70)
            XCTAssertEqual(try end("end"), 0, accuracy: most, "turned \(turned)")
            stage.window.traitOverrides.preferredContentSizeCategory = .large
            try await stage.frames(70)
            XCTAssertEqual(try end(line(29)), 0, accuracy: most, "turned \(turned)")
            XCTAssertNil(try stage.now().lines["end"])
        }
        try await stage.turn(.portrait)
        XCTAssertEqual(try stage.now().free.upperBound, below, accuracy: most)
        XCTAssertEqual(try end(line(29)), 0, accuracy: most)
    }

    /// Something of the newest message is on screen when a room opens, also on a turned phone.
    func testTheLargestTextShowsAMessageAtFirst() async throws {
        stage = try await RoomStage(size: .accessibilityExtraExtraExtraLarge)
        let room = try await stage.open(Records.timeline(rows(0..<30)))
        func seen() throws -> CGFloat {
            let frame = try stage.now()
            return frame.lines.filter { $0.key.hasPrefix("m:") }.reduce(0) {
                $0
                    + max(
                        0,
                        min($1.value.upperBound, frame.free.upperBound)
                            - max($1.value.lowerBound, frame.free.lowerBound))
            }
        }
        XCTAssertGreaterThan(try seen(), 44)
        // Why nobody can write stays: upright there is room for both.
        let timeline = Records.timeline(rows(0..<30))
        try await stage.publish(timeline.with(header: Records.header().with(send: .readOnly)), in: room)
        try await stage.frames(10)
        XCTAssertEqual(try end("end"), 0, accuracy: most)
        XCTAssertGreaterThan(try seen(), 44)
        try await stage.publish(timeline, in: room)
        try await stage.turn(.landscapeRight)
        XCTAssertNil(try stage.now().lines["end"], "a line without words")
        XCTAssertGreaterThan(try seen(), 44)
    }

    func testAnotherSizeKeepsWhatIsRead() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline(rows(0..<60)))
        try await dragToTheMiddle()
        let frame = try stage.now()
        // The one that the upper edge cuts: at the largest text the rest of it can fill the list.
        let id = try XCTUnwrap(
            frame.lines.filter { $0.key.hasPrefix("m:") && $0.value.upperBound >= frame.free.lowerBound + 1 }.min {
                $0.value.lowerBound < $1.value.lowerBound
            }?.key)
        let sizes: [UIContentSizeCategory] = [.accessibilityExtraExtraExtraLarge, .large]
        for size in sizes {
            stage.window.traitOverrides.preferredContentSizeCategory = size
            try await stage.frames(70)
            let now = try stage.now()
            XCTAssertTrue(now.lines[id]?.overlaps(now.free) ?? false, "the line that was read is gone")
        }
        let place = try XCTUnwrap(stage.now().lines[id]?.lowerBound)
        XCTAssertEqual(place, try XCTUnwrap(frame.lines[id]?.lowerBound), accuracy: 3)
    }

    // The timeline

    func testAnotherTimelineAfterAnOfflineStartDrawsNoEmptyFrame() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(
            Records.timeline(rows(0..<30), epoch: 1, loading: true, loaded: false, saved: true))
        let controller = try XCTUnwrap(stage.controller)
        stage.recorder?.clear()
        try room.publish(Records.timeline(epoch: 2, loading: true, loaded: false))
        try await stage.frames(20)
        try await stage.publish(Records.timeline(rows(5..<40), epoch: 2, more: true), in: room)
        try await stage.frames(20)
        XCTAssertTrue(stage.controller === controller, "another list")
        let frames = try XCTUnwrap(stage.recorder).frames
        XCTAssertGreaterThan(frames.count, 40)
        XCTAssertFalse(frames.contains { frame in !frame.lines.keys.contains { $0.hasPrefix("m:") } })
        XCTAssertEqual(try end(line(39)), 0, accuracy: most)
    }

    func testTheTopAsksForOlderMessages() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(Records.timeline(rows(0..<40), more: true))
        XCTAssertEqual(room.count("older"), 0, "asked from the end")
        let list = try XCTUnwrap(stage.controller?.view as? UICollectionView)
        for _ in 1...6 {
            list.contentOffset.y = -list.adjustedContentInset.top
            list.layoutIfNeeded()
        }
        try await waitUntil("a page is asked for") { room.count("older") == 1 }
    }

    func testAnotherLanguageDrawsTheRowsAnew() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline(rows(0..<30)))
        let model = try XCTUnwrap(stage.model)
        let looks = model.view.lines.map(\.look)
        stage.shown.texts = Texts(directory: KitFiles.strings, language: .ru) { XCTFail($0) }
        try await waitUntil("other rows") { model.view.lines.map(\.look) != looks }
        try await stage.frames(10)
        XCTAssertEqual(try end(line(29)), 0, accuracy: most)
    }

    // The bar

    func testTheTitleBeforeAndAfterTheHeader() async throws {
        let direct = Records.row(
            RoomStage.rid, name: "Leo", kind: .direct, marks: [.favorite, .encrypted], status: .online)
        stage = try await RoomStage(rooms: [direct])
        let gate = Gate()
        stage.account.onOpen { _ in await gate.pass() }
        stage.app.open(.room(rid: RoomStage.rid))
        let (account, model) = (stage.app.accounts[0], try XCTUnwrap(stage.model))
        let before = try XCTUnwrap(RoomFacts(account, model))
        XCTAssertTrue(before.name == "Leo" && before.kind == .direct && before.presence == .online)
        XCTAssertEqual(before.marks, [.favorite, .encrypted])
        gate.open()
        try await waitUntil("the room is open") { model.phase == .open }
        let header = Records.header("Leo B", encrypted: true, marked: true).with(kind: .direct, dmStatus: .away)
        try await stage.publish(
            Records.timeline(rows(0..<3)).with(header: header), in: try XCTUnwrap(stage.account.opened.last))
        let after = try XCTUnwrap(RoomFacts(account, model))
        XCTAssertTrue(after.name == "Leo B" && after.kind == .direct && after.presence == .away)
        XCTAssertEqual(after.marks, [.favorite, .encrypted])
        // Readable text goes into it, whatever the list says.
        let agreed = Records.header("Leo B", encrypted: true, sending: .agreed).with(kind: .direct, dmStatus: .away)
        try await stage.publish(
            Records.timeline(rows(0..<3), version: 5).with(header: agreed), in: try XCTUnwrap(stage.account.opened.last)
        )
        XCTAssertEqual(RoomFacts(account, model)?.marks, [.favorite])
        // What was known of people is old now.
        try stage.connect(.offline)
        try await waitUntil("the strip", timeout: 5) { account.strip.isShown }
        XCTAssertNil(RoomFacts(account, model)?.presence)
    }

    func testNothingOfARoomIsPrinted() async throws {
        let secret = "Leo-Secret"
        stage = try await RoomStage()
        let timeline = Records.timeline([Records.message(secret, body: RowRecords.plain(secret))], name: secret)
        try await stage.open(timeline.with(typing: L10n.mobile_text(text: secret)))
        let model = try XCTUnwrap(stage.model)
        let account = stage.app.accounts[0]
        let note = try XCTUnwrap(EncryptionNote(Records.header(secret, body: .enterPassphrase)))
        let sentence = L10n.mobile_text(text: secret)
        let shown: [Any?] = [
            RoomPage(app: stage.app, account: account, model: model),
            RoomScreen(app: stage.app, account: account, chat: Chat(rid: secret)),
            RoomFacts(account, model), note, RoomArea.locked(note), RoomArea.failed(sentence),
            RoomEnd(note: note, reason: sentence), RoomEndLine(end: RoomEnd(note: note, reason: sentence)) {},
            RoomNoteLine(note: sentence), TypingWords(words: secret), EncryptionStrip(note: note) {},
            EncryptionPanel(note: note) {}, stage.controller,
        ]
        for (number, one) in shown.enumerated() {
            var printed = ""
            dump(one, to: &printed)
            printed += "\(String(describing: one)) \(String(reflecting: one))"
            XCTAssertFalse(printed.contains(secret), "number \(number)")
        }
    }
}
