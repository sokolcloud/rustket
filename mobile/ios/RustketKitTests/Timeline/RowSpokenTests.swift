import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

final class RowSpokenTests: XCTestCase {
    private func spoken(_ row: MessageRow, spoilers: Bool = false) -> RowSpoken {
        RowValue(row, in: R.context()).face(startsGroup: true, showsSpoilers: spoilers).spoken
    }

    func testWhoAndWhenStandFirstWithAndWithoutAHeader() {
        let value = RowValue(R.row(edited: true, delivery: .sending), in: R.context())
        for starts in [true, false] {
            XCTAssertEqual(value.face(startsGroup: starts).spoken.label, "Bob, 10:30, (edited), Sending…\nhello")
        }
        XCTAssertEqual(spoken(R.row(author: R.author(" ", username: nil))).label, "10:30\nhello")
    }

    func testAllThatIsDrawnIsHeardInItsOrder() {
        let row = R.row(
            R.rich(R.block(.paragraph, R.span("look")), cut: true),
            thread: ThreadSummary(
                replies: 3, lastReplyMs: R.at, participants: [], following: .following,
                unread: ThreadMark(variant: .mention, filled: true)),
            inThread: "the plan", attachments: [R.image(caption: R.text("a cat"))], moreAttachments: 2,
            partHidden: true, reactions: [R.reaction("👍", count: 2, mine: true), R.reaction(":x:")], moreReactions: 5,
            delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)), encrypted: .decryptedPlaintextEdited)
        let label = spoken(row).label.split(separator: "\n").map(String.init)
        XCTAssertEqual(
            Array(label.dropLast()),
            [
                "Bob, 10:30, Encrypted message", "Replied in a thread: the plan", "look",
                "This message is too long: only its beginning is shown.",
                "This message also contains unencrypted content", "Image, cat.png, 121 KB", "a cat",
                "2 more attachments are not shown.", "Part of this message is too large to show.",
                "👍: 2, including you, :x:: 1, +5", "3 replies, Last reply 10:30, Mentions you",
            ])
        XCTAssertTrue(label.last?.hasPrefix("Message not sent, ") ?? false)
    }

    func testBlocksSayWhatTheirSignsShow() {
        let row = R.row(
            R.rich(
                R.block(.listItem(ordered: true, number: 3, level: 0), R.span("third")),
                R.block(.listItem(ordered: false, number: nil, level: 0), R.span("bullet")),
                R.block(.task(done: true), R.span("milk")), R.block(.rule), R.block(.paragraph),
                R.block(.code(language: "rust"), R.span("x")), R.block(.paragraph, quote: 1, R.span("one")),
                R.block(.paragraph, quote: 1, R.span("two")), R.block(.paragraph, R.span("mine"))))
        XCTAssertEqual(
            spoken(row).label, "Bob, 10:30\n3. third\nbullet\nDone, milk\nrust, x\nQuote, one\ntwo\nmine")
    }

    func testAttachmentsSayWhatTheyAre() {
        func label(_ attachments: Attachment...) -> String {
            String(spoken(R.row(R.plain(""), attachments: attachments)).label.dropFirst("Bob, 10:30\n".count))
        }
        XCTAssertEqual(label(R.image(name: nil, size: nil)), "Image")
        XCTAssertEqual(label(R.file(media: .audio, size: nil)), "Audio, report.pdf")
        XCTAssertEqual(label(R.image(size: nil, encrypted: true)), "Encrypted file, Image, cat.png")
        XCTAssertEqual(
            label(R.quote(), R.removed(depth: 1)), "Quote of Priya, 21 Dec 2026 at 10:30\nquoted\nFile removed")
        XCTAssertEqual(label(R.quote(author: "", atMs: nil)), "Quote\nquoted")
        XCTAssertEqual(label(R.preview()), "A page, Example\nAbout it")
    }

    func testASystemMessageIsHeardWithItsTime() {
        let call = VideoCallCard(callId: "secret", state: .ongoing, canJoin: true, again: nil, faces: [], joined: 1)
        let row = R.row(.system(text: L10n.room_render_sys_videoconf(user: "Sam")), call: call)
        let face = RowValue(row, in: R.context()).face(startsGroup: true)
        XCTAssertEqual(face.names, ["system", "call"])
        XCTAssertEqual(face.spoken.label, "Sam started a video conference\nVideo call\n10:30")
    }

    // MARK: Actions

    func testLinksAreActionsWithTheirWordsAndTheTrueHostWhereItIsShown() {
        let row = R.row(
            R.rich(
                R.block(
                    .paragraph, R.span("the ", link: "https://a.example/1"),
                    R.span("plan", bold: true, link: "https://a.example/1"), R.span(" or "),
                    R.span("bank.example", link: "https://evil.example/"), R.span(" (evil.example) "),
                    R.span("no", link: "javascript:alert(1)")),
                // The same again.
                R.block(.paragraph, R.span("the plan", link: "https://a.example/1"))),
            attachments: [R.preview(), R.card(title: "x", link: "file:///etc/hosts")])
        let actions = spoken(row).actions
        XCTAssertEqual(
            actions.map(\.name), ["the plan", "bank.example (evil.example)", "A page (https://example.org/a)"])
        XCTAssertEqual(
            actions.map(\.kind),
            ["https://a.example/1", "https://evil.example/", "https://example.org/a"].compactMap {
                URL(string: $0).map(RowAction.Kind.open)
            })
    }

    func testOnlyThePlaceOfALinkIsSaidAsItsPlace() {
        func name(_ link: String, _ after: String) -> String? {
            spoken(R.row(R.rich(R.block(.paragraph, R.span("Shop", link: link), R.span(after))))).actions.first?.name
        }
        let places = [
            ("https://other.example/x", "other.example"), ("https://other.example", "other.example"),
            ("https://other.example?x", "other.example"), ("https://other.example#x", "other.example"),
            ("https://other.example:8443/x", "other.example"), ("https://www.other.example/", "other.example"),
            ("https://shop.example@other.example/", "other.example"), ("mailto:a@Other.example?x", "other.example"),
        ]
        for (link, place) in places { XCTAssertEqual(name(link, " (\(place)) and"), "Shop (\(place))", link) }
        // The sender's own words.
        let others = [
            ("https://other.example/shop.example", "shop.example"),
            ("https://other.example/@shop.example", "shop.example"),
            ("https://other.example/?://shop.example", "shop.example"),
            ("https://shop.example.other.example/", "shop.example"), ("https://my-shop.example/", "shop.example"),
            ("https://shop.example@other.example/", "shop.example"),
            ("mailto:shop.example@other.example", "shop.example"),
            ("https://other.example/", "https"), ("https://other.example/", ""),
        ]
        for (link, words) in others { XCTAssertEqual(name(link, " (\(words))"), "Shop", link) }
    }

    func testALinkThatACutTookIsNoAction() {
        let before = String(repeating: "b", count: 12_000 - 40 - "shop.example (o".count)
        let row = R.row(
            R.rich(
                R.block(
                    .paragraph, R.span(before), R.span("shop.example", link: "https://other.example/"),
                    R.span(" (other.example)"))))
        XCTAssertEqual(spoken(row).actions, [])
        XCTAssertTrue(spoken(row).label.contains("bshop.example (o…"))
    }

    func testALongAddressAsItsOwnWordsIsSaidWithItsPlace() {
        let place = "https://shop.example." + String(repeating: "sub.", count: 30) + "other.example"
        for (words, link) in [(place, place + "/"), (place + "/x", place + "/x")] {
            let row = R.row(R.rich(R.block(.paragraph, R.span(words, link: link))))
            XCTAssertEqual(spoken(row).actions.map(\.name), [link])
        }
    }

    func testTheNumberOfTheCardsActionsIsBounded() {
        let cards = (0..<32).map { R.card(title: "c\($0)", link: "https://a.example/\($0)") }
        func actions(_ links: Int) -> Int {
            let spans = (0..<links).flatMap { [R.span("l", link: "https://b.example/\($0)"), R.span(" ")] }
            let text = TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans)
            return spoken(R.row(R.rich(text), attachments: cards)).actions.count
        }
        XCTAssertEqual(actions(18), 50, "each link of an ordinary row")
        XCTAssertEqual(actions(19), 50)
    }

    func testTheNumberAndTheNamesOfTheLinksAreBounded() {
        let spans = (0..<100).flatMap { [R.span("l\($0)", link: "https://a.example/\($0)"), R.span(" ")] }
        let many = TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans + [R.span("s", spoiler: true)])
        let actions = spoken(R.row(R.rich(many))).actions
        XCTAssertEqual(actions.count, 51)
        XCTAssertEqual(actions.last?.kind, .uncover, "the links do not take its place")
        let long = R.span(String(repeating: "w", count: 5000), link: "https://a.example/")
        XCTAssertEqual(spoken(R.row(R.rich(R.block(.paragraph, long)))).actions[0].name.count, 101)
        let blank = R.span("  ", link: "https://a.example/")
        XCTAssertEqual(spoken(R.row(R.rich(R.block(.paragraph, blank)))).actions[0].name, "https://a.example/")
    }

    /// Its place is outside the budget of the text and cannot be cut.
    func testALinkWithAPlaceTooLongToBeSaidHasOnlyItsWords() {
        func names(_ words: String, _ length: Int) -> [String] {
            let link = "https://" + String(repeating: "h", count: length)
            return spoken(R.row(R.rich(R.block(.paragraph, R.span(words, link: link))))).actions.map(\.name)
        }
        let start = "https://" + String(repeating: "h", count: 200)
        for words in [" ", start] {
            XCTAssertEqual(names(words, 512).map(\.count), [520])
            XCTAssertEqual(names(words, 513), [])
        }
        XCTAssertEqual(names("notes", 8000), ["notes"])
    }

    func testACoveredSpoilerIsHeardAsOne() {
        let row = R.row(
            R.rich(R.block(.paragraph, R.span("it is"), R.span("red", spoiler: true), R.span("now"))))
        let covered = spoken(row)
        XCTAssertEqual(covered.label, "Bob, 10:30\nit is Spoiler — tap to reveal now")
        XCTAssertEqual(covered.actions, [RowAction(name: "Spoiler — tap to reveal", kind: .uncover)])
        let shown = spoken(row, spoilers: true)
        XCTAssertEqual(shown.label, "Bob, 10:30\nit isrednow")
        XCTAssertEqual(shown.actions, [])
    }
}
