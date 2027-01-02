import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The server's own emoji as pictures in the app's rows. No failure names an address or a code.
@MainActor
final class OwnEmojiTests: XCTestCase {
    private typealias R = RowRecords

    private static let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
    private static let sizes: [UIContentSizeCategory] = [.large, .extraExtraExtraLarge, largest]

    private var stage: PictureStage!

    override func tearDown() async throws {
        RowView.heard = nil
        stage?.close()
        stage = nil
    }

    private func make(
        _ size: UIContentSizeCategory = .large, style: UIUserInterfaceStyle = .light, there: [String] = ["/e/tea"]
    ) throws {
        stage?.close()
        stage = try PictureStage(size: size, style: style)
        for address in there { answer(address) }
    }

    private func answer(_ address: String, _ width: Int = 64, _ height: Int = 64) {
        stage.server.answer(address, PictureStage.png(PictureStage.image(width, height)))
    }

    private func words(_ numbers: Range<Int>) -> [MessageRow] {
        numbers.map { R.row(R.plain("words \($0)")).named("w\($0)") }
    }

    private func text(_ spans: TextSpan..., kind: BlockKind = .paragraph, quote: UInt8 = 0) -> MessageBody {
        body(spans, kind: kind, quote: quote)
    }

    private func body(_ spans: [TextSpan], kind: BlockKind = .paragraph, quote: UInt8 = 0) -> MessageBody {
        .rich(
            text: RichText(blocks: [TextBlock(kind: kind, quoteDepth: quote, spans: spans)]), textCut: false)
    }

    private func reaction(_ key: String = ":tea:", url: String? = "/e/tea") -> ReactionStub {
        R.reaction(key, count: 2, key: key, imageUrl: url)
    }

    /// Until every one of these has ended, whoever wants it.
    private func ended(_ addresses: [String] = ["/e/tea"], pixels: [Int] = [108, 216]) async throws {
        let all = addresses.flatMap { address in pixels.map { (address, $0, PictureViewer<UIImage>()) } }
        try await waitUntil("the emoji") {
            all.allSatisfy { address, pixels, viewer in
                viewer.look(from: self.stage.emoji, server: "a", address: address, pixels: pixels).shown != .loading
            }
        }
        for _ in 0..<5 { try await Task.sleep(for: .milliseconds(20)) }
        if stage.controller != nil { try await stage.still() }
    }

    private func view(_ row: MessageRow) -> some View {
        let drawing = stage.drawing
        return TimelineLineView(
            line: TimelineLine(id: "m:\(row.id)", atMs: 0, startsGroup: true),
            item: .message(RowValue(row, in: drawing.context())), drawing: drawing
        )
        .environment(\.texts, drawing.texts)
        .environment(\.emoji, drawing.emoji)
    }

    private func content(_ view: some View, width: CGFloat = 390) -> UIView {
        let content = UIHostingConfiguration { view }.margins(.all, 0).makeContentView()
        // Clear of the clock, whose room would count as its own.
        content.frame = CGRect(x: 0, y: 100, width: width, height: 100)
        stage.window.addSubview(content)
        let height = content.systemLayoutSizeFitting(
            CGSize(width: width, height: 0), withHorizontalFittingPriority: .required,
            verticalFittingPriority: .fittingSizeLevel
        ).height
        content.frame = CGRect(x: 0, y: 100, width: width, height: height)
        content.backgroundColor = .systemBackground
        content.layoutIfNeeded()
        return content
    }

    private func height(_ row: MessageRow) -> CGFloat { height(of: view(row)) }

    private func height(of view: some View) -> CGFloat {
        let content = content(view)
        defer { content.removeFromSuperview() }
        return content.bounds.height
    }

    private func picture(_ row: MessageRow) -> UIImage { picture(of: view(row)) }

    private func picture(of view: some View) -> UIImage {
        let content = content(view)
        defer { content.removeFromSuperview() }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 3
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(size: content.bounds.size, format: format).image { _ in
            content.drawHierarchy(in: content.bounds, afterScreenUpdates: true)
        }
    }

    /// The bytes of a picture, read once.
    private struct Dots {
        let width, height: Int
        private let bytes: [UInt8]

