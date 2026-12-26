import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The bar over unread messages, on a window: one row of two stops, in every language.
@MainActor
final class UnreadLineTests: XCTestCase {
    private static let bars = [
        UnreadBar(count: 128, canJump: true), UnreadBar(count: nil, canJump: true),
        UnreadBar(count: 128, canJump: false), UnreadBar(count: nil, canJump: false),
    ]
    private static let widths: [CGFloat] = [375, 402]

    private var window: UIWindow!
    private var done: [String] = []

    override func setUp() async throws {
        try Ear.listen()
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.isHidden = false
    }

    override func tearDown() async throws {
        window.leave()
        window = nil
    }

    private func texts(_ language: TextLanguage) -> Texts {
        Texts(directory: KitFiles.strings, language: language) { XCTFail($0) }
    }

    private func line(_ bar: UnreadBar, _ texts: Texts, isJumping: Bool = false) -> AnyView {
        AnyView(
            UnreadLine(bar: bar, isJumping: isJumping) { [unowned self] in
                done.append("jump")
            } read: { [unowned self] in
                done.append("read")
            }
            .environment(\.texts, texts))
    }

    /// The bar as wide as this at the window's upper edge, laid out.
    private func show(
        _ bar: UnreadBar, _ texts: Texts, _ size: UIContentSizeCategory = .large, width: CGFloat = 375
    ) -> UIHostingController<AnyView> {
        let host = UIHostingController(rootView: line(bar, texts))
        host.safeAreaRegions = []
        window.traitOverrides.preferredContentSizeCategory = size
        window.rootViewController = host
        window.layoutIfNeeded()
        layOut(host, width)
        return host
    }

