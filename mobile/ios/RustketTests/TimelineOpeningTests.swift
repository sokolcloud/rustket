import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The list opens line by line, with another estimate for as long as that takes: it must come to rest at its end
/// whatever the lines are and whatever goes on meanwhile, and follow its insets afterwards.
@MainActor
final class TimelineOpeningTests: XCTestCase {
    private var window: UIWindow!
    private var room: MadeRoom!

    override func tearDown() async throws { close() }

    private func close() {
        window?.leave()
        window = nil
        room = nil
    }

    private var list: UICollectionView { room.controller.view as! UICollectionView }

    private func open(_ size: UIContentSizeCategory = .large, frame: CGRect? = nil) async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        if let frame { window.frame = frame }
        window.traitOverrides.preferredContentSizeCategory = size
        window.rootViewController = UINavigationController(rootViewController: room.controller)
        window.isHidden = false
        try await waitUntil("the lines") { !self.list.visibleCells.isEmpty }
        try await still()
    }

    private func still() async throws {
        var last = (CGFloat.nan, CGFloat.nan)
        var same = 0
        try await waitUntil("a list at rest") {
            let now = (self.list.contentOffset.y, self.list.contentSize.height)
            same = now == last ? same + 1 : 0
            last = now
            return same == 5
        }
    }

    /// The last line, or the one of `id`, ends where the free area does, also after that has become smaller.
    private func expectEnd(_ what: String, of id: String? = nil, line: UInt = #line) async throws {
        for inset in [0, 30, 0] as [CGFloat] {
            room.controller.additionalSafeAreaInsets.bottom = inset
            window.layoutIfNeeded()
            try await still()
            let frame = try XCTUnwrap(TimelineRecorder.frame(of: room.controller))
            let last = frame.lines.values.map(\.upperBound).max()
            let end = try XCTUnwrap(id.map { frame.lines[$0]?.upperBound } ?? last, line: line)
            XCTAssertEqual(end, frame.free.upperBound, accuracy: 1, "\(what), inset \(inset)", line: line)
        }
    }

    func testAnyLinesOpenAtTheirEnd() async throws {
        let kinds: [(String, Int, (inout MadeRow) -> Void)] = [
            ("the last one higher than the screen", 40, { if $0.number == 100_039 { $0.lines = 120 } }),
            ("all higher than the screen", 10, { $0.lines = 80 }),
            ("many low ones", 200, { ($0.lines, $0.hasFile, $0.startsGroup) = (1, false, false) }),
            ("fewer than fill it", 2, { $0.lines = 1 }),
        ]
        for size in [UIContentSizeCategory.extraSmall, .accessibilityExtraExtraExtraLarge] {
            for (what, count, change) in kinds {
                room = MadeRoom(100_000..<100_000 + count, change: change)
                try await open(size)
                try await expectEnd(what)
                close()
            }
        }
    }

    /// At accessibility sizes the list has lines of its own at the end. On a turned phone the note leaves the newest
    /// message too little room, and the list opens at the end of the reason, lower still at the message's.
    func testTheLineAtTheEndIsSeen() async throws {
        for (height, last) in [(CGFloat(500), nil), (300, "end"), (200, "m:100039")] {
            room = MadeRoom(100_000..<100_040)
            let end = RoomEnd(
                reason: L10n.room_composer_block_read_only, more: L10n.mobile_room_encryption_later)
            room.controller.show(room.view, room.drawing, end: end)
            try await open(.accessibilityLarge, frame: CGRect(x: 0, y: 0, width: 760, height: height))
            try await expectEnd("the line at the end, \(height) high", of: last)
            close()
        }
    }

    func testAnotherEpochOpensAtItsEndWhateverGoesOn() async throws {
        let events: [(String, (UICollectionView) -> Void)] = [
            ("a finger", { [unowned self] in room.controller.scrollViewWillBeginDragging($0) }),
            (
                "another size",
                { [unowned self] _ in window.traitOverrides.preferredContentSizeCategory = .accessibilityLarge }
            ),
            ("a turn", { [unowned self] _ in window.frame = CGRect(x: 0, y: 0, width: 874, height: 402) }),
        ]
        for (what, begin) in events {
            for next in [100_010..<100_110, 200_000..<200_100, 100_000..<100_000] {
                room = MadeRoom(100_000..<100_100)
                try await open()
                for _ in 1...8 {
                    list.contentOffset.y = list.contentSize.height / 2
                    list.layoutIfNeeded()
                }
                begin(list)
                window.layoutIfNeeded()
                room.epoch += 1
                room.change { $0 = next.map(MadeRow.init) }
                room.controller.scrollViewDidEndDragging(list, willDecelerate: false)
                try await expectEnd("\(what), \(next.count) lines")
                close()
            }
        }
    }
}