        init(_ image: UIImage?) throws {
            let image = try XCTUnwrap(image?.cgImage)
            (width, height) = (image.width, image.height)
            var bytes = [UInt8](repeating: 0, count: 4 * image.width * image.height)
            try bytes.withUnsafeMutableBytes { buffer in
                let context = try XCTUnwrap(
                    CGContext(
                        data: buffer.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8,
                        bytesPerRow: 4 * image.width, space: try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB)),
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
                context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            }
            self.bytes = bytes
        }

        /// Red, green, blue and how much of it is there.
        func at(_ x: Int, _ y: Int) -> [Int] {
            let start = 4 * (y * width + x)
            return bytes[start..<start + 4].map { Int($0) }
        }
    }

    /// Where a picture of a test stands, in points; nil: nothing of it is there.
    private func red(_ image: UIImage) throws -> CGRect? {
        try box(image) { $0[0] > 200 && $0[1] < 80 && $0[2] < 80 }
    }

    /// The same for an ordinary emoji.
    private func yellow(_ image: UIImage) throws -> CGRect? {
        try box(image) { $0[0] > 220 && $0[1] > 150 && $0[2] < 110 }
    }

    /// `image` has three dots in a point.
    private func box(_ image: UIImage, _ isMeant: ([Int]) -> Bool) throws -> CGRect? {
        let dots = try Dots(image)
        var box: CGRect?
        for y in 0..<dots.height {
            for x in 0..<dots.width {
                guard isMeant(dots.at(x, y)) else { continue }
                let place = CGRect(x: x, y: y, width: 1, height: 1)
                box = box?.union(place) ?? place
            }
        }
        return box.map { CGRect(x: $0.minX / 3, y: $0.minY / 3, width: $0.width / 3, height: $0.height / 3) }
    }

    private func line(_ style: UIFont.TextStyle, _ size: UIContentSizeCategory) -> CGFloat {
        UIFont.preferredFont(
            forTextStyle: style, compatibleWith: UITraitCollection(preferredContentSizeCategory: size)
        ).lineHeight
    }

    // The line

    private static let kinds: [(kind: BlockKind, quote: UInt8, style: UIFont.TextStyle)] = [
        (.paragraph, 0, .body), (.paragraph, 2, .body), (.heading(level: 1), 0, .title2),
        (.heading(level: 2), 0, .title3), (.heading(level: 3), 0, .headline), (.heading(level: 4), 0, .subheadline),
        (.listItem(ordered: true, number: 3, level: 1), 0, .body), (.task(done: true), 0, .body),
        (.bigEmoji, 0, .largeTitle),
    ]

    func testALineWithAPictureIsAsHighAsOneWithout() async throws {
        for size in Self.sizes {
            try make(size, there: ["/e/tea"])
            stage.server.hold("/e/held")
            try await ended()
            for (kind, quote, _) in Self.kinds {
                for lines in 1...3 {
                    func row(_ one: TextSpan) -> MessageRow {
                        let spans = (0..<lines).flatMap { [R.span($0 == 0 ? "a " : "\na "), one, R.span(" b")] }
                        return R.row(body(spans, kind: kind, quote: quote))
                    }
                    let wanted = height(row(R.span("x")))
                    for one in [R.own(), R.own("held")] {
                        XCTAssertEqual(
                            height(row(one)), wanted, accuracy: 0.5, "\(kind), \(lines) lines at \(size.rawValue)")
                    }
                    let alone = height(R.row(text(R.own(), kind: kind, quote: quote)))
                    let word = height(R.row(text(R.span("x"), kind: kind, quote: quote)))
                    XCTAssertEqual(alone, word, accuracy: 0.5, "\(kind) alone at \(size.rawValue)")
                }
            }
        }
    }

