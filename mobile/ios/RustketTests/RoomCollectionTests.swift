import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The list of the rooms on a real window. No message names a room.
@MainActor
final class RoomCollectionTests: XCTestCase {
    private struct Weak {
        weak var controller: RoomCollectionController?
    }

    private var window: UIWindow!
    private var controller: RoomCollectionController!
    private var rooms: RoomListModel!
    private var opened: [String] = []
    private var revision: UInt64 = 1

    override func setUp() async throws {
        rooms = RoomListModel.alone()
        _ = rooms.take(.signedIn)
        list(0..<200)
        controller = RoomCollectionController(input())
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.rootViewController = controller
        window.isHidden = false
        try await waitUntil("the first lines") { !self.view.visibleCells.isEmpty }
    }

    override func tearDown() async throws {
        window?.leave()
        window = nil
        controller = nil
        rooms = nil
    }

    private var view: UICollectionView { controller.view as! UICollectionView }

    private func list(_ numbers: some Sequence<Int>, preview: String = "Hello") {
        revision += 1
        let section = RoomSection(
            id: "all", kind: nil, title: .verbatim(text: "All"), rooms: numbers.map { RoomRow($0, preview: preview) },
            folded: nil)
        rooms.take(RoomListSnapshot(revision: revision, filter: "", loaded: true, sections: [section]))
    }

    private func input(
        head: [HeadLine] = [], covered: CGFloat = 0, now: Date = .now, presence: Bool = true
    ) -> RoomCollection {
        RoomCollection(
            head: head, items: rooms.shown.items,
            drawing: RowDrawing(now: now, formats: RoomFormats(.en), presence: presence), covered: covered,
            texts: Texts(directory: KitFiles.strings, language: .en) { _ in }, rooms: rooms, retry: {},
            act: { [weak self] item in
                switch item {
                case .header(let header): self?.opened.append("s:\(header.id)")
                case .room(let row, _): self?.opened.append(row.rid)
                }
            })
    }

    func testNoWordsCanBeReadUnderTheBar() async throws { try expectAnEdge(view) }

    /// The first line wholly below the bar, and where it stands on screen.
    private func top() throws -> (path: IndexPath, key: AnyHashable, y: CGFloat) {
        let bar = view.adjustedContentInset.top
        let lines = view.indexPathsForVisibleItems.sorted().compactMap { path in
            view.layoutAttributesForItem(at: path).map { (path, $0.frame.minY - self.view.contentOffset.y) }
        }
        let (path, y) = try XCTUnwrap(lines.first { $0.1 >= bar })
        return (path, key(path), y)
    }

    private func key(_ path: IndexPath) -> AnyHashable {
        view.key(at: path) ?? AnyHashable(path)
    }

    private func y(of key: AnyHashable) -> CGFloat? {
        view.indexPathsForVisibleItems.first { self.key($0) == key }
            .flatMap(view.layoutAttributesForItem)
            .map { $0.frame.minY - view.contentOffset.y }
    }

    private func scrollToTheMiddle() {
        view.scrollToItem(at: IndexPath(item: 100, section: 0), at: .top, animated: false)
        view.layoutIfNeeded()
        view.contentOffset.y += 17
        view.layoutIfNeeded()
    }

    func testNoSeenLineMovesWhenOthersDo() throws {
        scrollToTheMiddle()
        let changes: [(String, () -> Void)] = [
            ("one from below goes to the top", { self.list([180] + (0..<180) + (181..<200)) }),
            ("one from above goes to the top", { self.list([5, 180] + (0..<5) + (6..<180) + (181..<200)) }),
            ("many above go", { self.list(Array(50..<200)) }),
            ("they come back", { self.list(0..<200) }),
        ]
        for (what, change) in changes {
            let before = try top()
            change()
            controller.show(input())
            let after = try XCTUnwrap(y(of: before.key), what)
            XCTAssertEqual(after, before.y, accuracy: 1, what)
        }
    }

