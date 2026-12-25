import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The system's search field over the rooms. No message names a room or what is typed.
@MainActor
final class RoomSearchTests: XCTestCase {
    @Observable final class Cover {
        var isInFront = true
        var path: [Int] = []
    }

    private struct Screen: View {
        let rooms: RoomListModel
        let texts: Texts
        @Bindable var cover: Cover

        var body: some View {
            PageStack(path: $cover.path) {
                RoomCollection(
                    head: [], items: rooms.shown.items,
                    drawing: RowDrawing(
                        now: Date(timeIntervalSince1970: 1_000_000), formats: RoomFormats(.en), presence: true),
                    covered: 0, texts: texts, rooms: rooms, retry: {}, act: { _ in }
                )
                .ignoresSafeArea()
                .navigationTitle(Text(verbatim: "Rooms"))
                .navigationBarTitleDisplayMode(.inline)
                .modifier(RoomSearch(rooms: rooms, isCovered: { !cover.isInFront || !cover.path.isEmpty }))
                .navigationDestination(for: Int.self) { _ in Text(verbatim: "Page") }
            }
            .environment(\.texts, texts)
            .environment(\.scenePhase, .active)
        }
    }

    private let rooms = RoomListModel.alone()
    private let cover = Cover()
    private var window: UIWindow!
    private var list: UICollectionView!
    private var revision: UInt64 = 1
    private var pages: UINavigationController?

    override func setUp() async throws {
        _ = rooms.take(.signedIn)
        give(0..<200)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        show()
        window.makeKeyAndVisible()
        try await waitUntil("the first lines") {
            self.list = self.find(UICollectionView.self)
            return self.list?.visibleCells.isEmpty == false && self.field != nil
        }
    }

    override func tearDown() async throws {
        window?.endEditing(true)
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
        list = nil
    }

    private func find<Found: UIView>(_ type: Found.Type) -> Found? {
        func find(_ view: UIView) -> Found? { view as? Found ?? view.subviews.lazy.compactMap(find).first }
        return window.flatMap(find)
    }

    private var field: UISearchTextField? { find(UISearchTextField.self) }

    private func way(from responder: UIResponder) -> UINavigationController? {
        sequence(first: responder, next: \.next).lazy.compactMap { $0 as? UINavigationController }.first
    }

    private func give(_ numbers: some Sequence<Int>, filter: String = "") {
        revision += 1
        let section = RoomSection(
            id: "all", kind: nil, title: .verbatim(text: "All"), rooms: numbers.map { RoomRow($0, preview: "Hello") },
            folded: nil)
        rooms.take(RoomListSnapshot(revision: revision, filter: filter, loaded: true, sections: [section]))
    }

    /// The rooms as they come on screen, with nothing over them.
    private func show() {
        window.rootViewController = UIHostingController(
            rootView: Screen(
                rooms: rooms, texts: Texts(directory: KitFiles.strings, language: .en) { _ in }, cover: cover))
    }

    /// The first line that is wholly seen, and where.
    private func top() throws -> (key: AnyHashable, y: CGFloat) {
        let frame = try XCTUnwrap(ListRecorder.frame(of: list))
        let line = try XCTUnwrap(
            frame.lines.filter { $0.value.minY >= frame.top - 0.5 }.min { $0.value.minY < $1.value.minY })
        return (line.key, line.value.minY)
    }

    private func y(of key: AnyHashable) -> CGFloat? { ListRecorder.frame(of: list)?.lines[key]?.minY }

    /// Until the list and its insets have stood still for a while.
    private func settle() async throws {
        var last: [CGFloat] = []
        var same = 0
        try await waitUntil("the list stands still") {
            let insets = self.list.adjustedContentInset
            let now = [self.list.contentOffset.y, insets.top, insets.bottom, self.field?.frame.width ?? 0]
            same = now == last ? same + 1 : 0
            last = now
            return same == 60
        }
    }

    func testTheFieldMovesNoRowWhileOthersChange() async throws {
        list.scrollToItem(at: IndexPath(item: 100, section: 0), at: .top, animated: false)
        list.contentOffset.y += 17
        try await settle()
        let before = try top()

        rooms.openSearch()
        try await waitUntil("the field is typed in") { self.field?.isFirstResponder == true }
        give([180] + (0..<180) + (181..<200))
        try await settle()
        XCTAssertEqual(try XCTUnwrap(y(of: before.key)), before.y, accuracy: 1, "opened")

        give(Array(50..<200))
        rooms.closeSearch()
        try await waitUntil("the field is closed") { self.field?.isFirstResponder != true }
        give(0..<200)
        try await settle()
        XCTAssertEqual(try XCTUnwrap(y(of: before.key)), before.y, accuracy: 1, "closed")
    }