    /// As high as the line, upright, and where the line is.
    func testAPictureFillsItsLine() async throws {
        for size in Self.sizes {
            try make(size)
            try await ended()
            for (kind, quote, style) in Self.kinds {
                let box = try XCTUnwrap(red(picture(R.row(text(R.own(), kind: kind, quote: quote)))), "\(kind)")
                let side = line(style, size)
                // Or as wide as an emoji there, where that is less.
                XCTAssertLessThan(box.width, side + 1, "\(kind) at \(size.rawValue)")
                let font = UIFont.preferredFont(
                    forTextStyle: style, compatibleWith: UITraitCollection(preferredContentSizeCategory: size))
                let letter = ("\u{1F600}" as NSString).size(withAttributes: [.font: font]).width
                XCTAssertLessThan(box.width, letter + 1, "\(kind) at \(size.rawValue)")
                XCTAssertGreaterThan(box.width, side * 0.85, "\(kind) at \(size.rawValue)")
                XCTAssertEqual(box.height, box.width, accuracy: 0.7, "\(kind) at \(size.rawValue)")
                // In the middle of its line, below which the row ends.
                let air = UIFontMetrics(forTextStyle: .body).scaledValue(
                    for: 2, compatibleWith: UITraitCollection(preferredContentSizeCategory: size))
                let bottom = height(R.row(text(R.own(), kind: kind, quote: quote))) - box.midY
                XCTAssertEqual(bottom, air + side / 2, accuracy: 1, "\(kind) at \(size.rawValue)")
            }
        }
    }

    /// Each where its own letter stands, in rows of them that wrap.
    func testManyInARowStandBesideEachOther() async throws {
        try make(there: [])
        let colours: [UIColor] = [.red, .green, .blue]
        for (number, colour) in colours.enumerated() {
            stage.server.answer("/e/\(number)", PictureStage.png(PictureStage.image(64, 64, colour)))
        }
        try await ended(["/e/0", "/e/1", "/e/2"])
        let row = R.row(body((0..<20).map { R.own("\($0 % 3)") }))
        let plain = R.row(R.plain(String(repeating: "😀", count: 20)))
        XCTAssertEqual(height(row), height(plain), accuracy: 0.5)
        let dots = try Dots(picture(row))
        // In the middle of the upper line.
        let y = dots.height - 3 * Int(2 + 1.5 * line(.body, .large))
        var seen: [Int] = []
        for x in 0..<dots.width {
            let strong = dots.at(x, y).prefix(3).map { $0 > 200 }
            guard strong.count(where: { $0 }) == 1, let one = strong.firstIndex(of: true), seen.last != one else {
                continue
            }
            seen.append(one)
        }
        XCTAssertGreaterThan(seen.count, 8)
        XCTAssertEqual(seen, seen.indices.map { $0 % 3 })
    }

    func testAWidePictureIsWholeInBothLooks() async throws {
        for style in [UIUserInterfaceStyle.light, .dark] {
            try make(style: style, there: [])
            answer("/e/tea", 90, 30)
            try await ended()
            for row in [R.row(text(R.own(), kind: .bigEmoji)), R.row(R.rich(), reactions: [reaction()])] {
                let image = picture(row)
                let box = try XCTUnwrap(red(image))
                XCTAssertEqual(box.width / box.height, 3, accuracy: 0.3)
                // Nothing is drawn where the picture is not.
                let (dots, y) = (try Dots(image), Int((box.minY - 3) * 3))
                XCTAssertEqual(dots.at(Int(box.midX * 3), y), dots.at(Int((box.minX - 2) * 3), y))
            }
        }
    }

    /// The letter in its place is seen by nobody.
    func testAnEmptyPlaceIsEmpty() async throws {
        for style in [UIUserInterfaceStyle.light, .dark] {
            try make(style: style, there: [])
            stage.server.hold("/e/tea")
            let (empty, blank) = (picture(R.row(text(R.own()))), picture(R.row(text(R.span("\u{2003}")))))
            let (one, other) = (try Dots(empty), try Dots(blank))
            XCTAssertEqual(one.height, other.height)
            for y in one.height - 3 * 24..<one.height {
                for x in 3 * 58..<3 * 110 {
                    let far = zip(one.at(x, y), other.at(x, y)).contains { abs($0 - $1) > 2 }
                    if far { return XCTFail("something stands there") }
                }
            }
        }
    }

    /// Where an ordinary emoji would stand, whichever way the letters and the page go.
    func testAPictureStandsWhereAnOrdinaryOneWould() async throws {
        let hebrew = "\u{5E9}\u{5DC}\u{5D5}\u{5DD} "
        let texts = [("see ", " and more"), (hebrew, " " + hebrew), ("see " + hebrew, hebrew + "and more")]
        for size in [UIContentSizeCategory.large, Self.largest] {
            try make(size)
            try await ended()
            for (number, (before, after)) in texts.enumerated() {
                for way in [LayoutDirection.leftToRight, .rightToLeft] {
                    func picture(_ one: TextSpan) -> UIImage {
                        let row = R.row(text(R.span(before), one, R.span(after)))
                        return self.picture(of: view(row).environment(\.layoutDirection, way))
                    }
                    let what = "\(number), \(way) at \(size.rawValue)"
                    let one = try XCTUnwrap(red(picture(R.own())), what)
                    let other = try XCTUnwrap(yellow(picture(R.span("😀"))), what)
                    XCTAssertEqual(one.midX, other.midX, accuracy: 2.5, what)
                    XCTAssertEqual(one.midY, other.midY, accuracy: 2.5, what)
                }
            }
        }
    }

