import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What the actions of a row do, and whether its words can be read on their grounds.
@MainActor
final class RowLooksTests: XCTestCase {
    private typealias R = RowRecords

    func testTheActionsLeadWhereTheySay() throws {
        let row = R.row(
            R.rich(
                R.block(
                    .paragraph, R.span("the notes", link: "https://example.org/notes"),
                    R.span(" "), R.span("secret", spoiler: true))), collapsed: .ignoredAuthor)
        let acts = TimelineActs()
        var done: [String] = []
        acts.open = { done.append("open \($0.absoluteString)") }
        acts.uncover = { done.append("uncover \($0)") }
        acts.show = { done.append("show \($0)") }
        let value = RowValue(row, in: TimelineDrawing.made().context())
        for showsAnyway in [false, true] {
            let face = value.face(startsGroup: true, showsAnyway: showsAnyway, showsSpoilers: false)
            let view = RowView(row: value, face: face, startsGroup: true, acts: acts)
            for action in face.spoken.actions { view.act(action.kind) }
        }
        XCTAssertTrue(
            done == ["show \(row.id)", "open https://example.org/notes", "uncover \(row.id)"]
                || done == ["show \(row.id)", "uncover \(row.id)", "open https://example.org/notes"],
            "\(done.count) acts, not the three of the row")
    }

