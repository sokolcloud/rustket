import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The list of the rooms under a finger. The finger is told by hand; UIKit itself takes the list nowhere.
/// No message names a room.
@MainActor
final class RoomScrollTests: XCTestCase {
    private let texts = Texts(directory: KitFiles.strings, language: .en) { _ in }
    private var window: UIWindow!
    private var controller: RoomCollectionController!
    private var rooms: RoomListModel!
    private var opened: [String] = []
    private var revision: UInt64 = 1

    override func setUp() async throws {
        rooms = RoomListModel(strip: StripModel(clock: .system))
        _ = rooms.take(.signedIn)
        give(0..<200)
        controller = RoomCollectionController(input())
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.traitOverrides.preferredContentSizeCategory = .large
        window.rootViewController = UINavigationController(rootViewController: controller)
        window.isHidden = false
        try await waitUntil("the first lines") { !self.list.visibleCells.isEmpty }
    }

    override func tearDown() async throws {
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
        controller = nil
        rooms = nil
    }

    private var list: UICollectionView { controller.view as! UICollectionView }

    private func snapshot(_ numbers: some Sequence<Int>) -> RoomListSnapshot {
        revision += 1
        let section = RoomSection(
            id: "all", kind: nil, title: .verbatim(text: "All"), rooms: numbers.map { RoomRow($0, preview: "Hello") },
            folded: nil)
        return RoomListSnapshot(revision: revision, filter: "", loaded: true, sections: [section])
    }

    private func give(_ numbers: some Sequence<Int>) { rooms.take(snapshot(numbers)) }

    /// `items`: what the model does not show, if anything.
    private func input(
        head: [HeadLine] = [], items: [RoomItem]? = nil, covered: CGFloat = 0, minute: Double = 0
    ) -> RoomCollection {
        RoomCollection(
            head: head, items: items ?? rooms.shown.items,
            drawing: RowDrawing(
                now: Date(timeIntervalSince1970: 1_000_000 + minute * 60), formats: RoomFormats(.en), presence: true),
            covered: covered, texts: texts, rooms: rooms, retry: {},
            act: { [weak self] item in if case .room(let row, _) = item { self?.opened.append(row.rid) } })
    }

    private func path(_ item: Int) -> IndexPath { IndexPath(item: item, section: 0) }

    /// Puts a finger on the line; the other one takes it off.
    private func press(_ item: Int) throws -> () -> Void {
        let place = try XCTUnwrap(list.backgroundView as? TouchWatch.Place)
        let frame = try XCTUnwrap(list.layoutAttributesForItem(at: path(item))?.frame)
        let finger = Finger(list.convert(CGPoint(x: frame.midX, y: frame.midY), to: nil))
        place.touches.touchesBegan([finger], with: UIEvent())
        return { place.touches.touchesEnded([finger], with: UIEvent()) }
    }

    // The list after another text size

    /// In the middle of the list the text gets larger, and the lines settle.
    private func grow() {
        list.scrollToItem(at: path(100), at: .top, animated: false)
        list.layoutIfNeeded()
        window.traitOverrides.preferredContentSizeCategory = .accessibilityLarge
        window.updateTraitsIfNeeded()
        window.layoutIfNeeded()
    }

    /// Whether the list may be scrolled, or is put back by the next layout.
    private func canBeScrolled() -> Bool {
        let y = list.contentOffset.y + 60
        list.contentOffset.y = y
        list.setNeedsLayout()
        list.layoutIfNeeded()
        return abs(list.contentOffset.y - y) < 1
    }

    func testAFingerEndsTheSettling() async throws {
        grow()
        XCTAssertFalse(canBeScrolled())
        let release = try press(100)
        XCTAssertTrue(canBeScrolled(), "the list was put back under the finger")
        release()
    }

    func testAScrollEndsTheSettling() async throws {
        grow()
        XCTAssertFalse(canBeScrolled())
        controller.scrollViewWillBeginDragging(list)
        XCTAssertTrue(canBeScrolled(), "the list was put back while it scrolled")
    }

    /// Also when the height of the content never stays the same.
    func testTheSettlingEndsAfterASecond() async throws {
        grow()
        XCTAssertFalse(canBeScrolled())
        var count = 200
        try await waitUntil("the end of the settling") {
            count += 1
            self.give(0..<count)
            self.controller.show(self.input())
            return self.canBeScrolled()
        }
    }

    // The tap