    /// The line through the words goes on through the picture.
    func testAStruckOneHasItsLine() async throws {
        for size in Self.sizes {
            try make(size)
            try await ended()
            // Nothing but the line is drawn of spaces.
            let image = picture(
                R.row(text(R.span("x\u{2003}\u{2003}", strike: true), R.own(strike: true), R.span("x"))))
            let (dots, box) = (try Dots(image), try XCTUnwrap(red(image)))
            func dark(_ x: CGFloat) -> [Int] {
                (Int(box.minY * 3)..<Int(box.maxY * 3)).filter { y in
                    dots.at(Int(x * 3), y).prefix(3).allSatisfy { $0 < 130 }
                }
            }
            let (words, own) = (dark(box.minX - 6), dark(box.midX))
            let (first, last) = (try XCTUnwrap(words.first), try XCTUnwrap(words.last))
            XCTAssertEqual(CGFloat(own.first ?? 0), CGFloat(first), accuracy: 2, size.rawValue)
            XCTAssertEqual(CGFloat(own.last ?? 0), CGFloat(last), accuracy: 2, size.rawValue)
            XCTAssertEqual(
                try Dots(picture(R.row(text(R.own())))).height, dots.height, "as high as without it")
        }
    }

    // Reactions

    func testAReactionIsAsLargeWithItsPictureAndBesideAnOrdinaryOne() async throws {
        for size in Self.sizes {
            try make(size)
            stage.server.hold("/e/held")
            try await ended()
            func width(_ chip: ReactionStub) -> CGSize {
                let face = RowValue(R.row(reactions: [chip]), in: stage.drawing.context()).face(startsGroup: true)
                guard case .reactions(let all)? = face.parts.last else { return .zero }
                let host = UIHostingController(
                    rootView: ReactionEmoji(chip: all.chips[0], style: .footnote).font(.footnote)
                        .environment(\.messagePictures, MessagePictures())
                        .environment(\.emoji, stage.drawing.emoji))
                host.safeAreaRegions = []
                stage.window.addSubview(host.view)
                defer { host.view.removeFromSuperview() }
                return host.sizeThatFits(in: CGSize(width: 300, height: 10_000))
            }
            let (there, held) = (width(reaction()), width(reaction(url: "/e/held")))
            XCTAssertEqual(there, held, size.rawValue)
            XCTAssertEqual(there.width, there.height, accuracy: 0.5)
            let ordinary = width(R.reaction("😀"))
            XCTAssertEqual(there.height, ordinary.height, accuracy: 0.5, size.rawValue)
            XCTAssertEqual(there.width, ordinary.width, accuracy: 8, size.rawValue)
            // On the line of its count: one that hangs lower or higher makes the two higher.
            func withCount(_ chip: ReactionChip) -> CGFloat {
                height(
                    of: HStack(alignment: .firstTextBaseline, spacing: 4) {
                        ReactionEmoji(chip: chip, style: .footnote)
                        Text(verbatim: "2")
                    }
                    .font(.footnote)
                    .environment(\.messagePictures, MessagePictures())
                    .environment(\.emoji, stage.drawing.emoji))
            }
            let own = ReactionChip(
                key: "k", emoji: ":tea:", isCustom: true, count: "2", isMine: false,
                picture: EmojiLook(address: "/e/tea"))
            let usual = ReactionChip(key: "k", emoji: "😀", isCustom: false, count: "2", isMine: false)
            XCTAssertEqual(withCount(own), withCount(usual), accuracy: 0.5, size.rawValue)
            let (row, plain) = (R.row(reactions: [reaction()]), R.row(reactions: [R.reaction("😀", count: 2)]))
            XCTAssertEqual(height(row), height(plain), accuracy: 0.5, size.rawValue)
            let box = try XCTUnwrap(red(picture(row)))
            XCTAssertEqual(box.width, line(.footnote, size), accuracy: 1)
            XCTAssertEqual(box.height, line(.footnote, size), accuracy: 1)
        }
    }

