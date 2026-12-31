import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The ways to the card of a person, by the finger and by ear.
final class PersonWaysTests: PersonPageTestCase {
    /// Which points of a column of the window ask for somebody.
    private func column(_ x: CGFloat, _ area: ClosedRange<CGFloat>) async throws -> [CGFloat] {
        var (hits, isHit): ([CGFloat], Bool) = ([], false)
        acts.person = { ask, _ in if case .author = ask { isHit = true } }
        for y in stride(from: area.lowerBound + 0.5, to: area.upperBound, by: 1) {
            isHit = false
            try await TestFinger.tap(CGPoint(x: x, y: y), in: stage.window)
            if isHit { hits.append(y) }
        }
        return hits
    }

    private func frame(_ id: String) throws -> CGRect {
        let cell = try XCTUnwrap(controller.cell("m:\(id)"), "it is not on screen")
        return cell.convert(cell.bounds, to: nil)
    }

    func testPictureAndNameAreAsHighAsAFinger() async throws {
        let last = R.row(R.rich(R.block(.paragraph, R.span("words that go on for a while, in more than one line"))))
        try await openRoom(last: last.named("29", atMs: 29_000))
        let row = try frame("29")
        for (what, x) in [("the picture", CGFloat(30)), ("the name", 75)] {
            let hits = try await column(x, row.minY - 6...min(row.maxY, row.minY + 70))
            XCTAssertGreaterThanOrEqual(hits.count, 43, what)
            XCTAssertLessThanOrEqual(hits.count, 46, what)
            let first = try XCTUnwrap(hits.first)
            XCTAssertGreaterThanOrEqual(first, row.minY, "\(what): it reaches into another row")
            XCTAssertLessThan(first, row.minY + 8, "\(what): it begins too low")
        }
        // Beside both.
        let beside = try await column(300, row.minY...row.minY + 50)
        XCTAssertTrue(beside.isEmpty, "a tap beside the name")
    }

    /// At a larger text size the picture stands beside the name alone, and its place there is not kept.
    func testNothingIsLeftOfALargerTextSize() async throws {
        let last = R.row(R.rich(R.block(.paragraph, R.span("words that go on for a while, in more than one line"))))
        try await openRoom(last: last.named("29", atMs: 29_000))
        let small = try frame("29").height
        stage.window.traitOverrides.preferredContentSizeCategory = .accessibilityExtraExtraExtraLarge
        try await waitUntil("the row grows") { (try? self.frame("29").height).map { $0 > small + 20 } ?? false }
        stage.window.traitOverrides.preferredContentSizeCategory = .large
        try await waitUntil("the row shrinks") { (try? self.frame("29").height).map { abs($0 - small) < 1 } ?? false }
        let row = try frame("29")
        let hits = try await column(75, row.minY...row.maxY)
        XCTAssertGreaterThanOrEqual(hits.count, 43)
        XCTAssertLessThanOrEqual(hits.count, 46)
    }

    func testAMessageWithoutAHeadAsksForNobody() async throws {
        try await openRoom()
        let row = try frame("29")
        let head = try frame("28")
        XCTAssertGreaterThan(row.minY, head.minY)
        let hits = try await column(30, row.minY...row.maxY)
        XCTAssertTrue(hits.isEmpty)
    }