    func testEachTouchMayOpenARoom() async throws {
        for (count, item) in [2, 3, 2].enumerated() {
            let release = try press(item)
            controller.collectionView(list, didSelectItemAt: path(item))
            XCTAssertEqual(opened.count, count + 1)
            give(0..<200)
            XCTAssertNotEqual(rooms.shown.revision, revision)
            release()
            try await waitUntil("the end of the touch") { self.rooms.shown.revision == self.revision }
        }
    }

    func testNoLineStaysPressed() async throws {
        let cell = try XCTUnwrap(list.cellForItem(at: path(2)))
        let release = try press(2)
        cell.isHighlighted = true
        release()
        try await waitUntil("the line's own look") { !cell.isHighlighted }
    }

    // The scroll

    func testAFlingHoldsUntilItsEnd() async throws {
        controller.scrollViewWillBeginDragging(list)
        give(0..<3)
        controller.scrollViewDidEndDragging(list, willDecelerate: true)
        XCTAssertNotEqual(rooms.shown.roomCount, 3)
        controller.scrollViewDidEndDecelerating(list)
        XCTAssertEqual(rooms.shown.roomCount, 3)
    }

    /// Its ground comes and goes with what lies under it.
    func testTheBarKnowsTheList() async throws {
        XCTAssertTrue(controller.contentScrollView(for: .top) === list)
    }

    // A list that is pulled past an end

    private var top: CGFloat { -list.adjustedContentInset.top }
    private var end: CGFloat { list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height }

    /// Where the line stands on the screen.
    private func y(_ key: AnyHashable) -> CGFloat? {
        list.indexPathsForVisibleItems.first { list.key(at: $0) == key }.flatMap(list.layoutAttributesForItem)
            .map { $0.frame.minY - list.contentOffset.y }
    }

    /// The lines without some rooms, with others.
    private func items(_ numbers: some Sequence<Int>) -> [RoomItem] {
        RoomListView(snapshot(numbers), folded: []).items
    }

    func testAListPulledPastItsTopStaysPulled() async throws {
        controller.scrollViewWillBeginDragging(list)
        list.contentOffset.y = top - 80
        let lines: [StatusLine] = [StatusLine(text: L10n.connection_offline, detail: nil, retry: false)]
        let changes: [(String, RoomCollection)] = [
            ("a minute", input(minute: 1)),
            ("the strip's seconds", input(head: [.strip(lines)], minute: 1)),
            ("a new first room", input(items: items([500] + Array(0..<200)), minute: 1)),
            ("a shorter list", input(items: items(0..<100), minute: 1)),
            ("few rooms", input(items: items(0..<3), minute: 1)),
            ("the strip comes", input(items: items(0..<3), covered: 60, minute: 1)),
            ("the strip grows", input(items: items(0..<3), covered: 80, minute: 1)),
        ]
        for (what, change) in changes {
            controller.show(change)
            list.layoutIfNeeded()
            XCTAssertEqual(list.contentOffset.y, top - 80, accuracy: 1, what)
        }
        // Nobody pulls any more.
        controller.scrollViewDidEndDecelerating(list)
        controller.show(input(minute: 2))
        XCTAssertEqual(list.contentOffset.y, top, accuracy: 1)
    }

    /// What is seen does not move, whatever the change makes of the end.
    func testAListPulledPastItsEndStaysPulled() async throws {
        let changes: [(String, RoomCollection)] = [
            ("a minute", input(minute: 1)),
            ("the last room goes", input(items: items(0..<199))),
            ("one more room", input(items: items(0..<201))),
            ("three more rooms", input(items: items(0..<203))),
            ("a room above goes", input(items: items(Array(0..<50) + Array(51..<200)))),
            ("a room above comes", input(items: items([500] + Array(0..<200)))),
            ("the strip comes", input(covered: 60)),
        ]
        for (what, change) in changes {
            controller.show(input())
            controller.scrollViewWillBeginDragging(list)
            // The last lines get their real heights on the way.
            try await waitUntil("the end of the list") {
                let end = self.end
                self.list.contentOffset.y = end
                self.list.layoutIfNeeded()
                return abs(self.end - end) < 0.5
            }
            list.contentOffset.y = end + 80
            list.layoutIfNeeded()
            let first = try XCTUnwrap(list.indexPathsForVisibleItems.min().flatMap(list.key))
            let before = try XCTUnwrap(y(first))
            controller.show(change)
            list.layoutIfNeeded()
            XCTAssertEqual(try XCTUnwrap(y(first), what), before, accuracy: 1, what)
            controller.scrollViewDidEndDecelerating(list)
        }
    }
}