    /// The head of "who reacted", which is in no row.
    func testAHeadOutsideARowHasItsPicture() async throws {
        try make()
        let chip = ReactionChip(
            key: "k", emoji: ":tea:", isCustom: true, count: "2", isMine: false, picture: EmojiLook(address: "/e/tea"))
        let head = content(
            ReactionEmoji(chip: chip, style: .title2).font(.title2).showsEmoji()
                .environment(\.emoji, stage.drawing.emoji))
        defer { head.removeFromSuperview() }
        try await ended()
        let image = UIGraphicsImageRenderer(
            size: head.bounds.size,
            format: {
                let format = UIGraphicsImageRendererFormat()
                (format.scale, format.preferredRange) = (3, .standard)
                return format
            }()
        ).image { _ in head.drawHierarchy(in: head.bounds, afterScreenUpdates: true) }
        XCTAssertEqual(try red(image)?.width ?? 0, line(.title2, .large), accuracy: 1)
        XCTAssertEqual(stage.server.asked.count, 2, "the head's own and the test's large one")
    }

    // Nothing moves

    func testNothingMovesWhenOneComes() async throws {
        for size in [UIContentSizeCategory.large, Self.largest] {
            for isLast in [false, true] {
                try make(size)
                stage.server.hold("/e/tea")
                let row = R.row(
                    text(R.span("Come for "), R.own(), R.span(" at four, and bring a cup "), R.own(), R.span(" along")),
                    reactions: [reaction(), R.reaction("👍")])
                let around = size == .large ? 12 : 2
                try await stage.show(
                    words(0..<around) + [row.named("p")] + (isLast ? [] : words(around..<around + 1)))
                let recorder = TimelineRecorder(stage.controller)
                recorder.start()
                let before = try XCTUnwrap(TimelineRecorder.frame(of: stage.controller))
                XCTAssertNotNil(before.lines["m:p"])
                var drawn: [String] = []
                RowView.heard = { drawn.append($0) }
                stage.server.open("/e/tea")
                try await ended(pixels: [size == .large ? 108 : 216])
                recorder.stop()
                XCTAssertGreaterThan(recorder.frames.count, 3)
                for frame in recorder.frames {
                    XCTAssertEqual(frame.lines, before.lines)
                    XCTAssertEqual(frame.offset, before.offset)
                }
                // Neither its row nor another one is drawn for it.
                XCTAssertEqual(drawn, [])
                XCTAssertEqual(stage.server.asked, ["a /e/tea"])
                RowView.heard = nil
            }
        }
    }

    /// Its words need more lines than the picture: what is read stays where it is.
    func testAFailureWhileTheListIsScrolledUp() async throws {
        let code = String(repeating: "long_code_", count: 12)
        for isSeen in [true, false] {
            try make(there: [])
            stage.server.hold("/e/tea")
            stage.server.fail("/e/tea", FfiError.Timeout)
            let row = R.row(text(R.span("a "), R.own(code, url: "/e/tea"))).named("p")
            try await stage.show(words(0..<40) + [row] + words(40..<80))
            let list = stage.list
            stage.controller.scrollViewWillBeginDragging(list)
            func scroll(_ step: CGFloat, while goesOn: (ClosedRange<CGFloat>?) -> Bool) {
                var steps = 0
                while steps < 400, goesOn(TimelineRecorder.frame(of: stage.controller)?.lines["m:p"]) {
                    list.contentOffset.y += step
                    list.layoutIfNeeded()
                    steps += 1
                }
            }
            // In the middle of the screen, or with its last points below the bar.
            scroll(-10) { ($0?.lowerBound ?? 0) < 400 }
            let edge = list.adjustedContentInset.top
            if !isSeen { scroll(5) { ($0?.upperBound ?? 0) > edge + 12 } }
            stage.controller.scrollViewDidEndDragging(list, willDecelerate: false)
            try await stage.still()
            try await waitUntil("asked for") { self.stage.server.inside == 1 }
            let before = try XCTUnwrap(TimelineRecorder.frame(of: stage.controller))
            let own = before.lines["m:p"]
            stage.server.open("/e/tea")
            try await ended(pixels: [108])
            let after = try XCTUnwrap(TimelineRecorder.frame(of: stage.controller))
            if let own, let now = after.lines["m:p"] {
                XCTAssertGreaterThan(now.upperBound - now.lowerBound, own.upperBound - own.lowerBound + 15)
            } else {
                XCTFail("it is not on screen")
            }
            // The first line that is whole in sight is the one that is read.
            let free = list.free(list.adjustedContentInset)
            let read = try XCTUnwrap(
                before.lines.filter { $0.value.lowerBound >= free.lowerBound && $0.key != "m:p" }
                    .min { $0.value.lowerBound < $1.value.lowerBound })
            XCTAssertEqual(
                try XCTUnwrap(after.lines[read.key]).lowerBound, read.value.lowerBound, accuracy: 0.5, "seen: \(isSeen)"
            )
            // It comes back as it was.
            stage.server.fail("/e/tea", nil)
            answer("/e/tea")
            stage.emoji.retry("a")
            try await waitUntil("the picture") {
                guard let now = TimelineRecorder.frame(of: self.stage.controller)?.lines["m:p"], let own else {
                    return false
                }
                return abs((now.upperBound - now.lowerBound) - (own.upperBound - own.lowerBound)) < 0.5
            }
        }
    }