    func testTheFingerOpensTheCardOfTheAuthor() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await openRoom(size, last: R.row(R.plain("w")).named("29", atMs: 29_000))
            server.shows(Self.everything())
            let row = try frame("29")
            try await TestFinger.tap(CGPoint(x: 30, y: row.minY + 28), in: stage.window)
            try await waitUntil("the card") { self.isThere("card.sheet") }
            XCTAssertTrue(server.calls == [.card(.id(userId: "u-bob"), RoomStage.rid)])
            try await stage.close()
            stage = nil
        }
    }

    func testAMentionOpensTheCardAndALinkBesideItsOwn() async throws {
        let body = R.rich(
            R.block(.paragraph, R.span("@leo", mention: MentionRef(kind: .user, target: "leo"))),
            R.block(.paragraph, R.span("a link", link: "https://example.org/a")))
        try await openRoom(last: R.row(body).named("29", atMs: 29_000))
        let row = try frame("29")
        var links = 0
        acts.open = { _ in links += 1 }
        // From below: the link, then the name, then what is above it.
        try await TestFinger.tap(CGPoint(x: 80, y: row.maxY - 14), in: stage.window)
        XCTAssertEqual(links, 1)
        XCTAssertTrue(server.calls.isEmpty)
        server.shows(Self.everything())
        try await TestFinger.tap(CGPoint(x: 80, y: row.maxY - 14 - 24), in: stage.window)
        try await waitUntil("the card") { self.isThere("card.sheet") }
        XCTAssertTrue(server.calls == [.card(.username(username: "leo"), RoomStage.rid)])
        XCTAssertEqual(links, 1, "a link of the app's own has gone out")
    }

    /// The finger's area of the name reaches over the first words.
    func testALinkUnderTheNameStaysALink() async throws {
        let body = R.rich(R.block(.paragraph, R.span("a link of words", link: "https://example.org/a")))
        try await openRoom(last: R.row(body).named("29", atMs: 29_000))
        var (links, asks) = (0, 0)
        acts.open = { _ in links += 1 }
        acts.person = { _, _ in asks += 1 }
        let row = try frame("29")
        try await TestFinger.tap(CGPoint(x: 80, y: row.maxY - 14), in: stage.window)
        XCTAssertEqual([links, asks], [1, 0])
    }

    /// The row's own tap must not take what opens what is covered, nor give it away.
    func testACoveredTextIsUncoveredBesideTheName() async throws {
        let body = R.rich(R.block(.paragraph, R.span("some words that are covered", spoiler: true)))
        try await openRoom(last: R.row(body).named("29", atMs: 29_000))
        var (uncovered, asks) = (0, 0)
        acts.uncover = { _ in uncovered += 1 }
        acts.person = { _, _ in asks += 1 }
        let row = try frame("29")
        try await TestFinger.tap(CGPoint(x: 300, y: row.maxY - 8), in: stage.window)
        XCTAssertEqual([uncovered, asks], [1, 0])
        for (index, x) in [CGFloat(30), 75].enumerated() {
            try await TestFinger.tap(CGPoint(x: x, y: row.minY + 28), in: stage.window)
            XCTAssertEqual([uncovered, asks], [1, index + 1], "at \(x)")
        }
    }

    /// The author's gesture lies under the whole row: what has buttons of its own keeps every tap on them, also where
    /// they reach over what is drawn, and nothing below the name asks for the author.
    func testTheWholeRowKeepsItsButtons() async throws {
        let chips = (0..<8).map { R.reaction(["👍", "🎉", "❤️", "😀"][$0 % 4], key: ":e\($0):") }
        let failed = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))
        let covered = R.rich(R.block(.paragraph, R.span("some words that are covered", spoiler: true)))
        for (what, row) in [
            ("a thread", R.row(R.plain("w"), thread: Records.summary(3), reactions: chips)),
            ("covered", R.row(covered, thread: Records.summary(3), reactions: chips)),
            ("not sent", R.row(R.plain("w"), reactions: chips, delivery: failed)),
        ] {
            try await openRoom(last: row.named("29", atMs: 29_000))
            var hits: [String] = []
            acts.person = { _, _ in hits.append("author") }
            acts.chip = { chip, _ in hits.append("chip") }
            acts.openThread = { _, _ in hits.append("thread") }
            acts.uncover = { _ in hits.append("uncover") }
            acts.retry = { _ in hits.append("retry") }
            acts.discard = { _ in hits.append("discard") }
            let frame = try frame("29")
            var found: [String] = []
            for y in stride(from: frame.minY + 1, to: frame.maxY, by: 2) {
                hits = []
                try await TestFinger.tap(CGPoint(x: 80, y: y), in: stage.window)
                XCTAssertLessThanOrEqual(hits.count, 1, "\(what): one tap does two things")
                if let hit = hits.first { found.append(hit) }
            }
            let order = found.reduce(into: [String]()) { if $0.last != $1 { $0.append($1) } }
            switch what {
            case "a thread": XCTAssertEqual(order, ["author", "chip", "thread"])
            case "covered": XCTAssertEqual(order.filter { $0 != "uncover" }, ["author", "chip", "thread"])
            default: XCTAssertEqual(order, ["author", "chip", "retry"])
            }
            XCTAssertGreaterThanOrEqual(found.count { $0 == "chip" }, 42, "\(what): two lines of 44 points")
            XCTAssertLessThanOrEqual(found.count { $0 == "author" }, 23, what)
            try await stage.close()
            stage = nil
        }
    }

    func testTheMenuIsStillThereOnPictureAndName() async throws {
        try await openRoom(last: R.row(R.plain("w")).named("29", atMs: 29_000))
        let cell = try XCTUnwrap(controller.cell("m:29"))
        for x in [CGFloat(30), 75] {
            XCTAssertNotNil(try MadeMenu(controller, at: CGPoint(x: x, y: cell.frame.minY + 28)))
        }
    }

    func testTheRowsActionOpensItByEar() async throws {
        try await openRoom(last: R.row(R.plain("w")).named("29", atMs: 29_000))
        server.shows(Self.everything())
        let row = try XCTUnwrap(Ear.element("row.29", in: stage.window))
        try XCTUnwrap(row.card).act()
        try await waitUntil("the card") { self.isThere("card.sheet") }
        XCTAssertTrue(server.calls == [.card(.id(userId: "u-bob"), RoomStage.rid)])
    }

    func testAMentionOpensItsCardByEar() async throws {
        let body = R.rich(R.block(.paragraph, R.span("@leo", mention: MentionRef(kind: .user, target: "leo"))))
        try await openRoom(last: R.row(body).named("29", atMs: 29_000))
        server.shows(Self.everything())
        let row = try XCTUnwrap(Ear.element("row.29", in: stage.window))
        let action = try XCTUnwrap(row.actions.first { $0.name.hasPrefix("@leo") })
        XCTAssertNotEqual(row.card?.name, action.name, "the author's own is another one")
        action.act()
        try await waitUntil("the card") { self.isThere("card.sheet") }
        XCTAssertTrue(server.calls == [.card(.username(username: "leo"), RoomStage.rid)])
    }

    private func title() throws -> Ear.Element { try XCTUnwrap(Ear.element("room.title", in: stage.window)) }

    func testTheTitleIsAButtonOnlyInADirectMessage() async throws {
        try await openRoom()
        XCTAssertFalse(try title().object.accessibilityTraits.contains(.button))
        XCTAssertFalse(try title().activate(), "it offers an action that does nothing")
        try await TestFinger.tap(try title().object.accessibilityFrame.middle, in: stage.window)
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertTrue(server.calls.isEmpty && over.isEmpty)
        try await stage.close()

        // On iOS 26 `TestFinger` reaches no button of a bar, not even a plain one: there a walk has to.
        let fingerReaches = if #available(iOS 27, *) { true } else { false }
        for byFinger in fingerReaches ? [true, false] : [false] {
            stage = try await RoomStage(
                rooms: [Records.row(RoomStage.rid, name: "Bob", roomName: "bob", kind: .direct)])
            room = try await stage.open(Records.timeline(rows(0..<20), kind: .direct))
            server.shows(Self.everything())
            try await rest()
            let title = try title()
            XCTAssertTrue(title.object.accessibilityTraits.contains([.button, .header]))
            XCTAssertGreaterThanOrEqual(title.object.accessibilityFrame.height, 43.5)
            if byFinger {
                try await TestFinger.tap(title.object.accessibilityFrame.middle, in: stage.window)
            } else {
                title.activate()
            }
            try await waitUntil("the card, by the finger: \(byFinger)") { self.isThere("card.sheet") }
            XCTAssertTrue(server.calls == [.card(.username(username: "bob"), RoomStage.rid)])
            try await stage.close()
            stage = nil
        }
    }

    /// The card comes once "who reacted" has left the screen.
    func testWhoReactedLeadsToTheCard() async throws {
        let last = R.row(R.plain("words"), reactions: [R.reaction("👍", key: ":+1:")])
        try await openRoom(last: last.named("29", atMs: 29_000))
        room.onWho { _ in
            WhoReacted(
                reactions: [
                    ReactionUsers(
                        key: ":+1:", emoji: "👍", imageUrl: nil, count: 2, mine: false,
                        users: [
                            Reactor(username: "leo", name: "Leo", avatarUrl: ""),
                            Reactor(username: "", name: "Nobody", avatarUrl: ""),
                        ], moreUsers: 0)
                ], moreReactions: 0)
        }
        server.shows(Self.everything())
        var heard: [UIView] = []
        Say.heard = { heard.append($0) }
        acts.showWho("29")
        try await waitUntil("who") { self.isThere("sheet.reacted") }
        let who = try XCTUnwrap(sheet)
        func row(_ name: String) -> Ear.Element? { Ear.elements(who.view).first { $0.label.contains(name) } }
        try await waitUntil("the people") { row("Leo") != nil }
        XCTAssertFalse(try XCTUnwrap(row("Nobody")).object.accessibilityTraits.contains(.button), "nobody's card")
        try XCTUnwrap(row("Leo")).activate()
        try await waitUntil("the card") { self.isThere("card.sheet") }
        XCTAssertNil(who.presentingViewController)
        XCTAssertTrue(heard.isEmpty, "the ear was sent to the row under the card")
        XCTAssertTrue(server.calls == [.card(.username(username: "leo"), RoomStage.rid)])
    }
}

extension CGRect {
    var middle: CGPoint { CGPoint(x: midX, y: midY) }
}
