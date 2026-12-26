import UIKit
import XCTest
import os

@testable import RustketApp
@testable import RustketKit

/// VoiceOver finds each message where the eye does. SwiftUI keeps the places of its elements until UIKit says that a
/// view over them has moved, and the page moves the list on screen by a layer. They are read here as the system reads
/// them, on the way too: then SwiftUI keeps the place of that moment.
final class WritingEarTests: WritingTestCase {
    /// How often the rows were told that the list is back in its place.
    private let told = OSAllocatedUnfairLock(initialState: 0)
    private var telling: NSKeyValueObservation?

    private var tellings: Int { told.withLock { $0 } }

    override func setUp() async throws { try Ear.listen() }

    override func tearDown() async throws {
        telling = nil
        try await super.tearDown()
    }

    private func openRoom(_ numbers: Range<Int> = 100_000..<100_200) async throws {
        try await open(numbers) { if $0.lines > 4 { $0.lines = 3 } }
        page.show(value())
        try await rest()
        told.withLock { $0 = 0 }
        telling = list.superview?.layer.observe(\.transform) { [told] layer, _ in
            if layer.transform.m43 != 0 { told.withLock { $0 += 1 } }
        }
    }

    private func value(_ line: String? = nil) -> ComposerValue {
        var value = ComposerValue(words: ComposerValue.Words(field: "Message", send: "Send", hide: "Hide"))
        value.line = line.map { ComposerValue.Line(kind: .note, text: $0) }
        return value
    }

    /// For each message on screen: so much lower than its cell VoiceOver has its frame, or the point of a double tap.
    private func away() -> [CGFloat] {
        list.visibleCells.flatMap { cell in
            let place = UIAccessibility.convertToScreenCoordinates(cell.bounds, in: cell)
            return Ear.elements(cell).filter { $0.id.hasPrefix("row.") }.map { row in
                let ways = [
                    row.object.accessibilityFrame.minY - place.minY,
                    row.object.accessibilityActivationPoint.y - place.midY,
                ]
                return ways.max { abs($0) < abs($1) } ?? 0
            }
        }
    }

    private func checkEar(_ what: String, line: UInt = #line) {
        let away = away()
        XCTAssertFalse(away.isEmpty, "\(what): no message is told", line: line)
        let wrong = away.filter { abs($0) > 0.5 }
        let worst = wrong.max { abs($0) < abs($1) } ?? 0
        XCTAssertEqual(wrong.count, 0, "\(what): \(wrong.count) of \(away.count) are \(worst) pt off", line: line)
    }

    /// The newest message has another height.
    private func change() {
        guard let last = room.rows.last else { return }
        room.change(last.id) { $0.lines = $0.lines == 1 ? 2 : 1 }
    }

    /// In the middle of the way that `step` makes; somebody listens in every frame of it.
    private func onTheWay(_ change: @escaping () -> Void, _ step: () async throws -> Void) async throws {
        var isDone = false
        midway {
            isDone = true
            change()
        }
        let own = recorder.beforeFrame
        recorder.beforeFrame = { [unowned self] in
            own?()
            _ = away()
        }
        try await step()
        try await rest()
        recorder.beforeFrame = nil
        XCTAssertTrue(isDone, "nothing happened on the way")
    }

    private func turnBack() async throws {
        _ = field.becomeFirstResponder()
        try await frames(100)
        XCTAssertFalse(isKeyboardUp, "it did not turn back")
    }

    // The list is back in its place, and nothing in it has moved

    /// The answer to a question comes in the frame in which its ring did: the composer is higher for a moment.
    func testTheComposerIsHigherForAMoment() async throws {
        for numbers in [100_000..<100_003, 100_000..<100_200] {
            try await openRoom(numbers)
            page.show(value("A line over the field."))
            change()
            _ = away()
            page.show(value())
            try await rest()
            checkEar("the composer was higher, \(numbers.count) messages")
        }
    }

