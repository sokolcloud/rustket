import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Which frames count as settled. The other tests see only what comes of it.
final class TimelineWitnessTests: RoomReadingTestCase {
    private var place: CGFloat?
    private var settled = false
    private var time: CFTimeInterval = 100
    private let page = UIViewController()

    private func witness() -> TimelineWitness {
        let witness = TimelineWitness(page) { [unowned self] in place }
        witness.heard = { [unowned self] in settled = $0 }
        return witness
    }

    /// One frame, a sixtieth of a second later, with one line, which begins at `top` in the content.
    @discardableResult
    private func see(
        _ witness: TimelineWitness, _ offset: CGFloat, top: CGFloat = 1000, isDrawn: Bool = true, byApp: Bool = false,
        id: String = "m:1", lost: Bool = false
    ) -> Bool {
        time += 1.0 / 60
        let line = TimelineLine(id: id, atMs: 1)
        let standing = TimelineStanding(
            lines: [TimelineStanding.Line(line, top: top - offset, bottom: top - offset + 50)], free: 0...500,
            isAtBottom: false)
        _ = witness.sees(
            TimelineWitness.Look(
                time: time, number: 1, viewing: 1, standing: standing, offset: offset, isDrawn: isDrawn,
                isMovedByApp: byApp)
        ) { lost && $0 != id ? nil : top }
        return settled
    }

    func testAListAtRestIsSettled() async throws {
        let witness = witness()
        XCTAssertEqual((0..<4).map { _ in see(witness, 900) }, [false, false, true, true])
        XCTAssertFalse(see(witness, 890))
    }

    func testNothingIsSettledWhileTheAppMovesTheList() async throws {
        let witness = witness()
        XCTAssertFalse((0..<6).contains { _ in see(witness, 900, byApp: true) })
        XCTAssertTrue(see(witness, 900))
        _ = witness.takes(RustketKit.ScrollTarget(number: 1, place: .newest))
        XCTAssertFalse((0..<6).contains { _ in see(witness, 900) }, "before the end of a target was told")
        witness.ended()
        XCTAssertTrue(see(witness, 900))
    }

    func testALineWithoutItsCellIsNotSettled() async throws {
        let witness = witness()
        XCTAssertFalse((0..<6).contains { _ in see(witness, 900, isDrawn: false) })
        XCTAssertTrue(see(witness, 900))
    }

    /// The finger goes on, and the list with it, for so many frames.
    private func drag(_ witness: TimelineWitness, from offset: CGFloat, frames: Int, id: String = "m:1") -> [Bool] {
        (0..<frames).map { frame in
            place = (place ?? 300) + 3
            return see(witness, offset - CGFloat(frame) * 3, id: id)
        }
    }

    /// A page of 5,000 points comes above while the finger goes on: the time that it needs runs on.
    func testAPageAboveIsNoMovementOfTheLines() async throws {
        let witness = witness()
        XCTAssertFalse(drag(witness, from: 900, frames: 8).contains(true))
        let after = [5876, 5873, 5870].map { offset in
            place! += 3
            return see(witness, CGFloat(offset), top: 6000)
        }
        XCTAssertEqual(after.first, false)
        XCTAssertEqual(after.last, true)
        place! += 3
        XCTAssertFalse(see(witness, 5000, top: 6000), "a movement that is none of the finger's")
    }

    /// The uppermost line changes all the time while a finger moves the list; one that is gone is another matter.
    func testAnotherLineThatTheOffsetIsHeldAgainst() async throws {
        let witness = witness()
        _ = drag(witness, from: 900, frames: 8)
        XCTAssertEqual(drag(witness, from: 876, frames: 4, id: "m:2").last, true)
        place! += 3
        XCTAssertFalse(see(witness, 864, id: "m:3", lost: true), "after its line has gone")
        XCTAssertFalse(drag(witness, from: 861, frames: 7, id: "m:3").contains(true))
        XCTAssertEqual(drag(witness, from: 840, frames: 3, id: "m:3").last, true)
    }

    func testTheTimeOfAFingerStartsAgain() async throws {
        let witness = witness()
        let ends: [(String, () -> Void)] = [
            ("off the screen", { witness.disappears() }),
            (
                "a turn",
                { [unowned self] in
                    witness.isTurning = true
                    XCTAssertFalse(drag(witness, from: 870, frames: 30).contains(true), "in a turn")
                    witness.isTurning = false
                }
            ),
            (
                "a movement by the app",
                { [unowned self] in
                    _ = witness.takes(RustketKit.ScrollTarget(number: 1, place: .newest))
                    XCTAssertFalse(drag(witness, from: 870, frames: 30).contains(true), "on its way")
                    witness.ended()
                }
            ),
        ]
        for (what, end) in ends {
            XCTAssertEqual(drag(witness, from: 900, frames: 12).last, true, what)
            end()
            XCTAssertFalse(drag(witness, from: 500, frames: 8).contains(true), what)
            XCTAssertEqual(drag(witness, from: 476, frames: 4).last, true, what)
        }
    }

    /// The list itself is told so too, not only the reading.
    func testAListThatGoesToItsTopIsNotSettledOnTheWay() async throws {
        try await open(Records.timeline(rows(0..<200)))
        // Without a reading no number of a movement speaks for it.
        controller.witness.reading = nil
        var frames: [Bool] = []
        XCTAssertTrue(controller.scrollViewShouldScrollToTop(list))
        controller.witness.heard = { frames.append($0) }
        try await waitUntil("some frames") { frames.count >= 10 }
        XCTAssertFalse(frames.prefix(10).contains(true))
        controller.scrollViewDidScrollToTop(list)
        try await waitUntil("its rest") { frames.last == true }
    }
}
