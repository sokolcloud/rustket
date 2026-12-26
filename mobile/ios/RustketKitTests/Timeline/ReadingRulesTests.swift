import RustketCore
import XCTest

@testable import RustketKit

final class ReadingRulesTests: XCTestCase {
    func testWhatIsReallyOnScreen() throws {
        let cases = try TimelineTable.read().visible
        XCTAssertFalse(cases.isEmpty)
        for test in cases {
            let lines = test.lines.enumerated().map { index, line in
                TimelineStanding.Line(
                    TimelineLine(id: line.id.map { "m:\($0)" } ?? "d:\(index)", atMs: 0, isMessage: line.id != nil),
                    top: line.y, bottom: line.y + line.height)
            }
            let standing = TimelineStanding(
                lines: lines, free: test.top...max(test.top, test.bottom), isAtBottom: false)
            XCTAssertEqual(VisibleRows.of(standing).map { TimelineLines.message(ofLine: $0.id) }, test.shown, test.name)
        }
    }

    // The bar

    func testTheBar() throws {
        let cases = try TimelineTable.read().bar
        XCTAssertFalse(cases.isEmpty)
        for test in cases {
            let bar = UnreadBarRules.bar(kind: test.kind, count: test.count, test.facts)
            XCTAssertEqual(bar.map(BarCase.Shows.init), test.shows, test.name)
        }
    }

    /// Every reading with every place of the first unread message, in a room of each way to count.
    func testTheTableHoldsTheWholeGridOfTheBar() throws {
        let cases = try TimelineTable.read().bar
        for kind in [RoomKind.channel, .direct] {
            let held = cases.filter { $0.kind == kind }.map(\.facts).filter {
                $0.isVisible && $0.firstPageLoaded && !$0.loadingBefore && !$0.savedRows
            }
            for reading in [RoomReading.notWaiting, .firstUnread, .olderMessages, .catchingUp, .askingServer] {
                for bits in 0..<8 {
                    let isHeld = held.contains {
                        $0.reading == reading && $0.firstBelow == (bits & 1 != 0) && $0.firstShown == (bits & 2 != 0)
                            && $0.waitedLong == (bits & 4 != 0)
                    }
                    XCTAssertTrue(isHeld, "\(reading), \(bits)")
                }
            }
        }
    }

    /// Android's `theUnreadBarSaysOneLine`.
    func testTheUnreadBarSaysOneLine() {
        func said(_ count: Int64?, _ canJump: Bool) -> [String?] {
            let bar = UnreadBar(count: count, canJump: canJump)
            let (title, words) = (Texts.english.resolve(bar.title), Texts.english.resolve(bar.words))
            return [words, bar.jumpLabel.map(Texts.english.resolve), SpokenRules.unreadBar(title, words)]
        }
        XCTAssertEqual(said(3, true), ["3 unread messages", "Jump to first unread", "3 unread messages"])
        XCTAssertEqual(
            said(nil, true), ["Jump to first unread", nil, "Unread messages, Jump to first unread"])
        XCTAssertEqual(said(3, false), ["3 unread messages", nil, "3 unread messages"])
        XCTAssertEqual(said(nil, false), ["Unread messages", nil, "Unread messages"])
        XCTAssertEqual(UnreadBar(count: 3, canJump: true).title, L10n.room_timeline_unread_count(count: 3))
        XCTAssertEqual(UnreadBar(count: nil, canJump: true).title, L10n.room_timeline_unread)
    }

    func testTheBarStaysAsItWasWhileItJumps() {
        let atTap = UnreadBar(count: nil, canJump: true)
        for now in [UnreadBar(count: nil, canJump: false), UnreadBar(count: 3, canJump: true)] {
            XCTAssertEqual(UnreadBarRules.shown(now, atTap: atTap), atTap)
            XCTAssertEqual(UnreadBarRules.shown(now, atTap: nil), now)
        }
        XCTAssertNil(UnreadBarRules.shown(nil, atTap: atTap))
    }

