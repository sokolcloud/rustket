import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Which frames count as settled. The other tests see only what comes of it.
final class TimelineWitnessTests: RoomReadingTestCase {
    private var place: CGFloat?
    private var settled = false
    private let page = UIViewController()

    private func witness() -> TimelineWitness {
        let witness = TimelineWitness(page) { [unowned self] in place }
        witness.heard = { [unowned self] in settled = $0 }
        return witness
    }

    /// One frame with one line, which begins at `top` in the content.
    @discardableResult
    private func see(
        _ witness: TimelineWitness, _ offset: CGFloat, top: CGFloat = 1000, isDrawn: Bool = true, byApp: Bool = false
    ) -> Bool {
        let line = TimelineLine(id: "m:1", atMs: 1)
        let standing = TimelineStanding(
            lines: [TimelineStanding.Line(line, top: top - offset, bottom: top - offset + 50)], free: 0...500,
            isAtBottom: false)
        _ = witness.sees(
            TimelineWitness.Look(
                number: 1, viewing: 1, standing: standing, offset: offset, isDrawn: isDrawn, isMovedByApp: byApp)
        ) { _ in top }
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

    /// A page of 5,000 points comes above while the finger goes on.
    func testAPageAboveIsNoMovementOfTheLines() async throws {
        let witness = witness()
        place = 300
        see(witness, 900)
        place = 303
        XCTAssertTrue(see(witness, 897))
        place = 306
        XCTAssertTrue(see(witness, 5894, top: 6000))
        place = 309
        XCTAssertFalse(see(witness, 5000, top: 6000), "a movement that is none of the finger's")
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
