import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

final class QuoteRulesTests: XCTestCase {
    private func quote(_ id: String, _ at: Int64? = nil) -> Quote { Quote(id: id, atMs: at, words: nil) }

    private func rich(_ id: String, delivery: Delivery = .sent, ephemeral: Bool = false) -> MessageRow {
        Records.message(id, body: R.plain("hello"), delivery: delivery, ephemeral: ephemeral)
    }

    // The table

    func testExcerptsAreAsTheTableSays() throws {
        let cases = try ComposerTable.read().excerpt
        XCTAssertGreaterThan(cases.count, 10)
        for one in cases { XCTAssertEqual(QuoteRules.excerpt(one.line) ?? "", one.shown, one.name) }
        for line in ["", "  ", "\t\u{3000}\u{2028}"] { XCTAssertNil(QuoteRules.excerpt(line)) }
    }

    func testWhatComesBackIsAsTheTableSays() throws {
        let cases = try ComposerTable.read().quotes
        XCTAssertGreaterThan(cases.count, 5)
        for one in cases {
            let ids = QuoteRules.back(one.sent.map { quote($0) }, one.since.map { quote($0) }).map(\.id)
            XCTAssertEqual(ids, one.quotes, one.name)
        }
        let many = (0..<21).map { quote("a\($0)") }
        XCTAssertEqual(QuoteRules.back(many, [quote("b")]).count, 22, "none is lost")
    }

    /// Of a page that has failed the table asks for no other one; a tap is a new wish. And where one is gone already our
    /// rule asks for nothing: the message is refused anyway.
    func testWhereAMessageStandsIsAsTheTableSays() throws {
        let cases = try ComposerTable.read().older
        XCTAssertGreaterThan(cases.count, 30)
        for one in cases {
            let room = Records.timeline(
                one.rows.map { rich($0) }, more: one.hasMoreBefore,
                error: one.failed ? ErrorInfo(kind: .network, reason: nil) : nil, from: one.loadedFrom)
            let quotes = zip(one.ids, one.at).map { quote($0, $1) }
            let places = quotes.map { QuoteRules.place($0, in: room) }
            XCTAssertEqual(places.contains(.older), one.notLoaded, one.name)
            if !one.failed { XCTAssertEqual(places.contains(.older), one.needsOlder, one.name) }
            let isGone = places.contains(.gone)
            XCTAssertEqual(QuoteRules.needPages(quotes, in: room), one.notLoaded && !isGone, one.name)
        }
    }

    func testAMessageThatTheFacadeDoesNotQuoteIsGone() {
        let rows = [
            Records.message("removed", body: .removed), Records.message("system", text: "x"),
            rich("sending", delivery: .sending), rich("ephemeral", ephemeral: true),
        ]
        let room = Records.timeline(rows, more: true)
        for row in rows { XCTAssertEqual(QuoteRules.place(quote(row.id), in: room), .gone, row.id) }
        XCTAssertFalse(QuoteRules.needPages([quote("removed"), quote("above")], in: room))
    }

    /// On a slow network nobody is told to remove a quote that is fine.
    func testNothingIsGoneBeforeTheFirstPage() {
        let room = Records.timeline([rich("a")], loaded: false, from: 5)
        XCTAssertEqual(QuoteRules.place(quote("a"), in: room), .loaded)
        for at in [nil, 1, 9] as [Int64?] { XCTAssertEqual(QuoteRules.place(quote("z", at), in: room), .older) }
        XCTAssertTrue(QuoteRules.needPages([quote("z", 9)], in: room))
    }

    // What a row offers

