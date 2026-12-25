import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// At large text the list's last line can be higher than the screen. The newest message stands above it, and must be
/// found and seen all the same.
final class RoomEndTests: RoomReadingTestCase {
    private static let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge

    private func timeline(
        _ count: Int, note: Bool = true, readOnly: Bool = false, last: Int = 0
    ) -> TimelineSnapshot {
        let timeline = Records.timeline(
            rows(0..<count - 1, lines: 0) + rows(count - 1..<count, lines: last), body: note ? .waitingKeys : nil,
            reading: .firstUnread, first: "\(count - 1)", version: UInt64(count))
        return readOnly ? timeline.with(header: timeline.header.with(send: .readOnly)) : timeline
    }

    private var button: String? { Ear.element("button.newest", in: stage.window)?.label }

    private func tapNewest(line: UInt = #line) async throws {
        try await waitUntil("the button", line: line) { self.button != nil }
        XCTAssertTrue(try XCTUnwrap(Ear.element("button.newest", in: stage.window)).activate(), line: line)
        try await rest()
    }

    /// The newest message ends where the free area ends, and was told.
    private func expectAtNewest(
        _ id: Int, before: Set<String> = [], _ what: String, line: UInt = #line
    ) async throws {
        try await expectTold(before: before, what, line: line)
        let frame = try stage.now()
        let place = try XCTUnwrap(frame.lines["m:\(id)"], "\(what): it is not on screen", line: line)
        XCTAssertEqual(place.upperBound, frame.free.upperBound, accuracy: 1.5, what, line: line)
        XCTAssertTrue(told.contains("\(id)"), "\(what): not told", line: line)
        XCTAssertNil(button, "\(what): a button to where the list is", line: line)
    }

    private func toTheEnd() async throws {
        let bottom = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
        list.setContentOffset(CGPoint(x: 0, y: bottom), animated: false)
        try await rest()
        XCTAssertEqual(list.contentOffset.y, bottom, accuracy: 1, "it does not stay there")
    }

    func testTheNewestMessageIsFoundAtEverySize() async throws {
        for size in [UIContentSizeCategory.accessibilityLarge, Self.largest] {
            for (what, note, readOnly) in [("note", true, false), ("both", true, true), ("read only", false, true)] {
                for isTurned in [false, true] {
                    let what = "\(size.rawValue), \(what), turned \(isTurned)"
                    stage = try await RoomStage(size: size)
                    room = try await stage.open(timeline(60, note: note, readOnly: readOnly))
                    if isTurned { try await stage.turn(.landscapeRight) }
                    try await rest()
                    if button != nil { try await tapNewest() }
                    try await expectTold(what)
                    XCTAssertTrue(told.contains("59"), "\(what): the newest message is not seen")
                    XCTAssertNil(button, "\(what): the button leads nowhere")
                    try await stage.close()
                    (stage, room) = (nil, nil)
                }
            }
        }
    }

    func testTheRoomOpensAtItsNewestMessage() async throws {
        try await open(timeline(60), Self.largest)
        try await expectAtNewest(59, "opened")
        let before = told
        // Another timeline does too.
        let other = Records.timeline(rows(0..<61, lines: 0), epoch: 2, body: .waitingKeys, version: 90)
        try await stage.publish(other, in: room)
        try await expectAtNewest(60, before: before, "another timeline")
    }

    /// A private room whose password was not saved yet, in the language with the highest lines.
    func testALockedRoomInThai() async throws {
        stage = try await RoomStage(.th, size: Self.largest)
        let locked = Records.timeline(rows(0..<20, lines: 1), name: "platform-team", body: .savePassphrase)
        room = try await stage.open(locked.with(header: locked.header.with(kind: .private)))
        try await rest()
        try await expectAtNewest(19, "opened")
        try await toTheEnd()
        XCTAssertTrue(try seen().isEmpty, "the last line is too low for this test")
        try await tapNewest()
        try await expectAtNewest(19, "back")
    }

    func testBelowTheNewestMessageTheButtonLeadsBack() async throws {
        try await open(timeline(60), Self.largest)
        try await toTheEnd()
        XCTAssertTrue(try seen().isEmpty, "the last line is too low for this test")
        XCTAssertEqual(button, stage.shown.texts.resolve(L10n.room_timeline_jump_to_latest))
        try await tapNewest()
        try await expectAtNewest(59, "back")
    }

    /// Whoever reads the last line stays there.
    func testANewMessageAboveTheScreenIsCountedAndNotTold() async throws {
        let one = L10n.room_timeline_new_messages(count: "1")
        try await open(timeline(60), Self.largest)
        try await toTheEnd()
        let count = tellings
        try await stage.publish(timeline(61), in: room)
        try await rest()
        XCTAssertFalse(try seen().contains("60"), "it stands there")
        XCTAssertEqual(tellings, count, "told")
        XCTAssertEqual(button, stage.shown.texts.resolve(one))
        try await tapNewest()
        try await expectAtNewest(60, "the new one")
    }

