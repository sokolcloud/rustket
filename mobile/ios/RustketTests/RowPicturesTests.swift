import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures of every kind of row and line, for a person to look at: written into the folder that
/// `RUSTKET_ROW_PICTURES` names, and skipped without it.
@MainActor
final class RowPicturesTests: XCTestCase {
    private typealias R = RowRecords

    /// The invented words of a look.
    private struct Words {
        let name, short, long, link, code: String

        static let en = Words(
            name: "Maya Lindqvist", short: "Lunch at one?",
            long: "The build is green again, and the notes for the release are in the usual place.",
            link: "the release notes", code: "let answer = values.filter { $0.isReady }.map(\\.count).reduce(0, +)")
        static let ru = Words(
            name: "Екатерина Воробьёва", short: "Обед в час?",
            long: "Сборка снова зелёная, а заметки к выпуску лежат там же, где и всегда.",
            link: "заметки к выпуску", code: "let ответ = значения.filter { $0.готово }.map(\\.число).reduce(0, +)")
        static let th = Words(
            name: "ณัฐธิดา ศรีสุวรรณ", short: "กินข้าวเที่ยงกี่โมง", long: "การสร้างผ่านแล้วและบันทึกของรุ่นนี้อยู่ในที่เดิมทุกครั้งที่ปล่อยรุ่นใหม่",
            link: "บันทึกของรุ่น", code: "let answer = values.map(\\.count).reduce(0, +)")
    }

    private struct Look {
        let name: String
        let language: TextLanguage
        let words: Words
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
    }

    private let looks = [
        Look(name: "light-en", language: .en, words: .en, style: .light, size: .large),
        Look(name: "dark-ru", language: .ru, words: .ru, style: .dark, size: .large),
        Look(
            name: "largest-th", language: .th, words: .th, style: .light, size: .accessibilityExtraExtraExtraLarge),
    ]

    private struct Drawn: Identifiable {
        let id: Int
        let line: TimelineLine
        let item: TimelineItem
    }

    private func texts(_ w: Words) -> [MessageRow] {
        let author = R.author(w.name)
        return [
            R.row(R.plain(w.long), author: author),
            R.row(R.plain(w.short), author: author, edited: true).following,
            R.row(
                R.rich(
                    R.block(
                        .paragraph, R.span("Bold ", bold: true), R.span("italic ", italic: true),
                        R.span("strike", strike: true), R.span(" "), R.span("code()", code: true), R.span(" "),
                        R.span(w.link, link: "https://example.org/notes"), R.span(" "),
                        R.span("@leo", mention: MentionRef(kind: .user, target: "leo")), R.span(" "),
                        R.span("@maya", mention: MentionRef(kind: .user, target: "maya")), R.span(" "),
                        R.span("@all", mention: MentionRef(kind: .all, target: "all")))), author: author),
            R.row(
                R.rich(
                    R.block(.heading(level: 1), R.span(w.short)), R.block(.heading(level: 2), R.span(w.short)),
                    R.block(.heading(level: 3), R.span(w.short)), R.block(.heading(level: 4), R.span(w.short)),
                    R.block(.paragraph), R.block(.rule),
                    R.block(.listItem(ordered: false, number: nil, level: 0), R.span(w.long)),
                    R.block(.listItem(ordered: false, number: nil, level: 2), R.span(w.long)),
                    R.block(.listItem(ordered: true, number: 9, level: 0), R.span(w.short)),
                    R.block(.listItem(ordered: true, number: 10, level: 0), R.span(w.long)),
                    R.block(.task(done: true), R.span(w.short)), R.block(.task(done: false), R.span(w.long))),
                author: author),
            R.row(
                R.rich(
                    R.block(.paragraph, quote: 1, R.span(w.long)), R.block(.paragraph, quote: 2, R.span(w.short)),
                    R.block(.paragraph, quote: 5, R.span(w.short)),
                    R.block(.code(language: "swift"), R.span(w.code, code: true)),
                    R.block(
                        .paragraph, R.span(w.short + " "), R.span("secret words", spoiler: true), R.span(" ok"))),
                author: author),
            R.row(R.rich(R.block(.bigEmoji, R.span("🎉👍"))), author: author, encrypted: .decrypted),
            R.row(R.plain(w.short), author: author, encrypted: .decrypted).following,
        ]
    }

