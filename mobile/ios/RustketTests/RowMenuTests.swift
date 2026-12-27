import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The menu of a message over the real page: what is read under it, and what moves. No failure names a message.
final class RowMenuTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private func menu(_ number: Int) throws -> MadeMenu {
        try XCTUnwrap(MadeMenu(controller, on: "m:\(number)"), "no menu")
    }

    /// At its end, with sixty messages.
    private func openRoom() async throws {
        try await open(Records.timeline(rows(0..<60)))
        try await expectTold("before")
    }

    private func publish(_ numbers: Range<Int>) async throws {
        try await stage.publish(Records.timeline(rows(numbers), version: room.snapshot().version + 1), in: room)
    }

    private var hidden: Int { room.count("hidden") }

    /// Longer than the page waits between two looks at itself: what must not be told meanwhile would be.
    private func wait() async throws { try await Task.sleep(for: .milliseconds(1200)) }

    // What is read

    /// Without a "hidden" the core keeps the line above the first unread message where it is.
    func testUnderTheMenuNothingIsReadAndTheRoomStaysShown() async throws {
        for isPresented in [true, false] {
            try await openRoom()
            let menu = try menu(59)
            try await menu.open(over: isPresented ? stage.page : nil)
            let calls = room.calls.count
            try await publish(0..<61)
            XCTAssertTrue(try seen().contains("60"), "it does not stand there")
            try await wait()
            XCTAssertEqual(room.calls.count, calls, "told under the menu")
            try await menu.close()
            try await waitUntil("told again") { self.told.contains("60") }
            XCTAssertEqual(room.calls[calls], "renewed")
            XCTAssertEqual(hidden, 0)
            try await expectTold("after the menu")
            try await stage.close()
            stage = nil
        }
    }

    /// The page of "Select text…" is there long before the menu's end is told.
    func testASheetInTheMenusPlaceHidesTheRoom() async throws {
        try await openRoom()
        let menu = try menu(59)
        try await menu.open(over: stage.page)
        try await wait()
        XCTAssertEqual(hidden, 0)
        try await menu.fades()
        let sheet = UIViewController()
        try XCTUnwrap(stage.page).present(sheet, animated: false)
        try await waitUntil("hidden") { self.room.calls.last == "hidden" }
        let calls = room.calls.count
        menu.ends()
        try await publish(0..<61)
        try await wait()
        XCTAssertEqual(room.calls.count, calls, "told under a sheet")
        sheet.dismiss(animated: false)
        try await waitUntil("shown again") { self.told.contains("60") }
        try await expectTold("after the sheet")
    }

    /// The sheet comes in the very turn in which the end is told.
    func testNoViewingBeginsUnderASheet() async throws {
        try await openRoom()
        let menu = try menu(59)
        try await menu.open()
        try await menu.fades()
        let calls = room.calls.count
        let sheet = UIViewController()
        try XCTUnwrap(stage.page).present(sheet, animated: false)
        menu.ends()
        XCTAssertEqual(Array(room.calls[calls...]), ["hidden"])
        sheet.dismiss(animated: false)
        try await waitUntil("shown again") { self.told.contains("59") }
    }

    /// Of another message, and of the same one again.
    func testTheLateEndOfOneMenuEndsNoOther() async throws {
        try await openRoom()
        for second in [58, 59] {
            let one = try menu(59)
            try await one.open(over: stage.page)
            try await one.fades()
            let other = try menu(second)
            try await other.open(over: stage.page)
            let calls = room.calls.count
            one.ends()
            try await wait()
            XCTAssertEqual(room.calls.count, calls, "the end of the first one was taken for the second one's")
            try await other.close()
            try await waitUntil("told again") { self.told.contains("59") }
        }
        XCTAssertEqual(hidden, 0)
    }

    func testAMovementThatEndsUnderTheMenuDoesNotEndThePause() async throws {
        try await openRoom()
        XCTAssertTrue(controller.scrollViewShouldScrollToTop(list))
        let menu = try menu(59)
        try await menu.open()
        let calls = room.calls.count
        controller.scrollViewDidScrollToTop(list)
        try await publish(0..<61)
        try await wait()
        XCTAssertEqual(room.calls.count, calls)
        try await menu.close()
        try await waitUntil("told again") { self.told.contains("60") }
    }

    // A menu whose end nobody tells

    /// The room would never be marked as read again.
    func testTheListIsTakenAwayWithTheMenuOpen() async throws {
        try await openRoom()
        let menu = try menu(59)
        try await menu.open(over: stage.page)
        try room.publish(Records.timeline(version: 10))
        try await waitUntil("no list") { self.stage.controller == nil }
        try await menu.fades()
        try await publish(0..<61)
        try await waitUntil("told again") { self.told.contains("60") }
        try await expectTold("a new list")
        let calls = room.calls.count
        menu.ends()
        try await wait()
        XCTAssertEqual(room.calls.count, calls, "a late end changes something")
    }

    func testThePageGoesUnderAnotherWithTheMenuOpen() async throws {
        try await openRoom()
        try await menu(59).open()
        let over = UIViewController()
        over.modalPresentationStyle = .fullScreen
        try XCTUnwrap(stage.window.rootViewController).present(over, animated: false)
        try await waitUntil("hidden") { self.room.calls.last == "hidden" }
        over.dismiss(animated: false)
        try await waitUntil("told again") { self.told.contains("59") }
        try await expectTold("back again")
    }

    func testTheRoomIsLeftWithTheMenuOpen() async throws {
        try await openRoom()
        try await menu(59).open()
        stage.app.setPath([], for: "a")
        try await waitUntil("the page is gone") { self.stage.controller == nil }
        room = try await stage.open(Records.timeline(rows(0..<60)))
        try await waitUntil("told") { self.told.contains("59") }
    }

    /// It was on screen and is not any more, and the system has said nothing.
    func testAnEndThatIsNeverTold() async throws {
        try await openRoom()
        let menu = try menu(59)
        try await menu.open(over: stage.page)
        try await menu.fades()
        let calls = room.calls.count
        try await waitUntil("told again") { self.told.contains("59") && self.room.calls.count > calls }
        XCTAssertEqual(room.calls[calls], "renewed")
    }

    /// Nothing was presented for it, or nobody told that it had come. No finger moves a list under a menu.
    func testAFingerOnTheListEndsAMenuThatWasNeverSeen() async throws {
        try await openRoom()
        for comes in [true, false] {
            try await menu(59).open(comes: comes)
            try await waitUntil("it lies over nothing") { !self.controller.witness.isMenuUp }
            let calls = room.calls.count
            controller.scrollViewWillBeginDragging(list)
            letGo()
            try await waitUntil("told again") { self.told.contains("59") && self.room.calls.count > calls }
            XCTAssertEqual(room.calls[calls], "renewed")
        }
        XCTAssertEqual(hidden, 0)
    }

    /// The list went while the finger was down.
    func testAMenuOfAListThatIsGonePausesNothing() async throws {
        try await openRoom()
        let menu = try menu(59)
        let old = controller
        try room.publish(Records.timeline(version: 10))
        try await waitUntil("no list") { self.stage.controller == nil }
        try await menu.open()
        try await publish(0..<61)
        XCTAssertFalse(controller === old)
        try await waitUntil("told") { self.told.contains("60") }
    }

    // What moves

    private func goToTheMiddle() async throws {
        controller.scrollViewWillBeginDragging(list)
        list.contentOffset.y /= 2
        letGo()
        try await rest()
    }

    private func anchor() throws -> (line: String, place: CGFloat) {
        let frame = try stage.now()
        let line = try XCTUnwrap(
            frame.lines.filter { $0.key.hasPrefix("m:") && $0.value.lowerBound > frame.free.lowerBound }
                .min { $0.value.lowerBound < $1.value.lowerBound })
        return (line.key, line.value.lowerBound)
    }

    private func expectStill(_ before: (line: String, place: CGFloat), _ what: String, line: UInt = #line) throws {
        let now = try XCTUnwrap(stage.now().lines[before.line], "\(what): it is not there", line: line)
        XCTAssertEqual(now.lowerBound, before.place, accuracy: 0.5, what, line: line)
    }

    func testAMessageThatGoesOutMovesNothingUnderTheMenu() async throws {
        try await openRoom()
        try await goToTheMiddle()
        let (reading, before) = (try XCTUnwrap(stage.model).reading, try anchor())
        reading.sends()
        let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
        try await menu.open()
        reading.sent()
        try await stage.frames(20)
        try expectStill(before, "sent")
        try await menu.close()
        try await stage.frames(20)
        try expectStill(before, "after the menu")
    }

    func testAJumpEndsWithTheMenu() async throws {
        let gate = Gate()
        try await open(Records.timeline(rows(30..<90), more: true, reading: .olderMessages))
        try await rest()
        XCTAssertTrue(told.contains("89"))
        room.onOlder([Records.timeline(rows(0..<90), reading: .firstUnread, first: "5", version: 5)], at: gate)
        let (reading, before) = (try XCTUnwrap(stage.model).reading, try anchor())
        reading.jumpToFirstUnread()
        XCTAssertTrue(reading.isJumping)
        let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
        try await menu.open()
        XCTAssertFalse(reading.isJumping)
        gate.open()
        try await waitUntil("the page") { self.stage.model?.view.lines.contains { $0.id == "m:5" } ?? false }
        try await stage.frames(20)
        try expectStill(before, "a page has come")
        try await menu.close()
        try await stage.frames(20)
        try expectStill(before, "after the menu")
    }

    /// A target that the list had not taken yet, or takes under the menu. Once a choice has closed it the next one counts.
    func testNoTargetIsGoneToUnderTheMenu() async throws {
        try await openRoom()
        try await goToTheMiddle()
        let before = try anchor()
        // A finger rests on the list: what it is to go to waits.
        controller.witness.finger = { 300 }
        controller.go(to: ScrollTarget(number: 900, place: .newest))
        let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
        try await menu.open(over: stage.page)
        controller.witness.finger = { nil }
        try await stage.frames(20)
        try expectStill(before, "one that waited")
        controller.go(to: ScrollTarget(number: 901, place: .newest))
        try await stage.frames(20)
        try expectStill(before, "a new one")
        try await menu.fades()
        controller.go(to: ScrollTarget(number: 902, place: .newest))
        try await stage.frames(20)
        XCTAssertTrue(controller.followsNewest, "a wish after the choice was dropped")
        menu.ends()
    }

    // The menu itself

    func testNoMenuWithoutChoices() async throws {
        let removed = Records.message("60", at: 60_000, body: .removed)
        let hidden = R.row(R.plain("words"), collapsed: .ignoredAuthor).named("61", atMs: 61_000)
        let file = R.row(R.rich(), attachments: [R.file()]).named("62", atMs: 62_000)
        try await open(Records.timeline(rows(0..<60) + [removed, hidden, file]))
        XCTAssertNil(try MadeMenu(controller, on: "m:60"), "a removed message")
        XCTAssertNil(try MadeMenu(controller, on: "m:61"), "one of an ignored author")
        XCTAssertNotNil(try MadeMenu(controller, on: "m:62"))
        XCTAssertNil(try MadeMenu(controller, at: CGPoint(x: 100, y: list.contentSize.height + 50)), "no line")
        XCTAssertEqual(try entries("62"), ["Quote"], "it has no text")
        XCTAssertEqual(try entries("59"), ["Quote", "Copy text", "Select text…"])
        try await stage.publish(
            Records.timeline(rows(0..<20), version: 9, send: .readOnly, encrypted: false), in: room)
        try await rest()
        XCTAssertEqual(try entries("19"), ["Copy text", "Select text…"], "nobody can write")
        for line in stage.model?.view.lines ?? [] where !line.isMessage {
            guard controller.cell(line.id) != nil else { continue }
            XCTAssertNil(try MadeMenu(controller, on: line.id), "a line that is no message")
        }
    }

    private func entries(_ id: String) throws -> [String] {
        let entries = RowMenu.entries(try XCTUnwrap(controller.message("m:\(id)")).face)
        for entry in entries { XCTAssertNotNil(UIImage(systemName: entry.symbol), "a picture that iOS has not") }
        return entries.map(\.title)
    }

    func testTheMenuKeepsItsMessage() async throws {
        let gate = Gate()
        try await open(Records.timeline(rows(50..<110), more: true))
        try await goToTheMiddle()
        let number = try XCTUnwrap(Int(try anchor().line.dropFirst(2)))
        let menu = try menu(number)
        var chosen: [String] = []
        let acts = controller.drawing.acts
        let quote = acts.quote
        acts.quote = {
            chosen.append($0)
            quote($0)
        }
        try await menu.open(over: stage.page)
        room.onOlder([Records.timeline(rows(0..<110), version: 5)], at: gate)
        gate.open()
        stage.model?.loadOlder()
        try await waitUntil("the page") { self.stage.model?.view.lines.contains { $0.id == "m:5" } ?? false }
        try await stage.frames(5)
        try menu.choose(0)
        XCTAssertEqual(chosen, ["\(number)"])
        let composer = try XCTUnwrap(stage.model).writing.composer
        XCTAssertEqual(composer.quotes.map(\.id), ["\(number)"])
        composer.removeQuote("\(number)")
        // Its cell is another message's by now.
        let left = rows(0..<110).filter { $0.id != "\(number)" }
        try await stage.publish(Records.timeline(left, version: 9), in: room)
        try await stage.frames(5)
        try menu.choose(0)
        XCTAssertEqual(chosen, ["\(number)", "\(number)"])
        XCTAssertEqual(composer.quotes.count, 0)
        XCTAssertEqual(stage.app.messages.current?.text, L10n.mobile_refusal_message_gone)
        try await menu.close()
    }

    /// What is lifted is a picture of what is on screen: the cell may be another message's in a moment, and all of a
    /// high row would be many screens.
    func testAPictureOfTheRowIsLifted() async throws {
        try await open(Records.timeline(rows(0..<20) + rows(20..<21, lines: 400)))
        let menu = try menu(20)
        let preview = try XCTUnwrap(menu.preview)
        let cell = try XCTUnwrap(controller.cell("m:20"))
        XCTAssertGreaterThan(cell.bounds.height, 2 * list.bounds.height)
        XCTAssertFalse(preview.view.isDescendant(of: cell) || cell.isDescendant(of: preview.view))
        XCTAssertLessThanOrEqual(preview.view.bounds.height, list.bounds.height)
        XCTAssertGreaterThan(preview.view.bounds.height, 100)
        XCTAssertTrue(preview.target.container === list)
    }
}
