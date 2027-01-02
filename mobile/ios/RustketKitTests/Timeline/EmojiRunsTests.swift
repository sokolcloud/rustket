import Foundation
import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

/// The server's own emoji in the texts of a row: a picture for the eye, the words for everything else.
final class EmojiRunsTests: XCTestCase {
    private func runs(_ spans: TextSpan..., budget: TextBudget = .body) -> [RichRun] {
        var budget = budget
        let text = RichText(blocks: [R.block(.paragraph).with(spans)])
        return RichRules.blocks(text, in: R.context(), budget: &budget)[0].runs
    }

    private func value(_ row: MessageRow) -> RowValue { RowValue(row, in: R.context()) }

    private func face(_ row: MessageRow) -> RowFace { value(row).face(startsGroup: true) }

    private func body(_ spans: [TextSpan], kind: BlockKind = .paragraph) -> MessageBody {
        .rich(text: RichText(blocks: [R.block(kind).with(spans)]), textCut: false)
    }

    /// A picture that is one run with something would be drawn for all of it, or not at all.
    func testEachPictureIsARunOfItsOwn() {
        let all = runs(
            R.span("a"), R.span("b"), R.own(), R.own(), R.own("cup"), R.span("c"), R.span("d"), R.own("old", url: ""))
        XCTAssertEqual(all.map(\.text), ["ab", ":tea:", ":tea:", ":cup:", "cd:old:"])
        XCTAssertEqual(all.map(\.emoji), [nil, "/e/tea", "/e/tea", "/e/cup", nil])
    }

    /// An ordinary emoji is a letter of its font.
    func testAnOrdinaryEmojiStaysInTheWords() {
        let smile = TextSpan(
            text: "😀", bold: false, italic: false, strike: false, code: false, spoiler: false, link: nil, mention: nil,
            emoji: EmojiRef(shortcode: "grinning", unicode: "😀", imageUrl: nil), timestampMs: nil, namesHost: false)
        XCTAssertEqual(runs(R.span("a "), smile, R.span(" b")), [RichRun("a 😀 b")])
    }

    func testCodeKeepsTheWords() {
        XCTAssertEqual(runs(R.own(code: true)).map(\.emoji), [nil])
        let block = face(R.row(body([R.own()], kind: .code(language: nil))))
        XCTAssertEqual(block.text[0].runs, [RichRun(":tea:", style: .code)])
        XCTAssertEqual(block.emoji, [])
    }

    func testALinkGoesOnBehindThePicture() {
        let link = "https://example.org/a"
        let all = runs(R.span("the ", link: link), R.own(link: link), R.span(" shop", link: link))
        XCTAssertEqual(all.map(\.text), ["the ", ":tea:", " shop"])
        XCTAssertEqual(all.map(\.emoji), [nil, "/e/tea", nil])
        XCTAssertEqual(Set(all.map(\.tap)), [URL(string: link)])
        XCTAssertEqual(Set(all.map(\.role)), [.link])
    }

    /// For the ear, a copy, a quote and the cut it is as if there were no pictures.
    func testTheWordsStayForEverythingElse() {
        let link = "https://example.org/a"
        func spans(_ hasPictures: Bool) -> [TextSpan] {
            let all = [
                R.span("Come for "), R.own(), R.own("cup", link: link), R.span(" to "), R.own("cup"),
                R.span("the shop"),
            ]
            guard !hasPictures else { return all }
            return all.map { R.span($0.text, link: $0.link) }
        }
        let quote = R.quote(text: nil)
        func row(_ hasPictures: Bool) -> MessageRow {
            let reaction = R.reaction(":tea:", imageUrl: hasPictures ? "/e/tea" : nil)
            return R.row(body(spans(hasPictures)), attachments: [quote], reactions: [reaction])
        }
        let (one, other) = (face(row(true)), face(row(false)))
        XCTAssertEqual(one.emoji.count, 2)
        XCTAssertEqual(other.emoji, [])
        XCTAssertEqual(one.spoken, other.spoken)
        XCTAssertEqual(one.words, "Come for :tea::cup: to :cup:the shop")
        XCTAssertEqual(one.words, other.words)
        XCTAssertEqual(QuoteRules.words(one), QuoteRules.words(other))
        for size in 40..<140 {
            func cut(_ hasPictures: Bool) -> [RichBlock] {
                var budget = TextBudget(size)
                return RichRules.blocks(
                    RichText(blocks: [R.block(.paragraph).with(spans(hasPictures))]), in: R.context(), budget: &budget)
            }
            XCTAssertEqual(cut(true).plain, cut(false).plain, "\(size)")
        }
    }