    /// At the largest text a turned phone may show a header and no room.
    func testAHeaderAloneOnScreenHoldsTheList() throws {
        window.frame.size.height = 200
        window.traitOverrides.preferredContentSizeCategory = .accessibilityExtraExtraExtraLarge
        func show(_ above: Range<Int>) {
            revision += 1
            let sections = [("a", Array(above)), ("b", Array(100..<200))].map { id, numbers in
                RoomSection(
                    id: id, kind: nil, title: .verbatim(text: "All"),
                    rooms: numbers.map { RoomRow($0, preview: "Hello") }, folded: nil)
            }
            rooms.take(RoomListSnapshot(revision: revision, filter: "", loaded: true, sections: sections))
            controller.show(input())
            view.layoutIfNeeded()
        }
        show(0..<40)
        view.scrollToItem(at: IndexPath(item: 41, section: 0), at: .top, animated: false)
        // The lines get their real heights as they come on screen.
        for _ in 1...4 {
            view.layoutIfNeeded()
            let header = try XCTUnwrap(view.layoutAttributesForItem(at: IndexPath(item: 41, section: 0))?.frame)
            window.frame.size.height = view.adjustedContentInset.top + header.height
            window.layoutIfNeeded()
            view.contentOffset.y = header.minY - view.adjustedContentInset.top
        }
        view.layoutIfNeeded()
        let bar = view.contentOffset.y + view.adjustedContentInset.top
        let seen = view.indexPathsForVisibleItems.filter {
            (view.layoutAttributesForItem(at: $0)?.frame.maxY ?? 0) > bar + 1
        }
        XCTAssertEqual(seen.map(\.item), [41], "what is not behind the bar")
        let before = try top()
        for above in [0..<50, 0..<30, 5..<6, 0..<40] {
            show(above)
            XCTAssertEqual(try XCTUnwrap(y(of: before.key), "\(above)"), before.y, accuracy: 1, "\(above)")
        }
    }

    func testBoldTextMovesNoSeenLine() throws {
        window.traitOverrides.preferredContentSizeCategory = .accessibilityLarge
        window.layoutIfNeeded()
        scrollToTheMiddle()
        let before = try top()
        window.traitOverrides.legibilityWeight = .bold
        window.layoutIfNeeded()
        XCTAssertEqual(try XCTUnwrap(y(of: before.key)), before.y, accuracy: 1)
    }

    func testTheStripMovesNothingAndAtTheTopHidesNothing() throws {
        controller.show(input(covered: 60))
        XCTAssertEqual(view.contentOffset.y, -view.adjustedContentInset.top, accuracy: 0.5)
        controller.show(input())
        XCTAssertEqual(view.contentOffset.y, -view.adjustedContentInset.top, accuracy: 0.5)
        scrollToTheMiddle()
        let before = try top()
        for covered in [60, 0] as [CGFloat] {
            controller.show(input(covered: covered))
            XCTAssertEqual(try XCTUnwrap(y(of: before.key)), before.y, accuracy: 1)
        }
    }

    /// Its content is; the system's own least height is another from one iOS to the next.
    func testAHeaderIsAsHighAsItsContent() throws {
        window.traitOverrides.preferredContentSizeCategory = .large
        window.layoutIfNeeded()
        let header = try XCTUnwrap(view.cellForItem(at: IndexPath(item: 0, section: 0)))
        XCTAssertEqual(header.frame.height, 44, accuracy: 0.5)
    }

    func testANewMinuteAndPresenceMoveNothing() throws {
        scrollToTheMiddle()
        let before = try top()
        let height = view.contentSize.height
        controller.show(input(now: .now.addingTimeInterval(86400), presence: false))
        XCTAssertEqual(try XCTUnwrap(y(of: before.key)), before.y, accuracy: 1)
        XCTAssertEqual(view.contentSize.height, height, accuracy: 1)
    }

    /// Each selection stands for a tap of its own, without a finger.
    func testALineIsOpenedOnceAndTheHeadNever() throws {
        controller.show(input(head: [.secrets]))
        func select(_ item: Int) {
            let path = IndexPath(item: item, section: 0)
            if controller.collectionView(view, shouldSelectItemAt: path) {
                controller.collectionView(view, didSelectItemAt: path)
            }
        }
        select(0)
        XCTAssertEqual(opened, [])
        select(1)
        select(2)
        XCTAssertEqual(opened, ["s:all", "0"])
        XCTAssertEqual(view.indexPathsForSelectedItems, [])
    }