    /// A list that shows the newest message over a high last line goes on to the next one, as a list at its end does.
    func testTheNextMessageIsFollowed() async throws {
        try await open(timeline(60), Self.largest)
        for count in 61...63 {
            let before = told
            try await stage.publish(timeline(count, last: count % 2), in: room)
            try await expectAtNewest(count - 1, before: before, "message \(count - 1)")
        }
    }

    /// A finger on the list, and one that has only just let go.
    func testAFingerIsNotOverruled() async throws {
        for isFling in [false, true] {
            try await open(timeline(60), Self.largest)
            if isFling { beginFling() } else { controller.scrollViewWillBeginDragging(list) }
            let place = try XCTUnwrap(stage.now().lines["m:59"]).upperBound
            try await stage.publish(timeline(61), in: room)
            try await stage.frames(10)
            let now = try XCTUnwrap(stage.now().lines["m:59"], "fling \(isFling): it went on").upperBound
            XCTAssertEqual(now, place, accuracy: 1.5, "fling \(isFling)")
            if isFling { controller.scrollViewDidEndDecelerating(list) } else { letGo() }
            try await stage.close()
            (stage, room) = (nil, nil)
        }
    }

    // The last line changes while the newest message is read

    func testTheLastLineComesAndGrows() async throws {
        let without = Records.timeline(rows(0..<60, lines: 0), version: 1)
        for (size, isTurned) in [(Self.largest, false), (.accessibilityLarge, true), (.accessibilityLarge, false)] {
            stage = try await RoomStage(size: size)
            room = try await stage.open(without)
            if isTurned { try await stage.turn(.landscapeRight) }
            try await rest()
            XCTAssertTrue(try seen().contains("59"))
            for (what, next) in [
                ("note", timeline(60)), ("both", timeline(60, readOnly: true)), ("none", without),
                ("read only", timeline(60, note: false, readOnly: true)),
            ] {
                try await stage.publish(next, in: room)
                try await rest()
                XCTAssertTrue(try seen().contains("59"), "\(size.rawValue), turned \(isTurned), \(what): pushed away")
                XCTAssertNil(button, what)
            }
            try await stage.close()
            (stage, room) = (nil, nil)
        }
    }

    func testTheTextGetsLarger() async throws {
        try await open(timeline(60))
        for size in [UIContentSizeCategory.accessibilityLarge, Self.largest, .large] {
            stage.window.traitOverrides.preferredContentSizeCategory = size
            try await stage.frames(90)
            try await rest()
            XCTAssertTrue(try seen().contains("59"), "\(size.rawValue): pushed away")
            XCTAssertNil(button, size.rawValue)
        }
    }

    /// It was scrolled to, and stays although its text changes.
    func testWhoeverReadsTheLastLineStaysThere() async throws {
        try await open(timeline(60), Self.largest)
        try await toTheEnd()
        XCTAssertTrue(try seen().isEmpty, "the last line is too low for this test")
        try await stage.publish(timeline(60, readOnly: true), in: room)
        try await rest()
        XCTAssertTrue(try seen().isEmpty, "back at the newest message")
        XCTAssertNotNil(try stage.now().lines["end"])
    }

    /// The newest message stays above what comes over the list's lower end.
    func testAShortMessageDoesNotCoverIt() async throws {
        try await open(timeline(60), Self.largest)
        let free = try stage.now().free
        stage.app.messages.post(L10n.mobile_text(text: "words"))
        try await waitUntil("the message") {
            ((try? self.stage.now().free.upperBound) ?? .infinity) < free.upperBound - 10
        }
        try await rest()
        let frame = try stage.now()
        XCTAssertEqual(
            try XCTUnwrap(frame.lines["m:59"]).upperBound, frame.free.upperBound, accuracy: 1.5, "it is covered")
    }

    /// The screen's own edge moves, and nothing that lies over the list does.
    func testAnotherEdgeOfTheScreenDoesNotCoverIt() async throws {
        try await open(timeline(60), Self.largest)
        let controller = try XCTUnwrap(stage.controller)
        for edge in [CGFloat(40), 0] {
            let old = list.adjustedContentInset.bottom
            controller.additionalSafeAreaInsets.bottom = edge
            try await waitUntil("the edge") { abs(self.list.adjustedContentInset.bottom - old) > 30 }
            try await rest()
            let frame = try stage.now()
            let end = try XCTUnwrap(frame.lines["m:59"]).upperBound
            let lower = list.convert(list.bounds, to: nil).maxY - list.adjustedContentInset.bottom
            XCTAssertEqual(end, lower, accuracy: 1.5, "an edge of \(edge)")
        }
    }
}