    func testHowLongAShortWaitIs() {
        XCTAssertEqual(UnreadBarRules.wait(.catchingUp), .seconds(1))
        XCTAssertEqual(UnreadBarRules.wait(.askingServer), .seconds(4))
        for reading in [RoomReading.notWaiting, .firstUnread, .olderMessages] {
            XCTAssertNil(UnreadBarRules.wait(reading))
        }
    }

    // The jump

    func testTheNextStepOfAJump() throws {
        let cases = try TimelineTable.read().jump
        XCTAssertFalse(cases.isEmpty)
        for test in cases { XCTAssertTrue(JumpRules.next(test.timeline) == test.then, test.name) }
    }

    func testTheDividerIsNoGoal() {
        let rows = [Records.message("a"), Records.message("b")]
        let timeline = Records.timeline(rows, divider: "a", reading: .firstUnread, first: "b")
        XCTAssertEqual(JumpRules.next(timeline), .scroll(to: "b"))
    }

    func testWhatMovesATimeline() {
        let rows = [Records.message("b")]
        func place(
            _ rows: [MessageRow], epoch: UInt64 = 1, more: Bool = true, reading: RoomReading = .olderMessages,
            first: String? = nil, loading: Bool = false
        ) -> JumpRules.Place {
            JumpRules.Place(
                Records.timeline(rows, epoch: epoch, more: more, loading: loading, reading: reading, first: first))
        }
        let before = place(rows)
        XCTAssertEqual(before, place(rows + [Records.message("c")], loading: true))
        XCTAssertNotEqual(before, place([Records.message("a")] + rows))
        XCTAssertNotEqual(before, place(rows, epoch: 2))
        XCTAssertNotEqual(before, place(rows, more: false))
        XCTAssertNotEqual(before, place(rows, reading: .firstUnread))
        XCTAssertNotEqual(before, place(rows, first: "b"))
    }

    func testTheRestAfterTooMany() {
        XCTAssertEqual(JumpRules.rest(nil), .seconds(10))
        XCTAssertEqual(JumpRules.rest(2_000), .seconds(2))
        XCTAssertEqual(JumpRules.rest(.max), .seconds(15))
    }

    func testWhereTheRowOfAJumpGoes() {
        XCTAssertEqual(RevealPlace.top(area: 1000, row: 100), 250)
        XCTAssertEqual(RevealPlace.top(area: 1000, row: 100, divider: 40), 250)
        XCTAssertEqual(RevealPlace.top(area: 1000, row: 900, divider: 40), 100)
        XCTAssertEqual(RevealPlace.top(area: 1000, row: 1000, divider: 40), 0)
        XCTAssertEqual(RevealPlace.top(area: 1000, row: 2500, divider: 40), 0)
        XCTAssertEqual(RevealPlace.top(area: 160, row: 60, divider: 48), 48)
        XCTAssertEqual(RevealPlace.top(area: 160, row: 140, divider: 48), 20)
    }

    func testWhereThatRowGoesInAnotherArea() {
        func again(_ top: CGFloat, row: CGFloat = 100, divider: CGFloat = 40) -> CGFloat? {
            RevealedLine(top: top, row: row, divider: divider).again(in: 100...600)
        }
        for top in [140, 300, 500] as [CGFloat] { XCTAssertNil(again(top)) }
        XCTAssertEqual(again(120), 140)
        XCTAssertEqual(again(-900), 140)
        XCTAssertEqual(again(520), 500)
        // The row alone fits.
        XCTAssertEqual(again(100, row: 480), 120)
        XCTAssertNil(again(120, row: 480))
        XCTAssertNil(again(90, row: 501))
        XCTAssertNil(RevealedLine(top: 0, row: 10).again(in: 5...5))
    }