    func testWhatEachRowOffers() {
        let failure = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))
        let call = VideoCallCard(callId: "c", state: .ongoing, canJoin: true, again: nil, faces: [], joined: 1)
        let table: [(String, MessageRow, quote: Bool, copy: Bool)] = [
            ("sent", R.row(), true, true),
            ("edited", R.row(edited: true), true, true),
            ("a reply shown in the room", R.row(inThread: "the plan"), true, true),
            ("a picture", R.row(R.plain(""), attachments: [R.image()]), true, false),
            ("blank", R.row(R.plain(" \u{3000}"), attachments: [R.card(title: "x")]), true, false),
            ("removed", R.row(.removed), false, false),
            ("a call", R.row(.system(text: L10n.mobile_text(text: "x")), call: call), false, false),
            ("not readable", R.row(.encrypted(reason: .noKey)), false, false),
            ("a system line", R.row(.system(text: L10n.mobile_text(text: "x"))), false, true),
            ("on its way", R.row(delivery: .sending), false, true),
            ("failed", R.row(delivery: failure), false, true),
            ("ephemeral", R.row(ephemeral: true), false, true),
            ("decrypted", R.row(encrypted: .decrypted), false, true),
        ]
        for (name, row, quote, copy) in table {
            let choices = RowValue(row, in: R.context()).face(startsGroup: false).choices
            XCTAssertEqual([choices.quote, choices.copy], [quote, copy], name)
            let closed = RowValue(row, in: R.context(send: .readOnly)).face(startsGroup: true).choices
            XCTAssertEqual([closed.quote, closed.copy], [false, copy], name + ", nobody writes here")
        }
    }

    func testARowOfAnIgnoredAuthorOffersNothingBeforeItIsShown() {
        for collapsed in [Collapsed.ignoredAuthor, .blockedAuthor] {
            let value = RowValue(R.row(collapsed: collapsed), in: R.context())
            XCTAssertEqual(value.face(startsGroup: true).choices, .none)
            let shown = value.face(startsGroup: true, showsAnyway: true)
            XCTAssertEqual(shown.choices, RowChoices(quote: true, copy: true, more: true))
            let hidden = value.quoteWords(showsAnyway: false)
            XCTAssertEqual(hidden?.author, "Bob")
            XCTAssertNil(hidden?.excerpt)
            XCTAssertEqual(value.quoteWords(showsAnyway: true)?.excerpt, "hello")
        }
    }

    func testTheActionsStandBehindThoseOfAFailure() {
        let failure = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))
        let body = R.rich(R.block(.paragraph, R.span("the plan", link: "https://a.example/1")))
        func actions(_ row: MessageRow) -> [String] {
            RowValue(row, in: R.context()).face(startsGroup: true).spoken.actions.map(\.name)
        }
        XCTAssertEqual(
            actions(R.row(body)), ["Quote", "Copy text", "Select text…", "More", "Link: the plan", "Bob: User info"])
        XCTAssertEqual(
            actions(R.row(body, delivery: failure)),
            ["Retry", "Discard", "Copy text", "Select text…", "Link: the plan", "Bob: User info"])
    }

    // Words

    private func words(_ row: MessageRow) -> QuoteWords? {
        RowValue(row, in: R.context()).quoteWords(showsAnyway: false)
    }

    func testTheExcerptIsTheFirstLineWithWords() {
        let body = R.rich(
            R.block(.paragraph, R.span(" \n")), R.block(.paragraph, R.span("\n  one "), R.span("two\nthree")),
            R.block(.paragraph, R.span("four")))
        XCTAssertEqual(words(R.row(body, attachments: [R.file()])), QuoteWords(author: "Bob", excerpt: "one two"))
        let names: [([Attachment], String?)] = [
            ([R.file()], "report.pdf"), ([R.card(title: "x"), R.image()], "cat.png"), ([R.image(name: nil)], nil),
            ([R.quote()], nil), ([], nil),
        ]
        for (attachments, name) in names {
            XCTAssertEqual(words(R.row(R.plain(""), attachments: attachments))?.excerpt, name)
        }
        XCTAssertNil(words(R.row(.system(text: L10n.mobile_text(text: "x")))))
    }

    /// Neither in the bar nor in a copy, as long as it is covered.
    func testACoveredSpoilerIsNotTold() {
        let value = RowValue(
            R.row(R.rich(R.block(.paragraph, R.span("it was "), R.span("the butler", spoiler: true)))), in: R.context())
        let excerpt = value.quoteWords(showsAnyway: false)?.excerpt
        XCTAssertTrue(excerpt?.hasPrefix("it was ") ?? false)
        XCTAssertFalse(excerpt?.contains("butler") ?? true)
        XCTAssertFalse(value.face(startsGroup: true).choices.copy)
        let open = value.face(startsGroup: true, showsSpoilers: true)
        XCTAssertTrue(open.choices.copy)
        XCTAssertEqual(open.words, "it was the butler")
    }

    func testACopyHasTheSignsOfItsBlocks() {
        let row = R.row(
            R.rich(
                R.block(.listItem(ordered: true, number: 3, level: 0), R.span("third")),
                R.block(.task(done: true), R.span("milk")), R.block(.task(done: false), R.span("tea")),
                R.block(.rule), R.block(.paragraph, quote: 2, R.span("theirs")), R.block(.paragraph, R.span("mine"))),
            attachments: [R.file()])
        XCTAssertEqual(
            RowValue(row, in: R.context()).face(startsGroup: true).words,
            "3. third\n☑ milk\n☐ tea\n———\n> > theirs\nmine")
    }

    func testNothingOfAQuoteIsPrinted() {
        let quote = Quote(id: "walnut1", atMs: 5, words: QuoteWords(author: "Hazel", excerpt: "Pecans"))
        let written = Written(text: "Almonds", quotes: [quote])
        for value in [quote, quote.words as Any, written, written.kept] as [Any] {
            var printed = "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
            for word in ["walnut1", "Hazel", "Pecans", "Almonds"] { XCTAssertFalse(printed.contains(word)) }
        }
    }

    /// A page asks for it again, whatever older replies there are.
    func testAThreadsFirstMessageThatHasNotComeIsNotGone() {
        let error = ErrorInfo(kind: .timeout, reason: nil)
        let quote = Quote(id: "p", atMs: 5, words: nil)
        let table: [(ThreadInfo, QuoteRules.Place)] = [
            (Records.thread("p", error: error), .older), (Records.thread("p", waiting: true), .older),
            (Records.thread("t", error: error), .gone),
            (Records.thread("p", parent: Records.message("p", body: RowRecords.plain("a"))), .loaded),
        ]
        for (index, (thread, place)) in table.enumerated() {
            XCTAssertEqual(
                QuoteRules.place(quote, in: Records.timeline(thread: thread)), place, "number \(index)")
        }
    }
}
