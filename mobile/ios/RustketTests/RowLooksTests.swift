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
                    R.span("secret", spoiler: true))), collapsed: .ignoredAuthor)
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