    func testTheActionsOfAFailedMessage() {
        let row = R.row(delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)))
        let acts = TimelineActs()
        var done: [String] = []
        acts.retry = { done.append("retry \($0)") }
        acts.discard = { done.append("discard \($0)") }
        let value = RowValue(row, in: TimelineDrawing.made().context())
        let face = value.face(startsGroup: true)
        let view = RowView(row: value, face: face, startsGroup: true, acts: acts)
        for action in face.spoken.actions { view.act(action.kind) }
        XCTAssertEqual(done, ["retry \(row.id)", "discard \(row.id)"])
    }

    /// The row before the discarded one stands where that stood, its "Discard" under the finger that taps once more.
    func testASecondDiscardWaits() {
        let acts = TimelineActs()
        var now = ContinuousClock.now
        acts.now = { now }
        var done: [String] = []
        acts.retry = { _ in done.append("retry") }
        acts.discard = { done.append("discard \($0)") }
        func tap(_ kind: FailedAction.Kind, _ id: String) {
            let row = Records.message(
                id, mine: true, delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)))
            let value = RowValue(row, in: TimelineDrawing.made().context())
            // As a finger and as VoiceOver do it.
            RowView(row: value, face: value.face(startsGroup: true), startsGroup: true, acts: acts).act(.failed(kind))
        }
        tap(.discard, "2")
        now += .milliseconds(400)
        tap(.discard, "1")
        XCTAssertEqual(done, ["discard 2"], "the message before it is gone too")
        tap(.retry, "1")
        XCTAssertEqual(done, ["discard 2", "retry"], "only \"Discard\" waits")
        now += .milliseconds(399)
        tap(.discard, "1")
        XCTAssertEqual(done.count, 2)
        // A tap that was not taken makes nobody wait longer.
        now += .milliseconds(1)
        tap(.discard, "1")
        XCTAssertEqual(done.last, "discard 1")
    }

    /// Quiet, no part of the link, and in its own order between letters from right to left.
    func testAHostIsDrawnBesideItsLink() throws {
        let row = R.row(
            R.rich(
                R.block(.paragraph, R.span("שלום", link: "https://2.b.example/"), R.host(" (2.b.example)"))))
        let face = RowValue(row, in: TimelineDrawing.made().context()).face(startsGroup: true)
        let text = RunDrawing.text(try XCTUnwrap(face.text.first).runs)
        let runs = Array(text.runs)
        XCTAssertEqual(runs.map { $0.link != nil }, [true, false])
        let host = try XCTUnwrap(runs.last)
        XCTAssertEqual(host.swiftUI.foregroundColor, Color(.secondaryText))
        XCTAssertEqual(String(text[host.range].characters), " \u{2066}(2.b.example)\u{2069}")
    }

    /// With one the quote and the card are higher, and with a long one still more. That they keep these lines where
    /// there is little room `RowPicturesTests.testNoTextIsCut` holds, whose sheet "5-hosts" has all of them.
    func testTheHostOfAQuoteACardAndAPreviewHasLinesOfItsOwn() throws {
        let long = String(repeating: "sub.", count: 22) + "other.example"
        let link = "https://other.example/"
        func height(_ attachment: Attachment) -> CGFloat {
            let row = RowValue(R.row(R.rich(), attachments: [attachment]), in: TimelineDrawing.made().context())
            let host = UIHostingController(
                rootView: RowView(
                    row: row, face: row.face(startsGroup: false), startsGroup: false, acts: TimelineActs()))
            host.safeAreaRegions = []
            return host.sizeThatFits(in: CGSize(width: 390, height: 10_000)).height
        }
        let line = UIFont.preferredFont(forTextStyle: .footnote).lineHeight
        let pairs: [(String, (String?) -> Attachment)] = [
            ("quote", { R.quote(id: nil, host: $0) }),
            ("card", { R.card(title: "shop.example", link: link, host: $0) }),
            ("preview", { R.preview(url: link, site: $0) }),
        ]
        for (what, made) in pairs {
            let (none, short, two) = (height(made(nil)), height(made("other.example")), height(made(long)))
            XCTAssertGreaterThan(short, none + 0.9 * line, what)
            XCTAssertGreaterThan(two, short + 0.9 * line, what)
        }
    }

    /// A text that can be selected takes the taps on its links.
    func testNoTextWithALinkCanBeSelected() throws {
        let words = RichBlock(.paragraph, [RichRun("words")])
        let link = RichBlock(
            .paragraph, [RichRun("the "), RichRun("notes", link: URL(string: "https://example.org/notes"))])
        XCTAssertTrue(BlocksView.isSelectable(words, of: 60, takesTaps: false))
        XCTAssertFalse(BlocksView.isSelectable(words, of: 61, takesTaps: false))
        XCTAssertFalse(BlocksView.isSelectable(link, of: 1, takesTaps: false))
        // There a tap anywhere shows what is covered.
        XCTAssertFalse(BlocksView.isSelectable(words, of: 1, takesTaps: true))
    }

    /// The whole row takes the tap that shows a spoiler, and it is as high as a finger.
    func testACoveredRowIsAsHighAsAFinger() async throws {
        func height(_ body: MessageBody) -> CGFloat {
            let row = RowValue(R.row(body), in: TimelineDrawing.made().context())
            let face = row.face(startsGroup: false, showsAnyway: false, showsSpoilers: false)
            let host = UIHostingController(
                rootView: RowView(row: row, face: face, startsGroup: false, acts: TimelineActs()))
            host.safeAreaRegions = []
            return host.sizeThatFits(in: CGSize(width: 390, height: 10_000)).height
        }
        XCTAssertLessThan(height(R.plain("secret")), 40)
        XCTAssertGreaterThanOrEqual(height(R.rich(R.block(.paragraph, R.span("secret", spoiler: true)))), 44)
    }

    // MARK: Contrast

    func testWordsCanBeReadOnTheirGrounds() {
        let ground = UIColor.systemBackground
        let card = UIColor.secondarySystemBackground
        let accent = UIColor(resource: .accent)
        let pairs: [(String, UIColor, UIColor)] = [
            ("quiet", UIColor(resource: .secondaryText), ground),
            ("quiet on a card", UIColor(resource: .secondaryText), card), ("link", accent, ground),
            ("link on a card", accent, card), ("error", UIColor(resource: .errorText), ground),
            ("mention of me", UIColor(resource: .onAccent), accent),
            ("words on a card", .label, card),
        ]
        for style in [UIUserInterfaceStyle.light, .dark] {
            let traits = UITraitCollection(userInterfaceStyle: style)
            for (what, words, behind) in pairs {
                let contrast = Contrast.of(words.resolvedColor(with: traits), behind.resolvedColor(with: traits))
                XCTAssertGreaterThanOrEqual(contrast, 4.5, "\(what), style \(style.rawValue)")
            }
        }
        let all = BadgePalette.of(.groupMention, dark: false)
        XCTAssertGreaterThanOrEqual(
            Contrast.of(UIColor(Color(rgb: all.content)), UIColor(Color(rgb: all.background))), 4.5)
    }
}

/// How well words can be read on a ground.
enum Contrast {
    static func of(_ one: UIColor, _ other: UIColor) -> Double {
        let (light, dark) = (max(luminance(one), luminance(other)), min(luminance(one), luminance(other)))
        return (light + 0.05) / (dark + 0.05)
    }

    private static func parts(_ color: UIColor) -> [CGFloat] {
        var (red, green, blue) = (CGFloat(0), CGFloat(0), CGFloat(0))
        color.getRed(&red, green: &green, blue: &blue, alpha: nil)
        return [red, green, blue]
    }

    /// A colour of this strength over another one.
    static func mix(_ color: UIColor, _ strength: CGFloat, over ground: UIColor, _ traits: UITraitCollection)
        -> UIColor
    {
        let mixed = zip(parts(ground.resolvedColor(with: traits)), parts(color.resolvedColor(with: traits))).map {
            $0 * (1 - strength) + $1 * strength
        }
        return UIColor(red: mixed[0], green: mixed[1], blue: mixed[2], alpha: 1)
    }

    private static func luminance(_ color: UIColor) -> Double {
        let linear = parts(color).map { part in
            part <= 0.04045 ? Double(part) / 12.92 : pow((Double(part) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
    }
}
