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
        // The way to a thread by the words that are drawn.
        let reply = spoken(R.row(inThread: "the plan"))
        XCTAssertEqual(
            reply.actions.filter { $0.kind == .openThread }.map(\.name), ["Replied in a thread: the plan"])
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
        XCTAssertEqual(
            label(R.quote(id: nil, host: "b.example")),
            "Quote of Priya, (b.example), 21 Dec 2026 at 10:30\nquoted")
        XCTAssertEqual(label(R.quote(author: "", id: nil, atMs: nil, host: "b.example")), "Quote, (b.example)\nquoted")
        let card = R.card(title: "a.example", link: "https://b.example/", author: "CI", host: "b.example")
        XCTAssertEqual(label(card), "a.example, (b.example), CI")
    }

    func testASystemMessageIsHeardWithItsTime() {
        let call = VideoCallCard(callId: "secret", state: .ongoing, canJoin: true, again: nil, faces: [], joined: 1)
        let row = R.row(.system(text: L10n.room_render_sys_videoconf(user: "Sam")), call: call)
        let face = RowValue(row, in: R.context()).face(startsGroup: true)
        XCTAssertEqual(face.names, ["system", "call"])
        XCTAssertEqual(face.spoken.label, "Sam started a video conference\nVideo call\n10:30")
    }

    // MARK: Actions

    /// First, before anything of the message; also of one that nobody has shown yet. While a retry waits there is no
    /// button, and none is offered.
    func testWhatCanBeDoneWithAFailedMessageIsOffered() {
        let failure = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))
        let body = R.rich(R.block(.paragraph, R.span("the plan", link: "https://a.example/1")))
        func face(_ row: MessageRow, _ context: RowContext = R.context()) -> RowFace {
            RowValue(row, in: context).face(startsGroup: false)
        }
        let row = face(R.row(body, delivery: failure))
        XCTAssertEqual(row.spoken.ways.map(\.name), ["Retry", "Discard", "Link: the plan"])
        XCTAssertEqual(row.spoken.ways.prefix(2).map(\.kind), [.failed(.retry), .failed(.discard)])
        XCTAssertNil(row.spoken.shows, "a double tap would do it")
        let closed = face(R.row(body, delivery: failure), R.context(send: .readOnly))
        XCTAssertEqual(closed.spoken.ways.map(\.name), ["Discard", "Link: the plan"])
        let hidden = face(R.row(body, delivery: failure, collapsed: .ignoredAuthor))
        XCTAssertEqual(hidden.spoken.ways.map(\.kind), [.failed(.retry), .failed(.discard), .show])

        XCTAssertEqual(row.spoken(isRetrying: false), row.spoken)
        let waits = row.spoken(isRetrying: true)
        XCTAssertEqual(waits.ways.map(\.name), ["Link: the plan"])
        XCTAssertEqual(waits.label, row.spoken.label + "\nSending…")
        // Of a row that has none of it any more nothing is said.
        let sent = face(R.row(body))
        XCTAssertEqual(sent.spoken(isRetrying: true), sent.spoken)
    }

    func testLinksAreActionsWithTheirWordsAndTheTrueHostWhereItIsShown() {
        let row = R.row(
            R.rich(
                R.block(
                    .paragraph, R.span("the ", link: "https://a.example/1"),
                    R.span("plan", bold: true, link: "https://a.example/1"), R.span(" or "),
                    R.span("bank.example", link: "https://evil.example/"), R.host(" (evil.example)"),
                    R.span(" "),
                    R.span("no", link: "javascript:alert(1)")),
                // The same again.
                R.block(.paragraph, R.span("the plan", link: "https://a.example/1"))),
            attachments: [R.preview(), R.card(title: "x", link: "file:///etc/hosts")])
        let actions = spoken(row).ways
        XCTAssertEqual(
            actions.map(\.name),
            ["Link: the plan", "Link: bank.example (evil.example)", "Link: A page (https://example.org/a)"])
        XCTAssertEqual(
            actions.map(\.kind),
            ["https://a.example/1", "https://evil.example/", "https://example.org/a"].compactMap {
                URL(string: $0).map(RowAction.Kind.open)
            })
    }

    /// Words of the sender that only look like it stay their words.
    func testOnlyWhatTheFacadeNamesIsSaidAsThePlaceOfALink() {
        func names(_ spans: TextSpan..., spoilers: Bool = false) -> [String] {
            let row = R.row(.rich(text: RichText(blocks: [R.block(.paragraph).with(spans)]), textCut: false))
            return spoken(row, spoilers: spoilers).ways.map(\.name)
        }
        let (one, two) = (R.span("one", link: "https://a.example/"), R.span("two", link: "https://b.example/"))
        XCTAssertEqual(names(one, R.span(" (a.example)")), ["Link: one"])
        XCTAssertEqual(names(R.span("(a.example) "), one), ["Link: one"])
        XCTAssertEqual(names(one, R.host(" (a.example:8443)")), ["Link: one (a.example:8443)"])
        XCTAssertEqual(names(R.host("(a.example) "), one), ["Link: one (a.example)"])
        // Each belongs to one of the two.
        XCTAssertEqual(names(one, R.host(" (a.example)"), two), ["Link: one (a.example)", "Link: two"])
        XCTAssertEqual(names(one, R.host("(b.example) "), two), ["Link: one", "Link: two (b.example)"])
        XCTAssertEqual(names(one, R.host(" (a.example)"), R.span(" "), two), ["Link: one (a.example)", "Link: two"])
        let more = R.span("more", spoiler: true, link: "https://a.example/")
        let covered = "Spoiler — tap to reveal"
        XCTAssertEqual(names(more, R.host(" (a.example)", spoiler: true)), [covered])
        XCTAssertEqual(
            names(more, R.host(" (a.example)", spoiler: true), spoilers: true), ["Link: more (a.example)"])
    }

    func testALinkThatACutTookIsNoAction() {
        let before = String(repeating: "b", count: 12_000 - 40 - 40 - "shop.exa".count)
        let row = R.row(
            R.rich(R.block(.paragraph, R.span(before), R.span("shop.example", link: "https://shop.example/"))))
        XCTAssertEqual(spoken(row).ways, [])
        XCTAssertTrue(spoken(row).label.contains("bshop.exa…"))
    }

    func testALongAddressAsItsOwnWordsIsSaidWithItsPlace() {
        let place = "https://shop.example." + String(repeating: "sub.", count: 30) + "other.example"
        for (words, link) in [(place, place + "/"), (place + "/x", place + "/x")] {
            let row = R.row(R.rich(R.block(.paragraph, R.span(words, link: link))))
            XCTAssertEqual(spoken(row).ways.map(\.name), ["Link: " + link])
        }
    }

    func testTheNumberOfTheCardsActionsIsBounded() {
        let cards = (0..<32).map { R.card(title: "c\($0)", link: "https://a.example/\($0)") }
        func actions(_ links: Int) -> Int {
            let spans = (0..<links).flatMap { [R.span("l", link: "https://b.example/\($0)"), R.span(" ")] }
            let text = TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans)
            return spoken(R.row(R.rich(text), attachments: cards)).ways.count
        }
        XCTAssertEqual(actions(18), 50, "each link of an ordinary row")
        XCTAssertEqual(actions(19), 50)
    }

    func testTheNumberAndTheNamesOfTheLinksAreBounded() {
        let spans = (0..<100).flatMap { [R.span("l\($0)", link: "https://a.example/\($0)"), R.span(" ")] }
        let many = TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans + [R.span("s", spoiler: true)])
        let actions = spoken(R.row(R.rich(many))).ways
        XCTAssertEqual(actions.count, 51)
        XCTAssertEqual(actions.last?.kind, .uncover, "the links do not take its place")
        let long = R.span(String(repeating: "w", count: 5000), link: "https://a.example/")
        XCTAssertEqual(
            spoken(R.row(R.rich(R.block(.paragraph, long)))).ways[0].name,
            "Link: " + String(repeating: "w", count: 100) + "… (https://a.example/)")
        let blank = R.span("  ", link: "https://a.example/")
        XCTAssertEqual(spoken(R.row(R.rich(R.block(.paragraph, blank)))).ways[0].name, "Link: https://a.example/")
    }

    /// The facade has judged whole words: the beginning of one can be another place.
    func testALongNameIsCutBetweenWordsOrSaidWithItsPlace() {
        func name(_ words: String, link: String = "https://evil.example/x", host: String? = nil) -> String? {
            let spans = [R.span(words, link: link)] + (host.map { [R.host($0)] } ?? [])
            let row = R.row(.rich(text: RichText(blocks: [R.block(.paragraph).with(spans)]), textCut: false))
            return spoken(row).ways.first?.name
        }
        let (some, many) = (String(repeating: "a", count: 85), String(repeating: "a", count: 100))
        XCTAssertEqual(name(some + " github.examplelogin"), "Link: \(some)…")
        XCTAssertEqual(name(some + " github.examplelogin", host: " (evil.example)"), "Link: \(some)… (evil.example)")
        // Just whole, and by a space that parts no words to the facade.
        XCTAssertEqual(name(many + " b"), "Link: \(many)…")
        XCTAssertEqual(name("see " + some + "\u{2009}github.examplelogin"), "Link: see…")
        // One long word.
        XCTAssertEqual(name(many + "b"), "Link: \(many)… (https://evil.example/x)")
        XCTAssertEqual(name(many + "b", host: " (evil.example)"), "Link: \(many)… (evil.example)")
        XCTAssertEqual(
            name(many + "b", link: "mailto:a@b.example?subject=c"), "Link: \(many)… (mailto:a@b.example?subject=c)")
        XCTAssertNil(name(many + "b", link: "https://" + String(repeating: "h", count: 513)))
    }

    /// Its place is outside the budget of the text and cannot be cut.
    func testALinkWithAPlaceTooLongToBeSaidHasOnlyItsWords() {
        func names(_ words: String, _ length: Int) -> [String] {
            let link = "https://" + String(repeating: "h", count: length)
            return spoken(R.row(R.rich(R.block(.paragraph, R.span(words, link: link))))).ways.map(\.name)
        }
        let start = "https://" + String(repeating: "h", count: 200)
        for words in [" ", start] {
            XCTAssertEqual(names(words, 512).map(\.count), ["Link: ".count + 520])
            XCTAssertEqual(names(words, 513), [])
        }
        XCTAssertEqual(names("notes", 8000), ["Link: notes"])
    }

    func testAQuoteWithAnIdLeadsToItsMessage() {
        let row = R.row(
            attachments: [
                R.quote(author: "Priya", text: nil, id: "q1"), R.quote(author: "Sam", text: nil, id: "q2", depth: 1),
                R.quote(author: "", text: nil, id: "q3"), R.quote(author: "", text: nil, id: "q4", atMs: nil),
                R.quote(author: "Ann", text: nil, id: nil), R.quote(author: "Priya", text: nil, id: "q1"),
                R.quote(author: String(repeating: "n", count: 300), text: nil, id: "q5"),
            ])
        let spoken = spoken(row)
        XCTAssertEqual(
            spoken.ways.prefix(4),
            [
                RowAction(name: "Jump to message (Priya)", kind: .goToQuoted("q1")),
                RowAction(name: "Jump to message (Sam)", kind: .goToQuoted("q2")),
                RowAction(name: "Jump to message (21 Dec 2026 at 10:30)", kind: .goToQuoted("q3")),
                RowAction(name: "Jump to message", kind: .goToQuoted("q4")),
            ])
        XCTAssertEqual(spoken.ways.count, 5)
        XCTAssertLessThan(spoken.ways[4].name.count, 130)
        XCTAssertTrue(spoken.label.contains("\nQuote, 21 Dec 2026 at 10:30\nQuote\n"))
    }

    func testNoTwoActionsHaveTheSameName() {
        let hour: Int64 = 3_600_000
        let quotes = [
            R.quote(author: "Sam", text: nil, id: "1"), R.quote(author: "Sam", text: nil, id: "2", atMs: R.at + hour),
            R.quote(author: "Sam", text: nil, id: "3", atMs: R.at + hour), R.quote(author: "Ann", text: nil, id: "4"),
            R.quote(author: "Leo", text: nil, id: "5", atMs: nil),
            R.quote(author: "Leo", text: nil, id: "6", atMs: nil),
        ]
        let words = ["Jump to message (Ann)", "here", "here", "here 2"]
        let spans = words.enumerated().flatMap { [R.span($1, link: "https://b.example/\($0)"), R.span(" ")] }
        let text = TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans)
        XCTAssertEqual(
            spoken(R.row(R.rich(text), attachments: quotes)).ways.map(\.name),
            [
                "Link: Jump to message (Ann)", "Link: here", "Link: here 2", "Link: here 2 2",
                "Jump to message (Sam, 21 Dec 2026 at 10:30)", "Jump to message (Sam, 21 Dec 2026 at 11:30)",
                "Jump to message (Sam, 21 Dec 2026 at 11:30) 2", "Jump to message (Ann)", "Jump to message (Leo)",
                "Jump to message (Leo) 2",
            ])
    }

    func testWhatADoubleTapShows() {
        let spoiler = R.rich(R.block(.paragraph, R.span("s", spoiler: true), R.span("a", link: "https://b.example/1")))
        XCTAssertEqual(spoken(R.row(spoiler)).shows, .uncover)
        XCTAssertNil(spoken(R.row(spoiler), spoilers: true).shows)
        XCTAssertEqual(spoken(R.row(collapsed: .ignoredAuthor)).shows, .show)
        XCTAssertNil(spoken(R.row(attachments: [R.quote()])).shows)
    }

    /// In the order of the text, by the user name, and each once.
    func testWhoIsMentionedHasACardByEar() throws {
        func at(_ name: String, _ words: String? = nil, spoiler: Bool = false) -> TextSpan {
            R.span(words ?? "@" + name, spoiler: spoiler, mention: MentionRef(kind: .user, target: name))
        }
        let info = Texts.english.resolve(L10n.room_panel_user_info)
        func ways(_ row: MessageRow, spoilers: Bool = false) -> [RowAction] {
            spoken(row, spoilers: spoilers).actions.filter {
                switch $0.kind {
                case .person, .open: true
                default: false
                }
            }
        }
        let row = R.row(
            R.rich(
                R.block(
                    .paragraph, at("leo", "Retry"), R.span(" and "), R.span("here", link: "https://example.org/a"),
                    at("ann"), at("leo")),
                R.block(
                    .paragraph, at("maya"), R.span("@all", mention: MentionRef(kind: .all, target: "all")))))
        XCTAssertEqual(
            ways(row).map(\.kind).filter { if case .person = $0 { true } else { false } },
            [.person("leo"), .person("ann")])
        XCTAssertEqual(ways(row).map(\.name).filter { $0.hasSuffix(info) }, ["@leo: \(info)", "@ann: \(info)"])
        XCTAssertEqual(ways(row).count, 3)
        let hidden = R.row(R.rich(R.block(.paragraph, at("leo", spoiler: true))))
        XCTAssertEqual(ways(hidden), [], "covered")
        XCTAssertEqual(ways(hidden, spoilers: true).map(\.kind), [.person("leo")])
        // They share the most of the links, and a long name is cut.
        let many = R.row(R.rich(TextBlock(kind: .paragraph, quoteDepth: 0, spans: (0..<80).map { at("u\($0)") })))
        XCTAssertEqual(ways(many).count, RowSpoken.maxLinks)
        let long = ways(R.row(R.rich(R.block(.paragraph, at(String(repeating: "x", count: 300))))))
        XCTAssertLessThan(try XCTUnwrap(long.first).name.count, 130)
    }

    /// Never what shows the row or its spoilers.
    func testQuotesCountAsLinks() {
        let quotes = (0..<32).map { R.quote(author: "q\($0)", text: nil, id: "q\($0)") }
        func row(_ links: Int, _ collapsed: Collapsed? = nil, covers: Bool = false) -> MessageRow {
            let spans = (0..<links).flatMap { [R.span("l", link: "https://b.example/\($0)"), R.span(" ")] }
            let end = covers ? [R.span("s", spoiler: true)] : []
            let text = TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans + end)
            return R.row(R.rich(text), attachments: quotes, collapsed: collapsed)
        }
        XCTAssertEqual(spoken(row(18)).ways.count, 50)
        XCTAssertEqual(spoken(row(40)).ways.count, 50)
        XCTAssertEqual(spoken(row(40)).ways.last?.kind, .goToQuoted("q9"))
        // There a tap on a quote shows what is covered.
        let covered = spoken(row(3, covers: true)).ways
        XCTAssertEqual(covered.count, 4)
        XCTAssertEqual(covered.last?.kind, .uncover)
        XCTAssertEqual(spoken(row(3, covers: true), spoilers: true).ways.count, 35)
        XCTAssertEqual(spoken(row(3, .ignoredAuthor)).ways.map(\.kind), [.show])
    }

    func testACoveredSpoilerIsHeardAsOne() {
        let row = R.row(
            R.rich(R.block(.paragraph, R.span("it is"), R.span("red", spoiler: true), R.span("now"))))
        let covered = spoken(row)
        XCTAssertEqual(covered.label, "Bob, 10:30\nit is Spoiler — tap to reveal now")
        XCTAssertEqual(covered.ways, [RowAction(name: "Spoiler — tap to reveal", kind: .uncover)])
        let shown = spoken(row, spoilers: true)
        XCTAssertEqual(shown.label, "Bob, 10:30\nit isrednow")
        XCTAssertEqual(shown.ways, [])
    }
}