    func testOneThatIsCutShowsItsWords() {
        for room in 0...5 {
            let all = runs(R.span("ab "), R.own(), budget: TextBudget(40 + 3 + 8 + room))
            XCTAssertEqual(all.contains { $0.emoji != nil }, room == 5, "\(room)")
            XCTAssertEqual(all.map(\.text).joined(), "ab " + ":tea:".prefix(room) + (room == 5 ? "" : "…"))
        }
    }

    /// A word that is cut leads nowhere, and its picture stays.
    func testOneBeforeTheCutLosesItsLinkAlone() {
        var seen = 0
        for budget in 40..<300 {
            let word = [R.own(link: "https://example.org/a"), R.span("abcdefgh")]
            let all = runs(word[0], word[1], budget: TextBudget(budget))
            guard all.count > 2, all[0].text == ":tea:" else { continue }
            seen += 1
            XCTAssertNil(all[0].tap)
            XCTAssertEqual(all[0].emoji, "/e/tea")
        }
        XCTAssertGreaterThan(seen, 0)
    }

    /// Nothing of a covered one is in the face, so that nobody can ask for it.
    func testACoveredOneIsKnownOnlyOnceItIsShown() {
        let value = value(
            R.row(
                body([R.span("a "), R.own(spoiler: true), R.own("cup")]),
                attachments: [R.card(title: "t", link: nil)],
                reactions: [R.reaction(":pot:", imageUrl: "/e/pot")]))
        let covered = value.face(startsGroup: true)
        XCTAssertEqual(covered.emoji, [EmojiLook(address: "/e/cup"), EmojiLook(address: "/e/pot")])
        XCTAssertEqual(covered.text[0].runs.map(\.emoji), [nil, nil, "/e/cup"])
        XCTAssertEqual(covered.text[0].runs[1].text, String(repeating: RichRules.bar, count: 5))
        let shown = value.face(startsGroup: true, showsSpoilers: true)
        XCTAssertEqual(Set(shown.emoji.map(\.address)), ["/e/tea", "/e/cup", "/e/pot"])
    }

    func testAFoldedRowAndOneWithoutThemHaveNone() {
        let row = R.row(body([R.own()]), collapsed: .ignoredAuthor)
        XCTAssertEqual(face(row).emoji, [])
        XCTAssertEqual(value(row).face(startsGroup: true, showsAnyway: true).emoji.count, 1)
        XCTAssertEqual(face(R.row(R.plain("a"), attachments: [R.quote()], reactions: [R.reaction("👍")])).emoji, [])
    }

    func testTheRowKnowsThoseOfItsAttachments() {
        let quote = Attachment(
            depth: 0,
            content: .quote(
                author: "Priya", avatarUrl: nil, tsMs: nil,
                text: RichText(blocks: [R.block(.bigEmoji, R.own("big"))]), messageId: nil, linkHost: nil))
        let inner = R.image(caption: RichText(blocks: [R.block(.paragraph, R.own("in"))]), depth: 1)
        let face = face(R.row(R.rich(), attachments: [quote, inner]))
        XCTAssertEqual(face.emoji, [EmojiLook(address: "/e/big", isBig: true), EmojiLook(address: "/e/in")])
    }

