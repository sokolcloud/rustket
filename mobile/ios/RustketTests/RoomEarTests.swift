import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What VoiceOver finds on a message with quotes and links, and what it hears of a way. No failure names a message.
final class RoomEarTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private static let link = "https://example.org/a"

    private func open(last: MessageRow) async throws -> Ear.Element {
        try await open(Records.timeline(rows(0..<30) + [last.named("30", atMs: 30_000)]))
        return try row()
    }

    private func row() throws -> Ear.Element { try XCTUnwrap(Ear.element("row.30", in: stage.window)) }

    func testADoubleTapFollowsNothing() async throws {
        let body = R.rich(R.block(.paragraph, R.span("a", link: Self.link)))
        let ear = try await open(last: R.row(body, attachments: [R.quote(author: "Sam", text: "one", id: "1")]))
        XCTAssertTrue(ear.activate(), "it becomes a finger's tap in the middle of the row")
        try await stage.frames(20)
        XCTAssertEqual(stage.account.links.count, 0)
        XCTAssertEqual(room.calls.count { $0.hasPrefix("quote ") }, 0)
        XCTAssertNil(try XCTUnwrap(stage.model).reading.target)
        // Nothing tells the person of a double tap that does nothing.
        XCTAssertFalse(ear.object.accessibilityTraits.contains(.button))
        XCTAssertEqual(ear.object.accessibilityTraits, .none)
        XCTAssertNil(ear.object.accessibilityHint)
        XCTAssertEqual(ear.own.count, 2, "the double tap is among the actions")
    }

    func testADoubleTapShowsWhatIsCovered() async throws {
        let spoiler = R.rich(R.block(.paragraph, R.span("secret", spoiler: true)))
        for row in [R.row(spoiler), R.row(R.plain("secret"), collapsed: .ignoredAuthor)] {
            let ear = try await open(last: row)
            XCTAssertEqual(ear.own.count, 1)
            XCTAssertFalse(ear.label.contains("secret"))
            XCTAssertFalse(ear.object.accessibilityTraits.contains(.button))
            XCTAssertTrue(ear.activate())
            try await waitUntil("the words") { (try? self.row().label.contains("secret")) ?? false }
            try await stage.close()
            stage = nil
        }
    }

    /// The words of an ignored person are in every link, quote, file and card too.
    func testAnIgnoredPersonsMessageOffersOnlyToBeShown() async throws {
        let body = R.rich(
            R.block(.paragraph, R.span("secret", link: Self.link), R.span(" "), R.span("secret", spoiler: true)))
        let within = [
            R.quote(author: "secret", text: "secret", id: "1"), R.image(name: "secret.png", caption: R.text("secret")),
            R.card(title: "secret", link: Self.link, text: "secret"),
        ]
        let ear = try await open(last: R.row(body, attachments: within, collapsed: .ignoredAuthor))
        XCTAssertEqual(ear.actions.map(\.name), ["Show message", "Bob: User info"])
        XCTAssertFalse(ear.label.contains("secret"))
        XCTAssertEqual(ear.object.accessibilityValue ?? "", "")
        try XCTUnwrap(ear.own.first).act()
        try await waitUntil("the words") { (try? self.row().label.contains("secret")) ?? false }
        // Its links, and what shows the spoiler.
        XCTAssertEqual(try row().own.count, 3)
    }

    func testEachWayHasAName() async throws {
        let quotes = [
            R.quote(author: "Sam", text: "one", id: "1", atMs: R.at),
            R.quote(author: "Sam", text: "two", id: "2", atMs: R.at + 3_600_000),
        ]
        let body = R.rich(R.block(.paragraph, R.span("Jump to message (Sam)", link: Self.link)))
        let names = try await open(last: R.row(body, attachments: quotes)).own.map(\.name)
        XCTAssertEqual(names.count, 3)
        XCTAssertEqual(Set(names).count, 3, "\(Set(names).count) names for three ways")
    }

    /// To the room, and then to its message, once that can be read: between them nothing is waited for.
    func testAWayWithTwoLegsIsSaidOnce() async throws {
        var said = 0
        Say.said = { if $0 == L10n.room_timeline_loading { said += 1 } }
        let ear = try await open(last: R.row(R.rich(R.block(.paragraph, R.span("a", link: Self.link)))))
        stage.account.onLink { _ in LinkTarget(target: .name(name: "guests"), messageId: "older") }
        let (door, page) = (Gate(), Gate())
        defer {
            door.open()
            page.open()
        }
        let closed = Records.timeline(
            rid: "outside", name: "guests", loaded: false, version: 1, send: .notJoined,
            join: JoinOffer(codeRequired: false))
        stage.account.onTarget { _ in
            await door.pass()
            return closed
        }
        func line() -> Bool { Ear.elements(stage.window).contains { $0.id == "way" } }
        try XCTUnwrap(ear.own.first).act()
        try await waitUntil("the word") { said == 1 }
        door.open()
        try await waitUntil("the other room") { self.stage.model?.unreadable != nil }
        let other = try XCTUnwrap(stage.account.opened.last)
        try await waitUntil("the end of the first leg") { !self.stage.app.isOnTheWay && !line() }
        let number = stage.app.wayNumber
        other.onReveal { _ in
            await page.pass()
            return .gone
        }
        try other.publish(Records.timeline(rows(0..<20), rid: "outside", name: "guests", version: 2, send: .notJoined))
        try await waitUntil("the second leg") { self.stage.app.isOnTheWay && line() }
        XCTAssertEqual(stage.app.wayNumber, number)
        // Longer than it waits before it says a word.
        try await Task.sleep(for: .milliseconds(1800))
        XCTAssertTrue(stage.app.isOnTheWay)
        XCTAssertEqual(said, 1, "said for each leg")
    }

    // The browser

    func testAnAnswerInTheBackgroundOpensNothing() async throws {
        let ear = try await open(last: R.row(R.rich(R.block(.paragraph, R.span("a", link: Self.link)))))
        let gate = Gate()
        stage.account.onLink { _ in
            await gate.pass()
            return nil
        }
        // The system opens nothing for an app in the background.
        stage.shown.opensLinks = false
        try XCTUnwrap(ear.own.first).act()
        try await waitUntil("the question") { self.stage.account.links.count == 1 }
        stage.app.scene(.background)
        stage.shown.phase = .background
        gate.open()
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(stage.shown.links.count, 0, "opened behind the person's back")
        XCTAssertNil(stage.app.messages.current)
    }

    func testALinkThatIsBeingOpenedIsNotOpenedAgain() async throws {
        let opener = LinkOpener()
        let links = try ["https://example.org/a", "https://example.org/b"].map { try XCTUnwrap(URL(string: $0)) }
        var answers: [(Bool) -> Void] = []
        var refused = 0
        func tap(_ number: Int) {
            opener.open(links[number], { answers.append($1) }, refused: { refused += 1 })
        }
        tap(0)
        tap(0)
        XCTAssertEqual(answers.count, 1)
        // Another one is.
        tap(1)
        XCTAssertEqual(answers.count, 2)
        answers[0](true)
        tap(0)
        XCTAssertEqual(answers.count, 3)
        XCTAssertEqual(refused, 0)
        answers[2](false)
        XCTAssertEqual(refused, 1)
        tap(0)
        XCTAssertEqual(answers.count, 4, "refused once, it is dead")
    }
}
