import Foundation
import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

final class RichRulesTests: XCTestCase {
    private func blocks(_ blocks: TextBlock..., me: String? = "maya", budget: TextBudget = .body) -> [RichBlock] {
        var budget = budget
        return RichRules.blocks(RichText(blocks: blocks), in: R.context(me: me), budget: &budget)
    }

    private func body(_ body: MessageBody) -> RowFace { RowValue(R.row(body), in: R.context()).face(startsGroup: true) }

    // MARK: Kinds and looks

    func testEveryKindOfBlockIsDrawnAsItsKind() {
        let out = blocks(
            R.block(.paragraph, R.span("p")), R.block(.paragraph), R.block(.heading(level: 1), R.span("h1")),
            R.block(.heading(level: 9), R.span("h9")), R.block(.heading(level: 0), R.span("h0")),
            R.block(.code(language: "rust"), R.span("fn main() {}")), R.block(.code(language: " "), R.span("x")),
            R.block(.listItem(ordered: true, number: 3, level: 0), R.span("third")),
            R.block(.listItem(ordered: false, number: nil, level: 1), R.span("bullet")),
            R.block(.listItem(ordered: false, number: nil, level: 255), R.span("deep")),
            R.block(.task(done: true), R.span("done")), R.block(.task(done: false), R.span("todo")),
            R.block(.bigEmoji, R.span("🎉")), R.block(.rule))
        XCTAssertEqual(
            out.map(\.kind),
            [
                .paragraph, .paragraph, .heading(level: 1), .heading(level: 4), .heading(level: 1),
                .code(language: "rust"), .code(language: nil), .item(marker: "3.", level: 0),
                .item(marker: "•", level: 1), .item(marker: "•", level: 5), .task(done: true, words: "Done"),
                .task(done: false, words: "Not done"), .bigEmoji, .rule,
            ])
        XCTAssertTrue(out[1].runs.isEmpty, "an empty line")
        XCTAssertEqual(out[5].runs, [RichRun("fn main() {}", style: .code)])
        XCTAssertTrue(out[13].runs.isEmpty)
    }

    func testEveryStyleIsKeptAndNeighboursOfOneLookAreOneRun() {
        let runs = blocks(
            R.block(
                .paragraph, R.span("b", bold: true), R.span("i", italic: true), R.span("s", strike: true),
                R.span("c", code: true), R.span("bi", bold: true, italic: true), R.span("p"), R.span(""), R.span("q")))[
                0
            ]
            .runs
        XCTAssertEqual(
            runs,
            [
                RichRun("b", style: .bold), RichRun("i", style: .italic), RichRun("s", style: .strike),
                RichRun("c", style: .code), RichRun("bi", style: [.bold, .italic]), RichRun("pq"),
            ])
    }

    func testQuotesNestOnlyAsDeepAsThereIsRoom() {
        let out = blocks(R.block(.paragraph, quote: 2, R.span("a")), R.block(.paragraph, quote: 255, R.span("b")))
        XCTAssertEqual(out.map(\.quoteDepth), [2, 5])
    }

    func testAMentionOfTheReaderStandsOut() {
        func roles(me: String?) -> [RunRole] {
            let kinds: [(MentionKind, String)] = [
                (.user, "Maya"), (.user, "bob"), (.all, "all"), (.here, "here"), (.room, "x"),
            ]
            return kinds.map { kind, target in
                let mention = R.span("@x", mention: MentionRef(kind: kind, target: target))
                let run = blocks(R.block(.paragraph, mention), me: me)[0].runs[0]
                XCTAssertEqual(run.style, .bold)
                return run.role
            }
        }
        XCTAssertEqual(roles(me: "maya"), [.mentionOfMe, .mention, .mentionOfAll, .mentionOfAll, .mention])
        XCTAssertEqual(roles(me: nil), [.mention, .mention, .mentionOfAll, .mentionOfAll, .mention])
    }

