import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Rows that a member of a server can send to do harm: laid out in time, of a finite height, and drawn within
/// themselves. No message names a row by its words.
@MainActor
final class RowViewTests: XCTestCase {
    private typealias R = RowRecords

    private var window: UIWindow!
    private let sizes: [UIContentSizeCategory] = [.large, .accessibilityExtraExtraExtraLarge]

    /// How long the main thread may be busy at once. Without the optimizer it only shows that nothing explodes.
    private var most: Double { _isDebugAssertConfiguration() ? 1000 : 100 }

    override func setUp() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.overrideUserInterfaceStyle = .light
        window.isHidden = false
    }

    override func tearDown() async throws {
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
    }

    /// A letter with 1,000 marks above and below it. The same one again would be drawn over itself.
    private static let marked = String(
        String.UnicodeScalarView(
            ["a"] + (0..<1000).compactMap { Unicode.Scalar(0x300 + UInt32($0 % 0x34)) }))

    private static var hostile: [(String, MessageRow)] {
        let word = String(repeating: "w", count: 256 * 1024)
        // The most that the facade gives of a name or a title.
        let name = String(repeating: "W", count: 300)
        let many = (0..<1000).map { R.span("w\($0 % 10) ", bold: $0 % 2 == 0, italic: $0 % 3 == 0) }
        let links = (0..<1000).map { R.span("l\($0 % 10) ", link: "https://example.org/\($0)") }
        // As many as a row keeps of these are higher than a screen.
        let long = (0..<1000).map { R.span("a link of many words, \($0) ", link: "https://example.org/\($0)") }
        let bars = (0..<300).map { TextBlock(kind: .paragraph, quoteDepth: 5, spans: [R.span("quoted \($0)")]) }
        let key = ":" + String(repeating: "long_key_", count: 33) + ":"
        let nested = (0..<32).map { R.quote(text: String(repeating: "quoted ", count: 40), depth: UInt8($0 % 3)) }
        let place = String(repeating: "h", count: 100)
        let named = (0..<1000).flatMap {
            [R.span("a.example", link: "https://b.example/\($0)"), R.host(" (\(place))"), R.span(" ")]
        }
        func addresses(_ start: String, _ count: Int) -> MessageRow {
            let link = start + String(repeating: "h", count: count)
            return R.row(attachments: (0..<32).map { _ in R.card(title: "Notes", link: link) })
        }
        return [
            ("one word", R.row(R.plain(word))),
            ("line breaks", R.row(R.plain(String(repeating: "\n", count: 10_000)))),
            ("lines", R.row(R.plain(String(repeating: "a\n", count: 10_000)))),
            ("looks", R.row(.rich(text: RichText(blocks: [paragraph(many)]), textCut: false))),
            ("links", R.row(.rich(text: RichText(blocks: [paragraph(links)]), textCut: false))),
            ("long links", R.row(.rich(text: RichText(blocks: [paragraph(long)]), textCut: false))),
            ("links with hosts", R.row(.rich(text: RichText(blocks: [paragraph(named)]), textCut: false))),
            (
                "quotes and previews with hosts",
                R.row(
                    attachments: (0..<16).flatMap { _ in
                        [R.quote(author: name, id: nil, host: place), R.preview(title: name, site: name)]
                    })
            ),
            ("bars", R.row(.rich(text: RichText(blocks: bars), textCut: false))),
            ("code", R.row(R.rich(R.block(.code(language: word), R.span(word, code: true))))),
            ("files", R.row(attachments: (0..<32).map { _ in R.image(name: name, caption: R.text(word)) })),
            ("quotes", R.row(attachments: nested)),
            (
                "cards",
                R.row(attachments: (0..<32).map { _ in R.card(title: name, link: nil, author: name, text: word) })
            ),
            ("mail addresses", addresses("mailto:", 8000)), ("hosts", addresses("https://", 8000)),
            ("shorter mail addresses", addresses("mailto:", 500)), ("shorter hosts", addresses("https://", 500)),
            ("reactions", R.row(reactions: (0..<50).map { R.reaction(key, count: .max, mine: $0 % 2 == 0) })),
            (
                "marks",
                R.row(
                    R.plain(String(repeating: marked + "\n", count: 5)), author: R.author(marked),
                    attachments: [R.file(name: marked), R.quote(author: marked, text: marked)],
                    reactions: [R.reaction(marked)])
            ),
        ]
    }

    private static func paragraph(_ spans: [TextSpan]) -> TextBlock {
        TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans)
    }

    private func view(_ row: MessageRow, _ drawing: TimelineDrawing, startsGroup: Bool = true) -> TimelineLineView {
        TimelineLineView(
            line: TimelineLine(id: "m:m", atMs: 0, startsGroup: startsGroup),
            item: .message(RowValue(row, in: drawing.context())), drawing: drawing)
    }

    func testHostileRowsAreLaidOutInTime() async throws {
        let drawing = TimelineDrawing.made()
        for size in sizes {
            window.traitOverrides.preferredContentSizeCategory = size
            for (what, row) in Self.hostile {
                let view = view(row, drawing)
                var (laidOut, drawn) = (Double.infinity, Double.infinity)
                var height: CGFloat = 0
                // The first time is not the row's alone, and other work of the machine is not its own either.
                for _ in 0..<3 {
                    let start = CACurrentMediaTime()
                    let content = UIHostingConfiguration { view }.margins(.all, 0).makeContentView()
                    window.addSubview(content)
                    let fits = content.systemLayoutSizeFitting(
                        CGSize(width: 390, height: 0), withHorizontalFittingPriority: .required,
                        verticalFittingPriority: .fittingSizeLevel)
                    content.frame = CGRect(x: 0, y: 0, width: 390, height: fits.height)
                    content.layoutIfNeeded()
                    laidOut = min(laidOut, (CACurrentMediaTime() - start) * 1000)
                    CATransaction.flush()
                    drawn = min(drawn, (CACurrentMediaTime() - start) * 1000)
                    height = fits.height
                    XCTAssertEqual(fits.width, 390, accuracy: 0.5, "\(what): wider than the list")
                    content.removeFromSuperview()
                }
                print(
                    String(
                        format: "rows: %@ at %@: laid out in %.1f ms, drawn after %.1f ms, %.0f pt", what,
                        size.rawValue, laidOut, drawn, height))
                XCTAssertTrue(height.isFinite && height > 20 && height < 1_000_000, "\(what): \(height) pt")
                XCTAssertLessThan(laidOut, most, "\(what) at \(size.rawValue)")
                // In the largest text the most that a row keeps of a message fills a hundred screens.
                XCTAssertLessThan(drawn, size == .large ? most : 3 * most, "\(what) at \(size.rawValue), drawn")
            }
        }
    }

    /// Each of them can take a tenth of a second: at first only those are drawn that are seen.
    func testARoomOpensOnTheRowsThatAreSeen() async throws {
        let drawing = TimelineDrawing.made()
        for size in sizes {
            window.traitOverrides.preferredContentSizeCategory = size
            for (what, row) in Self.hostile + [("ordinary", R.row(R.plain("some words")))] {
                let context = drawing.context()
                let ids = (0..<30).map { "m:\($0)" }
                let controller = TimelineController(drawing)
                controller.show(
                    RustketKit.TimelineView(
                        epoch: 1, number: 1, viewing: 1,
                        lines: ids.enumerated().map { TimelineLine(id: $1, atMs: Int64($0), startsGroup: true) },
                        items: Dictionary(
                            uniqueKeysWithValues: ids.map { ($0, .message(RowValue(row.named($0), in: context))) }),
                        top: (.more, false), tapped: nil))
                window.rootViewController = controller
                let list = try XCTUnwrap(controller.view as? UICollectionView)
                try await waitUntil("the rows") { !list.visibleCells.isEmpty }
                // The list has come to rest.
                try await Task.sleep(for: .milliseconds(200))
                let end = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
                XCTAssertEqual(list.contentOffset.y, end, accuracy: 1, "\(what): not at the end")
                XCTAssertEqual(controller.cellsDrawn, list.visibleCells.count, "\(what) at \(size.rawValue)")
            }
        }
    }

    func testAPageOfHostileRowsScrolls() async throws {
        let drawing = TimelineDrawing.made()
        let hostile = Self.hostile
        var items: [String: TimelineItem] = [:]
        let lines = (0..<50).map { number in
            let id = "m:\(number)"
            items[id] = .message(RowValue(hostile[number % hostile.count].1.named("\(number)"), in: drawing.context()))
            return TimelineLine(id: id, atMs: Int64(number), startsGroup: number % 2 == 0)
        }
        let controller = TimelineController(drawing)
        controller.show(
            RustketKit.TimelineView(
                epoch: 1, number: 1, viewing: 1, lines: lines, items: items, top: (.more, false), tapped: nil))
        window.traitOverrides.preferredContentSizeCategory = .large
        window.rootViewController = controller
        let list = try XCTUnwrap(controller.view as? UICollectionView)
        try await waitUntil("the rows") { !list.visibleCells.isEmpty }
        controller.scrollViewWillBeginDragging(list)
        var (steps, most) = (0, 0)
        // 7,200 points a second.
        while list.contentOffset.y > 0, steps < 5000 {
            let before = controller.cellsDrawn
            list.contentOffset.y -= 120
            list.layoutIfNeeded()
            CATransaction.flush()
            most = max(most, controller.cellsDrawn - before)
            steps += 1
            await Task.yield()
        }
        controller.scrollViewDidEndDragging(list, willDecelerate: false)
        XCTAssertLessThan(list.contentOffset.y, 1, "the way up has no end")
        // Those above are made ahead: each once, and one at a time.
        XCTAssertLessThanOrEqual(most, 2, "rows drawn in one step")
        XCTAssertLessThanOrEqual(controller.cellsDrawn, lines.count + 5, "rows drawn on the way")
    }

    /// A picture of a text can be higher than the phone can draw at once.
    func testALongTextIsDrawnToItsEnd() async throws {
        let drawing = TimelineDrawing.made()
        for size in sizes {
            for (what, row) in Self.hostile where ["one word", "code", "long links"].contains(what) {
                let controller = TimelineController(drawing)
                let line = TimelineLine(id: "m:m", atMs: 0, startsGroup: true)
                controller.show(
                    RustketKit.TimelineView(
                        epoch: 1, number: 1, viewing: 1, lines: [line],
                        items: ["m:m": .message(RowValue(row, in: drawing.context()))], top: (.more, false),
                        tapped: nil))
                window.traitOverrides.preferredContentSizeCategory = size
                window.rootViewController = controller
                let list = try XCTUnwrap(controller.view as? UICollectionView)
                try await waitUntil("the row") { !list.visibleCells.isEmpty }
                let end = list.contentOffset.y
                XCTAssertGreaterThan(end, 0, "\(what) at \(size.rawValue): not higher than the screen")
                for part in 0...10 {
                    list.contentOffset.y = end * CGFloat(part) / 10
                    list.layoutIfNeeded()
                    let format = UIGraphicsImageRendererFormat()
                    format.scale = 1
                    let image = UIGraphicsImageRenderer(bounds: window.bounds, format: format).image { _ in
                        window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
                    }
                    // The middle of the screen, beside the avatars.
                    let middle = CGRect(x: 100, y: window.bounds.midY - 100, width: 200, height: 200)
                    let shown = try XCTUnwrap(image.cgImage?.cropping(to: middle))
                    XCTAssertLessThan(
                        try Self.darkest(shown), 100, "\(what) at \(size.rawValue): nothing at \(part) tenths")
                }
            }
        }
    }

    /// The words above and below a row stay clean, whatever its letters carry: more than what is empty in the rows
    /// around it, 2 points and in the largest text 7, it does not get.
    func testNothingIsDrawnOutsideARow() async throws {
        let drawing = TimelineDrawing.made()
        let marked = [
            (try XCTUnwrap(Self.hostile.last).1, true),
            (R.row(R.plain("a" + String(repeating: "\u{301}\u{323}", count: 50))), false),
        ]
        for (size, empty) in zip(sizes, [2, 7]) {
            for (row, startsGroup) in marked {
                window.traitOverrides.preferredContentSizeCategory = size
                let width: CGFloat = 390
                let gap: CGFloat = 150
                let host = UIHostingController(
                    rootView: VStack(spacing: 0) {
                        Color.white.frame(height: gap)
                        view(row, drawing, startsGroup: startsGroup)
                        Color.white.frame(height: gap)
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    .background(Color.white))
                host.safeAreaRegions = []
                window.rootViewController = host
                let height = host.sizeThatFits(in: CGSize(width: width, height: 100_000)).height
                host.view.frame = CGRect(x: 0, y: 0, width: width, height: height)
                host.view.layoutIfNeeded()
                let format = UIGraphicsImageRendererFormat()
                format.scale = 1
                let image = UIGraphicsImageRenderer(bounds: host.view.bounds, format: format).image { _ in
                    host.view.drawHierarchy(in: host.view.bounds, afterScreenUpdates: true)
                }
                let picture = try XCTUnwrap(image.cgImage)
                func hasInk(_ rows: Range<Int>) throws -> Bool {
                    let part = try XCTUnwrap(
                        picture.cropping(
                            to: CGRect(x: 0, y: rows.lowerBound, width: picture.width, height: rows.count)))
                    return try Self.darkest(part) < 200
                }
                XCTAssertTrue(try hasInk(Int(gap)..<picture.height - Int(gap)), "no row in the picture")
                XCTAssertFalse(try hasInk(0..<Int(gap) - empty), "above the row at \(size.rawValue)")
                XCTAssertFalse(
                    try hasInk(picture.height - Int(gap) + empty..<picture.height), "below the row at \(size.rawValue)")
            }
        }
    }

    /// Marks above and below the letters of ordinary words, also in a row that follows one of the same author.
    func testMarksOfAFollowingRowAreWhole() async throws {
        let drawing = TimelineDrawing.made()
        for size in [UIContentSizeCategory.large, .extraExtraExtraLarge, .accessibilityExtraExtraExtraLarge] {
            window.traitOverrides.preferredContentSizeCategory = size
            for (name, words) in [("th", "ที่นี่ ปู่ ญี่ปุ่น"), ("ar", "بِسْمِ ٱللَّٰهِ"), ("hi", "हिन्दी र्कि द्ध्री")] {
                let row = RowValue(R.row(R.plain(words)), in: drawing.context())
                let (whole, following) = (try ink(row, true, drawing), try ink(row, false, drawing))
                XCTAssertGreaterThan(whole, 20)
                XCTAssertEqual(following, whole, accuracy: 1, "\(name) at \(size.rawValue): marks are cut")
            }
        }
    }

    /// How many lines of the picture of a row have something dark in them, at three pixels a point.
    private func ink(_ row: RowValue, _ startsGroup: Bool, _ drawing: TimelineDrawing) throws -> Int {
        let face = row.face(startsGroup: false, showsAnyway: false, showsSpoilers: false)
        let host = UIHostingController(
            rootView: RowView(row: row, face: face, startsGroup: startsGroup, acts: drawing.acts)
                .padding(.vertical, 40).background(Color.white))
        host.safeAreaRegions = []
        window.rootViewController = host
        let height = host.sizeThatFits(in: CGSize(width: 380, height: 10_000)).height
        host.view.frame = CGRect(x: 0, y: 0, width: 380, height: height)
        host.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 3
        let picture = UIGraphicsImageRenderer(bounds: host.view.bounds, format: format).image { _ in
            host.view.drawHierarchy(in: host.view.bounds, afterScreenUpdates: true)
        }
        let image = try XCTUnwrap(picture.cgImage)
        let bytes = try Self.greys(image)
        return (0..<image.height).filter { line in
            bytes[line * image.width..<(line + 1) * image.width].contains { $0 < 170 }
        }.count
    }

    /// The Kit leaves the place that a link leads to whole, and so does the view.
    func testACardWithoutATitleNamesTheWholePlaceOfItsLink() async throws {
        let host = "www." + ["a", "b", "c"].map { String(repeating: $0, count: 60) }.joined(separator: ".") + ".org"
        let context = TimelineDrawing.made().context()
        func title(_ title: String?) throws -> String {
            let row = RowValue(R.row(attachments: [R.card(title: title, link: "https://\(host)/notes")]), in: context)
            let cards = row.face(startsGroup: true, showsAnyway: false, showsSpoilers: false).parts.compactMap {
                part -> CardLook? in
                if case .attachments(let nodes) = part, case .card(let card)? = nodes.first?.look { return card }
                return nil
            }
            return try XCTUnwrap(cards.first?.shownTitle)
        }
        XCTAssertTrue(try title(nil).contains(host), "the view cuts the place")
        XCTAssertEqual(try title(String(repeating: "W", count: 300)).count, 151)
    }

    private static func greys(_ image: CGImage) throws -> [UInt8] {
        var bytes = [UInt8](repeating: 255, count: image.width * image.height)
        let context = try XCTUnwrap(
            CGContext(
                data: &bytes, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue))
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        context.flush()
        return bytes
    }

    private static func darkest(_ image: CGImage) throws -> UInt8 { try greys(image).min() ?? 255 }
}