    func testAtTheVeryTopTheFirstLineStaysWhole() async throws {
        try await settle()
        for isOpen in [true, false] {
            if isOpen { rooms.openSearch() } else { rooms.closeSearch() }
            try await waitUntil("the field") { (self.field?.isFirstResponder == true) == isOpen }
            give(isOpen ? [190] + Array(0..<190) : Array(0..<200))
            try await settle()
            XCTAssertEqual(list.contentOffset.y, -list.adjustedContentInset.top, accuracy: 0.5)
        }
    }

    /// The field shows what the model has, and nothing of it once the model has closed the search.
    func testTheFieldFollowsTheModel() async throws {
        rooms.openSearch()
        try await waitUntil("the field is typed in") { self.field?.isFirstResponder == true }
        try XCTUnwrap(field).insertText("Ro")
        try await waitUntil("the text") { self.rooms.searchText == "Ro" }
        rooms.closeSearch()
        try await waitUntil("the field is empty") { self.field?.text?.isEmpty != false }
        try await waitUntil("the field is left") { self.field?.isFirstResponder != true }
        XCTAssertNil(rooms.searchText)
    }

    private var search: UISearchController? {
        func find(_ controller: UIViewController) -> UISearchController? {
            controller.navigationItem.searchController ?? controller.children.lazy.compactMap(find).first
        }
        return window?.rootViewController.flatMap(find)
    }

    /// The system can end the search of a list that something covers. The person has not.
    func testOnlyAListInFrontEndsItsSearch() async throws {
        for isInFront in [true, false] {
            cover.isInFront = isInFront
            rooms.openSearch()
            try await waitUntil("the field is typed in") { self.field?.isFirstResponder == true }
            try XCTUnwrap(field).insertText("Ro")
            try await waitUntil("the text") { self.rooms.searchText == "Ro" }
            try await settle()
            // As UIKit tells of a press on "Cancel": this is where SwiftUI ends a search.
            let bar = try XCTUnwrap(search).searchBar
            let ends = try XCTUnwrap(bar.delegate?.searchBarCancelButtonClicked)
            ends(bar)
            if isInFront {
                try await waitUntil("the search ends") { self.rooms.searchText == nil }
            } else {
                try await settle()
                XCTAssertEqual(rooms.searchText != nil, true)
            }
            try await settle()
        }
    }

    /// The page over the list, or the list again, and nothing moves.
    private func go(_ path: [Int]) async throws {
        cover.path = path
        // Of a list under a page it is not found any more.
        pages = pages ?? way(from: list)
        let stack = try XCTUnwrap(pages)
        do {
            try await waitUntil("the way to \(path.count) pages") {
                stack.viewControllers.count == path.count + 1 && (self.list.window != nil) == path.isEmpty
                    && stack.transitionCoordinator == nil
            }
        } catch {
            XCTFail(
                "\(stack.viewControllers.count - 1) pages; the list is \(list.window == nil ? "covered" : "there"); "
                    + (stack.transitionCoordinator == nil ? "nothing moves" : "something moves"))
            throw error
        }
    }

    /// While the field opens or closes UIKit of iOS 26 refuses a page. Slowly, so that the page comes in the middle.
    func testAPageComesAndGoesWhileTheFieldMoves() async throws {
        pages = way(from: list)
        defer { window.layer.speed = 1 }
        for wait in [0, 50, 200, 1000] {
            window.layer.speed = 0.2
            rooms.openSearch()
            try await Task.sleep(for: .milliseconds(wait))
            try await go([1])
            try await go([])
            rooms.closeSearch()
            try await Task.sleep(for: .milliseconds(wait))
            try await go([1])
            try await go([])
            window.layer.speed = 1
            try await settle()
        }
    }

    /// However often: a person would stand before a tapped room that never comes.
    func testPagesThatUIKitRefusesOftenCome() async throws {
        pages = way(from: list)
        let refusal = try Refusal(try XCTUnwrap(pages))
        defer { refusal.end() }
        // One try can be refused twice: the way back to the old pages, and the new ones.
        refusal.left = 15
        cover.path = [1]
        try await waitUntil("the page", timeout: 40) { self.pages?.viewControllers.count == 2 }
        XCTAssertEqual(refusal.left, 0)
        XCTAssertEqual(cover.path, [1])
    }

    /// Of a list that has just come SwiftUI tells the old pages then, as if a person had gone back.
    func testAPageThatUIKitRefusesAtTheStartIsNoWayBack() async throws {
        for wait in [0, 5, 20] {
            cover.path = []
            show()
            window.layoutIfNeeded()
            let root = try XCTUnwrap(window.rootViewController)
            try await waitUntil("the stack") { self.stack(in: root) != nil }
            let stack = try XCTUnwrap(stack(in: root))
            let refusal = try Refusal(stack)
            defer { refusal.end() }
            try await Task.sleep(for: .milliseconds(wait))
            refusal.left = 1
            cover.path = [1]
            try await waitUntil("the page after \(wait) ms") { stack.viewControllers.count == 2 }
            XCTAssertEqual(refusal.left, 0)
            XCTAssertEqual(cover.path, [1])
            // What a person does counts.
            try await waitUntil("the page at rest") { stack.transitionCoordinator == nil }
            stack.popViewController(animated: true)
            try await waitUntil("the way back") { self.cover.path.isEmpty }
            XCTAssertEqual(stack.viewControllers.count, 1)
        }
    }

