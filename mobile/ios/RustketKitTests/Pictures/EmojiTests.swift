import Foundation
import Observation
import RustketCore
import XCTest

@testable import RustketKit

/// The server's own emoji of a row. A picture here is the text of its bytes.
@MainActor
final class EmojiTests: XCTestCase {
    private let clock = ManualClock()
    private let server = FakePictures()
    private var loader: PictureLoader<String>!
    private var row: RowPictures<String>!
    private let tea = EmojiLook(address: "/tea")
    private let big = EmojiLook(address: "/tea", isBig: true)

    override func setUp() async throws {
        row = RowPictures()
        loader = PictureLoader(
            clock: clock.model,
            .emoji(size: \.utf8.count) { asset, pixels in
                let text = String(decoding: asset.bytes, as: UTF8.self)
                return text.hasPrefix("odd") ? nil : "\(pixels) \(text)"
            })
        loader.connect { [server] in try await server.fetch($0, $1) }
    }

    override func tearDown() async throws {
        server.openAll()
        row = nil
        loader.close()
        loader = nil
    }

    private func look(
        _ emoji: EmojiLook, large: Bool = false, row: RowPictures<String>? = nil
    ) -> PictureLoader<String>.Look {
        (row ?? self.row).emoji.look(emoji, inLargestText: large, from: loader, server: "s1")
    }

    private func shows(_ emoji: EmojiLook, _ wanted: PictureShown, large: Bool = false) async throws {
        try await waitUntil("\(wanted)") { look(emoji, large: large).shown == wanted }
    }

    private func settled(_ count: Int) async throws {
        try await waitUntil("\(count) downloads, there are \(server.asked.count)") {
            server.asked.count == count && server.inside == 0
        }
        try await quietWindow(0.05)
        XCTAssertEqual(server.asked.count, count)
    }

    func testTheKindHasASmallMemoryAndNoLetters() async throws {
        let kind = PictureKind<String>.emoji(size: \.utf8.count) { _, _ in "" }
        XCTAssertEqual(kind.limit, 8 << 20)
        XCTAssertFalse(kind.takesLetters)
        let letter = LetterAvatar(background: 0, foreground: 0, text: "M")
        server.answer("/tea", Records.asset("<svg/>", type: "image/svg+xml", letter: letter))
        try await shows(tea, .file)
    }

    func testThereAreTwoSizes() async throws {
        XCTAssertEqual(EmojiSize.allCases.map(\.pixels), [108, 216])
        for (emoji, large, pixels) in [(tea, false, 108), (big, false, 216), (tea, true, 216), (big, true, 216)] {
            try await waitUntil("its own size") {
                guard case .there(.picture(let text)) = look(emoji, large: large) else { return false }
                return text == "\(pixels) s1 /tea"
            }
        }
        try await settled(2)
    }

    /// In its words and as a reaction, or ten times.
    func testOneAddressOfARowIsOneWish() async throws {
        server.hold("/tea")
        for _ in 0..<10 { _ = look(tea) }
        try await waitUntil("under way") { server.inside == 1 }
        XCTAssertEqual(loader.wanted, 1)
        server.open("/tea")
        try await shows(tea, .bitmap)
        try await settled(1)
    }

    func testARowWithoutThemHasNothingOfThem() async throws {
        row.keep([], inLargestText: false)
        row.comesBack()
        row.leave()
        XCTAssertFalse(row.hasAskedForEmoji)
        _ = look(tea)
        XCTAssertTrue(row.hasAskedForEmoji)
    }

    func testOneThatFailedComesWhenTheAccountIsReachable() async throws {
        server.fail("/tea", FfiError.Timeout)
        try await shows(tea, .failed)
        XCTAssertEqual(clock.waits, [])
        server.fail("/tea", nil)
        loader.retry("s2")
        XCTAssertEqual(look(tea).shown, .failed)
        loader.retry("s1")
        try await shows(tea, .bitmap)
        try await settled(2)
    }

    /// Nobody sees an empty place in which words stood.
    func testTheWordsStayWhileItIsAskedForAgain() async throws {
        server.fail("/tea", FfiError.Timeout)
        try await shows(tea, .failed)
        for count in 2...3 {
            server.hold("/tea")
            loader.retry("s1")
            try await waitUntil("under way") { server.inside == 1 }
            XCTAssertEqual(server.asked.count, count)
            XCTAssertEqual(look(tea).shown, .failed)
            row.keep([tea], inLargestText: false)
            XCTAssertEqual(look(tea).shown, .failed)
            server.open("/tea")
            try await settled(count)
            XCTAssertEqual(look(tea).shown, .failed)
        }
        // The size of the text changes: the words stay in the other one too.
        server.hold("/tea")
        row.keep([tea], inLargestText: true)
        XCTAssertEqual(look(tea, large: true).shown, .failed)
        server.fail("/tea", nil)
        server.open("/tea")
        loader.retry("s1")
        try await shows(tea, .bitmap, large: true)
        // That it had failed is over.
        loader.drop("s1")
        XCTAssertEqual(look(tea, large: true).shown, .loading)
    }

