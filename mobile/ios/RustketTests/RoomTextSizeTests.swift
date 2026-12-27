import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The lines of the rooms at every text size. No message names a room.
@MainActor
final class RoomTextSizeTests: XCTestCase {
    private static let sizes: [UIContentSizeCategory] = [
        .extraSmall, .small, .medium, .large, .extraLarge, .extraExtraLarge, .extraExtraExtraLarge,
        .accessibilityMedium, .accessibilityLarge, .accessibilityExtraLarge, .accessibilityExtraExtraLarge,
        .accessibilityExtraExtraExtraLarge,
    ]

    private let rooms = RoomListModel.alone()
    private let texts = Texts(directory: KitFiles.strings, language: .en) { _ in }
    private let drawing = RowDrawing(
        now: Date(timeIntervalSince1970: 1_000_000), formats: RoomFormats(.en, zone: .gmt), presence: true)
    private var window: UIWindow!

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

    private func row(
        _ number: Int, name: String = "Room", kind: RoomKind = .direct, count: UInt64 = 0, dot: Bool = false,
        marks: [RowMark] = [], at: Int64? = 1000, preview: String? = "Hello"
    ) -> RoomRow {
        RoomRow(
            rid: "\(number)", kind: kind, name: name, roomName: "", avatarUrl: "",
            indicator: Indicator(
                count: count, variant: count > 0 ? .mention : nil, dot: dot, highlighted: count > 0 || dot,
                marked: false),
            favorite: marks.contains(.favorite), muted: marks.contains(.muted), readOnly: false,
            encrypted: marks.contains(.encrypted), invited: marks.contains(.invited),
            hasDraft: marks.contains(.draft), dmStatus: .online, lastActivityMs: at,
            preview: preview.map { RoomPreview(kind: .text, text: L10n.mobile_text(text: $0), tsMs: 1000) },
            read: count == 0 && !dot,
            unsent: marks.contains(.notSent) ? .failed : marks.contains(.waiting) ? .waiting : nil)
    }

