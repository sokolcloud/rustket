import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// A list that a finger has pulled past an end.
final class RoomPullTests: XCTestCase {
    /// It ends at 634 and begins at -100.
    private let room = ScrollRoom(content: 1100, list: 500, topInset: 100, bottomInset: 34)

    private func line(_ y: CGFloat) -> CGRect { CGRect(x: 0, y: y, width: 300, height: 60) }

    func testHowFarItIsPulled() {
        XCTAssertEqual(
            [-180, -100, 0, 634, 714].map { AnchorRules.pull($0, in: room) }, [-80, 0, 0, 0, 80])
        // Shorter than the list: both ends are the top.
        let short = ScrollRoom(content: 60, list: 500, topInset: 100, bottomInset: 34)
        XCTAssertEqual([-130, -100, -70].map { AnchorRules.pull($0, in: short) }, [-30, 0, 30])
    }

    func testPastTheTopItStaysAsFar() {
        XCTAssertEqual(AnchorRules.offset(.top, line: nil, in: room, pull: -80), -180)
        // The strip came: the inset was 40.
        XCTAssertEqual(AnchorRules.offset(-120, oldTopInset: 40, in: room, pull: -80), -180)
        XCTAssertEqual(AnchorRules.offset(-40, oldTopInset: 40, in: room), -100)
    }

    func testPastTheEndNoLineMoves() {
        // The line stood 30 below the bar at the offset 714; then something above it came or went.
        let anchor = ListAnchor.line(id: "a", edge: .top, at: 30)
        for moved in [-60, 0, 60] as [CGFloat] {
            let line = line(844 + moved)
            XCTAssertEqual(AnchorRules.offset(anchor, line: line, in: room, pull: 80), 714 + moved)
            XCTAssertEqual(AnchorRules.offset(anchor, line: line, in: room), 634)
        }
        XCTAssertEqual(AnchorRules.offset(714, oldTopInset: 40, in: room, pull: 80), 714)
        XCTAssertEqual(AnchorRules.offset(714, oldTopInset: 40, in: room), 634)
        // Its line went, and no other one stayed.
        XCTAssertEqual(AnchorRules.offset(anchor, line: nil, in: room, pull: 80), -100)
        // Not past the top by it.
        XCTAssertEqual(AnchorRules.offset(anchor, line: line(0), in: room, pull: 80), -100)
    }
}

/// The line about secrets that are only in memory waits as the rooms do.
@MainActor
final class RoomSecretsTests: XCTestCase {
    private var rooms: RoomListModel!

    override func setUp() async throws {
        let clock = ManualClock().model
        rooms = RoomListModel(
            strip: StripModel(clock: clock),
            filter: FilterSender(calls: FakeAccount(), tracker: CallTracker(), clock: clock))
        _ = rooms.take(Records.state(2, phase: .signedIn, connection: .online, user: "alice"))
    }

    func testTheLineComesAndGoesAtOnceWhenNothingHoldsTheList() async throws {
        XCTAssertFalse(rooms.showsSecretsInMemory)
        for isInMemory in [true, false] {
            rooms.offer(secretsInMemory: isInMemory)
            XCTAssertEqual(rooms.showsSecretsInMemory, isInMemory)
        }
    }

    func testTheLineWaitsForTheFingerAndTheScroll() async throws {
        let holds: [(String, (Bool) -> Void)] = [("a finger", rooms.touch), ("a scroll", rooms.scroll)]
        for (what, hold) in holds {
            for isInMemory in [true, false] {
                hold(true)
                rooms.offer(secretsInMemory: isInMemory)
                XCTAssertEqual(rooms.showsSecretsInMemory, !isInMemory, what)
                hold(false)
                XCTAssertEqual(rooms.showsSecretsInMemory, isInMemory, what)
            }
        }
        // There and back under the finger: nothing comes.
        rooms.touch(true)
        rooms.offer(secretsInMemory: true)
        rooms.offer(secretsInMemory: false)
        rooms.touch(false)
        XCTAssertFalse(rooms.showsSecretsInMemory)
        // What is told of the encryption keys waits as well.
        let banner = EncryptionBanner(text: L10n.e2e_banner_enter_password)
        rooms.touch(true)
        rooms.offer(banner: banner)
        XCTAssertNil(rooms.banner)
        rooms.touch(false)
        XCTAssertEqual(rooms.banner, banner)
        rooms.scroll(true)
        rooms.offer(banner: nil)
        XCTAssertEqual(rooms.banner, banner)
        rooms.scroll(false)
        XCTAssertNil(rooms.banner)
        // The end of the touch is never told.
        rooms.touch(true)
        rooms.offer(secretsInMemory: true)
        rooms.letGo()
        XCTAssertTrue(rooms.showsSecretsInMemory)
    }
}