    /// The size of the text has changed.
    func testTheOtherSizeStandsInUntilItIsThere() async throws {
        func text(_ large: Bool) -> String? {
            guard case .there(.picture(let text)) = look(tea, large: large) else { return nil }
            return text
        }
        for (first, pixels, other) in [(false, 108, 216), (true, 216, 108)] {
            loader.drop("s1")
            try await shows(tea, .bitmap, large: first)
            server.hold("/tea")
            server.fail("/tea", FfiError.Timeout)
            row.keep([tea], inLargestText: !first)
            let before = server.asked.count
            XCTAssertEqual(text(!first), "\(pixels) s1 /tea")
            try await waitUntil("under way") { server.inside == 1 }
            server.open("/tea")
            try await settled(before + 1)
            XCTAssertEqual(text(!first), "\(pixels) s1 /tea", "without a network")
            server.fail("/tea", nil)
            loader.retry("s1")
            try await waitUntil("its own size") { text(!first) == "\(other) s1 /tea" }
            XCTAssertEqual(loader.wanted, 1)
            row.keep([], inLargestText: false)
        }
    }

    func testWhatIsNoPictureIsNotAskedForAgain() async throws {
        server.answer("/tea", Records.asset("odd"))
        try await shows(tea, .file)
        loader.retry("s1")
        XCTAssertEqual(look(tea).shown, .file)
        try await settled(1)
    }

    func testARowThatLeavesWantsNothingUntilItIsBack() async throws {
        let others = (0..<4).map { _ in RowPictures<String>() }
        for (number, other) in others.enumerated() {
            server.hold("/\(number)")
            _ = look(EmojiLook(address: "/\(number)"), row: other)
        }
        try await waitUntil("four") { server.inside == 4 }
        XCTAssertEqual(look(tea).shown, .loading)
        row.leave()
        server.openAll()
        try await settled(4)
        row.comesBack()
        try await settled(5)
        XCTAssertEqual(look(tea).shown, .bitmap)
    }

    /// An edit, or a spoiler that is covered again.
    func testARowWantsOnlyThoseItHas() async throws {
        let cup = EmojiLook(address: "/cup")
        for emoji in [tea, big, cup] { try await shows(emoji, .bitmap) }
        XCTAssertEqual(loader.wanted, 3)
        row.keep([tea, big, cup], inLargestText: false)
        XCTAssertEqual(loader.wanted, 3)
        row.keep([big], inLargestText: false)
        XCTAssertEqual(loader.wanted, 1)
        row.keep([tea], inLargestText: true)
        XCTAssertEqual(loader.wanted, 1, "the same size")
        row.keep([tea], inLargestText: false)
        XCTAssertEqual(loader.wanted, 0)
    }

    /// The others stand still when one comes.
    func testOneThatComesDrawsWhatShowsIt() async throws {
        let cup = EmojiLook(address: "/cup")
        for name in ["/tea", "/cup"] { server.hold(name) }
        var drawn = [0, 0]
        func watch(_ emoji: EmojiLook, _ index: Int) {
            withObservationTracking {
                _ = look(emoji)
            } onChange: {
                Task { @MainActor in
                    drawn[index] += 1
                    watch(emoji, index)
                }
            }
        }
        watch(tea, 0)
        watch(cup, 1)
        server.open("/tea")
        try await waitUntil("drawn") { drawn[0] == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual(drawn, [1, 0])
    }

    func testNothingStaysOfAWorkspaceThatIsSignedOut() async throws {
        try await shows(tea, .bitmap)
        XCTAssertGreaterThan(loader.bytes, 0)
        server.hold("/tea")
        loader.drop("s1")
        XCTAssertEqual(loader.bytes, 0)
        XCTAssertEqual(look(tea).shown, .loading)
    }

    func testNothingOfThemIsPrinted() async throws {
        server.hold("/7Hq")
        _ = look(EmojiLook(address: "/7Hq"))
        for value in [row as Any, row.emoji, tea] {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq") || text.contains("/tea"), "\(type(of: value))")
        }
    }
}
