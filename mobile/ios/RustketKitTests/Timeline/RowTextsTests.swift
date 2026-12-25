import Foundation
import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

/// How much of a message's texts a row draws, against the table that holds Android's rule too.
final class RowTextsTests: XCTestCase {
    func testHowMuchOfTheTextsIsDrawn() throws {
        let cases = try RowTextsTable.read().texts
        XCTAssertFalse(cases.isEmpty)
        XCTAssertEqual(cases.count, Set(cases.map(\.name)).count)
        let context = R.context()
        let stamp = try XCTUnwrap(context.formats.stamp(R.at))
        for test in cases {
            var budget = test.place == .body ? TextBudget.body : .attachments
            if test.opened { budget = TextBudget(test.place == .body ? 48_000 : 32_000) }
            let text = RichText(blocks: test.blocks.map { R.block(.paragraph).with($0.flatMap(\.spans)) })
            let blocks = RichRules.blocks(text, in: context, budget: &budget)
            let times = Set(test.blocks.joined().filter { $0.look == .time }.map(\.text))
            XCTAssertLessThan(times.count, 2, test.name)
            let kept = blocks.enumerated().map { index, block -> Int in
                var runs = block.runs
                if budget.isCut, index == blocks.count - 1 {
                    XCTAssertEqual(runs.popLast()?.text, RichRules.ellipsis, test.name)
                }
                var drawn = runs.map(\.text).joined()
                // What is counted of a time is its stand-in, which nobody sees.
                if let time = times.first {
                    XCTAssertTrue(drawn.hasPrefix(stamp), test.name)
                    drawn = drawn.replacingOccurrences(of: stamp, with: time)
                }
                return drawn.utf16.count
            }
            XCTAssertEqual(kept, test.kept, test.name)
            XCTAssertEqual(budget.isCut, test.cut, test.name)
        }
    }

    /// A table that says more than is read here is not passed over.
    func testAnUnknownMemberOrWordFails() throws {
        let good = """
            {"texts": [{"name": "n", "place": "body", "opened": false, "kept": [1], "cut": false,
             "blocks": [[{"text": "a", "times": 1, "as": "host", "spans": 1}]]}]}
            """
        func read(_ json: String) throws { _ = try JSONDecoder().decode(RowTextsTable.self, from: Data(json.utf8)) }
        XCTAssertNoThrow(try read(good))
        for (known, wrong) in [
            ("\"body\"", "\"title\""), ("\"host\"", "\"hosts\""), ("\"cut\": false", "\"cut\": false, \"x\": 1"),
            ("\"cut\": false,", ""), ("\"spans\": 1", "\"spans\": 1, \"x\": 1"), ("\"times\": 1,", ""),
            ("\"kept\": [1]", "\"kept\": [1.5]"), ("{\"texts\"", "{\"more\": [], \"texts\""),
        ] {
            XCTAssertThrowsError(try read(good.replacingOccurrences(of: known, with: wrong)), wrong)
        }
    }
}

private struct RowTextsTable: Decodable {
    let texts: [Case]

    static func read() throws -> RowTextsTable {
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: RowTextsTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("row-texts.json"))
        return try JSONDecoder().decode(RowTextsTable.self, from: data)
    }

    private enum Member: String, CodingKey, CaseIterable { case texts }

    init(from decoder: Decoder) throws {
        texts = try decoder.members(Member.self).decode([Case].self, forKey: .texts)
    }

    struct Case: Decodable {
        enum Place: String, Decodable { case body, attachments }

        let name: String
        let place: Place
        let opened: Bool
        let blocks: [[Piece]]
        let kept: [Int]
        let cut: Bool

        private enum Member: String, CodingKey, CaseIterable { case name, place, opened, blocks, kept, cut }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            place = try members.decode(Place.self, forKey: .place)
            opened = try members.decode(Bool.self, forKey: .opened)
            blocks = try members.decode([[Piece]].self, forKey: .blocks)
            kept = try members.decode([Int].self, forKey: .kept)
            cut = try members.decode(Bool.self, forKey: .cut)
        }
    }

    struct Piece: Decodable {
        enum Look: String, Decodable { case text, link, host, mention, spoiler, time }

        let text: String
        let look: Look
        private let count: Int

        private enum Member: String, CodingKey, CaseIterable { case text, times, `as`, spans }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            let one = try members.decode(String.self, forKey: .text)
            text = String(repeating: one, count: try members.decode(Int.self, forKey: .times))
            look = try members.decode(Look.self, forKey: .as)
            count = try members.decode(Int.self, forKey: .spans)
        }

        var spans: [TextSpan] {
            let span =
                switch look {
                case .text: R.span(text)
                case .link: R.span(text, link: "https://example.com")
                case .host: R.host(text)
                case .mention: R.span(text, mention: MentionRef(kind: .user, target: String(text.dropFirst())))
                case .spoiler: R.span(text, spoiler: true)
                case .time: R.span(text, timestampMs: R.at)
                }
            return [TextSpan](repeating: span, count: count)
        }
    }
}
