import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What a tap on a link or a quote of a row brings: the core is asked, and only then the browser, which is an opener
/// of the test. No failure names a link.
final class RoomLinksTests: RoomReadingTestCase {
    private typealias R = RowRecords

    /// The last row holds these links, whose words are "0", "1" and so on.
    private func open(links: [String]) async throws {
        let spans = links.enumerated().flatMap { [R.span("\($0)", link: $1), R.span(" ")] }
        let block = TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans)
        let row = R.row(.rich(text: RichText(blocks: [block]), textCut: false))
        try await open(unread(rows(0..<30) + [row.named("30", atMs: 30_000)]))
    }

    /// By its words: the system gives the actions in an order of its own.
    private func tap(_ number: Int) throws {
        let actions = try XCTUnwrap(Ear.element("row.30", in: stage.window)).actions
        try XCTUnwrap(actions.first { $0.name.contains("\(number)") }, "no such action").act()
    }

    private var opened: [String] { stage.shown.links.map(\.absoluteString) }

    private func targetIsThisRoom(_ message: String) {
        stage.account.onLink { _ in LinkTarget(target: .room(rid: RoomStage.rid), messageId: message) }
    }

    func testTheBrowserOpensOnlyWhatTheCoreDoesNotKnow() async throws {
        let links = ["https://example.org/a", "mailto:leo@example.org"]
        try await open(links: links)
        for (number, link) in links.enumerated() {
            let gate = Gate()
            stage.account.onLink { _ in
                await gate.pass()
                return nil
            }
            try tap(number)
            try await waitUntil("the question") { self.stage.account.links.count == number + 1 }
            try await stage.frames(20)
            XCTAssertEqual(opened.count, number, "opened before the answer")
            gate.open()
            try await waitUntil("the browser") { self.opened.count == number + 1 }
            XCTAssertTrue(opened.last == link && stage.account.links.last == link, "another address")
        }
        targetIsThisRoom("3")
        try tap(0)
        try await waitUntil("the message") { self.toldEver.contains("3") }
        try await stage.frames(20)
        XCTAssertEqual(opened.count, 2, "a message of the server went to the browser")
    }

    /// The core reads the address as the system writes it.
    func testWhatTheSystemChangesInAnAddress() async throws {
        try await open(links: ["https://чат.example/channel/кот?msg=a", "https://example.org/50%25?x=a%2Fb"])
        for number in 0...1 {
            try tap(number)
            try await waitUntil("the browser") { self.opened.count == number + 1 }
        }
        XCTAssertEqual(
            stage.account.links,
            ["https://xn--80a0bn.example/channel/%D0%BA%D0%BE%D1%82?msg=a", "https://example.org/50%25?x=a%2Fb"])
    }

    func testOfTwoTapsTheNewerCounts() async throws {
        try await open(links: ["https://example.org/a", "https://example.org/b"])
        let gate = Gate()
        stage.account.onLink { link in
            if link.hasSuffix("/a") { await gate.pass() }
            return nil
        }
        try tap(0)
        try await waitUntil("the first question") { self.stage.account.links.count == 1 }
        try tap(1)
        try await waitUntil("the browser") { self.opened.count == 1 }
        gate.open()
        try await stage.frames(30)
        XCTAssertTrue(opened == ["https://example.org/b"], "\(opened.count) links went out")
        // The same one twice at once.
        try tap(1)
        try tap(1)
        try await waitUntil("the browser again") { self.opened.count == 2 }
        try await stage.frames(30)
        XCTAssertEqual(opened.count, 2)
    }

    func testAPageThatIsGoneOpensNothing() async throws {
        for isBack in [true, false] {
            try await open(links: ["https://example.org/a"])
            let gate = Gate()
            stage.account.onLink { _ in
                await gate.pass()
                return nil
            }
            try tap(0)
            try await waitUntil("the question") { self.stage.account.links.count == 1 }
            let path = isBack ? nil : HomePath(server: "a", places: [.room(rid: "random")])
            stage.app.navigator.path = path
            gate.open()
            try await Task.sleep(for: .milliseconds(500))
            XCTAssertEqual(opened.count, 0, "back: \(isBack)")
            try await stage.close()
            stage = nil
        }
    }

    // Quotes

    private func open(quotes: [Attachment], body: MessageBody = R.plain("yes")) async throws {
        let row = R.row(body, attachments: quotes).named("30", atMs: 30_000)
        try await open(unread(rows(0..<30) + [row]))
    }

    func testAQuoteLeadsToItsMessage() async throws {
        try await open(quotes: [R.quote(id: "3"), R.quote(author: "Sam", id: nil)])
        let actions = try XCTUnwrap(Ear.element("row.30", in: stage.window)).actions
        XCTAssertEqual(actions.count, 1, "one without an id leads somewhere")
        XCTAssertFalse(toldEver.contains("3"), "it stands there already")
        try XCTUnwrap(actions.first).act()
        try await waitUntil("the message") { self.toldEver.contains("3") }
        XCTAssertEqual(room.count("quote 3"), 1)
        XCTAssertEqual(opened.count, 0)
        XCTAssertEqual(stage.account.links.count, 0)
        XCTAssertEqual(try XCTUnwrap(stage.model).reading.lit, "m:3")
    }

    private func words(_ word: String) -> RichText {
        let link = R.span(word, link: "https://example.org/\(word)")
        return RichText(blocks: [R.block(.paragraph, R.span("before "), link, R.span(" after"))])
    }

    /// Links in the words of a file and of a card within a quote, and the card's title.
    private var quoteWithLinks: [Attachment] {
        let card = AttachmentContent.card(
            title: "title", link: "https://example.org/title", author: nil, text: words("card"))
        return [
            R.quote(author: "Sam", text: "one", id: "3"), R.image(caption: words("file"), depth: 1),
            Attachment(depth: 1, content: card),
        ]
    }

    private static let linksInQuote = ["file", "title", "card"].map { "https://example.org/\($0)" }

    func testLinksInAFileAndACardWithinAQuoteAreActionsOfTheRow() async throws {
        try await open(quotes: quoteWithLinks)
        let actions = try XCTUnwrap(Ear.element("row.30", in: stage.window)).actions
        XCTAssertEqual(actions.count, 4)
        for (number, link) in Self.linksInQuote.enumerated() {
            let word = try XCTUnwrap(link.split(separator: "/").last)
            try XCTUnwrap(actions.first { $0.name.hasPrefix("Link: \(word)") }, "no action").act()
            try await waitUntil("the browser") { self.opened.count == number + 1 }
        }
        XCTAssertTrue(opened == Self.linksInQuote && stage.account.links == Self.linksInQuote, "other addresses")
        XCTAssertEqual(room.calls.count { $0.hasPrefix("quote ") }, 0)
    }

    /// The drawn quote, without the row's own element. That a finger on a link in a quote opens the link and not the
    /// quote, only a walk can see, and does for the quote's own words.
    func testLinksInAFileAndACardWithinAQuoteAreDrawnAsLinks() async throws {
        stage = try await RoomStage()
        let value = RowValue(R.row(attachments: quoteWithLinks), in: TimelineDrawing.made().context())
        let face = value.face(startsGroup: true, showsSpoilers: false)
        let view = RowView(row: value, face: face, startsGroup: true, acts: TimelineActs())
        stage.window.rootViewController = UIHostingController(rootView: view.drawn.padding(.top, 100))
        try await stage.pause()
        let first = UIAccessibilityCustomRotorSearchPredicate()
        first.searchDirection = .next
        let links = Ear.elements(stage.window).flatMap { text in
            let rotors = (text.object.accessibilityCustomRotors ?? []).filter { $0.systemRotorType == .link }
            return rotors.compactMap { $0.itemSearchBlock(first)?.targetElement as? NSObject }
        }
        XCTAssertEqual(links.map(\.accessibilityLabel), ["file", "title", "card"])
        XCTAssertTrue(links.allSatisfy { $0.accessibilityTraits.contains(.link) && !$0.accessibilityFrame.isEmpty })
    }

    /// The drawn quote alone. That a touch on it leads there, only a walk can see.
    func testASmallQuoteIsLargeEnoughForAFinger() async throws {
        stage = try await RoomStage()
        func largest(_ id: String?) async throws -> CGRect {
            let row = R.row(attachments: [R.quote(author: "", text: "a", id: id, atMs: nil)])
            let value = RowValue(row, in: TimelineDrawing.made().context())
            let face = value.face(startsGroup: true, showsSpoilers: false)
            // Without the row's own element, which hides what is in it.
            let view = RowView(row: value, face: face, startsGroup: true, acts: TimelineActs())
            stage.window.rootViewController = UIHostingController(rootView: view.drawn.padding(.top, 100))
            try await stage.pause()
            return try XCTUnwrap(Ear.elements(stage.window).last).object.accessibilityFrame
        }
        let frame = try await largest("1")
        XCTAssertGreaterThanOrEqual(frame.height, 43.9)
        XCTAssertGreaterThanOrEqual(frame.width, 43.9)
        let other = try await largest(nil)
        XCTAssertLessThan(other.height, 43.9, "one that leads nowhere needs no room")
    }
}
