import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The lines that lead to a thread: where they stand in a message, and where a finger finds them.
@MainActor
final class RowThreadLinesTests: XCTestCase {
    private typealias R = RowRecords

    private var window: UIWindow!
    private var tapped: [String] = []
    private var acts: TimelineActs!
    private let width: CGFloat = 390

    override func setUp() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.overrideUserInterfaceStyle = .light
        window.isHidden = false
        acts = TimelineActs()
        acts.openThread = { [unowned self] _, _ in tapped.append("thread") }
        acts.person = { [unowned self] _, _ in tapped.append("person") }
        acts.open = { [unowned self] _ in tapped.append("link") }
        acts.uncover = { [unowned self] _ in tapped.append("uncover") }
        acts.unlockRow = { [unowned self] _ in tapped.append("unlock") }
    }

    override func tearDown() async throws {
        window?.leave()
        window = nil
        acts = nil
    }

    private static func thread(unread: ThreadMark? = nil) -> ThreadSummary {
        ThreadSummary(replies: 2, lastReplyMs: R.at, participants: [], following: .unknown, unread: unread)
    }

    /// Shows the row at the top of the window. Its height. `keys`: by them a locked one is told.
    @discardableResult
    private func show(_ row: MessageRow, startsGroup: Bool = true, keys: Encryption? = nil) -> CGFloat {
        let drawing = TimelineDrawing.made(.ru, acts: acts)
        var context = drawing.context()
        if let keys {
            // The room says above its messages what opens them: each of them is one short line.
            context = RowContext(
                R.header(body: .enterPassphrase), formats: drawing.formats.rows, texts: drawing.texts, me: "maya",
                now: Date(timeIntervalSince1970: Double(R.at) / 1000))
            context.keys = keys
        }
        let value = RowValue(row, in: context)
        let host = UIHostingController(
            rootView: RowView(
                row: value, face: value.face(startsGroup: startsGroup), startsGroup: startsGroup, acts: acts
            )
            .environment(\.texts, drawing.texts)
            .background(Color.white))
        host.safeAreaRegions = []
        let page = UIViewController()
        window.rootViewController = page
        page.view.backgroundColor = .white
        page.addChild(host)
        page.view.addSubview(host.view)
        // In the window, or it is measured at the phone's text size.
        let height = host.sizeThatFits(in: CGSize(width: width, height: 10_000)).height
        host.view.frame = CGRect(x: 0, y: 0, width: width, height: height)
        host.didMove(toParent: page)
        window.layoutIfNeeded()
        return height
    }

    /// The window's lines down to `height`, three to a point, each with the greys right of `left`.
    private func lines(_ height: CGFloat, from left: CGFloat = 0) throws -> [[UInt8]] {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 3
        let bounds = CGRect(x: 0, y: 0, width: width, height: height)
        let image = UIGraphicsImageRenderer(bounds: bounds, format: format).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        let picture = try XCTUnwrap(image.cgImage)
        let wide = picture.width
        var bytes = [UInt8](repeating: 255, count: wide * picture.height)
        let context = try XCTUnwrap(
            CGContext(
                data: &bytes, width: wide, height: picture.height, bitsPerComponent: 8, bytesPerRow: wide,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue))
        context.draw(picture, in: CGRect(x: 0, y: 0, width: wide, height: picture.height))
        context.flush()
        return (0..<picture.height).map { Array(bytes[$0 * wide + Int(left * 3)..<($0 + 1) * wide]) }
    }

    /// Below the line over it a reply looks like every other message: the picture beside the name.
    func testAReplyIsDrawnLikeEveryMessageBelowItsLine() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            window.traitOverrides.preferredContentSizeCategory = size
            let plain = show(R.row(R.plain("On Friday.")))
            let expected = try lines(plain)
            let reply = show(R.row(R.plain("On Friday."), inThread: "When?"))
            let shown = try lines(reply)
            // From the name down; what is above it is empty in the one and the line in the other.
            let count = Int((plain - 14) * 3)
            let same = zip(shown.suffix(count), expected.suffix(count)).filter { one, other in
                zip(one, other).allSatisfy { abs(Int($0) - Int($1)) < 24 }
            }.count
            XCTAssertEqual(same, count, "lines that differ at \(size.rawValue)")
            if size == .large { XCTAssertEqual(reply - plain, 34, accuracy: 1.5) }
        }
    }

    /// As much room above the line under a message as below it to the next one, however many lines it has.
    func testTheGapsRoundTheLineUnderAMessageAreEven() async throws {
        // The words of the message have no letter below their line.
        let plain = show(R.row(R.plain("When")))
        let next: CGFloat = 10
        let marks: [(String, ThreadMark?)] = [("one", nil), ("two", ThreadMark(variant: .mention, filled: true))]
        for (name, unread) in marks {
            let height = show(R.row(R.plain("When"), thread: Self.thread(unread: unread)))
            // In Russian the mark of the second does not fit beside the rest.
            XCTAssertEqual(height - plain > 45, name == "two", name)
            let shown = try lines(height, from: 60)
            let inked = shown.indices.filter { shown[$0].contains { $0 < 170 } }
            let text = Int((plain - 2) * 3)
            let first = try XCTUnwrap(inked.first { $0 > text + 6 }, name)
            let last = try XCTUnwrap(inked.last, name)
            let (above, below) = (CGFloat(first - text) / 3, height - CGFloat(last) / 3 + next)
            XCTAssertEqual(above, below, accuracy: 4, "\(name): \(above) above, \(below) below")
            XCTAssertLessThan(max(above, below), 22, name)
        }
    }

    /// 44 points of height above the air at the row's end, and each place to tap has its own.
    func testWhereAFingerFindsTheLineUnderAMessage() async throws {
        let height = show(R.row(R.plain("When"), thread: Self.thread()))
        try await expect("thread", from: height - 45, to: height - 3, at: 200)
        try await expect("person", from: 12, to: height - 48, at: 70)
        let link = R.rich(R.block(.paragraph, R.span("www.example.org", link: "https://www.example.org/")))
        let linked = show(R.row(link, thread: Self.thread()))
        XCTAssertGreaterThan(linked, height)
        try await expect("thread", from: linked - 45, to: linked - 3, at: 90)
        try await expect("link", from: linked - 52, to: linked - 52, at: 90)
    }

    /// Words that are covered or locked are one place to tap: it ends where the thread's begins.
    func testWhereAFingerFindsTheLineUnderAClosedMessage() async throws {
        let covered = R.rich(R.block(.paragraph, R.span("hidden", spoiler: true)))
        let rows: [(String, MessageBody, Encryption?)] = [
            ("uncover", covered, nil), ("unlock", .encrypted(reason: .locked), .passphraseNeeded(lastWrong: false)),
        ]
        for (act, body, keys) in rows {
            for startsGroup in [true, false] {
                let height = show(R.row(body, thread: Self.thread()), startsGroup: startsGroup, keys: keys)
                try await expect("thread", from: height - 45, to: height - 3, at: 200)
                // All of the line of words.
                try await expect(act, from: startsGroup ? 26 : 3, to: startsGroup ? 42 : 20, at: 200)
            }
        }
    }

    func testWhereAFingerFindsTheLineOverAReply() async throws {
        for startsGroup in [true, false] {
            let height = show(R.row(R.plain("On Friday."), inThread: "When?"), startsGroup: startsGroup)
            try await expect("thread", from: 1, to: 43, at: 200)
            if startsGroup { try await expect("person", from: 46, to: 60, at: 70) }
            try await expect(nil, from: height - 4, to: height - 4, at: 200)
        }
    }

    private func expect(_ what: String?, from top: CGFloat, to bottom: CGFloat, at x: CGFloat) async throws {
        for y in Set([top, (top + bottom) / 2, bottom]).sorted() {
            tapped = []
            try await TestFinger.tap(CGPoint(x: x, y: y), in: window)
            if what != nil { try await waitUntil("a tap at \(y)") { !self.tapped.isEmpty } }
            XCTAssertEqual(tapped, what.map { [$0] } ?? [], "at \(y)")
        }
    }
}
