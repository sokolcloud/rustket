import XCTest

@testable import RustketKit

final class SettledRuleTests: XCTestCase {
    /// A list and a finger that the test moves frame by frame.
    private struct Screen {
        var rule = SettledRule()
        var rate: Double = 60
        var time: TimeInterval = 100
        var offset: CGFloat = 5000
        /// Nil: none is on the list.
        var finger: CGFloat?

        init(rate: Double = 60, finger: CGFloat? = 300) {
            (self.rate, self.finger) = (rate, finger)
            _ = next()
        }

        /// The list goes back by `way`, and the finger with it, or as far as `finger` says.
        mutating func next(_ way: CGFloat = 0, finger: CGFloat? = nil, late: Double = 1, app: Bool = false) -> Bool {
            time += late / rate
            offset -= way
            self.finger = self.finger.map { $0 + (finger ?? way) }
            return rule.next(.init(time: time, offset: offset, finger: self.finger, isMovedByApp: app))
        }

        /// The same way in each of so many frames.
        mutating func go(_ way: CGFloat, _ frames: Int) -> [Bool] { (0..<frames).map { _ in next(way) } }

        /// At so many points a second.
        mutating func go(speed: Double, for seconds: Double) -> [Bool] {
            go(speed / rate, Int((seconds * rate).rounded()))
        }
    }

    // Without a finger

    func testAListThatStandsStill() {
        var screen = Screen(finger: nil)
        XCTAssertEqual(screen.go(0, 3), [false, true, true])
        XCTAssertEqual([screen.next(9), screen.next(), screen.next(), screen.next()], [false, false, true, true])
    }

    func testAFling() {
        var screen = Screen(finger: nil)
        XCTAssertFalse(screen.go(90, 60).contains(true))
        XCTAssertFalse(screen.go(1, 60).contains(true), "a slow one")
    }

    func testAMovementByTheApp() {
        for finger in [nil, 300] as [CGFloat?] {
            var screen = Screen(finger: finger)
            XCTAssertFalse((0..<60).contains { _ in screen.next(app: true) })
            XCTAssertFalse((0..<60).contains { _ in screen.next(2, app: true) })
        }
    }

    func testLinesThatComeAboveAreNoMovement() {
        var screen = Screen(finger: nil)
        _ = screen.go(0, 3)
        screen.rule.shifted(by: 2_000)
        screen.offset += 2_000
        XCTAssertTrue(screen.next())
    }

    // Under a finger

    /// 10 and 60 points in a sixtieth of a second, at both rates.
    func testASlowDragIsSettledAfterSomeTimeAndAQuickOneNever() {
        for rate in [60.0, 120] {
            var slow = Screen(rate: rate)
            XCTAssertFalse(slow.go(speed: 600, for: 0.13).contains(true), "too early, \(rate)")
            _ = slow.go(speed: 600, for: 0.04)
            XCTAssertFalse(slow.go(speed: 600, for: 2).contains(false), "it stays settled, \(rate)")
            var quick = Screen(rate: rate)
            XCTAssertFalse(quick.go(speed: 3600, for: 2).contains(true), "\(rate)")
        }
    }

    /// The slowest flick that was measured goes at some 1050 points a second, reading drags at 200 to 600.
    func testTheLimitLiesBetweenADragAndAFlick() {
        for rate in [60.0, 120] {
            var drag = Screen(rate: rate)
            XCTAssertEqual(drag.go(speed: 700, for: 0.2).last, true, "\(rate)")
            var flick = Screen(rate: rate)
            XCTAssertFalse(flick.go(speed: 900, for: 2).contains(true), "\(rate)")
        }
    }

    /// Nothing in one frame, and twice the way in the next.
    func testATouchThatComesAFrameLate() {
        var screen = Screen()
        XCTAssertEqual(screen.go(speed: 480, for: 0.2).last, true)
        XCTAssertEqual([screen.next(), screen.next(16), screen.next(8)], [true, true, true])
    }

    /// A finger that is felt 60 times a second on a screen that draws 120.
    func testAFingerThatComesInSteps() {
        for begin in [0, 1] {
            func drag(_ speed: CGFloat) -> [Bool] {
                var screen = Screen(rate: 120)
                return (0..<240).map { screen.next($0 % 2 == begin ? speed / 60 : 0) }
            }
            let slow = drag(600)
            XCTAssertFalse(slow.prefix(16).contains(true))
            XCTAssertFalse(slow.dropFirst(20).contains(false), "a slow drag in steps")
            XCTAssertFalse(drag(2000).contains(true), "a quick drag in steps")
        }
    }

    func testAFrameThatComesLateIsLong() {
        var screen = Screen()
        _ = screen.go(10, 12)
        XCTAssertTrue(screen.next(60, late: 6), "600 points a second")
        XCTAssertFalse(screen.next(300, late: 6), "3000 points a second")
        // How the list went meanwhile nobody knows: one frame is not enough.
        XCTAssertFalse(screen.next(100, late: 30))
        XCTAssertFalse(screen.next(50), "quick after a long frame in which nothing much happened")
    }

