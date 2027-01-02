import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The bar over the messages, the button to the newest one, and where they lead.
final class RoomJumpTests: RoomReadingTestCase {
    private func unread(_ first: Int, of count: Int, version: UInt64 = 1) -> TimelineSnapshot {
        Records.timeline(
            rows(0..<count), divider: "\(first)", reading: .firstUnread, first: "\(first)", version: version)
    }

    private func tap(_ id: String, line: UInt = #line) async throws {
        try await waitUntil("the button", line: line) { Ear.element(id, in: self.stage.window) != nil }
        XCTAssertTrue(try XCTUnwrap(Ear.element(id, in: stage.window)).activate(), line: line)
    }

    /// Where a line begins, from the upper end of the free area.
    private func top(_ id: String) throws -> CGFloat {
        let frame = try stage.now()
        return try XCTUnwrap(frame.lines[id], "it is not on screen").lowerBound - frame.free.lowerBound
    }

    func testTheWayToTheFirstUnreadMessage() async throws {
        for (what, first, count) in [("near", 45, 60), ("far", 100, 500), ("the oldest", 0, 200)] {
            try await open(unread(first, of: count))
            var heard: [UIView] = []
            Say.heard = { heard.append($0) }
            let before = toldEver
            XCTAssertFalse(before.contains("\(first)"), "\(what): it stands there already")
            stage.recorder?.clear()
            // As it is while the bar still covers a part of it.
            let area = try stage.now().free
            try await tap("bar.jump")
            try await waitUntil("the message") { self.toldEver.contains("\(first)") }
            try await expectTold(what)
            XCTAssertTrue(toldEver.subtracting(before).subtracting(try seen()).isEmpty, "\(what): told on its way")
            XCTAssertEqual(controller.movement, .none)
            if what == "far" {
                let place = try top("m:\(first)") + stage.now().free.lowerBound
                let quarter = area.lowerBound + (area.upperBound - area.lowerBound) / 4
                XCTAssertEqual(place, quarter, accuracy: 1.5)
            }
            XCTAssertGreaterThanOrEqual(try top("unread:\(first)"), -1, "\(what): the line above it is covered")
            let item = try XCTUnwrap(
                (0..<list.numberOfItems(inSection: 0)).first { controller.line($0)?.id == "m:\(first)" })
            XCTAssertEqual(heard.count, 1)
            XCTAssertTrue(heard.first === list.cellForItem(at: IndexPath(item: item, section: 0)), what)
            // None of those between was ever drawn.
            let drawn = try XCTUnwrap(stage.recorder).frames.reduce(into: Set<String>()) { $0.formUnion($1.lines.keys) }
            if what == "far" { XCTAssertFalse(drawn.contains("m:300"), "it came by") }
            XCTAssertNil(Ear.element("bar.read", in: stage.window), "\(what): a bar over the message itself")
            try await stage.close()
            stage = nil
        }
    }

    /// So high between the bars, which are others on each phone, and the field.
    private func openLow(_ height: CGFloat, _ size: UIContentSizeCategory = .accessibilityMedium) async throws {
        let low = Records.timeline(rows(0..<100, lines: 0), divider: "50", reading: .firstUnread, first: "50")
        try await open(low, size)
        let page = try XCTUnwrap(stage.page)
        // The home indicator can keep its place or lose it with the window's height.
        for _ in 1...2 {
            let room =
                page.view.keyboardLayoutGuide.layoutFrame.minY - page.view.safeAreaInsets.top - page.place.least
            stage.window.frame.size.height += height - room
            try await rest()
        }
    }