    func testATimeIsWrittenInTheFormatsHandedInAndOneNoCalendarKnowsAsItStands() {
        let out = blocks(
            R.block(
                .paragraph, R.span("fallback", timestampMs: R.at), R.span(" "), R.span("then", timestampMs: .max),
                R.span(" "), R.span("before", timestampMs: .min)))
        XCTAssertEqual(out.plain, "21 Dec 2026 at 10:30 then before")
    }

    // MARK: Links

    func testALinkIsOneOnlyWhenItOpensAndLeadsToItsOwnAddress() {
        let addresses = [
            "https://evil.example/", "mailto:a@example.com", "javascript:alert(1)", "intent://x#Intent;end",
            "HTTPS://EXAMPLE.COM/", "https://example.com/a b", "https://",
        ]
        let runs = addresses.map { blocks(R.block(.paragraph, R.span("bank.example", link: $0)))[0].runs[0] }
        XCTAssertEqual(
            runs.map { $0.link?.absoluteString },
            ["https://evil.example/", "mailto:a@example.com", nil, nil, "HTTPS://EXAMPLE.COM/", nil, nil])
        XCTAssertEqual(runs.map(\.role), [.link, .link, .plain, .plain, .link, .plain, .plain])
    }

    /// `opens` of `mobile/rules/reading.json`, which holds Android's rule too.
    func testTheTableOfAddressesHolds() throws {
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: Self.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("reading.json"))
        let table = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let cases = try XCTUnwrap(table["opens"] as? [[String: Any]])
        XCTAssertGreaterThan(cases.count, 40)
        for one in cases {
            XCTAssertEqual(Set(one.keys), ["name", "url", "opens"])
            let name = try XCTUnwrap(one["name"] as? String)
            let address = one["url"] as? String
            XCTAssertTrue(address != nil || one["url"] is NSNull, name)
            XCTAssertEqual(LinkRules.opens(address), try XCTUnwrap(one["opens"] as? Bool), name)
            XCTAssertEqual(LinkRules.link(address) != nil, LinkRules.opens(address), name)
        }
    }

    func testTwoLinksSideBySideStayTwo() {
        let runs = blocks(
            R.block(.paragraph, R.span("one", link: "https://a.example/"), R.span("two", link: "https://b.example/")))[
                0
            ]
            .runs
        XCTAssertEqual(runs.map(\.text), ["one", "two"])
        XCTAssertEqual(runs.map { $0.link?.absoluteString }, ["https://a.example/", "https://b.example/"])
    }

    /// Words that name another place, and behind them the true one, as the facade writes it.
    private func named(before: String = "") -> TextBlock {
        R.block(
            .paragraph, R.span("first", link: "https://first.example/"), R.span(" and " + before),
            R.span("shop.", link: "https://other.example/x"),
            R.span("example", bold: true, link: "https://other.example/x"), R.span(" (other.example)"),
            R.span(", he said"))
    }

    func testACutLeavesNoLinkWithoutItsTrueHost() {
        let all = blocks(named())
        XCTAssertEqual(all[0].runs.filter { $0.link != nil }.count, 3)
        let length = all.plain.utf16.count
        for characters in 0...length {
            let runs = blocks(named(), budget: TextBudget(characters: 40 + characters, lines: 9))[0].runs
            let text = runs.map(\.text).joined()
            let links = runs.filter { $0.link != nil }.map(\.text)
            // Of a link that is not at the cut nothing is taken.
            if text.hasPrefix("first and ") { XCTAssertEqual(links.first, "first", "after \(characters)") }
            let isWhole = text.contains("(other.example)")
            XCTAssertEqual(links.contains("example"), isWhole, "after \(characters)")
            XCTAssertEqual(links.contains { "shop.".hasPrefix($0) }, isWhole, "after \(characters)")
            XCTAssertTrue(runs.allSatisfy { ($0.role == .link) == ($0.link != nil) })
            XCTAssertEqual(text.hasSuffix("…"), characters < length)
        }
        // Its words stay.
        let cut = blocks(named(), budget: TextBudget(characters: 40 + "first and shop.example (o".count, lines: 9))
        XCTAssertEqual(cut.plain, "first and shop.example (o…")
    }

    func testACutByLinesOrRunsTakesTheLinkToo() {
        let lines = blocks(
            R.block(.paragraph, R.span("shop.example", link: "https://other.example/"), R.span("\n(other.example)")),
            budget: TextBudget(characters: 500, lines: 1))
        XCTAssertEqual(lines[0].runs, [RichRun("shop.example"), RichRun("…")])
        for room in 0...4 {
            var spans = (0..<(1000 - room)).map { R.span("a", bold: $0.isMultiple(of: 2)) }
            spans += named().spans.dropFirst(2)
            let runs = blocks(TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans))[0].runs
            XCTAssertEqual(
                runs.contains { $0.link != nil }, runs.contains { $0.text.hasPrefix(" (other.example)") }, "\(room)")
        }
    }

    func testNoTextOfAMessageTurnsRoundWhatFollowsIt() {
        let turns = "\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}\u{2066}\u{2067}\u{2068}\u{2069}"
        let text = RichText(blocks: [R.block(.paragraph, R.span("a\(turns)b"))])
        let row = R.row(
            R.rich(
                R.block(.paragraph, R.span(turns), R.span("c", link: "https://a.example/"), R.span("d\(turns)")),
                R.block(.code(language: nil), R.span("\(turns)e")), R.block(.paragraph, R.span(turns))),
            attachments: [
                R.image(caption: text),
                Attachment(
                    depth: 0,
                    content: .quote(
                        author: "Priya", avatarUrl: nil, tsMs: nil, text: text, messageId: nil, linkHost: nil)),
                Attachment(depth: 0, content: .card(title: "x", link: nil, author: nil, text: text, linkHost: nil)),
            ])
        let face = RowValue(row, in: R.context()).face(startsGroup: true)
        let said = strings(in: face).joined().unicodeScalars
        XCTAssertFalse(said.contains { turns.unicodeScalars.contains($0) })
        XCTAssertEqual(face.text.plain, "cd\ne\n")
        XCTAssertEqual(face.text[2].runs, [])
        XCTAssertEqual(face.attachments.compactMap { $0.file?.caption.plain ?? $0.quote?.text.plain }, ["ab", "ab"])
        // Marks that only say how the letters beside them stand are kept.
        let marks = "a\u{200E}b\u{200F}c\u{061C}d"
        XCTAssertEqual(Array(body(R.plain(marks)).text.plain.unicodeScalars), Array(marks.unicodeScalars))
    }

    // MARK: Spoilers

    func testACoveredBlockOfCodeSaysNoLanguage() {
        let row = R.row(
            R.rich(
                R.block(.code(language: "the lamp"), R.span("x", spoiler: true)),
                R.block(.code(language: "rust"), R.span("y"))))
        let value = RowValue(row, in: R.context())
        let covered = value.face(startsGroup: true)
        XCTAssertEqual(covered.text.map(\.kind), [.code(language: nil), .code(language: "rust")])
        XCTAssertFalse(strings(in: covered).contains { $0.contains("lamp") })
        let shown = value.face(startsGroup: true, showsSpoilers: true)
        XCTAssertEqual(shown.text[0].kind, .code(language: "the lamp"))
        XCTAssertTrue(shown.spoken.label.contains("the lamp, x"))
    }

    func testTheCardsOfACoveredLinkAreCoveredWithIt() {
        let hidden = "https://hidden.example/lamp"
        let caption = RichText(blocks: [R.block(.paragraph, R.span("it", spoiler: true, link: "https://b.example/2"))])
        let row = R.row(
            // Of a user's name the facade's card says nothing.
            R.rich(
                R.block(
                    .paragraph, R.span("lamp", spoiler: true, link: "https://maya@hidden.example/lamp"),
                    R.span("open", link: "https://open.example/"))),
            attachments: [
                R.preview(url: hidden, title: "A lamp"), R.preview(url: "https://open.example/", title: "Open"),
                R.image(caption: caption), R.card(title: "lamp two", link: "https://b.example/2"),
                R.image(name: "lamp.png", depth: 1), R.card(title: "No link"),
            ])
        let value = RowValue(row, in: R.context())
        let covered = value.face(startsGroup: true)
        XCTAssertFalse(strings(in: covered).contains { $0.contains("lamp") || $0.contains("b.example") })
        XCTAssertEqual(covered.attachments.map { $0.card?.title }, ["Open", nil, "No link"])
        XCTAssertEqual(covered.spoken.actions.map(\.name).last, "Spoiler — tap to reveal")
        let shown = value.face(startsGroup: true, showsSpoilers: true)
        XCTAssertEqual(shown.attachments.map { $0.card?.title }, ["A lamp", "Open", nil, "lamp two", "No link"])
        XCTAssertEqual(shown.attachments[3].children.count, 1)
    }

    func testTheCardOfACoveredLinkThatWasCutIsCoveredToo() {
        let hidden = "https://hidden.example/"
        let long = String(repeating: "a", count: 12_000 - 40 - 2)
        let row = R.row(
            R.rich(R.block(.paragraph, R.span(long), R.span("the lamp", spoiler: true, link: hidden))),
            attachments: [R.preview(url: hidden, title: "A lamp")])
        let value = RowValue(row, in: R.context())
        XCTAssertEqual(value.face(startsGroup: true).attachments, [])
        XCTAssertEqual(value.face(startsGroup: true, showsSpoilers: true).attachments.count, 1)
    }

    func testNothingOfACoveredSpoilerIsInTheFaceAndOnATapAllOfItIs() {
        let long = String(repeating: "secret", count: 50)
        let row = R.row(
            R.rich(
                R.block(
                    .paragraph, R.span("see "), R.span("ab", spoiler: true),
                    R.span("cd", bold: true, spoiler: true, link: "https://hidden.example/x"), R.span(" and "),
                    R.span(long, spoiler: true))),
            attachments: [
                R.image(caption: RichText(blocks: [R.block(.paragraph, R.span("hush", spoiler: true))])),
                R.quote(id: "q"),
            ])
        let value = RowValue(row, in: R.context())
        let covered = value.face(startsGroup: true)
        XCTAssertEqual(covered.text.plain, "see ████ and " + String(repeating: "█", count: 20))
        XCTAssertEqual(covered.text[0].runs.map(\.role), [.plain, .covered, .plain, .covered])
        XCTAssertEqual(covered.text[0].runs[1].style, [])
        XCTAssertEqual(covered.attachments[0].file?.caption.plain, "████")
        for word in ["ab", "cd", "secret", "hidden", "hush"] {
            XCTAssertFalse(strings(in: covered).contains { $0.contains(word) }, "in the covered face")
        }
        XCTAssertEqual(covered.spoken.actions.map(\.kind), [.uncover])

        let shown = value.face(startsGroup: true, showsSpoilers: true)
        XCTAssertEqual(shown.text.plain, "see abcd and " + long)
        XCTAssertEqual(shown.attachments[0].file?.caption.plain, "hush")
        XCTAssertEqual(shown.spoken.actions.map(\.name), ["Link: cd", "Jump to message (Priya)"])
        XCTAssertTrue(shown.spoken.label.contains("see abcd and secret"))
    }

    func testARowWithoutASpoilerHasNoOtherFace() {
        let value = RowValue(R.row(), in: R.context())
        XCTAssertEqual(value.face(startsGroup: true, showsSpoilers: true), value.face(startsGroup: true))
    }

    // MARK: What a text may take

    func testATextOverTheBudgetEndsWithADotsRunAndTheNote() {
        let face = body(R.plain(String(repeating: "a", count: 256 * 1024)))
        // The block costs its line.
        XCTAssertEqual(face.text.plain, String(repeating: "a", count: 12_000 - 40) + "…")
        XCTAssertEqual(face.names, ["header", "text", "note"])
        XCTAssertEqual(face.notes, ["This message is too long: only its beginning is shown."])
    }

    func testATextThatJustFitsIsNotCut() {
        let face = body(R.plain(String(repeating: "a", count: 12_000 - 40)))
        XCTAssertEqual(face.text.plain.count, 12_000 - 40)
        XCTAssertEqual(face.names, ["header", "text"])
    }

    func testTheNoteStandsOnceForWhatTheFacadeCut() {
        XCTAssertEqual(body(R.rich(R.block(.paragraph, R.span("start")), cut: true)).notes.count, 1)
        let both = R.rich(R.block(.paragraph, R.span(String(repeating: "a", count: 20_000))), cut: true)
        let row = R.row(both, attachments: [R.image(caption: R.text(String(repeating: "c", count: 20_000)))])
        XCTAssertEqual(RowValue(row, in: R.context()).face(startsGroup: true).notes.count, 1)
    }

    func testLinesAreBoundedLikeCharacters() {
        // Within one block, as in code.
        for lineBreak in ["\n", "\r\n", "\r", "\u{2028}", "\u{85}"] {
            let text = String(repeating: "x" + lineBreak, count: 3000)
            let face = body(R.rich(R.block(.code(language: nil), R.span(text))))
            XCTAssertEqual(face.text.plain.unicodeScalars.filter { $0 == "x" }.count, 300)
            XCTAssertEqual(face.notes.count, 1)
        }
        // In many runs.
        let spans = (0..<3000).map { R.span("\n", bold: $0.isMultiple(of: 2)) }
        let many = blocks(TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans))
        XCTAssertLessThanOrEqual(many.plain.filter { $0 == "\n" }.count, 300)
        // Empty blocks.
        let empty = [TextBlock](repeating: R.block(.paragraph), count: 20_000)
        let face = body(.rich(text: RichText(blocks: empty + [R.block(.paragraph, R.span("end"))]), textCut: false))
        XCTAssertEqual(face.text.count, 300)
        XCTAssertEqual(face.text.last?.runs, [RichRun("…")])
    }

    func testTheNumberOfRunsIsBounded() {
        let spans = (0..<20_000).map { R.span("x", bold: $0.isMultiple(of: 2)) }
        let runs = blocks(TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans))[0].runs
        XCTAssertEqual(runs.count, 1001)
        XCTAssertEqual(runs.last, RichRun("…"))
    }

    func testARuleIsNoPlaceForTheDots() {
        let rules = [TextBlock](repeating: R.block(.rule), count: 400)
        var budget = TextBudget.body
        let out = RichRules.blocks(RichText(blocks: rules), in: R.context(), budget: &budget)
        XCTAssertEqual(out.last, RichBlock(.paragraph, [RichRun("…")]))
        XCTAssertEqual(out.count, 301)
    }

    func testACutSplitsNoCharacter() {
        func cut(_ text: String, _ units: Int) -> String {
            var budget = TextBudget(characters: units, lines: 10)
            let kept = budget.take(text)
            XCTAssertTrue(budget.isCut)
            return kept
        }
        XCTAssertEqual(cut("😀😀😀", 5), "😀😀")
        XCTAssertEqual(cut("a👩‍👩‍👧b", 6), "a")
        XCTAssertEqual(cut("ae\u{301}b", 2), "a")
        XCTAssertEqual(cut("a🇩🇪🇫🇷", 7), "a🇩🇪")
        XCTAssertEqual(cut("ab", 1), "a")
        XCTAssertEqual(cut("ab", 0), "")
        // A character without an end is cut all the same.
        let tower = "a" + String(repeating: "\u{301}", count: 50_000)
        XCTAssertEqual(cut(tower, 1000).unicodeScalars.count, 1000)
    }

    func testAfterACutNothingFits() {
        var budget = TextBudget(characters: 100, lines: 10)
        XCTAssertEqual(budget.take(String(repeating: "a", count: 101)).count, 100)
        XCTAssertEqual(budget.take("b"), "")
        XCTAssertFalse(budget.openBlock())
        XCTAssertFalse(budget.openRun())
    }
}