    private func layOut(_ host: UIHostingController<AnyView>, _ width: CGFloat) {
        let height = host.sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude)).height
        host.view.frame = CGRect(x: 0, y: 0, width: width, height: height)
        host.view.layoutIfNeeded()
    }

    private func stops() -> [Ear.Element] { Ear.elements(window) }

    /// Every bar in every language; `what` names it.
    private func each(
        _ sizes: [UIContentSizeCategory],
        _ check: (_ what: String, UnreadBar, Texts, UIContentSizeCategory, CGFloat) throws -> Void
    ) rethrows {
        for size in sizes {
            for language in TextLanguage.allCases {
                let texts = texts(language)
                for (number, bar) in Self.bars.enumerated() {
                    for width in Self.widths {
                        let what = "\(language.rawValue), bar \(number), \(size.rawValue), \(width)"
                        try check(what, bar, texts, size, width)
                    }
                }
            }
        }
    }

    func testOneLineAtTheUsualSize() throws {
        try each([.large]) { what, bar, texts, size, width in
            let host = show(bar, texts, size, width: width)
            XCTAssertEqual(host.view.bounds.height, 44, accuracy: 0.5, what)
            let read = try XCTUnwrap(stops().last).object.accessibilityFrame
            XCTAssertGreaterThanOrEqual(read.width, 43.99, what)
            XCTAssertGreaterThanOrEqual(read.height, 43.99, what)
            guard bar.canJump else { return }
            let jump = try XCTUnwrap(stops().first).object.accessibilityFrame
            XCTAssertGreaterThanOrEqual(jump.height, 43.99, what)
            // All that the ticks leave.
            XCTAssertEqual(jump.minX, 0, accuracy: 0.5, what)
            XCTAssertEqual(jump.maxX, read.minX, accuracy: 0.5, what)
        }
    }

    /// The bar is as high as its words need beside the arrow and the ticks, and these stay beside them.
    func testNoWordsAreCut() throws {
        try each([.extraExtraExtraLarge, .accessibilityExtraExtraExtraLarge]) { what, bar, texts, size, width in
            let host = show(bar, texts, size, width: width)
            let traits = UITraitCollection(preferredContentSizeCategory: size)
            let font = UIFont.preferredFont(forTextStyle: .footnote, compatibleWith: traits)
            let (first, read) = (try XCTUnwrap(stops().first), try XCTUnwrap(stops().last))
            let ticks = read.object.accessibilityFrame
            XCTAssertLessThanOrEqual(ticks.maxX, width + 0.5, what)
            XCTAssertLessThanOrEqual(first.object.accessibilityFrame.maxX, ticks.minX + 0.5, what)
            let look = UIImage.SymbolConfiguration(font: font)
            let arrow = try XCTUnwrap(UIImage(systemName: "arrow.up", withConfiguration: look)).size.width
            let room = ticks.minX - 16 - (bar.canJump ? arrow + 8 : 0)
            let words = height(texts.resolve(bar.words), font, width: room, in: texts.language)
            XCTAssertGreaterThanOrEqual(host.view.bounds.height, max(44, words), what)
            if texts.language == .ru, bar == Self.bars[0], width == 375, size == .accessibilityExtraExtraExtraLarge {
                let plain = height(texts.resolve(bar.words), font, width: room)
                XCTAssertLessThan(host.view.bounds.height, plain, "no hyphen")
            }
            // Nor the marks over their letters.
            let (bytes, side, _) = try gray(host)
            XCTAssertTrue(bytes.prefix(side).allSatisfy { abs(Int($0) - Int(bytes[0])) < 12 }, "\(what): over the edge")
        }
    }

    /// Of the words on lines of this width; with a language long ones are broken as it does.
    private func height(_ words: String, _ font: UIFont, width: CGFloat, in language: TextLanguage? = nil) -> CGFloat {
        var looks: [NSAttributedString.Key: Any] = [.font: font]
        if let language {
            let lines = NSMutableParagraphStyle()
            lines.hyphenationFactor = 1
            looks[.paragraphStyle] = lines
            looks[.languageIdentifier] = SpokenRules.voice(language)
        }
        return (words as NSString).boundingRect(
            with: CGSize(width: width, height: .greatestFiniteMagnitude), options: .usesLineFragmentOrigin,
            attributes: looks, context: nil
        ).height
    }

    func testTwoStopsThatSayAndDoWhatTheyShould() throws {
        try each([.large]) { what, bar, texts, size, width in
            _ = show(bar, texts, size, width: width)
            let stops = stops()
            XCTAssertEqual(stops.map(\.id), [bar.canJump ? "bar.jump" : "bar.words", "bar.read"], what)
            let title = texts.resolve(bar.title)
            let jump = texts.resolve(L10n.room_timeline_jump_first_unread)
            let label = bar == Self.bars[1] ? "\(title), \(jump)" : title
            let hint = bar == Self.bars[0] ? jump : ""
            XCTAssertEqual(stops.map(\.label), [label, texts.resolve(L10n.room_timeline_mark_read)], what)
            if bar.canJump {
                let called = stops[0].object.accessibilityUserInputLabels ?? []
                XCTAssertEqual(called, bar.count == nil ? [jump] : [title, jump], what)
            }
            XCTAssertEqual(stops.map { $0.object.accessibilityHint ?? "" }, [hint, ""], what)
            XCTAssertEqual(stops.map { $0.object.accessibilityValue ?? "" }, ["", ""], what)
            XCTAssertEqual(
                stops.map { $0.object.accessibilityTraits.contains(.button) }, [bar.canJump, true], what)
            done = []
            if bar.canJump { stops[0].activate() }
            stops[1].activate()
            XCTAssertEqual(done, bar.canJump ? ["jump", "read"] : ["read"], what)
        }
    }

    /// The ring stands in the arrow's place.
    func testNothingMovesWhenTheWayBegins() async throws {
        let sizes: [UIContentSizeCategory] = [
            .extraSmall, .large, .extraExtraExtraLarge, .accessibilityExtraExtraExtraLarge,
        ]
        let texts = texts(.ru)
        for size in sizes {
            for bar in Self.bars.prefix(2) {
                let host = show(bar, texts, size)
                let before = host.view.bounds.height
                let places = stops().map(\.object.accessibilityFrame)
                let still = try inked(host)
                host.rootView = line(bar, texts, isJumping: true)
                layOut(host, 375)
                let loading = texts.resolve(L10n.room_timeline_loading)
                try await waitUntil("the value") { self.stops().first?.object.accessibilityValue == loading }
                XCTAssertEqual(stops().map(\.id), ["bar.jump", "bar.read"])
                XCTAssertEqual(host.view.bounds.height, before, size.rawValue)
                XCTAssertEqual(stops().map(\.object.accessibilityFrame), places, size.rawValue)
                try await waitUntil("the ring") { (try? self.inked(host)) != still }
            }
        }
    }

    /// Beside the words and at the arrow's place, at every size.
    func testTheRingIsAsLargeAsTheArrow() async throws {
        let texts = texts(.en)
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            let host = show(Self.bars[0], texts, size)
            let arrow = try drawn(host)
            host.rootView = line(Self.bars[0], texts, isJumping: true)
            layOut(host, 375)
            // It fades in.
            try await waitUntil("the ring") {
                guard let ring = try? self.drawn(host) else { return false }
                return abs(ring.width - arrow.width) <= arrow.width * 0.35
                    && abs(ring.height - arrow.height) <= arrow.height * 0.35
                    && abs(ring.midX - arrow.midX) <= 2 && abs(ring.midY - arrow.midY) <= arrow.height * 0.2
            }
        }
    }

    /// The bar's picture from its upper edge down, and how many pixels wide and high it is.
    private func gray(_ host: UIHostingController<AnyView>) throws -> ([UInt8], Int, Int) {
        let image = try XCTUnwrap(picture(host).cgImage)
        let (width, height) = (image.width, image.height)
        var bytes = [UInt8](repeating: 0, count: width * height)
        try bytes.withUnsafeMutableBytes { bytes in
            let context = CGContext(
                data: bytes.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)
            try XCTUnwrap(context).draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        }
        return (bytes, width, height)
    }

    /// What is drawn before the words, in points.
    private func drawn(_ host: UIHostingController<AnyView>) throws -> CGRect {
        let (bytes, width, height) = try gray(host)
        // The divider is no part of it.
        let rows = 0..<height - 6
        let inked = (0..<width).map { column in
            rows.filter { abs(Int(bytes[$0 * width + column]) - Int(bytes[0])) > 12 }
        }
        let first = try XCTUnwrap(inked.firstIndex { !$0.isEmpty })
        // The spokes of the ring stand closer together than it stands to the words.
        let gap = Int(5 * CGFloat(width) / 375)
        let end = (first..<width - gap).first { inked[$0..<$0 + gap].allSatisfy(\.isEmpty) } ?? width
        let high = inked[first..<end].joined()
        let (top, bottom) = (try XCTUnwrap(high.min()), try XCTUnwrap(high.max()))
        let scale = CGFloat(width) / 375
        return CGRect(
            x: CGFloat(first) / scale, y: CGFloat(top) / scale, width: CGFloat(end - first) / scale,
            height: CGFloat(bottom - top) / scale)
    }

    private func inked(_ host: UIHostingController<AnyView>) throws -> Data {
        try XCTUnwrap(picture(host).pngData())
    }

    private func picture(_ host: UIHostingController<AnyView>) -> UIImage {
        UIGraphicsImageRenderer(bounds: host.view.bounds).image { _ in
            host.view.drawHierarchy(in: host.view.bounds, afterScreenUpdates: true)
        }
    }

    func testPictures() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for (look, style) in [("light", UIUserInterfaceStyle.light), ("dark", .dark)] {
            window.overrideUserInterfaceStyle = style
            for (name, size) in [
                ("usual", UIContentSizeCategory.large), ("xxxl", .extraExtraExtraLarge),
                ("largest", .accessibilityExtraExtraExtraLarge),
            ] {
                for language in TextLanguage.allCases {
                    let texts = texts(language)
                    var pictures: [UIImage] = []
                    for bar in Self.bars {
                        pictures.append(picture(show(bar, texts, size)))
                    }
                    let host = show(Self.bars[0], texts, size)
                    host.rootView = line(Self.bars[0], texts, isJumping: true)
                    layOut(host, 375)
                    // The ring has faded in: only the picture depends on it.
                    try await Task.sleep(for: .milliseconds(400))
                    pictures.append(picture(host))
                    let high = pictures.reduce(0) { $0 + $1.size.height + 12 }
                    let sheet = UIGraphicsImageRenderer(size: CGSize(width: 375, height: high)).image { context in
                        UIColor.systemBackground.resolvedColor(with: window.traitCollection).setFill()
                        context.fill(CGRect(x: 0, y: 0, width: 375, height: high))
                        var top: CGFloat = 0
                        for picture in pictures {
                            picture.draw(at: CGPoint(x: 0, y: top))
                            top += picture.size.height + 12
                        }
                    }
                    let file = URL(fileURLWithPath: folder)
                        .appendingPathComponent("unread-\(name)-\(language.rawValue)-\(look).png")
                    try XCTUnwrap(sheet.pngData()).write(to: file)
                }
            }
        }
    }
}
