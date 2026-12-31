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

    /// Words that name another place, and behind them or before them the true one, as the facade marks it.
    private func named(leads: Bool = false) -> TextBlock {
        let words = [
            R.span("shop.", link: "https://other.example/x"),
            R.span("example", bold: true, link: "https://other.example/x"),
        ]
        let named = leads ? [R.host("(other.example) ")] + words : words + [R.host(" (other.example)")]
        return R.block(.paragraph).with(
            [R.span("first", link: "https://first.example/"), R.span(" and ")] + named + [R.span(", he said")])
    }

    func testACutLeavesNoLinkWithoutItsTrueHost() {
        for leads in [false, true] {
            let all = blocks(named(leads: leads))
            XCTAssertEqual(all[0].runs.filter { $0.link != nil }.count, 3)
            // The block, five runs and the host, and their characters.
            let whole = 40 + 3 * 40 + 2 * 8 + 8 + all.plain.utf16.count
            for size in 0...whole {
                let runs = blocks(named(leads: leads), budget: TextBudget(size))[0].runs
                let text = runs.map(\.text).joined()
                let links = runs.filter { $0.link?.host() == "other.example" }
                XCTAssertEqual(runs.filter { $0.role == .linkHost }.map(\.text), hosts(leads, text), "of \(size)")
                if !links.isEmpty { XCTAssertTrue(text.contains("(other.example)"), "of \(size)") }
                if text.contains("other"), text.contains("sh") { XCTAssertFalse(links.isEmpty, "of \(size)") }
                XCTAssertTrue(runs.allSatisfy { ($0.role == .link) == ($0.link != nil) })
                // Of a link that is not at the cut nothing is taken.
                XCTAssertEqual(runs.first?.link != nil, text.hasPrefix("first "), "of \(size)")
                XCTAssertEqual(text.hasSuffix("…"), size < whole, "of \(size)")
            }
        }
        // The host stands behind what is left of its words.
        let size = 40 + 45 + 13 + 24 + 45 + 43
        XCTAssertEqual(blocks(named(), budget: TextBudget(size)).plain, "first and shop.exa (other.example)…")
    }

    /// Whole, or not there.
    private func hosts(_ leads: Bool, _ text: String) -> [String] {
        text.contains("(") ? [leads ? "(other.example) " : " (other.example)"] : []
    }

    /// The facade read the whole word when it named no host.
    func testALinkInAWordThatIsCutIsWordsAlone() {
        let link = R.span("docs.", link: "https://docs.example/")
        /// The words that are left a link, of a text with room for the first link and as much more.
        func links(_ room: Int, _ spans: TextSpan...) -> [String] {
            let runs = blocks(R.block(.paragraph).with([link] + spans), budget: TextBudget(40 + 45 + room))[0].runs
            XCTAssertEqual(runs.last, RichRun("…"))
            return runs.filter { $0.link != nil }.map(\.text)
        }
        XCTAssertEqual(links(8 + 4, R.span("bank.example")), [])
        XCTAssertEqual(links(8 + 5 + 8 + 2, R.span("bank."), R.span("example", bold: true)), [])
        XCTAssertEqual(links(8 + 5, R.span(" bank.example")), ["docs."])
        XCTAssertEqual(links(8 + 6, R.span("bank. example")), ["docs."])
        // Right behind it, by a line and by a run.
        XCTAssertEqual(links(8, R.span("\n")), [])
        XCTAssertEqual(links(39, R.span("a", mention: MentionRef(kind: .user, target: "a"))), [])
        // All of the links in it, and all words of one.
        let see = R.span("see ", link: "https://a.example/")
        let notes = R.span("notes", bold: true, link: "https://a.example/")
        XCTAssertEqual(links(40 + 3, notes), [])
        XCTAssertEqual(links(44 + 40 + 3, see, notes), ["docs."])
        XCTAssertEqual(links(9 + 44 + 40 + 3, R.span(" "), see, notes), ["docs."])
        // The cut word begins behind its space.
        XCTAssertEqual(links(9 + 44 + 8 + 2, R.span(" "), see, R.span("notes")), ["docs.", "see "])
        // A space that parts no words to the facade.
        XCTAssertEqual(links(8 + 4, R.span("\u{2009}bank.example")), [])
    }

    /// The host behind the words that are cut is not that of a link before them in the same word.
    func testAHostKeepsOnlyItsOwnLinkInAWordThatIsCut() {
        let (evil, good) = ("https://evil.example/", "https://github.example/")
        func links(_ words: String, leads: Bool = false, room: Int) -> [String?] {
            let label = R.span(words, link: good)
            let host = R.host(leads ? "(github.example) " : " (github.example)")
            // In a message of ordinary length.
            let mention = R.span("@bob", mention: MentionRef(kind: .user, target: "bob"))
            var spans = (0..<221).flatMap { _ in [mention, R.span(" ")] }
            let left = 12_000 - 40 - 221 * (44 + 9) - (40 + 7) - (8 + 17) - (40 + room)
            spans += [R.span(String(repeating: "a", count: left - 9) + " "), R.span("github.", link: evil)]
            spans += leads ? [host, label] : [label, host]
            let face = body(.rich(text: RichText(blocks: [R.block(.paragraph).with(spans)]), textCut: false))
            let runs = face.text[0].runs
            XCTAssertEqual(runs.last, RichRun("…"))
            XCTAssertEqual(runs.filter { $0.role == .linkHost }.count, 1)
            let ways = face.spoken.ways.filter { $0.kind != .person("bob") }.count
            XCTAssertEqual(ways, runs.filter { $0.link != nil }.count)
            return runs.filter { $0.link != nil }.map(\.text)
        }
        XCTAssertEqual(links("comlogin,bank.example", room: 3), ["com"])
        XCTAssertEqual(links("comlogin,bank.example", leads: true, room: 3), ["com"])
        // The word that is cut is another one.
        XCTAssertEqual(links("com login,bank.example", room: 6), ["github.", "com lo"])
        // Behind the host the word goes on.
        let runs = blocks(
            R.block(
                .paragraph, R.span("github.", link: evil), R.span("com", link: good), R.host(" (github.example)"),
                R.span("login")), budget: TextBudget(40 + 47 + 25 + 43 + 8 + 2))[0].runs
        XCTAssertEqual(runs.map(\.text), ["github.", "com", " (github.example)", "lo", "…"])
        XCTAssertEqual(runs.map { $0.link != nil }, [false, true, false, false, false])
    }

    func testATimeThatIsCutStaysAsItCame() {
        let time = R.span("fallback", timestampMs: R.at)
        XCTAssertEqual(blocks(R.block(.paragraph, time), budget: TextBudget(40 + 40 + 4)).plain, "fall…")
        XCTAssertEqual(blocks(R.block(.paragraph, time), budget: TextBudget(40 + 40 + 8)).plain, "21 Dec 2026 at 10:30")
    }

    func testAHostWithoutWordsOfItsLinkIsNotDrawn() {
        let host = R.host(" (a.example)")
        for words in ["", "\u{202E}"] {
            let link = R.span(words, link: "https://a.example/")
            XCTAssertEqual(blocks(R.block(.paragraph, R.span("a"), link, host, R.span("b"))).plain, "ab")
        }
    }

    func testAHostIsNeverOneRunWithTheWordsBesideIt() {
        let link = R.span("docs", link: "https://a.example/")
        let runs = blocks(
            R.block(.paragraph, link, R.host(" (a.example)"), R.span(" (b.example)"), R.host("(c.example) "), link))[0]
            .runs
        XCTAssertEqual(runs.map(\.role), [.link, .linkHost, .plain, .linkHost, .link])
        XCTAssertEqual(runs.map(\.text), ["docs", " (a.example)", " (b.example)", "(c.example) ", "docs"])
    }

    /// The words of a link end where a spoiler begins or ends, and each part has a host of its own on its side. The
    /// runs are as the facade gives them (`a_host_stands_on_the_side_of_its_link` in its `dto/rich.rs`).
    func testAHostStandsOnTheSideOfItsLink() {
        let address = "https://evil.example/"
        let host = R.host(" (evil.example)")
        let hiddenHost = R.host(" (evil.example)", spoiler: true)
        let (bank, docs) = (R.span("bank.example", link: address), R.span("docs", link: address))
        let hidden = R.span("github.com", spoiler: true, link: address)
        let bob = R.span("@bob", spoiler: true, mention: MentionRef(kind: .user, target: "bob"))
        /// What is drawn, the links among it, and the names of the ways to them, while the spoilers are covered.
        func covered(_ spans: TextSpan...) -> (texts: [String], links: [String], ways: [String]) {
            let row = R.row(.rich(text: RichText(blocks: [R.block(.paragraph).with(spans)]), textCut: false))
            let value = RowValue(row, in: R.context())
            let shown = value.face(startsGroup: true, showsSpoilers: true)
            XCTAssertEqual(shown.text[0].runs.map(\.text), spans.map(\.text))
            XCTAssertEqual(shown.text[0].runs.filter { $0.link != nil }.count, spans.filter { $0.link != nil }.count)
            let face = value.face(startsGroup: true, showsSpoilers: false)
            let runs = face.text[0].runs
            return (
                runs.map(\.text), runs.filter { $0.link != nil }.map(\.text),
                face.spoken.ways.filter { $0.kind != .uncover }.map(\.name)
            )
        }
        func bar(_ length: Int) -> String { String(repeating: "█", count: length) }
        // A link beside a bar stays one, with its host.
        var seen = covered(bank, host, bob)
        XCTAssertEqual(seen.texts, ["bank.example", " (evil.example)", bar(4)])
        XCTAssertEqual(seen.links, ["bank.example"])
        XCTAssertEqual(seen.ways, ["Link: bank.example (evil.example)"])
        seen = covered(bob, bank, host)
        XCTAssertEqual(seen.texts, [bar(4), "bank.example", " (evil.example)"])
        XCTAssertEqual(seen.ways, ["Link: bank.example (evil.example)"])
        // One address on both sides: each part has its own host, and the one under the bar is not seen.
        seen = covered(docs, host, hidden, hiddenHost)
        XCTAssertEqual(seen.texts, ["docs", " (evil.example)", bar(RichRules.longestBar)])
        XCTAssertEqual(seen.ways, ["Link: docs (evil.example)"])
        seen = covered(hidden, hiddenHost, docs, host)
        XCTAssertEqual(seen.texts, [bar(RichRules.longestBar), "docs", " (evil.example)"])
        XCTAssertEqual(seen.ways, ["Link: docs (evil.example)"])
        // The covered part alone needed one: it does not stand for the other.
        seen = covered(docs, hidden, hiddenHost)
        XCTAssertEqual(seen.texts, ["docs", bar(RichRules.longestBar)])
        XCTAssertEqual(seen.ways, ["Link: docs"])
        // Before its words.
        let (before, hiddenBefore) = (R.host("(evil.example) "), R.host("(evil.example) ", spoiler: true))
        seen = covered(before, bank, hiddenBefore, hidden)
        XCTAssertEqual(seen.texts, ["(evil.example) ", "bank.example", bar(RichRules.longestBar)])
        XCTAssertEqual(seen.ways, ["Link: bank.example (evil.example)"])
    }

    /// Each part of a link that a spoiler parts keeps its own host at a cut, or is words alone.
    func testACutLeavesNoPartOfALinkWithoutItsHost() {
        let address = "https://evil.example/"
        let hidden = R.span("bank.example", spoiler: true, link: address)
        let hiddenHost = R.host(" (evil.example)", spoiler: true)
        let both = [R.span("github.com", link: address), R.host(" (evil.example)"), hidden, hiddenHost]
        // The first part needs none in the whole word: when that is cut, the host of the other is not its own.
        let one = [R.span("docs.", link: address), hidden, hiddenHost, R.span("login")]
        for (spans, needs) in [(both, [true, true]), (one, [false, true])] {
            let block = R.block(.paragraph).with(spans)
            let whole = 40 + 2 * 40 + 2 * 8 + spans.map(\.text.utf16.count).reduce(0, +)
            var sizes = 0
            for size in 0...whole {
                let runs = blocks(block, budget: TextBudget(size)).first?.runs ?? []
                let isCut = size < whole
                XCTAssertEqual(runs.last?.text == "…", isCut, "of \(size)")
                for (index, run) in runs.enumerated() {
                    if run.link != nil, isCut || needs[run.isSpoiler ? 1 : 0] {
                        let host = index + 1 < runs.count ? runs[index + 1] : nil
                        XCTAssertEqual(host?.role, .linkHost, "of \(size)")
                        XCTAssertEqual(host?.isSpoiler, run.isSpoiler, "of \(size)")
                    }
                    if run.role == .linkHost {
                        XCTAssertNotNil(runs[index - 1].link, "of \(size)")
                        XCTAssertEqual(runs[index - 1].isSpoiler, run.isSpoiler, "of \(size)")
                    }
                }
                sizes += runs.contains { $0.link != nil && $0.isSpoiler } ? 1 : 0
            }
            XCTAssertGreaterThan(sizes, 1)
        }
    }

    func testAHostIsDrawnInItsOwnOrder() {
        let runs = blocks(
            R.block(
                .paragraph, R.span("שלום", link: "https://2.b.example/"), R.host(" (2.b.example)"),
                R.host("(2.b.example) "), R.span("שלום", link: "https://2.b.example/")))[0].runs
        XCTAssertEqual(
            runs.map(\.drawn), ["שלום", " \u{2066}(2.b.example)\u{2069}", "\u{2066}(2.b.example)\u{2069} ", "שלום"])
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
        XCTAssertEqual(covered.spoken.ways.map(\.name).last, "Spoiler — tap to reveal")
        let shown = value.face(startsGroup: true, showsSpoilers: true)
        XCTAssertEqual(shown.attachments.map { $0.card?.title }, ["A lamp", "Open", nil, "lamp two", "No link"])
        XCTAssertEqual(shown.attachments[3].children.count, 1)
    }

    func testTheCardOfACoveredLinkThatWasCutIsCoveredToo() {
        let hidden = "https://hidden.example/"
        let long = String(repeating: "a", count: 12_000 - 40 - 40 - 2)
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
        XCTAssertEqual(covered.spoken.ways.map(\.kind), [.uncover])

        let shown = value.face(startsGroup: true, showsSpoilers: true)
        XCTAssertEqual(shown.text.plain, "see abcd and " + long)
        XCTAssertEqual(shown.attachments[0].file?.caption.plain, "hush")
        XCTAssertEqual(shown.spoken.ways.map(\.name), ["Open picture", "Link: cd", "Jump to message (Priya)"])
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
        for (lineBreak, kept) in [("\n", 292), ("\r\n", 285), ("\r", 292), ("\u{2028}", 292), ("\u{85}", 292)] {
            let text = String(repeating: "x" + lineBreak, count: 3000)
            let face = body(R.rich(R.block(.code(language: nil), R.span(text))))
            XCTAssertEqual(face.text.plain.unicodeScalars.filter { $0 == "x" }.count, kept)
            XCTAssertEqual(face.notes.count, 1)
        }
        // In many runs.
        let spans = (0..<3000).map { R.span("\n", bold: $0.isMultiple(of: 2)) }
        let many = blocks(TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans))
        XCTAssertEqual(many.plain.filter { $0 == "\n" }.count, 249)
        // Empty blocks.
        let empty = [TextBlock](repeating: R.block(.paragraph), count: 20_000)
        let face = body(.rich(text: RichText(blocks: empty + [R.block(.paragraph, R.span("end"))]), textCut: false))
        XCTAssertEqual(face.text.count, 300)
        XCTAssertEqual(face.text.last?.runs, [RichRun("…")])
    }

    func testTheNumberOfRunsIsBounded() {
        let spans = (0..<20_000).map { R.span("x", bold: $0.isMultiple(of: 2)) }
        let runs = blocks(TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans))[0].runs
        XCTAssertEqual(runs.count, 1330)
        XCTAssertEqual(runs.last, RichRun("…"))
        let links = (0..<20_000).map { R.span("x", link: "https://a.example/\($0)") }
        XCTAssertEqual(blocks(R.block(.paragraph).with(links))[0].runs.count, 292)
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
            var budget = TextBudget(units)
            let kept = budget.take(text)
            XCTAssertTrue(budget.isCut)
            return kept
        }
        XCTAssertEqual(cut("😀😀😀", 5), "😀😀")
        XCTAssertEqual(cut("a👩‍👩‍👧b", 6), "a")
        XCTAssertEqual(cut("ae\u{301}b", 2), "a")
        XCTAssertEqual(cut("a🇩🇪🇫🇷", 7), "a🇩🇪")
        XCTAssertEqual(cut("ab", 1), "a")
        // Nobody sees these two as one.
        XCTAssertEqual(Array(cut("a\r\nb", 41).unicodeScalars), ["a", "\r"])
        XCTAssertEqual(cut("ab", 0), "")
        // A character without an end is cut all the same.
        let tower = "a" + String(repeating: "\u{301}", count: 50_000)
        XCTAssertEqual(cut(tower, 1000).unicodeScalars.count, 1000)
    }

    func testAfterACutNothingFits() {
        var budget = TextBudget(100)
        XCTAssertEqual(budget.take(String(repeating: "a", count: 101)).count, 100)
        XCTAssertEqual(budget.take("b"), "")
        XCTAssertFalse(budget.openBlock())
        XCTAssertFalse(budget.openRun(isMore: false, isFirst: false))
    }
}