    /// The bar has room and the typing line has none. When the bar goes, that line has: the free area is a higher and
    /// another one.
    func testTheBarThatGoesLeavesTheMessageWhole() async throws {
        // The bar and the row that the list keeps are 44 points each, the typing line has 20.
        try await openLow(105, .large)
        let before = try stage.now().free
        try await tap("bar.jump")
        try await waitUntil("the message") { self.toldEver.contains("50") }
        try await expectTold("once the bar has gone")
        let frame = try stage.now()
        XCTAssertLessThan(frame.free.upperBound, before.upperBound, "nothing has come below")
        XCTAssertLessThan(frame.free.lowerBound, before.lowerBound, "the bar is still there")
        for id in ["unread:50", "m:50"] {
            let line = try XCTUnwrap(frame.lines[id], "it is not on screen")
            XCTAssertGreaterThanOrEqual(line.lowerBound, frame.free.lowerBound - 1)
            XCTAssertLessThanOrEqual(line.upperBound, frame.free.upperBound + 1)
        }
        let end = try XCTUnwrap(frame.lines["m:50"]).upperBound
        XCTAssertEqual(end, frame.free.upperBound, accuracy: 1, "it has moved farther than it had to")
    }

    /// What lies over the list comes and goes long after the way: a message that is gone or does not fit leaves the
    /// list where it is.
    func testTheListStaysOnceTheMessageIsGoneOrDoesNotFit() async throws {
        for (what, lines) in [("gone", 1), ("too high", 60)] {
            let all = rows(0..<200, lines: lines)
            try await open(Records.timeline(all, divider: "100", reading: .firstUnread, first: "100"))
            try await tap("bar.jump")
            try await waitUntil("the message") { self.toldEver.contains("100") }
            let left = what == "gone" ? all.filter { $0.id != "100" } : all
            try await stage.publish(Records.timeline(left, divider: "100", version: 2), in: room)
            try await rest()
            for connection in [Connection.offline, .online] {
                let before = try stage.now()
                try stage.connect(connection)
                try await waitUntil("the strip") { (try? self.stage.now().free) != before.free }
                try await rest()
                XCTAssertEqual(try stage.now().offset, before.offset, accuracy: 1, what)
            }
            try await stage.close()
            stage = nil
        }
    }

    /// By chance the list stands at the offset of the way again, but the person has gone to the top since: the line of
    /// the way is cut by the lower end now, and stays so.
    func testAMovementEndsTheWay() async throws {
        func page(_ first: Int, above lines: Int = 1, _ version: UInt64) -> TimelineSnapshot {
            var all = rows(first..<500)
            all[0] = Records.message(
                "\(first)", at: Int64(first) * 1000, revision: version,
                body: RowRecords.plain(String(repeating: "some words ", count: lines * 4)))
            return Records.timeline(
                all, more: true, divider: "300", reading: .firstUnread, first: "300", version: version)
        }
        try await open(page(300, above: 6, 1))
        try await tap("bar.jump")
        try await waitUntil("the message") { self.toldEver.contains("300") }
        try await rest()
        let place = list.contentOffset.y
        var frame = try stage.now()
        func isCut() -> Bool {
            guard let line = frame.lines["m:300"] else { return false }
            return line.lowerBound < frame.free.upperBound - 20 && line.upperBound > frame.free.upperBound + 20
        }
        var version: UInt64 = 1
        while !isCut(), version < 40 {
            version += 1
            try await stage.publish(page(299, above: 10 + Int(version), version), in: room)
            try await rest()
            guard controller.scrollViewShouldScrollToTop(list) else { continue }
            list.contentOffset.y = -list.adjustedContentInset.top
            controller.scrollViewDidScrollToTop(list)
            try await rest()
            frame = try stage.now()
        }
        XCTAssertTrue(isCut(), "the line is not where the test wants it")
        XCTAssertEqual(list.contentOffset.y, place, accuracy: 0.4, "not the offset of the way")
        let before = try XCTUnwrap(frame.lines["m:299"])
        try stage.connect(.offline)
        try await waitUntil("the strip") { (try? self.stage.now().free) != frame.free }
        try await rest()
        let after = try XCTUnwrap(try stage.now().lines["m:299"])
        XCTAssertEqual(after.lowerBound, before.lowerBound, accuracy: 1, "moved for a line that the person has left")
    }