    /// The most usual place for the same one twice in a row: one size for both, and so one download.
    func testAReactionWithTheEmojiOfABigOneIsTheSame() {
        let reactions = [R.reaction(":tea:", imageUrl: "/e/tea"), R.reaction(":cup:", imageUrl: "/e/cup")]
        let (big, cup) = (EmojiLook(address: "/e/tea", isBig: true), EmojiLook(address: "/e/cup"))
        func chips(_ face: RowFace) -> [EmojiLook?] {
            face.parts.flatMap { part in
                if case .reactions(let reactions) = part { return reactions.chips.map(\.picture) } else { return [] }
            }
        }
        let one = value(R.row(body([R.own()], kind: .bigEmoji), reactions: reactions))
        for startsGroup in [true, false] {
            let face = one.face(startsGroup: startsGroup)
            XCTAssertEqual(face.emoji, [big, cup])
            XCTAssertEqual(chips(face), [big, cup])
        }
        // Nothing of a covered one is told by a reaction either.
        let covered = value(R.row(body([R.own(spoiler: true)], kind: .bigEmoji), reactions: reactions))
        XCTAssertEqual(chips(covered.face(startsGroup: true)), [EmojiLook(address: "/e/tea"), cup])
        XCTAssertEqual(chips(covered.face(startsGroup: true, showsSpoilers: true)), [big, cup])
    }

    /// A member writes them.
    func testOnlySoManyAreDrawn() {
        XCTAssertEqual([EmojiBudget.mostAddresses, EmojiBudget.mostPlaces], [24, 60])
        func drawn(_ face: RowFace) -> Int { face.text.flatMap(\.runs).filter { $0.emoji != nil }.count }
        let different = (0..<30).map { R.own("e\($0)") }
        // A known one is drawn also behind those that are too many.
        let many = face(
            R.row(body(different + [R.own("e3")]), reactions: [R.reaction(":p:", key: "p", imageUrl: "/e/p")]))
        XCTAssertEqual(drawn(many), 25)
        XCTAssertEqual(many.emoji.count, 24)
        XCTAssertEqual(many.words, (0..<30).map { ":e\($0):" }.joined() + ":e3:")
        // The text, a quote and the reactions have one count.
        let quote = Attachment(
            depth: 0,
            content: .quote(
                author: "Priya", avatarUrl: nil, tsMs: nil,
                text: RichText(blocks: [R.block(.paragraph).with((0..<40).map { _ in R.own() })]), messageId: nil,
                linkHost: nil))
        let chips = (0..<10).map { R.reaction(":tea:", key: "\($0)", imageUrl: "/e/tea") }
        let full = face(R.row(body((0..<15).map { _ in R.own() }), attachments: [quote], reactions: chips))
        let quoted = full.attachments[0].quote?.text.flatMap(\.runs).filter { $0.emoji != nil }.count
        guard case .reactions(let reactions)? = full.parts.last else { return XCTFail("no reactions") }
        XCTAssertEqual([drawn(full), quoted, reactions.chips.filter { $0.picture != nil }.count], [15, 40, 5])
    }

    /// What a tap sets is the same whether there is room for the picture or not.
    func testAReactionKeepsItsWordsAndItsChange() {
        let chip = face(
            R.row(reactions: [R.reaction(":tea:", count: 2, mine: true, key: ":tea:", imageUrl: "/e/tea")]))
        guard case .reactions(let reactions)? = chip.parts.last else { return XCTFail("no reactions") }
        XCTAssertEqual(reactions.chips[0].picture, EmojiLook(address: "/e/tea"))
        XCTAssertEqual(reactions.chips[0].change, .react(key: ":tea:", emoji: nil, on: false))
        XCTAssertEqual(reactions.chips[0].spoken, L10n.mobile_room_reaction_mine(count: "2", emoji: ":tea:"))
        // One of the server's own beyond the bounds is still one.
        let many = (0..<30).map { R.reaction(":e:", key: "\($0)", imageUrl: "/e/\($0)") }
        guard case .reactions(let all)? = face(R.row(reactions: many)).parts.last else {
            return XCTFail("no reactions")
        }
        XCTAssertNil(all.chips[29].picture)
        XCTAssertEqual(all.chips[29].change, .react(key: "29", emoji: nil, on: true))
    }

    func testNothingOfThemIsPrinted() {
        let face = face(
            R.row(
                body([R.own("7Hq", url: "/7Hq")]), reactions: [R.reaction(":7Hq:", key: "7Hq", imageUrl: "/7Hq")]))
        let look = EmojiLook(address: "/7Hq")
        for value in [face as Any, face.text, face.text[0].runs[0], face.parts, look, face.emoji] {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq"), "\(type(of: value))")
        }
    }
}