    func testWhetherThatRowIsWhole() {
        func isWhole(_ top: CGFloat, row: CGFloat = 100, divider: CGFloat = 40) -> Bool {
            RevealedLine(top: top, row: row, divider: divider).isWhole(in: 100...600)
        }
        for top in [139.6, 300, 500.4] as [CGFloat] { XCTAssertTrue(isWhole(top)) }
        for top in [139, 501] as [CGFloat] { XCTAssertFalse(isWhole(top)) }
        XCTAssertTrue(isWhole(100, divider: 0))
        XCTAssertFalse(isWhole(100, row: 501, divider: 0))
        // Nothing to move, and still not all of it on screen.
        XCTAssertNil(RevealedLine(top: 120, row: 480, divider: 40).again(in: 100...600))
        XCTAssertFalse(isWhole(120, row: 480))
    }

    // The end of the list

    func testWhetherTheNewestIsSeenAboveTheLastLine() {
        func shows(_ below: CGFloat, area: CGFloat = 600, row: CGFloat = 100) -> Bool {
            RevealPlace.showsNewestAtEnd(area: area, row: row, below: below)
        }
        XCTAssertTrue(shows(0))
        XCTAssertTrue(shows(500))
        // Half of it, less what the list can stand from its end.
        XCTAssertTrue(shows(548))
        XCTAssertFalse(shows(549))
        XCTAssertFalse(shows(830))
        // Half of the area is enough of a high one.
        XCTAssertTrue(shows(290, row: 2000))
        XCTAssertFalse(shows(310, row: 2000))
        XCTAssertFalse(shows(0, area: 0))
        XCTAssertFalse(shows(0, area: -20))
    }

    func testWhichListGoesOnShowingTheNewest() {
        func follows(_ top: CGFloat, _ bottom: CGFloat, isAtBottom: Bool = false) -> Bool {
            FollowRules.follows(top: top, bottom: bottom, in: 100...600, isAtBottom: isAtBottom)
        }
        XCTAssertTrue(follows(500, 600))
        XCTAssertTrue(follows(501, 601))
        XCTAssertFalse(follows(503, 603), "it stands further up")
        XCTAssertFalse(follows(400, 500), "somebody has scrolled down to a last line")
        XCTAssertTrue(follows(400, 500, isAtBottom: true))
        XCTAssertFalse(follows(40, 140, isAtBottom: true), "the last line has pushed it away")
        XCTAssertFalse(follows(503, 603, isAtBottom: true))
        // Higher than the screen.
        XCTAssertTrue(follows(-900, 600))
    }

    /// The keyboard and what stands over it can take all of the list.
    func testTheNewestIsFollowedWhileNothingIsFree() {
        func follows(_ bottom: CGFloat, isAtBottom: Bool = false) -> Bool {
            FollowRules.follows(top: bottom - 80, bottom: bottom, in: 100...100, isAtBottom: isAtBottom)
        }
        XCTAssertTrue(follows(100))
        XCTAssertTrue(follows(100, isAtBottom: true))
        XCTAssertFalse(follows(40, isAtBottom: true), "somebody reads a high last line")
        XCTAssertFalse(follows(140), "somebody reads further up")
        XCTAssertFalse(follows(60), "somebody reads further down")
    }

    /// Below it stands a last line that fills the screen.
    func testANewestMessageAboveTheScreenIsNotSeen() {
        func shows(_ top: CGFloat) -> Bool {
            let lines = [
                TimelineStanding.Line(TimelineLine(id: "m:b", atMs: 0), top: top, bottom: top + 100),
                TimelineStanding.Line(
                    TimelineLine(id: "end", atMs: 0, isMessage: false), top: top + 100, bottom: top + 900),
            ]
            return FollowRules.showsNewest(
                TimelineStanding(lines: lines, free: 100...600, isAtBottom: true), newest: "m:b")
        }
        XCTAssertTrue(shows(500))
        XCTAssertTrue(shows(50))
        XCTAssertFalse(shows(49))
        XCTAssertFalse(shows(-10))
        XCTAssertFalse(shows(503))
    }