    /// Where a quarter of the list is less than the line above the first unread message.
    func testTheLineAboveIsSeenInALowList() async throws {
        try await openLow(184)
        try XCTUnwrap(stage.model).reading.jumpToFirstUnread()
        try await waitUntil("the message") { self.toldEver.contains("50") }
        try await rest()
        let frame = try stage.now()
        let line = try XCTUnwrap(frame.lines["unread:50"], "it is not on screen")
        XCTAssertGreaterThan(
            line.upperBound - line.lowerBound, (frame.free.upperBound - frame.free.lowerBound) / 4, "not low enough")
        XCTAssertGreaterThanOrEqual(line.lowerBound, frame.free.lowerBound - 1)
    }

    func testAFingerEndsTheWayThroughOlderPages() async throws {
        try await open(Records.timeline(rows(100..<200), more: true, reading: .olderMessages))
        let gate = Gate()
        room.onOlder([], at: gate)
        let reading = try XCTUnwrap(stage.model).reading
        try await tap("bar.jump")
        try await waitUntil("the way") { reading.isJumping }
        controller.scrollViewWillBeginDragging(list)
        XCTAssertFalse(reading.isJumping)
        letGo()
        gate.open()
    }

    /// The core catches up while the older page is on its way, and names no message then.
    func testTheBarStaysWhileTheWayGoesOn() async throws {
        func older(_ reading: RoomReading, from first: Int = 100, _ version: UInt64) -> TimelineSnapshot {
            Records.timeline(rows(first..<200), more: true, reading: reading, version: version)
        }
        func bar() -> [Ear.Element] { Ear.elements(stage.window).filter { $0.id.hasPrefix("bar.") } }
        func said(_ bar: [Ear.Element]) -> [String] {
            bar.map { "\($0.id), \($0.label), \($0.object.accessibilityValue ?? ""), \($0.object.accessibilityFrame)" }
        }
        try await open(older(.olderMessages, 1))
        let gate = Gate()
        // A room that waits for its page is never closed.
        defer { gate.open() }
        room.onOlder([older(.catchingUp, from: 50, 3)], at: gate)
        let reading = try XCTUnwrap(stage.model).reading
        let texts = stage.shown.texts
        let still = bar()
        let (labels, frames) = (still.map(\.label), still.map(\.object.accessibilityFrame))
        try await tap("bar.jump")
        try await waitUntil("the ring") {
            bar().first?.object.accessibilityValue == texts.resolve(L10n.room_timeline_loading)
        }
        let before = bar()
        let words = said(before)
        XCTAssertEqual(before.map(\.label), labels)
        XCTAssertEqual(before.map(\.object.accessibilityFrame), frames)

        try await stage.publish(older(.catchingUp, 2), in: room)
        try await rest()
        XCTAssertTrue(reading.isJumping)
        XCTAssertEqual(said(bar()), words)
        XCTAssertTrue(zip(bar(), before).allSatisfy { $0.object === $1.object }, "another element")
        try await tap("bar.jump")
        try await rest()
        XCTAssertTrue(reading.isJumping)
        XCTAssertEqual(room.count("older"), 1)
        XCTAssertEqual(said(bar()), words)

        gate.open()
        try await waitUntil("the end of the way") { !reading.isJumping }
        try await rest()
        XCTAssertEqual(bar().map(\.id), ["bar.words", "bar.read"])
        XCTAssertEqual(bar().first?.label, texts.resolve(L10n.room_timeline_unread))
        XCTAssertEqual(bar().first?.object.accessibilityValue ?? "", "")
    }

    func testTheWayToTheNewestMessage() async throws {
        try await open(unread(100, of: 500))
        XCTAssertNil(Ear.element("button.newest", in: stage.window))
        try await tap("bar.jump")
        try await waitUntil("the message") { self.toldEver.contains("100") }
        try await rest()
        let before = toldEver
        // A new one waits below, and the button counts it.
        try await stage.publish(unread(100, of: 501, version: 2), in: room)
        try await waitUntil("the number") {
            Ear.element("button.newest", in: self.stage.window)?.label
                == self.stage.shown.texts.resolve(L10n.room_timeline_new_messages(count: "1"))
        }
        try await tap("button.newest")
        try await waitUntil("the message") { self.toldEver.contains("500") }
        try await expectTold("the newest")
        XCTAssertTrue(toldEver.subtracting(before).subtracting(try seen()).isEmpty, "told on its way")
        let frame = try stage.now()
        XCTAssertEqual(try XCTUnwrap(frame.lines["m:500"]).upperBound, frame.free.upperBound, accuracy: 1)
        XCTAssertNil(Ear.element("button.newest", in: stage.window))
    }