    private func attachments(_ w: Words) -> [MessageRow] {
        let author = R.author(w.name)
        return [
            R.row(
                R.rich(), author: author,
                attachments: [R.image(name: "IMG_20261221_103000_long_name.png", caption: R.text(w.long))]),
            R.row(
                R.rich(), author: author,
                attachments: [
                    R.file(), R.file(name: nil, media: .audio), R.file(name: "demo.mp4", media: .video),
                    R.image(name: "key.png", encrypted: true), R.removed(),
                ]),
            R.row(
                R.plain(w.short), author: author,
                attachments: [
                    R.quote(author: w.name, text: w.long), R.quote(author: "Leo", text: w.short, depth: 1),
                    R.image(depth: 2),
                ]),
            R.row(
                R.plain(w.short), author: author,
                attachments: [
                    R.card(title: w.short, link: "https://example.org/a/b", author: "CI", text: w.long), R.preview(),
                ]),
            R.row(
                R.plain(w.short), author: author, attachments: [R.quote(text: w.short)], moreAttachments: 3,
                partHidden: true),
        ]
    }

    /// Where a link leads, beside each kind of words that say another place; also as long as the facade gives it.
    private func hosts(_ w: Words) -> [MessageRow] {
        let author = R.author(w.name)
        let long = String(repeating: "shop.example.", count: 6) + "other.example"
        let link = "https://other.example/x"
        return ["other.example", long].flatMap { host in
            [
                R.row(
                    R.rich(
                        R.block(
                            .paragraph, R.span(w.short + " "), R.span("shop.example", link: link),
                            R.host(" (\(host))"), R.span(" " + w.short)),
                        R.block(.paragraph, R.host("(\(host)) "), R.span(w.long + " " + w.long, link: link)),
                        // Letters from right to left around a host that begins with a number.
                        R.block(
                            .paragraph, R.span("שלום "), R.span("שלום", link: link), R.host(" (2.\(host))"),
                            R.span(" שלום"))),
                    author: author),
                R.row(
                    R.plain(w.short), author: author,
                    attachments: [
                        R.quote(author: w.name, text: w.long, id: nil, host: host),
                        R.quote(author: "", text: w.short, id: nil, atMs: nil, host: host),
                    ]),
                R.row(
                    R.plain(w.short), author: author,
                    attachments: [
                        R.card(title: "shop.example", link: link, author: "CI", text: w.short, host: host),
                        R.preview(url: link, title: w.short, site: "\(host) · \(w.name)"),
                    ]),
            ]
        }
    }