    private func picture(_ view: UIView, _ size: CGSize) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        return UIGraphicsImageRenderer(size: size, format: format).image { _ in
            view.drawHierarchy(in: view.bounds, afterScreenUpdates: true)
        }
    }

    // One list through all sizes

    private struct Lines {
        var head: [HeadLine] = []
        let items: [RoomItem]
    }

    /// Few at a time: at the largest text three lines fill the screen.
    private var shown: [Lines] {
        func item(_ row: RoomRow) -> RoomItem { .room(row, key: "r:\(row.rid)") }
        let long = String(repeating: "Everything about the move ", count: 6)
        let header = SectionHeader(
            id: "all", title: .verbatim(text: "All"), folded: true, mark: .count(Badge(count: 12, tone: .mention)))
        let strip = StatusLine(
            text: L10n.connection_offline, detail: L10n.mobile_text(text: "Soon"), retry: true)
        return [
            Lines(items: [
                item(row(1, count: 1234, marks: RowMark.allCases)), item(row(2, name: long, preview: long)),
                item(row(3, at: nil, preview: nil)),
            ]),
            Lines(items: [
                .header(header), item(row(4, name: "שלום עולם", dot: true, marks: [.favorite])),
                item(row(5, kind: .team(private: false), marks: [.muted, .draft])), item(row(6, count: 2)),
            ]),
            Lines(head: [.strip([strip])], items: [item(row(7, marks: [.encrypted])), item(row(8))]),
            Lines(head: [.secrets], items: [item(row(9))]),
        ]
    }

    private var list: UICollectionView? { window.rootViewController?.view as? UICollectionView }

    private func open(_ lines: Lines) async throws {
        window.rootViewController = RoomCollectionController(
            RoomCollection(
                head: lines.head, items: lines.items, drawing: drawing, covered: 0, texts: texts, rooms: rooms,
                retry: {}, act: { _ in }))
        try await waitUntil("the lines") { self.list?.visibleCells.isEmpty == false }
    }

    /// Once it stands still.
    private func stillPicture() async throws -> Data? {
        var last: Data?
        var same = 0
        try await waitUntil("a picture that stands still") {
            let next = self.picture(self.window, self.window.bounds.size).pngData()
            same = next == last ? same + 1 : 0
            last = next
            return same == 5
        }
        return last
    }

    /// As high as the line wants to be on this width.
    private func height(_ item: Int, of lines: Lines, _ size: UIContentSizeCategory, _ width: CGFloat) -> CGFloat {
        let line = Group {
            if item < lines.head.count {
                HeadLineView(line: lines.head[item], retry: {})
            } else {
                RoomLine(item: lines.items[item - lines.head.count], drawing: drawing, act: {})
            }
        }
        .environment(\.texts, texts)
        .environment(\.dynamicTypeSize, DynamicTypeSize(size) ?? .large)
        return UIHostingController(rootView: line)
            .sizeThatFits(in: CGSize(width: width, height: .greatestFiniteMagnitude)).height
    }

    /// The lines that were there before look as those of a list that never had another size, and have the
    /// height of their content.
    func testEachLineFollowsTheTextThroughAllSizes() async throws {
        for (number, lines) in shown.enumerated() {
            var anew: [Data?] = []
            for size in Self.sizes {
                window.traitOverrides.preferredContentSizeCategory = size
                try await open(lines)
                anew.append(try await stillPicture())
            }
            XCTAssertEqual(Set(anew).count, Self.sizes.count, "\(number): two sizes look the same")

            window.traitOverrides.preferredContentSizeCategory = Self.sizes[0]
            try await open(lines)
            for (size, alone) in zip(Self.sizes, anew) {
                let what = "lines \(number), \(size.rawValue)"
                window.traitOverrides.preferredContentSizeCategory = size
                let changed = try await stillPicture()
                XCTAssertTrue(changed == alone, "\(what): not as made anew")
                let list = try XCTUnwrap(list)
                XCTAssertFalse(list.visibleCells.isEmpty)
                for path in list.indexPathsForVisibleItems {
                    let frame = try XCTUnwrap(list.cellForItem(at: path)?.frame)
                    XCTAssertEqual(
                        frame.height, height(path.item, of: lines, size, frame.width), accuracy: 0.5,
                        "\(what), line \(path.item)")
                }
            }
        }
    }

    // A name and its marks

    private struct Ink {
        let image: CGImage
        let bytes: [UInt8]

        @MainActor
        init(_ picture: UIImage) throws {
            image = try XCTUnwrap(picture.cgImage)
            var bytes = [UInt8](repeating: 0, count: image.width * image.height * 4)
            let context = try XCTUnwrap(
                CGContext(
                    data: &bytes, width: image.width, height: image.height, bitsPerComponent: 8,
                    bytesPerRow: image.width * 4, space: CGColorSpaceCreateDeviceRGB(),
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            self.bytes = bytes
        }

        /// Whether something is drawn in these columns, in points.
        func isDrawn(in columns: Range<Int>) -> Bool {
            for y in 0..<image.height {
                for x in columns.lowerBound * 2..<columns.upperBound * 2 {
                    let at = (y * image.width + x) * 4
                    if bytes[at..<at + 3].contains(where: { $0 < 0xF0 }) { return true }
                }
            }
            return false
        }

        func part(_ columns: Range<Int>) -> Data? {
            image.cropping(
                to: CGRect(x: columns.lowerBound * 2, y: 0, width: columns.count * 2, height: image.height)
            ).flatMap { UIImage(cgImage: $0).pngData() }
        }
    }

    /// The narrowest iPhone, unless its display is zoomed.
    private static let width = 375

    /// A view alone at the upper end of a window of that width.
    private func ink(_ view: some View, _ size: UIContentSizeCategory) async throws -> Ink {
        window.traitOverrides.preferredContentSizeCategory = size
        window.frame = CGRect(x: 0, y: 0, width: Self.width, height: 700)
        window.rootViewController = UIHostingController(
            rootView: view.frame(maxHeight: .infinity, alignment: .top).ignoresSafeArea()
                .environment(\.texts, texts))
        _ = try await stillPicture()
        return try Ink(picture(window, window.bounds.size))
    }

    private func line(_ row: RoomRow) -> RoomLine {
        RoomLine(item: .room(row, key: "r:\(row.rid)"), drawing: drawing, act: {})
    }

    /// The name of a room with all marks is read to its last letter, and nothing stands out of the line.
    func testANameIsSeenBesideAllItsMarks() async throws {
        for size in [.accessibilityMedium, .accessibilityExtraExtraExtraLarge] as [UIContentSizeCategory] {
            // The last two have the widest symbols.
            for kind in [.channel, .discussion, .team(private: true)] as [RoomKind] {
                let what = "\(kind), \(size.rawValue)"
                let one = try await ink(line(row(1, name: "Room A", kind: kind, marks: RowMark.allCases)), size)
                let other = try await ink(line(row(1, name: "Room B", kind: kind, marks: RowMark.allCases)), size)
                XCTAssertNotEqual(one.part(0..<Self.width), other.part(0..<Self.width), "\(what): the last letter")
                for edge in [0..<15, Self.width - 15..<Self.width] {
                    XCTAssertFalse(one.isDrawn(in: edge), "\(what): out of the line")
                }
                // The avatar stands where it stands without marks.
                let bare = try await ink(line(row(1, name: "Room A", kind: kind)), size)
                XCTAssertEqual(one.part(0..<60), bare.part(0..<60), "\(what): the avatar")
            }
        }
    }

    /// A number and a date are read to their last digit: 6 and 9 are equally wide, so nothing else differs.
    func testANumberAndADateAreSeenToTheirLastDigit() async throws {
        let now = Date(timeIntervalSince1970: 315_532_800)
        // On the same day of 1976 and of 1979.
        func line(_ count: UInt64, _ seconds: Int64) -> RoomLine {
            let row = row(1, count: count, marks: RowMark.allCases, at: seconds * 1000)
            let drawing = RowDrawing(now: now, formats: RoomFormats(.en, zone: .gmt), presence: true)
            return RoomLine(item: .room(row, key: "r:1"), drawing: drawing, act: {})
        }
        for size in Self.sizes {
            let one = try await ink(line(1236, 189_302_400), size)
            let otherNumber = try await ink(line(1239, 189_302_400), size)
            let otherDate = try await ink(line(1236, 283_996_800), size)
            let whole = one.part(0..<Self.width)
            XCTAssertNotEqual(whole, otherNumber.part(0..<Self.width), "\(size.rawValue): the number")
            XCTAssertNotEqual(whole, otherDate.part(0..<Self.width), "\(size.rawValue): the date")
            XCTAssertFalse(one.isDrawn(in: Self.width - 15..<Self.width), "\(size.rawValue): out of the line")
        }
    }

    /// The same as the title of a room's page.
    func testATitleIsSeenBesideAllItsMarks() async throws {
        let look = RowRules.look(row(1, kind: .team(private: true), marks: RowMark.allCases), presence: false)
        func title(_ name: String) -> some View {
            RoomName(name: name, look: look, lines: nil, font: .title2).padding(.horizontal, 24)
        }
        for size in Self.sizes.suffix(5) {
            let one = try await ink(title("Room A"), size)
            let other = try await ink(title("Room B"), size)
            XCTAssertNotEqual(one.part(0..<Self.width), other.part(0..<Self.width), "\(size.rawValue): the last letter")
            for edge in [0..<22, Self.width - 22..<Self.width] {
                XCTAssertFalse(one.isDrawn(in: edge), "\(size.rawValue): out of the page")
            }
        }
    }
}