    func testAFingerOnTheListKeepsIt() async throws {
        try await open(unread(0..<200))
        beginFling()
        try await scroll(by: -80, frames: 30)
        controller.scrollViewDidEndDecelerating(list)
        try await rest()
        controller.scrollViewWillBeginDragging(list)
        let place = list.contentOffset.y
        let begun = room.count("renewed")
        try XCTUnwrap(stage.model).reading.goToNewest()
        try await stage.frames(30)
        XCTAssertEqual(list.contentOffset.y, place, accuracy: 0.5, "taken from under the finger")
        XCTAssertEqual(room.count("renewed"), begun, "ended before the finger let go")
        letGo()
        try await waitUntil("its end") { self.room.count("renewed") == begun + 1 }
        try await expectTold("where the finger let go")
        XCTAssertEqual(list.contentOffset.y, place, accuracy: 0.5)
    }

    /// Without an end the reading would wait for good.
    func testATargetThatIsReachedAlreadyEndsAllTheSame() async throws {
        try await open(unread(0..<60))
        let begun = room.count("renewed")
        try XCTUnwrap(stage.model).reading.goToNewest()
        try await waitUntil("its end") { self.room.count("renewed") == begun + 1 }
        try await expectTold("there already")
    }

    /// No line moves for the bar, nor for the button.
    func testTheBarMovesNoLine() async throws {
        let quiet = Records.timeline(rows(0..<200))
        try await open(quiet)
        beginFling()
        try await scroll(by: -80, frames: 20)
        controller.scrollViewDidEndDecelerating(list)
        try await rest()
        let before = try stage.now()
        stage.recorder?.clear()
        try await stage.publish(
            Records.timeline(rows(0..<200), reading: .firstUnread, first: "3", version: 2), in: room)
        try await waitUntil("the bar") { Ear.element("bar.read", in: self.stage.window) != nil }
        try await rest()
        XCTAssertGreaterThan(try stage.now().free.lowerBound, before.free.lowerBound + 40)
        let after = try stage.now()
        for (id, line) in after.lines {
            if let old = before.lines[id] { XCTAssertEqual(line.lowerBound, old.lowerBound) }
        }
    }

    func testTheBarsButtonsAreLargeEnoughAndRead() async throws {
        for size in [UIContentSizeCategory.extraSmall, .large, .accessibilityLarge] {
            try await open(unread(3, of: 200), size)
            for id in ["bar.jump", "bar.read"] {
                let frame = try XCTUnwrap(Ear.element(id, in: stage.window), "no \(id)").object.accessibilityFrame
                XCTAssertGreaterThanOrEqual(frame.height, 44, id)
                XCTAssertGreaterThanOrEqual(frame.width, 44, id)
            }
            let calls = room.calls.count
            try await tap("bar.read")
            try await waitUntil("marked") { self.room.calls.dropFirst(calls).contains("markRead") }
            try await stage.close()
            stage = nil
        }
    }

    func testWhatIsSaidIsSaidOnce() async throws {
        try await open(unread(3, of: 200))
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        try await tap("bar.read")
        try await waitUntil("the word") { !said.isEmpty }
        try await stage.publish(unread(3, of: 201, version: 2), in: room)
        try await waitUntil("the new message") { said.count == 2 }
        try await rest()
        XCTAssertTrue(
            said == [L10n.mobile_room_marked_read, L10n.room_timeline_new_messages(count: "1")],
            "\(said.count) sentences")
    }