    func testHowManyWaitBelow() throws {
        let cases = try TimelineTable.read().below
        XCTAssertFalse(cases.isEmpty)
        for test in cases { XCTAssertEqual(BelowCounter(seen: test.seen).count(test.rows), test.count, test.name) }
    }

    func testTheNewestIsToBeSeenToItsEnd() {
        func shows(_ bottom: CGFloat, newest: String? = "m:b") -> Bool {
            let line = TimelineStanding.Line(TimelineLine(id: "m:b", atMs: 0), top: bottom - 900, bottom: bottom)
            return FollowRules.showsNewest(
                TimelineStanding(lines: [line], free: 0...500, isAtBottom: false), newest: newest)
        }
        XCTAssertTrue(shows(500))
        XCTAssertTrue(shows(502))
        XCTAssertFalse(shows(503))
        XCTAssertFalse(shows(500, newest: "m:c"))
        XCTAssertTrue(shows(500, newest: nil))
    }

    // What is said of arrivals

    private func rows(_ ids: String...) -> [MessageRow] { ids.map { Records.message($0) } }

    private let now = ContinuousClock.now

    func testOnlyWhatComesFromOthersIsSaid() {
        var said = ArrivalsSaid()
        said.seen(Records.timeline(rows("a"), loaded: false, saved: true))
        said.seen(Records.timeline(rows("a", "b"), loading: true, loaded: false))
        said.seen(Records.timeline(rows("a", "b", "c")))
        XCTAssertNil(said.next(now))
        let own = [Records.message("mine", mine: true), Records.message("p", delivery: .sending)]
        said.seen(Records.timeline(rows("a", "b", "c") + own))
        XCTAssertNil(said.next(now))
        said.seen(Records.timeline(rows("a", "b", "c") + own + rows("d")))
        XCTAssertEqual(said.next(now), now)
        XCTAssertEqual(said.take(now), 1)
        XCTAssertNil(said.next(now))
        // What was on its way went out behind it.
        said.seen(Records.timeline(rows("a", "b", "c") + [own[0]] + rows("d") + [Records.message("p", mine: true)]))
        XCTAssertNil(said.next(now + .seconds(10)))
    }

    func testABurstIsSaidTogether() {
        var said = ArrivalsSaid()
        said.seen(Records.timeline(rows("a")))
        said.seen(Records.timeline(rows("a", "b")))
        XCTAssertEqual(said.take(now), 1)
        said.seen(Records.timeline(rows("a", "b", "c")))
        said.seen(Records.timeline(rows("a", "b", "c", "d", "e")))
        XCTAssertEqual(said.next(now + .seconds(1)), now + .seconds(5))
        XCTAssertEqual(said.next(now + .seconds(6)), now + .seconds(6))
        XCTAssertEqual(said.take(now + .seconds(6)), 3)
        XCTAssertNil(said.next(now + .seconds(6)))
    }

    func testOlderPagesAndALostMarkAreNoArrivals() {
        var said = ArrivalsSaid()
        said.seen(Records.timeline(rows("m"), more: true))
        said.seen(Records.timeline(rows("x", "y", "m")))
        XCTAssertNil(said.next(now))
        said.seen(Records.timeline(rows("x", "y")))
        XCTAssertNil(said.next(now))
        said.seen(Records.timeline(rows("x", "y", "z")))
        XCTAssertEqual(said.take(now), 1)
        var empty = ArrivalsSaid()
        empty.seen(Records.timeline())
        empty.seen(Records.timeline(rows("a")))
        XCTAssertEqual(empty.take(now), 1)
        var hidden = ArrivalsSaid()
        hidden.seen(Records.timeline(more: true))
        hidden.seen(Records.timeline(rows("a", "b")))
        XCTAssertNil(hidden.next(now))
    }
}