    func testTheKeyboardTurnsBack() async throws {
        for copies in [true, false] {
            try await openRoom()
            page.copiesNothing = !copies
            try await onTheWay {
                self.change()
                self.field.resignFirstResponder()
            } _: {
                try await self.turnBack()
            }
            checkEar("the keyboard turned back, copies \(copies)")
        }
    }

    func testTheListFollowsByTheFrame() async throws {
        try await openRoom()
        page.copiesNothing = true
        for step in [openKeyboard, closeKeyboard] {
            try await onTheWay(change, step)
            checkEar("by the frame, keyboard \(isKeyboardUp)")
        }
    }

    // Other ends of the way

    func testTheKeyboardMoves() async throws {
        try await openRoom()
        for step in [openKeyboard, closeKeyboard] {
            try await onTheWay(change, step)
            checkEar("keyboard \(isKeyboardUp)")
        }
    }

    /// By the frame: there nothing else tells SwiftUI.
    func testTheListIsMovedOnTheWay() async throws {
        let ways: [(String, () -> Void)] = [
            (
                "to a line",
                { self.page.timeline?.go(to: ScrollTarget(number: 78, place: .line(self.room.rows[100].id))) }
            ),
            (
                "by a finger",
                {
                    self.room.controller.scrollViewWillBeginDragging(self.list)
                    self.list.contentOffset.y -= 30
                    self.room.controller.scrollViewDidEndDragging(self.list, willDecelerate: false)
                }
            ),
            (
                "away and back",
                {
                    let own = self.page.timeline
                    self.page.show(nil)
                    self.page.show(own)
                }
            ),
        ]
        for (name, act) in ways {
            for turnsBack in [false, true] {
                try await openRoom()
                page.copiesNothing = true
                try await onTheWay {
                    act()
                    if turnsBack { self.field.resignFirstResponder() }
                } _: {
                    if turnsBack { try await self.turnBack() } else { try await self.openKeyboard() }
                }
                checkEar("the list went \(name), turned back \(turnsBack)")
            }
        }
    }

    func testThePageTurnsOrGoesOnTheWay() async throws {
        try await openRoom()
        try await onTheWay {
            self.window.windowScene?.ask(toTurn: .landscapeRight)
        } _: {
            _ = self.field.becomeFirstResponder()
            try await self.turn(.landscapeRight)
        }
        checkEar("the phone was turned")
        try await turn(.portrait)

        try await openRoom()
        let stack = try XCTUnwrap(page.navigationController)
        try await onTheWay {
            self.field.resignFirstResponder()
            stack.pushViewController(UIViewController(), animated: false)
        } _: {
            _ = self.field.becomeFirstResponder()
            try await self.frames(30)
        }
        stack.popViewController(animated: false)
        try await rest()
        checkEar("the page came back")
    }

    // What it costs

    /// Never when the list was not away. Nothing on screen moves for it, and no row is drawn.
    func testTheRowsAreToldOnce() async throws {
        try await openRoom()
        list.contentOffset.y -= 40
        list.contentOffset.y += 40
        page.view.setNeedsLayout()
        page.view.layoutIfNeeded()
        try await rest()
        XCTAssertEqual(tellings, 0, "the list was not away")

        let (lines, drawn) = (try now().list.lines, room.controller.cellsDrawn)
        recorder.clear()
        page.show(value("A line over the field."))
        page.show(value())
        try await rest()
        XCTAssertEqual(tellings, 1)
        XCTAssertEqual(room.controller.cellsDrawn, drawn, "rows are drawn anew")
        XCTAssertTrue(recorder.frames.allSatisfy { $0.list.lines == lines }, "the lines move")

        for copies in [true, false] {
            page.copiesNothing = !copies
            for step in [openKeyboard, closeKeyboard] {
                told.withLock { $0 = 0 }
                recorder.clear()
                try await step()
                // By the frame the list goes through its place at the beginning too.
                XCTAssertLessThanOrEqual(tellings, copies ? 1 : 2, "copies \(copies), keyboard \(isKeyboardUp)")
                if copies { try checkEnd("the rows are told, keyboard \(isKeyboardUp)") }
            }
        }
    }
}