    private func states(_ w: Words) -> [MessageRow] {
        let author = R.author(w.name)
        return [
            R.row(
                R.plain(w.short), author: author,
                thread: ThreadSummary(
                    replies: 12, lastReplyMs: R.at - 3 * R.day, participants: [], following: .following,
                    unread: ThreadMark(variant: .mention, filled: true)),
                reactions: [
                    R.reaction("👍", count: 3, mine: true), R.reaction("🎉", count: 12), R.reaction(":party_parrot:"),
                    R.reaction("❤️", count: 120, mine: true), R.reaction("😄"),
                ], moreReactions: 4),
            R.row(R.plain(w.short), author: author, inThread: w.long),
            R.row(R.plain(w.long), author: author, edited: true, delivery: .sending),
            R.row(R.plain(w.short), author: author, delivery: .failed(error: Self.offline)).following,
            R.row(R.plain(w.long), author: author, delivery: .failed(error: Self.offline), maybeSent: true),
            R.row(R.plain(w.short), author: author, delivery: .failed(error: Self.offline)).named("waits"),
            R.row(R.plain(w.long), author: author, edited: true, openLock: true),
            R.row(R.plain(w.short), author: author, openLock: true).following,
            R.row(R.plain(w.long), author: author, openLock: true).following,
            R.row(.encrypted(reason: .locked), author: author),
            R.row(.encrypted(reason: .noKey), author: author).following,
            R.row(.removed, author: author),
            R.row(R.plain(w.short), author: author, encrypted: .decryptedPlaintextEdited),
            R.row(R.plain(w.short), author: author, collapsed: .ignoredAuthor),
            R.row(.system(text: L10n.room_render_sys_uj(user: w.name)), author: author),
            R.row(
                .system(text: L10n.room_render_sys_uj(user: w.name)), author: author,
                call: VideoCallCard(callId: "c", state: .loading, canJoin: false, again: nil, faces: [], joined: 0)),
            R.row(R.rich(R.block(.paragraph, R.span(w.long)), cut: true), author: author),
        ]
    }

    private static let offline = FfiError.NotConnected.info()

    private func lines(_ rows: [MessageRow], _ context: RowContext) -> [Drawn] {
        rows.enumerated().map { index, row in
            Drawn(
                id: index,
                line: TimelineLine(id: "m:\(index)", atMs: 0, startsGroup: !row.followsPrevious),
                item: .message(RowValue(row, in: context)))
        }
    }

    private func between() -> [Drawn] {
        let tops: [(TopState, Bool)] = [
            (.loading, false), (.failed(L10n.mobile_error_server_generic), false), (.more, true), (.start, false),
        ]
        let items =
            tops.map { TimelineItem.top($0.0, offersOlder: $0.1) }
            + [.day(.today), .day(.date(Date(timeIntervalSince1970: 1_797_000_000), hasYear: true)), .divider]
        return items.enumerated().map {
            Drawn(id: $0, line: TimelineLine(id: "d:2026-12-21", atMs: 0, isMessage: false), item: $1)
        }
    }

    /// Offered its own height, a line takes all of it: a text that ends in "…" would leave some.
    func testNoTextIsCut() async throws {
        try await eachSheet { name, look, drawn, drawing, window in
            for one in drawn {
                let height = self.height(one, drawing, in: window)
                let tight = self.height(one, drawing, in: window, offered: height)
                XCTAssertEqual(tight, height, accuracy: 0.5, "line \(one.id) of \(name) in \(look.name)")
            }
        }
    }

    /// Were a text drawn in fewer lines than it was measured in, the rest would stay empty below the words.
    func testEveryLineThatIsMeasuredIsDrawn() async throws {
        try await eachSheet { name, look, drawn, drawing, window in
            let line = UIFont.preferredFont(forTextStyle: .footnote, compatibleWith: window.traitCollection).lineHeight
            for one in drawn {
                // Around the words of a button there is room for a finger.
                guard case .message(let row) = one.item,
                    case let face = row.face(startsGroup: true, showsAnyway: false, showsSpoilers: false),
                    face.failed == nil, face.spoken.actions.allSatisfy({ $0.kind != .show })
                else { continue }
                let image = try XCTUnwrap(self.picture(one, drawing, in: window).cgImage)
                XCTAssertLessThan(
                    try Self.emptyBelow(image) / 2, 6 + 0.6 * line, "line \(one.id) of \(name) in \(look.name)")
            }
        }
    }

    /// How many lines of points at the end are of one colour.
    private static func emptyBelow(_ image: CGImage) throws -> CGFloat {
        var bytes = [UInt8](repeating: 0, count: image.width * image.height)
        let context = try XCTUnwrap(
            CGContext(
                data: &bytes, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue))
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        context.flush()
        let ground = Int(bytes[0])
        // The last line of points may be half of the row only.
        let last = bytes.dropLast(image.width).lastIndex { abs(Int($0) - ground) > 12 } ?? 0
        return CGFloat(image.height - last / image.width)
    }