    /// The moment that the hand needs to flick on.
    func testAFlickAfterACatch() {
        for rate in [60.0, 120] {
            var screen = Screen(rate: rate, finger: nil)
            _ = screen.go(speed: 3600, for: 0.5)
            screen.finger = 300
            XCTAssertFalse(screen.go(0, 4).contains(true))
            XCTAssertFalse(screen.go(speed: 3600, for: 0.1).contains(true))
            screen.finger = nil
            XCTAssertFalse(screen.go(speed: 3600, for: 0.5).contains(true))
        }
    }

    func testAFlickThatBeginsSlowly() {
        var screen = Screen()
        for way in [2, 8, 30, 60, 70, 70] as [CGFloat] { XCTAssertFalse(screen.next(way)) }
        screen.finger = nil
        XCTAssertFalse(screen.go(70, 20).contains(true))
    }

    /// Slow, then quick, then slow again: the time starts anew.
    func testAQuickPartOfADrag() {
        var screen = Screen()
        XCTAssertEqual(screen.go(10, 12).last, true)
        _ = screen.next(60)
        XCTAssertFalse(screen.go(60, 5).contains(true))
        XCTAssertFalse(screen.go(10, 8).contains(true))
        XCTAssertEqual(screen.go(10, 6).last, true)
    }

    /// The quick way itself is forgotten too: eight frames of a fiftieth of a second are enough.
    func testTheTimeStartsRightAfterAQuickFrame() {
        var screen = Screen(rate: 50)
        XCTAssertFalse(screen.next(60))
        XCTAssertEqual(screen.go(10, 8), Array(repeating: false, count: 7) + [true])
    }

    /// The way is what counts, not the distance: a hand that shakes the list reads nothing.
    func testAQuickWayToAndFro() {
        var screen = Screen()
        XCTAssertFalse((0..<60).contains { screen.next($0 % 2 == 0 ? 40 : -40) })
    }

    /// Standing still under a finger is slow, but no rest.
    func testAFingerThatHoldsTheListStill() {
        for rate in [60.0, 120] {
            var screen = Screen(rate: rate)
            XCTAssertFalse(screen.go(speed: 0, for: 0.13).contains(true))
            _ = screen.go(speed: 0, for: 0.04)
            XCTAssertFalse(screen.go(speed: 0, for: 1).contains(false))
        }
    }

    /// What stood there at rest was seen already. The time of the finger begins with it.
    func testAFingerThatComesDownOnAListAtRest() {
        var screen = Screen(finger: nil)
        XCTAssertEqual(screen.go(0, 10).last, true)
        screen.finger = 300
        XCTAssertFalse(screen.go(0, 9).contains(true))
        XCTAssertEqual(screen.go(0, 3).last, true)
    }

    /// The list has to stand still without it: a fling can begin a frame after the finger has gone.
    func testAFingerThatIsLifted() {
        for frames in [2, 30] {
            var screen = Screen()
            _ = screen.go(0, frames)
            screen.finger = nil
            XCTAssertEqual(screen.go(0, 4), [false, false, true, true])
            screen.finger = 300
            _ = screen.go(0, frames)
            screen.finger = nil
            XCTAssertFalse(([screen.next()] + screen.go(60, 10)).contains(true), "a fling")
        }
    }

    func testAPageThatComesAboveDoesNotStartTheTimeAgain() {
        var screen = Screen()
        XCTAssertFalse(screen.go(10, 7).contains(true))
        screen.rule.shifted(by: 5_000)
        screen.offset += 5_000
        XCTAssertFalse(screen.next(10))
        XCTAssertEqual(screen.go(10, 3).last, true)
    }

    func testTheTimeStartsAgain() {
        var screen = Screen()
        XCTAssertEqual(screen.go(10, 12).last, true)
        screen.rule.startAgain()
        XCTAssertFalse(screen.go(10, 8).contains(true))
        XCTAssertEqual(screen.go(10, 3).last, true)
        XCTAssertFalse(screen.next(10, app: true))
        XCTAssertFalse(screen.go(10, 8).contains(true), "after a movement by the app")
    }

    func testWhatIsRoundedToThePixels() {
        var screen = Screen()
        XCTAssertEqual((0..<12).map { screen.next(10, finger: $0 % 2 == 0 ? 9.5 : 10.5) }.last, true)
    }

    /// The indicator is announced as a finger, and goes down for the list to go down.
    func testTheScrollIndicatorIsNoFinger() {
        var screen = Screen()
        XCTAssertFalse((0..<60).contains { _ in screen.next(-14, finger: 1) })
    }

    func testTheRubberBandIsNoFinger() {
        var screen = Screen()
        XCTAssertFalse((0..<60).contains { _ in screen.next(6, finger: 12) })
    }

    /// The finger rests on the list, which still goes on.
    func testAFlingThatIsCaught() {
        var screen = Screen(finger: nil)
        _ = screen.go(90, 5)
        screen.finger = 300
        XCTAssertFalse((0..<60).contains { _ in screen.next(10, finger: 0) })
        XCTAssertFalse(screen.go(10, 8).contains(true))
        XCTAssertEqual(screen.go(10, 3).last, true)
    }
}
