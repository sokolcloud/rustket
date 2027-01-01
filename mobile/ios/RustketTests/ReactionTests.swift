import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The reactions under a message, and the ring while a change of it is on its way. No failure names a message.
final class ReactionTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private func reacted(
        _ id: String, _ count: Int = 1, more: UInt32 = 0, thread: Bool = false, delivery: Delivery = .sent
    ) -> MessageRow {
        let emoji = ["👍", "🎉", "❤️", "😀", "🤔", "👏"]
        let stubs = (0..<count).map { R.reaction(emoji[$0 % emoji.count], key: ":e\($0):") }
        return R.row(
            R.plain("some words"),
            thread: thread
                ? ThreadSummary(replies: 1, lastReplyMs: nil, participants: [], following: .unknown, unread: nil) : nil,
            reactions: stubs, moreReactions: more,
            delivery: delivery
        ).named(id, atMs: Int64(id)! * 1000)
    }

    private func openRoom(
        _ last: [MessageRow], canReact: Bool = true, _ size: UIContentSizeCategory = .large,
        clock: ModelClock = .system
    ) async throws {
        try await open(
            Records.timeline(rows(0..<20) + last).with(header: Records.header(canReact: canReact)), size, clock: clock)
    }

    private var acts: TimelineActs { controller.drawing.acts }

    private func frame(_ id: String) throws -> CGRect {
        let cell = try XCTUnwrap(controller.cell("m:\(id)"), "it is not on screen")
        return cell.convert(cell.bounds, to: nil)
    }

    /// From the lower edge of its row upwards: which points at `x` do something, and what.
    private func column(_ id: String, x: CGFloat, below: CGFloat, height: CGFloat) async throws -> [CGFloat: String] {
        var hits: [CGFloat: String] = [:]
        var last: String?
        acts.chip = { last = "\($1) \($0.emoji.name(9))" }
        acts.showWho = { last = "who \($0)" }
        // The next row begins with its author's name.
        acts.person = { _, _ in }
        let row = try frame(id)
        var y = -below
        while y < height {
            last = nil
            try await TestFinger.tap(CGPoint(x: x, y: row.maxY - y - 0.5), in: stage.window)
            if let last { hits[y] = last }
            y += 1
        }
        return hits
    }

    func testAReactionTakesTheFingerWithinItsOwnRow() async throws {
        try await openRoom([reacted("20"), reacted("21")])
        // The chip's left end stands where the words begin.
        let hits = try await column("20", x: 80, below: 14, height: 60)
        XCTAssertGreaterThanOrEqual(hits.count, 43, "lower than a finger needs")
        XCTAssertLessThanOrEqual(hits.count, 46, "it takes more of the words than it may")
        XCTAssertEqual(Set(hits.values), ["20 👍"])
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(hits.keys.min()), 0, "it reaches into the next row")
        // 6 below what is drawn, and the row's own two: 8 below the chip nobody reacts.
        XCTAssertLessThanOrEqual(try XCTUnwrap(hits.keys.min()), 3)
        let beside = try await column("20", x: 300, below: 0, height: 44)
        XCTAssertTrue(beside.isEmpty, "a tap beside it")
    }

    /// The next message's first line is a quote or a link: the finger there means it.
    func testATapEightPointsUnderAReactionIsNotIts() async throws {
        try await openRoom([reacted("20"), reacted("21")])
        var taps = 0
        acts.chip = { _, _ in taps += 1 }
        acts.person = { _, _ in }
        let end = try frame("20").maxY - ReactionsView.reach - 2
        try await TestFinger.tap(CGPoint(x: 80, y: end + 8.5), in: stage.window)
        XCTAssertEqual(taps, 0)
        try await TestFinger.tap(CGPoint(x: 80, y: end + 4), in: stage.window)
        XCTAssertEqual(taps, 1)
    }

    func testTheAreaEndsWhereTheLineUnderItBegins() async throws {
        let failed = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))
        for (what, row) in [
            ("a thread", reacted("20", thread: true)), ("one that did not go out", reacted("20", delivery: failed)),
        ] {
            try await openRoom([row])
            var others = 0
            acts.retry = { _ in others += 1 }
            acts.discard = { _ in others += 1 }
            acts.openThread = { _, _ in others += 1 }
            let hits = try await column("20", x: 80, below: 0, height: 130)
            XCTAssertGreaterThanOrEqual(hits.count, 43, what)
            XCTAssertLessThanOrEqual(hits.count, 46, what)
            let (low, high) = (try XCTUnwrap(hits.keys.min()), try XCTUnwrap(hits.keys.max()))
            XCTAssertEqual(CGFloat(hits.count), high - low + 1, "\(what): with gaps")
            XCTAssertGreaterThanOrEqual(low, 15, "\(what): it takes the line's taps")
            try await stage.close()
            stage = nil
        }
    }

    func testTwoLinesOfReactionsShareTheRoomBetween() async throws {
        try await openRoom([reacted("20", 8)])
        let hits = try await column("20", x: 80, below: 0, height: 100)
        XCTAssertEqual(Set(hits.values).count, 2)
        for all in Dictionary(grouping: hits.keys, by: { hits[$0]! }).values {
            XCTAssertGreaterThanOrEqual(all.count, 43)
        }
    }

    func testAReactionIsAtLeast32High() {
        func height(_ row: MessageRow, _ size: DynamicTypeSize) -> CGFloat {
            let value = RowValue(row, in: TimelineDrawing.made().context())
            let host = UIHostingController(
                rootView: RowView(row: value, face: value.face(startsGroup: true), startsGroup: true, acts: .init())
                    .environment(\.dynamicTypeSize, size))
            host.safeAreaRegions = []
            return host.sizeThatFits(in: CGSize(width: 390, height: 10_000)).height
        }
        // With the parts' distance and the room below them.
        XCTAssertEqual(height(reacted("20"), .large) - height(reacted("20", 0), .large), 32 + 4 + 6, accuracy: 0.6)
        XCTAssertGreaterThan(height(reacted("20"), .accessibility5) - height(reacted("20", 0), .accessibility5), 60)
    }

    // What a tap does

    func testADoubleTapIsOneChange() async throws {
        let clock = ManualClock()
        try await openRoom([reacted("20")], clock: clock.model)
        let place = CGPoint(x: 80, y: try frame("20").maxY - 24)
        // The server is quick: the row may have the change before the second tap.
        for _ in 0..<2 { try await TestFinger.tap(place, in: stage.window) }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(room.calls.filter { $0.contains("react ") }, ["react :e0: 20"])
        clock.advance(by: RoomModel.doubleTap)
        try await TestFinger.tap(place, in: stage.window)
        try await waitUntil("once more") { self.room.calls.count { $0.contains("react ") } == 2 }
    }

    func testAReactionThatIsOnItsWayTakesNoTap() async throws {
        try await openRoom([reacted("20", 2)])
        let gate = Gate()
        defer { gate.open() }
        room.onChange { _ in await gate.pass() }
        let state = try XCTUnwrap(stage.model).state(of: "20")
        let place = CGPoint(x: 80, y: try frame("20").maxY - 24)
        try await TestFinger.tap(place, in: stage.window)
        XCTAssertEqual(state.changes.count, 1)
        try await stage.frames(5)
        var taps = 0
        acts.chip = { _, _ in taps += 1 }
        try await TestFinger.tap(place, in: stage.window)
        XCTAssertEqual(taps, 0)
        try await TestFinger.tap(CGPoint(x: place.x + 56, y: place.y), in: stage.window)
        XCTAssertEqual(taps, 1, "the one beside it")
    }

    /// The tap is not the row's either, which would uncover it.
    func testADoubleTapOnAReactionUncoversNothing() async throws {
        let body = R.rich(R.block(.paragraph, R.span("it is "), R.span("the end", spoiler: true)))
        let row = R.row(body, reactions: [R.reaction("👍", key: ":+1:")]).named("20", atMs: 20_000)
        try await openRoom([row])
        let gate = Gate()
        defer { gate.open() }
        room.onChange { _ in await gate.pass() }
        var uncovered = 0
        acts.uncover = { _ in uncovered += 1 }
        let place = CGPoint(x: 80, y: try frame("20").maxY - 24)
        try await TestFinger.tap(place, in: stage.window)
        try await stage.frames(5)
        XCTAssertEqual(stage.model?.state(of: "20").changes.count, 1)
        try await TestFinger.tap(place, in: stage.window)
        try await stage.frames(5)
        XCTAssertEqual(uncovered, 0)
        try await TestFinger.tap(CGPoint(x: 300, y: place.y), in: stage.window)
        XCTAssertEqual(uncovered, 1, "a tap beside it")
    }

    /// While the finger is down somebody takes back what it is on, or gives one that stands before it.
    func testAFingerSendsWhatItHasPressedOrNothing() async throws {
        let (thumb, party) = (R.reaction("👍", key: ":+1:"), R.reaction("🎉", key: ":tada:"))
        for (what, before, after, asked) in [
            ("nothing changes", [thumb, party], [thumb, party], ["react :+1: 20"]),
            ("it goes", [thumb, party], [party], []),
            ("one comes before it", [party], [thumb, party], ["react :tada: 20"]),
        ] {
            func row(_ stubs: [ReactionStub], _ revision: UInt64) -> MessageRow {
                R.row(R.plain("some words"), reactions: stubs).named("20", revision: revision, atMs: 20_000)
            }
            for attempt in 1...3 {
                try await openRoom([row(before, 7)])
                let place = CGPoint(x: 80, y: try frame("20").maxY - 24)
                let held = try await TestFinger.tap(place, in: stage.window) {
                    let next = Records.timeline(self.rows(0..<20) + [row(after, 8)], version: 9)
                    try self.room.publish(next)
                    // Not as long as a long press.
                    try await Task.sleep(for: .milliseconds(120))
                }
                try await stage.frames(20)
                let (drawn, sent) = (try reactionsDrawn("20"), room.calls.filter { $0.contains("react ") })
                try await stage.close()
                stage = nil
                // A slow Mac has made it one, which sends nothing.
                if held > .milliseconds(400), attempt < 3 {
                    print("\(what): held for \(held), once more")
                    continue
                }
                XCTAssertEqual(drawn, after.count, "\(what): not drawn")
                XCTAssertEqual(sent, asked, "\(what), held for \(held)")
                break
            }
        }
    }

    private func reactionsDrawn(_ id: String) throws -> Int {
        guard case .message(let row)? = stage.model?.view.item("m:\(id)") else { return 0 }
        return row.face(startsGroup: true).parts.reduce(0) {
            if case .reactions(let all) = $1 { $0 + all.chips.count } else { $0 }
        }
    }

    /// One's own goes, the row loses its line, and the message above comes under the second tap.
    func testADoubleTapReactsToNoOtherMessage() async throws {
        func row(_ id: String, _ stubs: [ReactionStub], _ revision: UInt64 = 7) -> MessageRow {
            R.row(R.plain("some words"), reactions: stubs)
                .named(id, revision: revision, atMs: Int64(id)! * 1000, followsPrevious: true)
        }
        let above = row("19", [R.reaction("👏", key: ":clap:")])
        let all = rows(0..<19)
        for up in [CGFloat(14), 22, 30] {
            try await open(
                Records.timeline(all + [above, row("20", [R.reaction("👍", mine: true, key: ":+1:")])]),
                clock: ManualClock().model)
            let room = room!
            let bare = row("20", [], 8)
            room.onChange { _ in try room.publish(Records.timeline(all + [above, bare], version: 9)) }
            let place = CGPoint(x: 80, y: try frame("20").maxY - up)
            try await TestFinger.tap(place, in: stage.window)
            try await waitUntil("its row is lower") { self.stage.model?.newest?.version == 9 }
            try await stage.frames(5)
            try await TestFinger.tap(place, in: stage.window)
            try await stage.frames(10)
            XCTAssertEqual(room.calls.filter { $0.contains("react ") }, ["unreact :+1: 20"], "\(up) up")
            try await stage.close()
            stage = nil
        }
    }

    func testOneWhoMayNotReactSeesWho() async throws {
        try await openRoom([reacted("20", more: 3)], canReact: false)
        try await TestFinger.tap(CGPoint(x: 80, y: try frame("20").maxY - 24), in: stage.window)
        XCTAssertNotNil(stage.model?.who)
        XCTAssertTrue(room.calls.allSatisfy { !$0.contains("react ") })
    }

    func testTheNumberOfTheOthersOpensWhoReacted() async throws {
        try await openRoom([reacted("20", more: 3)])
        try await TestFinger.tap(CGPoint(x: 80 + 56, y: try frame("20").maxY - 24), in: stage.window)
        XCTAssertNotNil(stage.model?.who)
    }

    // While it is on its way

    private func value(_ id: String) -> String? {
        Ear.element("row.\(id)", in: stage.window)?.object.accessibilityValue
    }

    /// Those that are drawn within the row.
    private func rings(_ id: String) throws -> Int {
        let cell = try XCTUnwrap(controller.cell("m:\(id)"), "it is not on screen")
        func all(_ view: UIView) -> [UIView] {
            view is UIActivityIndicatorView ? [view] : view.subviews.flatMap(all)
        }
        return all(cell).filter { ring in
            let frame = ring.convert(ring.bounds, to: cell)
            return frame.width > 5 && cell.bounds.insetBy(dx: -1, dy: -1).contains(frame)
        }.count
    }

    func testTheRingMovesNothingAndOnlyItsRowIsDrawnAnew() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            // One with a name over it, one without.
            for id in ["18", "19"] {
                try await open(Records.timeline(rows(0..<Int(id)! + 1)), size)
                let before = try stage.now().lines
                let version = try XCTUnwrap(stage.model).view.number
                let gate = Gate()
                defer { gate.open() }
                room.onChange { _ in await gate.pass() }
                var drawn: Set<String> = []
                RowView.heard = { drawn.insert($0) }
                defer { RowView.heard = nil }
                let state = try XCTUnwrap(stage.model).state(of: id)
                acts.choose(.pin, id, atMs: Int64(id)! * 1000)
                XCTAssertFalse(state.isSlow)
                XCTAssertEqual(value(id) ?? "", "", "at once there is no ring")
                try await waitUntil("the ring") { state.isSlow }
                try await stage.frames(10)
                XCTAssertEqual(value(id), stage.shown.texts.resolve(L10n.mobile_details_busy))
                XCTAssertEqual(try rings(id), 1, "\(id), \(size.rawValue)")
                XCTAssertEqual(try stage.now().lines, before)
                XCTAssertEqual(stage.model?.view.number, version)
                XCTAssertTrue(drawn.isSubset(of: [id]), "\(drawn.count) rows")
                gate.open()
                try await waitUntil("done") { !state.isSlow }
                try await stage.frames(10)
                XCTAssertEqual(value(id) ?? "", "")
                XCTAssertEqual(try rings(id), 0)
                XCTAssertEqual(try stage.now().lines, before)
                XCTAssertTrue(drawn.isSubset(of: [id]), "\(drawn.count) rows")
                try await stage.close()
                stage = nil
            }
        }
    }

    func testOnlyTheRowOfATappedReactionIsDrawnAnew() async throws {
        try await openRoom([reacted("20", 3), reacted("21", 3)])
        let gate = Gate()
        defer { gate.open() }
        room.onChange { _ in await gate.pass() }
        try await stage.frames(5)
        var drawn: Set<String> = []
        RowView.heard = { drawn.insert($0) }
        defer { RowView.heard = nil }
        try await TestFinger.tap(CGPoint(x: 80, y: try frame("20").maxY - 24), in: stage.window)
        try await stage.frames(10)
        XCTAssertEqual(drawn, ["20"])
    }

    // By ear

    func testDoneIsSaidOnce() async throws {
        try await openRoom([])
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        acts.choose(.pin, "19", atMs: 19_000)
        try await waitUntil("said") { !said.isEmpty }
        try await stage.frames(20)
        XCTAssertEqual(said, [L10n.room_timeline_act_pin])
        XCTAssertNil(stage.app.messages.current, "on screen it is seen")
        said = []
        room.onChange { _ in throw FfiError.Refused(refusal: .notAllowed) }
        acts.choose(.star, "19", atMs: 19_000)
        try await waitUntil("refused") { self.stage.app.messages.current != nil }
        try await stage.frames(20)
        XCTAssertEqual(said, [try XCTUnwrap(stage.app.messages.current).text])
    }

    func testTwoThatEndInOneTurnAreBothSaid() async throws {
        try await openRoom([])
        var told: [String] = []
        Say.told = { told.append($0) }
        defer { Say.told = nil }
        let changes = try XCTUnwrap(stage.app.accounts.first).changes
        for (message, change) in [("18", MessageChange.pin(true)), ("19", .star(true))] {
            changes.told(
                ChangeTold(chat: Chat(rid: RoomStage.rid), room: "", message: message, change: change, end: .done))
        }
        try await waitUntil("said") { !told.isEmpty }
        try await stage.frames(20)
        XCTAssertEqual(told, ["Pin, Star"])
    }
}