    /// On a bad line it goes on like this: the words stay, and so does what stands beside them.
    func testNothingMovesWhenOneFailsAgain() async throws {
        try make(there: [])
        stage.server.fail("/e/tea", FfiError.Timeout)
        let code = String(repeating: "long_code_", count: 12)
        let row = R.row(
            text(R.span("a "), R.own(code, url: "/e/tea")),
            reactions: [reaction(":tea_time:"), R.reaction("👍", count: 2)])
        try await stage.show(words(0..<12) + [row.named("p"), R.row(R.plain("last")).named("z")])
        try await ended(pixels: [108])
        let before = try XCTUnwrap(TimelineRecorder.frame(of: stage.controller))
        let picture = try Dots(UIImage(cgImage: stage.picture()))
        let recorder = TimelineRecorder(stage.controller)
        recorder.start()
        func look(_ what: String) throws {
            let now = try Dots(UIImage(cgImage: stage.picture()))
            let place = try stage.frame("p")
            for y in Int(place.minY)..<Int(place.maxY) {
                for x in 0..<now.width where now.at(x, y) != picture.at(x, y) {
                    return XCTFail("\(what): it has changed")
                }
            }
        }
        stage.server.hold("/e/tea")
        stage.emoji.retry("a")
        try await waitUntil("asked for again") { self.stage.server.inside == 1 }
        try await Task.sleep(for: .milliseconds(300))
        try look("meanwhile")
        stage.server.open("/e/tea")
        try await ended(pixels: [108])
        try look("afterwards")
        recorder.stop()
        XCTAssertGreaterThan(recorder.frames.count, 3)
        for frame in recorder.frames { XCTAssertEqual(frame.lines, before.lines) }
    }

    /// An SVG, or the page of a proxy: in a text and in a chip it is as if the server had no picture.
    func testWhatIsNoPictureIsItsWords() async throws {
        try make(there: [])
        stage.server.answer("/e/tea", Records.asset("<svg/>", type: "image/svg+xml"))
        try await ended()
        let (one, two) = (
            try Dots(picture(R.row(text(R.own()), reactions: [reaction()]))),
            try Dots(picture(R.row(R.plain(":tea:"), reactions: [reaction(url: nil)])))
        )
        XCTAssertEqual([one.width, one.height], [two.width, two.height])
        guard one.height == two.height else { return }
        for y in 0..<one.height {
            for x in 0..<one.width where one.at(x, y) != two.at(x, y) { return XCTFail("not the same") }
        }
    }