    private func stack(in controller: UIViewController) -> UINavigationController? {
        controller as? UINavigationController ?? controller.children.lazy.compactMap(stack).first
    }

    /// What iOS 26 does then, on every system: it leaves the pages as they are and says nothing.
    func testPagesThatUIKitRefusesAreAskedForAgain() async throws {
        pages = way(from: list)
        let refusal = try Refusal(try XCTUnwrap(pages))
        defer { refusal.end() }
        for (path, name) in [([1], "a page"), ([2, 3], "two others"), ([], "back")] {
            refusal.left = 1
            try await go(path)
            XCTAssertEqual(refusal.left, 0, "nothing was refused: \(name)")
            XCTAssertEqual(cover.path, path, "the app's own path is another one: \(name)")
        }
    }

    /// A link to a room ends the search and brings the page at once. Without animations UIKit misses the end:
    /// the field stays open under the page, and can open the search again at the return.
    func testNoFieldStaysOpenUnderAPage() async throws {
        UIView.setAnimationsEnabled(false)
        defer { UIView.setAnimationsEnabled(true) }
        for _ in 0..<3 {
            try await waitUntil("the field") { self.field?.window != nil }
            // As a tap does it.
            XCTAssertEqual(field?.becomeFirstResponder(), true)
            try await waitUntil("the search") { self.rooms.searchText != nil }
            try await settle()
            let field = try XCTUnwrap(search)
            XCTAssertTrue(field.isActive)
            rooms.closeSearch()
            try await go([1])
            try await waitUntil("the field is closed under the page", timeout: 3) { !field.isActive }
            try await go([])
            try await settle()
            XCTAssertEqual(rooms.searchText == nil, true, "a search that nobody opened")
            XCTAssertFalse(field.isActive)
        }
    }

    /// Whoever opens the field of a list that something covers, it was no person.
    func testNoSearchOpensInACoveredList() async throws {
        defer { UIView.setAnimationsEnabled(true) }
        for moves in [true, false] {
            UIView.setAnimationsEnabled(moves)
            cover.isInFront = false
            XCTAssertEqual(field?.becomeFirstResponder(), true)
            try await waitUntil("the field is closed again, \(moves)") {
                self.search?.isActive == false && self.field?.isFirstResponder != true
            }
            XCTAssertNil(rooms.searchText)
            try await settle()
            cover.isInFront = true
            XCTAssertEqual(field?.becomeFirstResponder(), true)
            try await waitUntil("the search opens at the first try") { self.rooms.searchText != nil }
            try await settle()
            XCTAssertEqual(rooms.searchText != nil && search?.isActive == true, true)
            rooms.closeSearch()
            try await waitUntil("the field is left") { self.field?.isFirstResponder != true }
            try await settle()
        }
    }

    /// Only covered it goes on, with its text.
    func testASearchUnderAPageGoesOn() async throws {
        rooms.openSearch()
        try await waitUntil("the field is typed in") { self.field?.isFirstResponder == true }
        try XCTUnwrap(field).insertText("Ro")
        try await waitUntil("the text") { self.rooms.searchText == "Ro" }
        try await go([1])
        try await go([])
        try await waitUntil("the field is typed in again") { self.field?.isFirstResponder == true }
        XCTAssertEqual(rooms.searchText == "Ro" && field?.text == "Ro", true)
    }

    func testTheFieldTakesWhatIsTypedAsItIs() async throws {
        rooms.openSearch()
        try await waitUntil("the field is typed in") { self.field?.isFirstResponder == true }
        let field = try XCTUnwrap(field)
        XCTAssertEqual(field.autocapitalizationType, .none)
        XCTAssertEqual(field.autocorrectionType, .no)
        XCTAssertNil(field.textContentType)
        XCTAssertFalse(field.isSecureTextEntry)
    }
}

/// Makes a stack refuse changes of its pages.
@MainActor
private final class Refusal {
    /// So many more.
    var left = 0
    private let method: Method
    private let original: IMP

    init(_ stack: UINavigationController) throws {
        typealias Set = @convention(c) (UINavigationController, Selector, NSArray, Bool) -> Void
        let set = #selector(UINavigationController.setViewControllers(_:animated:))
        method = try XCTUnwrap(class_getInstanceMethod(type(of: stack), set))
        original = method_getImplementation(method)
        let call = unsafeBitCast(original, to: Set.self)
        let refusing: @convention(block) (UINavigationController, NSArray, Bool) -> Void = { [weak self] in
            if let self, self.left > 0, $0 === stack {
                self.left -= 1
            } else {
                call($0, set, $1, $2)
            }
        }
        method_setImplementation(method, imp_implementationWithBlock(refusing))
    }

    func end() { method_setImplementation(method, original) }
}
