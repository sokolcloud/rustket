import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The sheets and the question over the real page of a room. No failure names a message.
final class RoomOverTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private var copies: [(words: String, staysHere: Bool)] = []

    override func setUp() async throws {
        try await super.setUp()
        Clipboard.heard = { [unowned self] in copies.append(($0, $1)) }
    }

    override func tearDown() async throws {
        Clipboard.heard = nil
        try await super.tearDown()
    }

    private var acts: TimelineActs { controller.drawing.acts }
    private var over: [UIViewController] { stage.window.rootViewController?.presentedOver ?? [] }
    private var alert: UIAlertController? { over.lazy.compactMap { $0 as? UIAlertController }.first }

    private func openRoom() async throws {
        let last = R.row(R.plain("words"), reactions: [R.reaction("👍", key: ":+1:")])
        try await open(Records.timeline(rows(0..<29) + [last.named("29", atMs: 29_000)]))
        room.onActions { _ in [.react, .quote, .reactions, .copyLink, .pin, .markUnread, .delete] }
        room.onWho { _ in WhoReacted(reactions: [Self.users("👍", 40)], moreReactions: 0) }
    }

    nonisolated private static func users(_ emoji: String, _ count: Int, mine: Bool = false) -> ReactionUsers {
        ReactionUsers(
            key: ":\(emoji):", emoji: emoji, imageUrl: nil, count: UInt32(count), mine: mine,
            users: (0..<count).map { Reactor(username: "user\($0)", name: "Person \($0)", avatarUrl: "") }, moreUsers: 0
        )
    }

    private func isThere(_ id: String) -> Bool {
        over.contains {
            $0.viewIfLoaded?.accessibilityIdentifier == id && $0.view.window != nil && !$0.isBeingPresented
                && !$0.isBeingDismissed
        }
    }

    private func element(_ id: String) -> Ear.Element? {
        over.last.flatMap { Ear.element(id, in: $0.view) }
    }

    private func press(_ id: String, line: UInt = #line) async throws {
        try await waitUntil(id, line: line) {
            if self.element(id) != nil { return true }
            // The list makes only the rows that are on screen.
            if let list = self.over.last.flatMap({ Self.scroll($0.view) }) {
                list.contentOffset.y = max(0, list.contentSize.height - list.bounds.height)
            }
            return false
        }
        element(id)?.activate()
    }

    private func nothing(_ what: String, line: UInt = #line) async throws {
        try await waitUntil("\(what): nothing lies over it", line: line) { self.over.isEmpty }
    }

    private var kinds: [(String, () -> Void, () -> Bool)] {
        [
            ("the menu", { self.acts.more("29", 29_000, nil) }, { self.isThere("sheet.menu") }),
            ("the picker", { self.acts.pick("29", 29_000) }, { self.isThere("sheet.picker") }),
            ("who reacted", { self.acts.showWho("29") }, { self.isThere("sheet.reacted") }),
            (
                "the question", { self.acts.choose(.delete, "29", atMs: 29_000) },
                { self.alert.map { $0.view.window != nil && !$0.isBeingPresented } ?? false }
            ),
        ]
    }

    func testTheListIsCoveredUnderEachAndReadAgainAfterIt() async throws {
        try await openRoom()
        for (what, show, isThere) in kinds {
            try await waitUntil("\(what): read before") { self.room.calls.last != "hidden" }
            show()
            try await waitUntil(what) { isThere() }
            try await waitUntil("\(what): covered") { self.asked.last == "hidden" }
            // Longer than the page waits between two looks at itself.
            try await Task.sleep(for: .milliseconds(1200))
            XCTAssertEqual(asked.last, "hidden", "\(what): read under it")
            var heard: [UIView] = []
            Say.heard = { heard.append($0) }
            stage.model?.closeOver()
            try await nothing(what)
            try await waitUntil("\(what): the ear is back at the row") {
                heard.last.map { $0 === self.controller.cell("m:29") } ?? false
            }
            try await waitUntil("\(what): read again") { self.room.calls.last?.hasPrefix("shown") ?? false }
        }
    }

    func testEachGoesWithItsMessage() async throws {
        for index in 0..<4 {
            try await openRoom()
            let (what, show, isThere) = kinds[index]
            show()
            try await waitUntil(what) { isThere() }
            try await stage.publish(Records.timeline(rows(0..<29), version: 9), in: room)
            try await nothing(what)
            XCTAssertNotNil(stage.controller, "the room has gone too")
            try await stage.close()
            stage = nil
        }
    }

    func testEachGoesWithItsRoomAndForAWarning() async throws {
        let ends: [(String, () throws -> Void)] = [
            ("the room is gone", { try self.room.end(.gone) }),
            ("left", { self.stage.app.setPath([], for: "a") }),
        ]
        for (reason, end) in ends {
            for index in 0..<4 {
                try await openRoom()
                let (what, show, isThere) = kinds[index]
                show()
                try await waitUntil(what) { isThere() }
                try end()
                try await nothing("\(what), \(reason)")
                try await stage.close()
                stage = nil
            }
        }
    }

    /// Its yes comes under the finger that has just chosen "Delete".
    func testTheYesToDeleteWaitsAndIsTakenOnce() async throws {
        try await openRoom()
        acts.choose(.delete, "29", atMs: 29_000)
        try await waitUntil("the question") { self.alert?.view.window != nil }
        let start = ContinuousClock.now
        let yes = try XCTUnwrap(alert?.actions.last)
        XCTAssertEqual(alert?.actions.map(\.title), ["Cancel", "Delete"])
        XCTAssertEqual(yes.style, .destructive)
        XCTAssertFalse(yes.isEnabled)
        try await waitUntil("it works") { yes.isEnabled }
        XCTAssertGreaterThanOrEqual(ContinuousClock.now - start, .milliseconds(750))
        let number = try XCTUnwrap(stage.model?.over?.number)
        stage.model?.confirmDelete(number)
        stage.model?.confirmDelete(number)
        try await waitUntil("deleted") { self.room.calls.contains { $0.hasPrefix("delete") } }
        try await nothing("the question")
        XCTAssertEqual(room.calls.count { $0.hasPrefix("delete") }, 1)
    }

    // The sheet of the menu

    func testTheMoreOfTheRowOpensTheMenuAndAnEntryClosesItFirst() async throws {
        try await openRoom()
        let more = try XCTUnwrap(
            Ear.element("row.29", in: stage.window)?.actions.first { $0.name == "More" }, "the row has no such action")
        more.act()
        try await waitUntil("the sheet") { self.isThere("sheet.menu") }
        try await waitUntil("answered") { self.element("quick.0") != nil }
        for id in ["quick.0", "quick.more", "menu.quote", "menu.reactions", "menu.copyText"] {
            let element = try XCTUnwrap(element(id), id).object
            XCTAssertGreaterThanOrEqual(element.accessibilityFrame.height, 43.5, id)
            XCTAssertGreaterThanOrEqual(element.accessibilityFrame.width, 43.5, id)
        }
        try await press("menu.pin")
        XCTAssertEqual(stage.model?.state(of: "29").changes.count, 0, "before the sheet has gone")
        try await waitUntil("pinned") { self.room.calls.contains { $0.hasPrefix("pin") } }
        try await nothing("an entry")
    }

    func testTheSheetGrowsDownwards() async throws {
        try await openRoom()
        let gate = Gate()
        defer { gate.open() }
        room.onActions { _ in
            await gate.pass()
            return [.react, .quote, .pin]
        }
        acts.more("29", 29_000, nil)
        try await waitUntil("the sheet") { self.isThere("sheet.menu") && self.element("menu.selectText") != nil }
        try await stage.frames(10)
        let ids = ["menu.quote", "menu.copyText", "menu.selectText"]
        let before = ids.map { element($0)?.object.accessibilityFrame }
        gate.open()
        try await waitUntil("the rest") { self.element("menu.pin") != nil || self.element("quick.0") != nil }
        try await stage.frames(20)
        XCTAssertEqual(ids.map { element($0)?.object.accessibilityFrame }, before)
        let first = try XCTUnwrap(element("quick.0")).object.accessibilityFrame
        XCTAssertGreaterThan(first.minY, try XCTUnwrap(before[2]).maxY)
    }

    func testFromTheMenuToTheNextSheetAndTheQuestion() async throws {
        try await openRoom()
        for (entry, isThere) in [
            ("menu.reactions", { self.isThere("sheet.reacted") }), ("quick.more", { self.isThere("sheet.picker") }),
            ("menu.selectText", { self.stage.model?.selecting != nil && self.over.count == 1 }),
            ("menu.delete", { self.alert != nil }),
        ] as [(String, () -> Bool)] {
            acts.more("29", 29_000, nil)
            try await waitUntil("the sheet") { self.isThere("sheet.menu") }
            try await press(entry)
            try await waitUntil(entry) { isThere() }
            XCTAssertEqual(over.count, 1)
            stage.model?.closeOver()
            try await nothing(entry)
        }
    }

    private static func scroll(_ view: UIView) -> UIScrollView? {
        (view as? UIScrollView) ?? view.subviews.lazy.compactMap(scroll).first
    }

    // The picker

    func testOneTapInThePickerReactsAndCloses() async throws {
        try await openRoom()
        acts.pick("29", 29_000)
        try await waitUntil("the picker") { self.isThere("sheet.picker") && self.element("emoji.0.3") != nil }
        let one = try XCTUnwrap(element("emoji.0.3")).object
        XCTAssertGreaterThanOrEqual(min(one.accessibilityFrame.width, one.accessibilityFrame.height), 43.9)
        let headings = Ear.elements(try XCTUnwrap(over.last).view).filter {
            $0.object.accessibilityTraits.contains(.header)
        }
        XCTAssertGreaterThan(headings.count, 0)
        element("emoji.0.3")?.activate()
        element("emoji.0.4")?.activate()
        try await nothing("the picker")
        try await waitUntil("reacted") { self.room.calls.contains { $0.contains("react ") } }
        XCTAssertEqual(room.calls.count { $0.contains("react ") }, 1)
    }

    // Who reacted

    func testWhoReactedWaitsFailsAndComes() async throws {
        try await openRoom()
        room.onWho { _ in throw FfiError.NotConnected }
        acts.showWho("29")
        try await press("reacted.retry")
        room.onWho { _ in WhoReacted(reactions: [Self.users("👍", 3)], moreReactions: 0) }
        try await waitUntil("asked twice") { self.room.count("who 29") == 2 }
        if element("reacted.0") == nil {
            try await waitUntil("there or refused again") {
                self.element("reacted.0") != nil || self.element("reacted.retry") != nil
            }
            if element("reacted.0") == nil { try await press("reacted.retry") }
        }
        try await waitUntil("there") { self.element("reacted.0") != nil }
        let head = try XCTUnwrap(element("reacted.0"))
        XCTAssertTrue(head.object.accessibilityTraits.contains([.header, .button]))
        try await waitUntil("all of it") { self.isThere("sheet.reacted") }
        head.activate()
        try await waitUntil("reacted") { self.room.calls.contains { $0.contains("react ") } }
        try await stage.frames(30)
        XCTAssertTrue(isThere("sheet.reacted"), "it closes")
    }

    func testAHeadIsNoButtonWhereNobodyCanReact() async throws {
        try await openRoom()
        try room.publish(Records.changed(room.snapshot(), header: Records.header(canReact: false)))
        try await waitUntil("taken") { self.stage.model?.canReact == false }
        acts.showWho("29")
        try await waitUntil("there") { self.element("reacted.0") != nil }
        let traits = try XCTUnwrap(element("reacted.0")).object.accessibilityTraits
        XCTAssertTrue(traits.contains(.header))
        XCTAssertFalse(traits.contains(.button))
    }

    func testANewAnswerMovesNothing() async throws {
        try await openRoom()
        acts.showWho("29")
        try await waitUntil("there") { self.element("reacted.0") != nil }
        try await waitUntil("its list") { self.over.last.flatMap { Self.scroll($0.view) } != nil }
        let list = try XCTUnwrap(over.last.flatMap { Self.scroll($0.view) })
        list.contentOffset.y = 600
        try await stage.frames(20)
        func places() -> [String: CGFloat] {
            Dictionary(
                Ear.elements(over[0].view).filter { $0.label.hasPrefix("Person") }.map {
                    ($0.label, $0.object.accessibilityFrame.minY)
                }, uniquingKeysWith: { one, _ in one })
        }
        let before = places()
        let height = list.contentSize.height
        XCTAssertGreaterThan(before.count, 2)
        // Another reaction comes above it.
        room.onWho { _ in WhoReacted(reactions: [Self.users("🎉", 3), Self.users("👍", 40)], moreReactions: 0) }
        let row = Records.message("29", at: 29_000, revision: 7, body: R.plain("words"))
        try await stage.publish(Records.timeline(rows(0..<29) + [row], version: 9), in: room)
        try await waitUntil("asked anew") { self.room.count("who 29") == 2 }
        try await waitUntil("the new ones") {
            guard case .ready(let groups, _)? = self.stage.model?.who?.phase else { return false }
            return groups.count == 2
        }
        try await stage.frames(30)
        XCTAssertNotEqual(list.contentSize.height, height, "nothing has come")
        let after = places()
        let same = before.filter { name, y in after[name].map { abs($0 - y) < 1.5 } ?? false }
        XCTAssertGreaterThanOrEqual(same.count, before.count - 1, "\(before.count - same.count) people moved")
    }

    // The link and "Mark unread"

    func testCopyLink() async throws {
        try await openRoom()
        room.onLink { _ in "https://a.example/channel/general?msg=29" }
        acts.choose(.copyLink, "29", atMs: 29_000)
        try await waitUntil("copied") { self.copies.count == 1 }
        XCTAssertTrue(copies.first?.words == "https://a.example/channel/general?msg=29")
        XCTAssertEqual(copies.first?.staysHere, false)
        XCTAssertEqual(stage.app.messages.current?.text, L10n.room_timeline_link_copied)
    }

    func testMarkUnreadLeavesThePageAfterTheCall() async throws {
        try await openRoom()
        let gate = Gate()
        defer { gate.open() }
        room.onChange { _ in await gate.pass() }
        let model = try XCTUnwrap(stage.model)
        acts.choose(.markUnread, "29", atMs: 29_000)
        XCTAssertTrue(stage.app.places.isEmpty, "it waits for the answer")
        XCTAssertTrue(model.state(of: "29").isUnderWay(.markUnread))
        try await waitUntil("asked") { self.room.calls.contains { $0.contains("nread") } }
        try await waitUntil("the page is gone") { self.stage.page == nil }
    }

    func testAPageOfThisKindPrintsNothing() async throws {
        try await openRoom()
        acts.pick("29", 29_000)
        try await waitUntil("the picker") { self.isThere("sheet.picker") }
        var text = "\(over)"
        dump(over, to: &text)
        dump(stage.model?.over, to: &text)
        XCTAssertFalse(text.contains("words"))
        XCTAssertFalse(text.contains("\"29\""))
    }
}
