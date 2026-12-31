import Foundation
import XCTest

@testable import RustketKit

/// The third-party notices cut into blocks: nothing lost or in another order, no block over the limit. The cases of
/// Android's `NoticeBlocksTest`, and more.
final class NoticeBlocksTests: XCTestCase {
    /// The text as the blocks give it back.
    private func join(_ blocks: [NoticeBlock]) -> String {
        blocks.enumerated().map { index, block in
            let before: String
            switch block.joint {
            case .paragraph: before = "\n\n"
            case .line: before = "\n"
            case .none: before = ""
            }
            return (index > 0 ? before : "") + block.text
        }.joined()
    }

    /// Runs of blank lines as one, none at either end.
    private func normal(_ text: String) -> String {
        text.replacingOccurrences(of: "\r\n", with: "\n").replacing(#/\n{2,}/#, with: "\n\n")
            .trimmingCharacters(in: CharacterSet(charactersIn: "\n"))
    }

    @discardableResult
    private func check(_ text: String, most: Int = NoticeBlocks.most, line: UInt = #line) -> [NoticeBlock] {
        let blocks = NoticeBlocks.split(text, most: most)
        XCTAssertTrue(join(blocks) == normal(text), "another text", line: line)
        // One that is cut in two would count twice.
        let between = blocks.dropFirst().map { [.paragraph: 2, .line: 1, .none: 0][$0.joint] ?? 0 }
        let count = (blocks.map(\.text.count) + between).reduce(0, +)
        XCTAssertEqual(count, normal(text).count, "a character is cut", line: line)
        for block in blocks {
            XCTAssertLessThanOrEqual(block.text.utf16.count, most, line: line)
            XCTAssertFalse(block.text.isEmpty, line: line)
        }
        return blocks
    }

    func testAnEmptyTextHasNoBlocks() {
        XCTAssertEqual(NoticeBlocks.split(""), [])
        XCTAssertEqual(NoticeBlocks.split("\n\n\n"), [])
        XCTAssertEqual(NoticeBlocks.split("\r\n\r\n"), [])
    }

    func testBlankLinesSeparateBlocksAndRunsOfThemCountAsOne() {
        let blocks = check("\n\nTitle\n-----\n\n\n\nfirst line\nsecond line\n\nlast\n")
        XCTAssertEqual(blocks.map(\.text), ["Title\n-----", "first line\nsecond line", "last"])
        XCTAssertEqual(blocks.map(\.joint), [.paragraph, .paragraph, .paragraph])
    }

    func testAFileWithoutALineEnd() {
        XCTAssertEqual(check("one\n\nlast").map(\.text), ["one", "last"])
        XCTAssertEqual(check("one").map(\.text), ["one"])
    }

    func testALineOfSpacesIsContent() {
        XCTAssertEqual(NoticeBlocks.split("a\n   \nb"), [NoticeBlock("a\n   \nb", .paragraph)])
    }

    func testOtherLineEndsAreReadAsOne() {
        XCTAssertEqual(join(NoticeBlocks.split("a\r\nb\r\n\r\nc\r\n")), "a\nb\n\nc")
        XCTAssertEqual(join(NoticeBlocks.split("a\rb\r\rc")), "a\nb\n\nc")
    }

    func testALongBlockIsCutAtLineEnds() {
        let lines = (1...100).map { "line number \($0) of the license" }
        let blocks = check(lines.joined(separator: "\n"), most: 200)
        XCTAssertGreaterThan(blocks.count, 10)
        XCTAssertEqual(blocks.dropFirst().first?.joint, .line)
        for block in blocks {
            XCTAssertTrue(block.text.components(separatedBy: "\n").allSatisfy(lines.contains))
        }
    }

    func testATextWithoutBlankLines() {
        let blocks = check((1...3000).map { "Copyright (c) \($0) someone" }.joined(separator: "\n"))
        XCTAssertGreaterThan(blocks.count, 1)
        XCTAssertTrue(blocks.dropFirst().allSatisfy { $0.joint == .line })
    }

    func testALineLongerThanTheLimitIsCutWithinIt() {
        // A character of two units at 29 and 30, one of seven and one with an accent of its own.
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F466}"
        let long = String(repeating: "x", count: 29) + "\u{1F600}" + String(repeating: "y", count: 7) + family
        let accents = String(repeating: "e\u{301}", count: 12)
        for text in [long, accents, "x" + accents] {
            let blocks = check("a\n\(text)\nb\n\nc", most: 10)
            XCTAssertTrue(blocks.contains { $0.joint == .none })
        }
    }

