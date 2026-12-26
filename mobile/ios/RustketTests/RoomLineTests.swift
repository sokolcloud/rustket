import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A line of the rooms that changes looks as one that was made anew. What comes into a cell while SwiftUI
/// changes the screen can stay invisible for good, although the tree has it.
@MainActor
final class RoomLineTests: XCTestCase {
    @Observable final class Shown {
        var head: [HeadLine] = []
        var items: [RoomItem] = []
        var presence = true
    }

    private struct Screen: View {
        let shown: Shown
        let rooms: RoomListModel
        let texts: Texts

        var body: some View {
            RoomCollection(
                head: shown.head, items: shown.items,
                drawing: RowDrawing(
                    now: Date(timeIntervalSince1970: 1_000_000), formats: RoomFormats(.en), presence: shown.presence),
                covered: 0, texts: texts, rooms: rooms, retry: {}, act: { _ in }
            )
            .ignoresSafeArea()
        }
    }

    private let rooms = RoomListModel.alone()
    private let texts = Texts(directory: KitFiles.strings, language: .en) { _ in }
    private var window: UIWindow!

    override func setUp() async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.overrideUserInterfaceStyle = .light
        window.isHidden = false
    }

    override func tearDown() async throws {
        window?.leave()
        window = nil
    }

    private func show(_ shown: Shown) async throws {
        window.rootViewController = UIHostingController(rootView: Screen(shown: shown, rooms: rooms, texts: texts))
        try await waitUntil("the lines") { self.list?.visibleCells.isEmpty == false }
    }

    private var list: UICollectionView? {
        func find(_ view: UIView) -> UICollectionView? {
            view as? UICollectionView ?? view.subviews.lazy.compactMap(find).first
        }
        return window.flatMap(find)
    }

    private func picture() -> Data? {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        let size = CGSize(width: window.bounds.width, height: 300)
        return UIGraphicsImageRenderer(size: size, format: format).pngData { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
    }

    /// The picture once it stands still.
    private func stillPicture() async throws -> Data? {
        var last = picture()
        for _ in 0..<50 {
            try await Task.sleep(for: .milliseconds(50))
            let next = picture()
            if next == last { return next }
            last = next
        }
        XCTFail("the picture does not stand still")
        return last
    }

    /// Each state after each other one, against the same state alone.
    private func expectNoTrace<State>(
        _ states: [(name: String, state: State)], _ set: (Shown, State) -> Void
    ) async throws {
        var alone: [Data?] = []
        for (_, state) in states {
            let shown = Shown()
            set(shown, state)
            try await show(shown)
            alone.append(try await stillPicture())
        }
        for (index, picture) in alone.enumerated() {
            XCTAssertFalse(alone[..<index].contains(picture), "\(states[index].name) looks as another one")
        }
        let shown = Shown()
        set(shown, states[0].state)
        try await show(shown)
        for from in states.indices {
            for to in states.indices where to != from {
                set(shown, states[from].state)
                _ = try await stillPicture()
                set(shown, states[to].state)
                let changed = try await stillPicture()
                XCTAssertEqual(changed == alone[to], true, "\(states[to].name) after \(states[from].name)")
            }
        }
    }

    private func row(
        _ indicator: Indicator = Indicator(count: 0, variant: nil, dot: false, highlighted: false, marked: false),
        favorite: Bool = false, muted: Bool = false, invited: Bool = false, draft: Bool = false,
        status: PresenceStatus? = nil,
        lastActivityMs: Int64? = nil, preview: String? = nil
    ) -> RoomItem {
        let row = RoomRow(
            rid: "1", kind: .direct, name: "Room", roomName: "", avatarUrl: "", indicator: indicator,
            favorite: favorite, muted: muted, readOnly: false, encrypted: false, invited: invited, hasDraft: draft,
            dmStatus: status, lastActivityMs: lastActivityMs,
            preview: preview.map { RoomPreview(kind: .text, text: L10n.mobile_text(text: $0), tsMs: 1000) },
            read: !indicator.marked)
        return .room(row, key: "r:1")
    }

    func testARowThatChangesLooksAsOneMadeAnew() async throws {
        let count = Indicator(count: 5, variant: .mention, dot: false, highlighted: true, marked: false)
        let dot = Indicator(count: 0, variant: .unread, dot: true, highlighted: true, marked: false)
        try await expectNoTrace([
            ("a bare row", row()),
            ("a count", row(count, lastActivityMs: 1000, preview: "Hello")),
            ("a dot", row(dot, preview: "Hello")),
            ("marks", row(favorite: true, muted: true)),
            ("another mark", row(muted: true, invited: true, lastActivityMs: 1000)),
            ("a status", row(status: .online)),
        ]) { $0.items = [$1] }
    }

    /// The mark of a draft comes to the signs of the room and takes none of them away.
    func testADraftComesToARowOnScreen() async throws {
        func unread(_ variant: BadgeVariant, count: UInt64) -> Indicator {
            Indicator(count: count, variant: variant, dot: count == 0, highlighted: variant != .muted, marked: false)
        }
        let kinds: [(String, Indicator?, Bool)] = [
            ("read", nil, false), ("muted", unread(.muted, count: 3), true),
            ("a count", unread(.mention, count: 5), false),
            ("a dot", unread(.unread, count: 0), false),
        ]
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            window.traitOverrides.preferredContentSizeCategory = size
            try await expectNoTrace(
                kinds.flatMap { name, indicator, muted in
                    [false, true].map { draft in
                        let quiet = Indicator(count: 0, variant: nil, dot: false, highlighted: false, marked: false)
                        return (
                            "\(name), draft \(draft)",
                            row(indicator ?? quiet, muted: muted, draft: draft, lastActivityMs: 1000, preview: "Hello")
                        )
                    }
                }
            ) { $0.items = [$1] }
        }
    }

    func testAHeaderThatChangesLooksAsOneMadeAnew() async throws {
        func header(_ folded: Bool, _ mark: FoldMark? = nil) -> RoomItem {
            .header(SectionHeader(id: "all", title: .verbatim(text: "All"), folded: folded, mark: mark))
        }
        try await expectNoTrace([
            ("open", header(false)),
            ("folded", header(true)),
            ("a count", header(true, .count(Badge(count: 5, tone: .mention)))),
            ("a dot", header(true, .dot(.unread, rooms: 2))),
        ]) { $0.items = [$1] }
    }

    /// With the largest texts the strip scrolls with the rooms.
    func testAStripThatChangesLooksAsOneMadeAnew() async throws {
        window.traitOverrides.preferredContentSizeCategory = .accessibilityLarge
        func line(_ text: LocalizedText, detail: LocalizedText? = nil, retry: Bool = false) -> StatusLine {
            StatusLine(text: text, detail: detail, retry: retry)
        }
        let connecting = line(L10n.connection_connecting)
        try await expectNoTrace([
            ("connecting", [connecting]),
            ("lost", [line(L10n.connection_offline, detail: L10n.mobile_text(text: "Soon"), retry: true)]),
            ("two lines", [connecting, line(L10n.app_loading_rooms)]),
        ]) { shown, lines in
            shown.head = [.strip(lines)]
            shown.items = [row()]
        }
    }
}