    /// The one that is there stays until the larger one comes, and also when that cannot be had.
    func testAPictureStaysWhenTheTextGrows() async throws {
        for isOffline in [false, true] {
            try make()
            try await stage.show([R.row(text(R.own(), R.span(" a ")), reactions: [reaction()]).named("p")])
            try await ended(pixels: [108])
            func side() throws -> CGFloat {
                let image = UIImage(cgImage: try stage.picture())
                return try box(image) { $0[0] > 200 && $0[1] < 80 && $0[2] < 80 }.map { $0.width * 3 } ?? 0
            }
            let before = try side()
            XCTAssertGreaterThan(before, 10)
            stage.server.hold("/e/tea")
            if isOffline { stage.server.fail("/e/tea", FfiError.Timeout) }
            stage.window.traitOverrides.preferredContentSizeCategory = Self.largest
            try await waitUntil("the larger one is asked for") { self.stage.server.inside == 1 }
            try await waitUntil("it is there, in its new size") { ((try? side()) ?? 0) > before * 1.5 }
            stage.server.open("/e/tea")
            try await ended(pixels: [216])
            XCTAssertGreaterThan(try side(), before * 1.5, "offline: \(isOffline)")
            try await waitUntil("one wish") { self.stage.emoji.wanted == 1 }
        }
    }

    // Who asks

    /// The same one alone in its message and as a reaction to it.
    func testABigOneAndItsReactionAreFetchedOnce() async throws {
        try make()
        try await stage.show([R.row(text(R.own(), kind: .bigEmoji), reactions: [reaction()]).named("p")])
        try await ended(pixels: [216])
        XCTAssertEqual(stage.server.asked, ["a /e/tea"])
        try await waitUntil("one wish") { self.stage.emoji.wanted == 1 }
    }

    func testACoveredOneIsNotFetched() async throws {
        try make(there: ["/e/tea", "/e/cup"])
        let row = R.row(text(R.own(spoiler: true), R.span(" and "), R.own("cup"))).named("p")
        try await stage.show([row])
        try await ended(["/e/cup"], pixels: [108])
        XCTAssertEqual(stage.server.asked, ["a /e/cup"])
        try await stage.show([row], opensSpoilers: true)
        try await ended(pixels: [108])
        XCTAssertEqual(stage.server.asked, ["a /e/cup", "a /e/tea"])
    }

    /// An edit takes one out of the row while it is on screen.
    func testARowWantsNoMoreWhatIsNoLongerInIt() async throws {
        try make(there: ["/e/tea", "/e/cup"])
        try await stage.show([R.row(text(R.own(), R.own("cup"))).named("p")])
        try await waitUntil("both") { self.stage.server.asked.count == 2 && self.stage.emoji.wanted == 2 }
        try await stage.show([R.row(text(R.span("only "), R.own("cup"))).named("p", revision: 8)])
        try await waitUntil("one") { self.stage.emoji.wanted == 1 }
        XCTAssertEqual(stage.server.asked.count, 2)
    }

    func testOnlyRowsOnScreenAsk() async throws {
        try make(there: (0..<60).map { "/e/\($0)" })
        let rows = (0..<60).map { R.row(text(R.own("\($0)"))).named("\($0)") }
        try await stage.show(rows)
        try await waitUntil("the emoji") { self.stage.server.inside == 0 && !self.stage.server.asked.isEmpty }
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertLessThanOrEqual(Set(stage.server.asked).count, stage.controller.cellsDrawn)
        XCTAssertFalse(stage.server.asked.contains("a /e/5"))
    }

    // The finger

    func testATapOnOneInALinkOpensTheLink() async throws {
        for size in [UIContentSizeCategory.large, Self.largest] {
            try make(size)
            var (links, people): ([String], Int) = ([], 0)
            stage.acts.open = { links.append($0.absoluteString) }
            stage.acts.person = { _, _ in people += 1 }
            let link = "https://example.org/a"
            let row = R.row(text(R.own(link: link), R.span(" shop ", link: link), R.own()))
            try await stage.show([row.named("p")])
            try await ended(pixels: [size == .large ? 108 : 216])
            let frame = try stage.frame("p")
            let side = line(.body, size)
            let start = frame.minX + (size == .large ? 60 : 12)
            let place = CGPoint(x: start + side / 2, y: frame.maxY - 2 - side / 2)
            let pixel = try Pixel(try stage.picture(), x: Int(place.x), y: Int(place.y))
            XCTAssertTrue(pixel.red > 200 && pixel.green < 80, "no picture under the finger")
            try await TestFinger.tap(place, in: stage.window)
            try await waitUntil("the link") { links == [link] }
            XCTAssertEqual(people, 0)
        }
    }

    // The most of them