    func testOneLongLine() {
        let blocks = check(String(repeating: "word ", count: 20_000))
        XCTAssertEqual(blocks.count, 25)
        XCTAssertTrue(blocks.dropFirst().allSatisfy { $0.joint == .none })
    }

    /// It cannot be cut, and nothing waits for ever.
    func testACharacterLongerThanTheLimit() {
        let character = "e" + String(repeating: "\u{301}", count: 20)
        XCTAssertEqual(NoticeBlocks.split(character, most: 10).map(\.text), [character])
        XCTAssertEqual(NoticeBlocks.split("a\(character)b", most: 10).map(\.text), ["a", character, "b"])
    }

    // Titles

    func testTheTitlesOfTheGenerator() {
        let (thin, thick) = (String(repeating: "-", count: 78), String(repeating: "=", count: 78))
        let text = """
            Software in the app
            ===================

            Words.

            \(thin)
            one 1.0 (LICENSE)
            two 2.0 (LICENSE)
            \(thin)

            \(thick)
            License texts
            \(thick)

            Not the file's own
            ==================

            \(thin)
            One line alone
            has no title.

            \(thin.dropLast())
            Of a licence itself
            \(thin.dropLast())

            \(thin)
            Of two kinds
            \(thick)

            \(thin)
            \(thin)
            """
        let titles = check(text).compactMap(\.title)
        XCTAssertEqual(titles, ["Software in the app", "one 1.0 (LICENSE)\ntwo 2.0 (LICENSE)", "License texts"])
    }

    // The file

    private func read(_ bytes: Data) async -> [String]? {
        guard case .shown(let blocks) = await NoticesFile({ bytes }).read() else { return nil }
        return blocks.map(\.text)
    }

    func testAFileIsReadOffTheMainThread() async {
        let state = await Task { @MainActor in
            await NoticesFile {
                XCTAssertFalse(Self.isOnMainThread)
                return Data("a\n\nb".utf8)
            }.read()
        }.value
        XCTAssertEqual(state, .shown([NoticeBlock("a", .paragraph), NoticeBlock("b", .paragraph)]))
    }

    private static var isOnMainThread: Bool { Thread.isMainThread }

    func testBytesThatAreNoUTF8TakeNothingElseWithThem() async {
        let words = await read(Data("one ".utf8) + [0xFF, 0xC3] + Data(" two\n\nthree".utf8))
        XCTAssertEqual(words?.count, 2)
        XCTAssertEqual(words?.first?.hasPrefix("one \u{FFFD}"), true)
        XCTAssertEqual(words?.first?.hasSuffix(" two"), true)
        XCTAssertEqual(words?.last, "three")
    }

    func testAFileThatCannotBeRead() async {
        let gone = await NoticesFile { throw CocoaError(.fileReadNoSuchFile) }.read()
        XCTAssertEqual(gone, .failed)
        // Nor one in which nothing stands.
        let empty = await NoticesFile { Data() }.read()
        XCTAssertEqual(empty, .failed)
    }

    /// Where `build-rust.sh` has made it.
    func testTheGeneratedNotices() throws {
        // <repo>/mobile/ios/RustketKitTests/Notices/NoticeBlocksTests.swift
        var folder = URL(fileURLWithPath: #filePath)
        for _ in 0..<3 { folder.deleteLastPathComponent() }
        let file = folder.appendingPathComponent("build/notices/THIRD-PARTY-NOTICES.txt")
        guard let bytes = try? Data(contentsOf: file) else { throw XCTSkip("this build has no notices") }
        let blocks = check(String(decoding: bytes, as: UTF8.self))
        XCTAssertGreaterThan(blocks.count, 100)
        XCTAssertEqual(blocks[0].title, "Third-party software in Rustket for iPhone")
        XCTAssertGreaterThan(blocks.filter { $0.title != nil }.count, 20)
    }
}