    /// Lines that lost their room are not met by ear, and are back with it.
    func testALineWithoutRoomIsNotThere() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityLarge] {
            stage = try await RoomStage(size: size)
            try stage.connect(.offline)
            let timeline = Records.timeline(rows(0..<60), body: .waitingKeys, reading: .firstUnread, first: "3")
            room = try await stage.open(timeline.with(typing: L10n.mobile_text(text: "Leo is typing")))
            try await rest()
            let above = ["strip.0", "bar.jump", "bar.read"] + (size == .large ? ["timeline.state"] : [])
            let all = above + ["room.typing"]
            func there() -> [String] {
                let ids = Ear.elements(stage.window).map(\.id)
                return all.filter(ids.contains)
            }
            XCTAssertEqual(there(), all)
            let whole = stage.window.frame
            var left: [Int] = []
            for height in stride(from: whole.height, to: 180, by: -20) {
                stage.window.frame.size.height = height
                try await stage.frames(8)
                guard let controller = stage.controller, !controller.view.isHidden else { break }
                XCTAssertNotNil(stage.model?.reading.bar)
                let free = try stage.now().free
                for id in there() {
                    let frame = try XCTUnwrap(Ear.element(id, in: stage.window)).object.accessibilityFrame
                    let isInPlace =
                        id == "room.typing" ? frame.minY >= free.upperBound - 2 : frame.maxY <= free.lowerBound + 2
                    XCTAssertTrue(isInPlace, "\(id) is read over the messages, \(size.rawValue), \(height) high")
                }
                left.append(there().count)
            }
            XCTAssertEqual(left.last, 0, "nothing lost its room: \(left)")
            stage.window.frame = whole
            try await waitUntil("all of them again") { there() == all }
            try await stage.close()
            (stage, room) = (nil, nil)
        }
    }

    /// A phone that is turned at the largest text has little room: the bar is there as long as the list keeps its row
    /// beside it, and never over it.
    func testTheBarOfATurnedPhone() async throws {
        func bar() -> [String] { Ear.elements(stage.window).map(\.id).filter { $0.hasPrefix("bar.") } }
        let all = ["bar.jump", "bar.read"]
        try await open(unread(3, of: 60), .accessibilityExtraExtraExtraLarge)
        XCTAssertEqual(bar(), all)
        try await stage.turn(.landscapeRight)
        try await rest()
        let whole = stage.window.frame
        // Higher than any phone is when it is turned: how much room there is does not hang on this one.
        stage.window.frame.size.height = 460
        try await rest()
        XCTAssertEqual(bar(), all)
        while bar() == all, stage.window.frame.height > 100 {
            let frame = try XCTUnwrap(Ear.element("bar.jump", in: stage.window)).object.accessibilityFrame
            XCTAssertLessThanOrEqual(frame.maxY, try stage.now().free.lowerBound + 2, "it lies over the messages")
            stage.window.frame.size.height -= 10
            try await stage.frames(8)
        }
        XCTAssertEqual(bar(), [])
        XCTAssertNotNil(stage.model?.reading.bar)
        XCTAssertFalse(try XCTUnwrap(stage.controller).view.isHidden, "the list went first")
        stage.window.frame = whole
        try await stage.turn(.portrait)
        try await waitUntil("the bar again") { bar() == all }
    }

    func testTheOrderByEar() async throws {
        stage = try await RoomStage()
        try stage.connect(.offline)
        room = try await stage.open(
            Records.timeline(
                rows(0..<60), body: .waitingKeys, reading: .firstUnread, first: "3", send: .readOnly))
        try await rest()
        beginFling()
        try await scroll(by: -80, frames: 10)
        controller.scrollViewDidEndDecelerating(list)
        try await rest()
        let wanted = ["strip.0", "bar.jump", "bar.read", "timeline.state", "row", "button.newest", "room.bottom"]
        var ids: [String] = []
        for id in Ear.elements(stage.window).map(\.id) {
            let id = id.hasPrefix("row.") ? "row" : id
            if wanted.contains(id), ids.last != id { ids.append(id) }
        }
        XCTAssertEqual(ids, wanted)
    }
}