    func testPictures() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"] else {
            throw XCTSkip("no folder for the pictures")
        }
        try await eachSheet { name, look, drawn, drawing, window in
            let rows = try drawn.map { try self.picture($0, drawing, in: window) }
            let file = URL(fileURLWithPath: folder).appendingPathComponent("\(name)-\(look.name).png")
            try XCTUnwrap(Self.sheet(rows).pngData()).write(to: file)
        }
    }

    private func eachSheet(
        _ act: (String, Look, [Drawn], TimelineDrawing, UIWindow) throws -> Void
    ) async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = UIWindow(windowScene: try XCTUnwrap(scene))
        defer { window.leave() }
        window.isHidden = false
        for look in looks {
            window.overrideUserInterfaceStyle = look.style
            window.traitOverrides.preferredContentSizeCategory = look.size
            let acts = TimelineActs()
            acts.isRetrying = { $0 == "waits" }
            let drawing = TimelineDrawing.made(look.language, acts: acts)
            let context = drawing.context()
            let sheets = [
                ("1-texts", lines(texts(look.words), context)),
                ("2-attachments", lines(attachments(look.words), context)),
                ("3-states", lines(states(look.words), context)), ("4-between", between()),
                ("5-hosts", lines(hosts(look.words), context)),
            ]
            for (name, drawn) in sheets { try act(name, look, drawn, drawing, window) }
        }
    }

    private func picture(_ drawn: Drawn, _ drawing: TimelineDrawing, in window: UIWindow) throws
        -> UIImage
    {
        let host = UIHostingController(
            rootView: TimelineLineView(line: drawn.line, item: drawn.item, drawing: drawing)
                .environment(\.texts, drawing.texts))
        host.safeAreaRegions = []
        window.rootViewController = host
        window.layoutIfNeeded()
        let height = height(drawn, drawing, in: window)
        window.frame = CGRect(x: 0, y: 0, width: 390, height: height)
        window.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        var isDrawn = false
        let image = UIGraphicsImageRenderer(size: window.bounds.size, format: format).image { _ in
            isDrawn = window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        // Of a window that is too high (3122 points were) there is none at all.
        XCTAssertTrue(isDrawn, "no picture of line \(drawn.id), \(height) points high")
        return image
    }

    /// How high it is alone.
    private func height(
        _ drawn: Drawn, _ drawing: TimelineDrawing, in window: UIWindow, offered: CGFloat = 100_000
    ) -> CGFloat {
        let size = DynamicTypeSize(window.traitCollection.preferredContentSizeCategory) ?? .large
        let host = UIHostingController(
            rootView: TimelineLineView(line: drawn.line, item: drawn.item, drawing: drawing)
                .environment(\.texts, drawing.texts)
                .environment(\.dynamicTypeSize, size))
        host.safeAreaRegions = []
        return host.sizeThatFits(in: CGSize(width: 390, height: offered)).height
    }

    /// Below each other, in as many columns as it takes.
    private static func sheet(_ rows: [UIImage]) -> UIImage {
        var places: [CGPoint] = []
        var (x, y, height) = (CGFloat(0), CGFloat(0), CGFloat(0))
        for row in rows {
            if y > 0, y + row.size.height > 1100 { (x, y) = (x + row.size.width + 10, 0) }
            places.append(CGPoint(x: x, y: y))
            y += row.size.height
            height = max(height, y)
        }
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        let size = CGSize(width: x + 390, height: height)
        return UIGraphicsImageRenderer(size: size, format: format).image { context in
            UIColor.orange.setFill()
            context.fill(CGRect(origin: .zero, size: size))
            for (row, place) in zip(rows, places) { row.draw(at: place) }
        }
    }
}

extension MessageRow {
    /// The same message within a group.
    fileprivate var following: MessageRow { named(id, followsPrevious: true) }
}