    /// Another room may have come under the finger before the list stood still.
    func testATapOpensTheTouchedLineOnceOrNothing() async throws {
        let place = try XCTUnwrap(view.backgroundView as? TouchWatch.Place)
        let path = IndexPath(item: 2, section: 0)
        let frame = try XCTUnwrap(view.layoutAttributesForItem(at: path)?.frame)
        let finger = Finger(view.convert(CGPoint(x: frame.midX, y: frame.midY), to: nil))
        func tap(_ selected: [IndexPath]) {
            place.touches.touchesBegan([finger], with: UIEvent())
            for path in selected { controller.collectionView(view, didSelectItemAt: path) }
            place.touches.touchesEnded([finger], with: UIEvent())
        }
        tap([IndexPath(item: 3, section: 0)])
        XCTAssertEqual(opened, [])
        tap([path, path])
        XCTAssertEqual(opened, ["1"])
        // Told late: also then for the touched line only, and not again.
        try await Task.sleep(for: .milliseconds(20))
        controller.collectionView(view, didSelectItemAt: path)
        controller.collectionView(view, didSelectItemAt: IndexPath(item: 3, section: 0))
        XCTAssertEqual(opened, ["1"])
    }

    func testAListThatGoesHoldsNothingAndIsFreed() async throws {
        controller.scrollViewWillBeginDragging(view)
        list(0..<3)
        XCTAssertNotEqual(rooms.shown.roomCount, 3)
        let gone = Weak(controller: controller)
        window.rootViewController = UIViewController()
        controller = nil
        try await waitUntil("the hold's end") { self.rooms.shown.roomCount == 3 }
        try await waitUntil("the controller is freed") { gone.controller == nil }
    }

    /// The end of a scroll that is never told.
    func testAScrollWithoutAnEndLetsGo() async throws {
        scrollToTheMiddle()
        XCTAssertTrue(controller.scrollViewShouldScrollToTop(view))
        list(0..<3)
        XCTAssertNotEqual(rooms.shown.roomCount, 3)
        try await waitUntil("the hold's end") { self.rooms.shown.roomCount == 3 }
    }

    func testNothingOfARoomIsPrinted() {
        var printed = ""
        dump(controller, to: &printed)
        dump(input(), to: &printed)
        printed += "\(input()) \(key(IndexPath(item: 1, section: 0)))"
        let strip = [StatusLine(text: L10n.mobile_text(text: "Room 0"), detail: nil, retry: false)]
        let views: [Any] = [
            Avatar(name: "Room 0", kind: .direct, address: "Room 0"), HeadLine.strip(strip),
            ConnectionStrip(lines: strip, retry: {}), HeadLineView(line: .strip(strip), retry: {}),
        ]
        for view in views {
            dump(view, to: &printed)
            printed += "\(view) \(String(reflecting: view))"
        }
        XCTAssertFalse(printed.contains("Room 0") || printed.contains("r:0"))
        let page: Any.Type = RoomScreen.self
        XCTAssertTrue(page is any Unprinted.Type)
    }
}

extension AccountSnapshot {
    /// Somebody is signed in and online.
    static let signedIn = AccountSnapshot(
        revision: 1, serverId: "a", phase: .signedIn, connection: .online, sync: .idle,
        me: Me(userId: "alice", username: "alice", name: nil, status: .online, avatarUrl: nil), login: nil,
        abilities: Abilities(
            createChannel: false, createPrivate: false, createDirect: false, directoryRooms: false,
            directoryPeople: false),
        savedData: nil, encryption: .off, push: PushState(status: .noToken, officialGateway: nil))
}

extension RoomRow {
    init(_ number: Int, preview: String) {
        self.init(
            rid: "\(number)", kind: .direct, name: "Room \(number)", roomName: "", avatarUrl: "",
            indicator: Indicator(count: 0, variant: nil, dot: false, highlighted: false, marked: false),
            favorite: false, muted: false, readOnly: false, encrypted: false, invited: false, hasDraft: false,
            dmStatus: .online, lastActivityMs: 1000,
            preview: RoomPreview(kind: .text, text: L10n.mobile_text(text: preview), tsMs: 1000), read: true)
    }
}