    /// 60 in a row with words of other looks between them, a hundred lines of text.
    private func full(_ hasPictures: Bool, _ number: Int = 0) -> MessageRow {
        let spans = (0..<60).flatMap { index -> [TextSpan] in
            let code = "e\(index % 24)"
            let one = hasPictures ? R.own(code) : R.span(":\(code):", strike: true)
            return [R.span("b\(index) ", bold: true), R.span("i", italic: true), one]
        }
        return R.row(body(spans)).named("\(number)")
    }

    func testTheMostOfThemAreLaidOutInTime() async throws {
        try make(there: (0..<24).map { "/e/e\($0)" })
        try await ended((0..<24).map { "/e/e\($0)" }, pixels: [108])
        let rows = [true, false].map { hasPictures in (0..<300).map { full(hasPictures, $0) } }
        // The first time is not theirs alone.
        _ = height(rows[0][0])
        var times: [Double] = []
        for all in rows {
            let start = CACurrentMediaTime()
            for row in all {
                let content = content(view(row))
                CATransaction.flush()
                content.removeFromSuperview()
            }
            times.append((CACurrentMediaTime() - start) * 1000 / 300)
        }
        print(String(format: "emoji: %.1f ms for a row with sixty, %.1f ms with their words", times[0], times[1]))
        XCTAssertLessThan(times[0], _isDebugAssertConfiguration() ? 200 : 50)
    }

    /// As many pieces as the longest text has, were there no bounds.
    @available(iOS 18, *)
    func testThousandsOfPiecesAreJoined() async throws {
        try make()
        let pieces = (0..<40_000).map { Text(verbatim: "\($0) ").bold($0 % 2 == 0) }
        let host = UIHostingController(rootView: EmojiWords.joined(pieces))
        XCTAssertGreaterThan(host.sizeThatFits(in: CGSize(width: 300, height: 10_000_000)).height, 1000)
    }

    // The picture

    func testAnEmojiIsMadeWholeInAClearSquare() async throws {
        for (width, height, pixels, side) in [(300, 100, 108, 108), (100, 300, 108, 108), (20, 10, 108, 20)] {
            let asset = PictureStage.png(PictureStage.image(width, height))
            let made = await Pictures.emoji(asset, pixels: pixels)
            let dots = try Dots(made)
            XCTAssertEqual([dots.width, dots.height], [side, side])
            XCTAssertGreaterThan(dots.at(side / 2, side / 2)[0], 200)
            XCTAssertEqual(dots.at(0, 0)[3], 0, "no margin")
        }
        let none = await Pictures.emoji(Records.asset("no picture"), pixels: 108)
        XCTAssertNil(none)
    }

    // To be looked at

    func testASheetOfThem() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for (name, size, style) in [
            ("light", UIContentSizeCategory.large, UIUserInterfaceStyle.light), ("dark", .large, .dark),
            ("largest", Self.largest, .light),
        ] {
            try make(size, style: style, there: [])
            stage.server.answer(
                "/e/tea", PictureStage.png(PictureStage.image(128, 128, .systemTeal, isClear: true)))
            answer("/e/wide", 90, 30)
            stage.server.hold("/e/held")
            stage.server.fail("/e/gone", FfiError.Timeout)
            try await ended(["/e/tea", "/e/wide", "/e/gone"])
            let link = "https://example.org/a"
            func block(_ kind: BlockKind, quote: UInt8 = 0) -> TextBlock {
                R.block(
                    kind, quote: quote, R.span("Come for "), R.own(), R.span(" and 😀 ", bold: true), R.own("wide"),
                    R.span(" at four, "), R.own("held"), R.span(" or "), R.own("gone"), R.span(" then "),
                    R.span("old ", strike: true), R.own(strike: true), R.span(" cups, ", strike: true),
                    R.span("the ", link: link), R.own(link: link), R.span(" shop", link: link))
            }
            let row = R.row(
                R.rich(
                    block(.paragraph), block(.heading(level: 1)), block(.listItem(ordered: false, number: 0, level: 0)),
                    block(.paragraph, quote: 1), R.block(.bigEmoji, R.own(), R.span("😀"), R.own("wide"))),
                reactions: [
                    reaction(), R.reaction("👍", count: 2), reaction(":wide:", url: "/e/wide"),
                    reaction(":held:", url: "/e/held"), reaction(":gone:", url: "/e/gone"),
                ])
            try XCTUnwrap(picture(row).pngData()).write(
                to: URL(fileURLWithPath: folder).appendingPathComponent("emoji-\(name).png"))
        }
    }
}
