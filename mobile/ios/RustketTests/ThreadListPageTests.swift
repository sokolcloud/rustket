import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The list of a room's threads over its room, and the button that leads there. No failure names a thread or what is
/// typed.
final class ThreadListPageTests: RoomReadingTestCase {
    private var heard: [UIView] = []
    private var said: [LocalizedText] = []
    private var words: [String] = []
    private var went: [String] = []
    private var gates: [Gate] = []

    override func setUp() async throws {
        try await super.setUp()
        Say.heard = { [unowned self] in heard.append($0) }
        Say.said = { [unowned self] in said.append($0) }
        Say.told = { [unowned self] in words.append($0) }
        Say.went = { [unowned self] in went.append($0) }
    }

    override func tearDown() async throws {
        for gate in gates { gate.open() }
        (Say.told, Say.went) = (nil, nil)
        stage?.window.endEditing(true)
        try await super.tearDown()
    }

    private func hold() -> Gate {
        gates.append(Gate())
        return gates[gates.count - 1]
    }

    // The stage

    private func label(_ text: LocalizedText) -> String { stage.shown.texts.resolve(text) }

    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    private func frame(_ id: String, line: UInt = #line) throws -> CGRect {
        try XCTUnwrap(part(id), "it is not there", line: line).object.accessibilityFrame
    }

    private func find<Found: UIView>(_ type: Found.Type, _ fits: @escaping (Found) -> Bool = { _ in true }) -> Found? {
        func find(_ view: UIView) -> Found? {
            if let found = view as? Found, fits(found) { return found }
            return view.subviews.lazy.compactMap(find).first
        }
        return find(stage.window)
    }

    private var listView: UICollectionView? {
        find(UICollectionView.self) { $0.accessibilityIdentifier == "threads.list" }
    }
    private var page: ThreadCollectionController { listView?.next as! ThreadCollectionController }
    private var field: UITextField? { find(UITextField.self) }
    private var model: ThreadListModel? { stage.app.threads(of: RoomStage.rid) }
    private var lists: [FakeThreadList] { room.threadLists }

    private var pages: UINavigationController {
        func stack(_ from: UIViewController) -> UINavigationController? {
            from as? UINavigationController ?? from.children.lazy.compactMap(stack).first
        }
        return stack(stage.window.rootViewController!)!
    }

    private func openRoom(
        _ size: UIContentSizeCategory = .large, header: RoomHeader = Records.header(), clock: ModelClock = .system
    ) async throws {
        try await open(Records.timeline(rows(0..<20), version: 3).with(header: header), size, clock: clock)
    }

    private func enter(line: UInt = #line) async throws {
        try XCTUnwrap(part("room.threads"), line: line).activate()
        try await waitUntil("the page", line: line) {
            self.listView?.window != nil && self.pages.transitionCoordinator == nil
                && self.pages.viewControllers.count == 3
        }
    }

    /// The list of this number has these rows.
    @discardableResult
    private func give(
        _ rows: [ThreadListRow], to number: Int = 1, more: Bool = false, error: ErrorInfo? = nil, line: UInt = #line
    ) async throws -> FakeThreadList {
        try await waitUntil("the list", line: line) { self.lists.count >= number }
        let list = lists[number - 1]
        try list.publish(list.next(rows, more: more, error: error))
        try await waitUntil("the rows", line: line) {
            guard let model = self.model else { return false }
            return Set(rows.map(\.id)).isSubset(of: model.rows.map(\.id)) && model.footer != .loading
        }
        try await settle()
        return list
    }

    private func threads(_ numbers: Range<Int>) -> [ThreadListRow] {
        numbers.map { Records.threadRow("t\($0)") }
    }

    private func openList(
        _ rows: [ThreadListRow], size: UIContentSizeCategory = .large, more: Bool = false,
        header: RoomHeader = Records.header(), clock: ModelClock = .system
    ) async throws {
        try await openRoom(size, header: header, clock: clock)
        try await enter()
        try await give(rows, more: more)
    }

    /// Until the list has stood still for a while.
    private func settle() async throws {
        var (last, same) = ([CGFloat](), 0)
        try await waitUntil("the list stands still") {
            guard let list = self.listView else { return false }
            let now = [list.contentOffset.y, list.contentSize.height, list.adjustedContentInset.bottom]
            same = now == last ? same + 1 : 0
            last = now
            return same == 30
        }
    }

    private func goBack(to count: Int) async throws {
        pages.popViewController(animated: true)
        try await waitUntil("back") {
            self.pages.viewControllers.count == count && self.pages.transitionCoordinator == nil
        }
    }

    private func tap(_ place: CGPoint) async throws { try await TestFinger.tap(place, in: stage.window) }

    private func tapRow(_ id: String, line: UInt = #line) async throws {
        let frame = try frame("threads.row.\(id)", line: line)
        try await tap(CGPoint(x: frame.midX, y: frame.minY + 14))
    }

    /// Where the bell of a row takes a finger.
    private func bell(_ id: String, line: UInt = #line) throws -> CGPoint {
        let frame = try frame("threads.row.\(id)", line: line)
        return CGPoint(x: frame.maxX - 30, y: frame.minY + 30)
    }

    private func typeWords(_ words: String) async throws {
        let frame = try frame("threads.search")
        try await tap(CGPoint(x: frame.midX, y: frame.midY))
        try await waitUntil("the keyboard") { self.field?.isFirstResponder == true }
        try XCTUnwrap(field).insertText(words)
        try await waitUntil("the words") { self.model?.words == words }
    }

    // 1. The button

    func testTheButtonSaysWhatIsUnreadAndWhatWaits() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            let long = "A room with a name that has no place beside anything else in the bar"
            try await openRoom(size, header: Records.header(long))
            var version: UInt64 = 10
            func show(_ header: RoomHeader) async throws {
                version += 1
                try await stage.publish(Records.timeline(rows(0..<20), version: version).with(header: header), in: room)
                try await rest()
                let (button, title) = (try frame("room.threads"), try frame("room.title"))
                XCTAssertGreaterThanOrEqual(button.width, 43.9)
                XCTAssertGreaterThanOrEqual(button.height, 43.9)
                XCTAssertTrue(stage.window.bounds.contains(button), "the button is cut")
                XCTAssertFalse(button.insetBy(dx: 1, dy: 1).intersects(title), "the title lies under the button")
                XCTAssertGreaterThan(title.width, 60)
            }
            func value() -> String? { part("room.threads")?.object.accessibilityValue }
            try await show(Records.header(long))
            XCTAssertEqual(part("room.threads")?.label, label(L10n.room_header_threads))
            XCTAssertEqual(value() ?? "", "")
            let plain = try frame("room.threads").width
            try await show(
                Records.header(
                    long, unreadThreads: ["p"],
                    mark: Indicator(count: 1234, variant: .thread, dot: false, highlighted: true, marked: true)))
            XCTAssertEqual(value()?.contains("1234"), true)
            XCTAssertGreaterThan(try frame("room.threads").width, plain, "the number is not drawn")
            try await show(
                Records.header(
                    long, unreadThreads: ["p"],
                    mark: Indicator(count: 0, variant: .thread, dot: true, highlighted: true, marked: true)))
            XCTAssertNotEqual(value() ?? "", "")
            XCTAssertGreaterThan(try frame("room.threads").width, plain, "the dot is not drawn")
            try await stage.publish(
                Records.timeline(rows(0..<20), version: 90).with(header: Records.header(long, threads: false)), in: room
            )
            try await waitUntil("no button") { self.part("room.threads") == nil }
            try await stage.close()
            stage = nil
        }
    }

    // 2. and 10. The page

    func testTheListOpensOverItsRoomAndGoesAsItWas() async throws {
        for (isRoom, reason) in [(false, RoomClosedReason.gone), (true, .gone), (true, .signedOut)] {
            try await openList(threads(0..<5))
            XCTAssertEqual(pages.topViewController?.navigationItem.title, label(L10n.room_header_threads))
            XCTAssertNil(part("room.title"))
            let gone = page
            let lines = gone.list.numberOfItems(inSection: 0)
            if isRoom { try room.end(reason) }
            // The core ends both of who signs out.
            if !isRoom || reason == .signedOut { try lists[0].end(reason) }
            var isSame = true
            try await waitUntil("the page goes") {
                let isThere = gone.view.window != nil
                if isThere, gone.list.numberOfItems(inSection: 0) != lines { isSame = false }
                let isOver = self.pages.viewControllers.count < 3 && self.pages.transitionCoordinator == nil
                if !isThere, !isOver { isSame = false }
                return isOver && !isThere
            }
            XCTAssertTrue(isSame, "it changed on its way")
            // The room of who has signed out says so on its own page.
            let isRoomGone = isRoom && reason == .gone
            XCTAssertEqual(pages.viewControllers.count, isRoomGone ? 1 : 2)
            XCTAssertEqual(stage.app.messages.current == nil, !isRoomGone)
            try await stage.close()
            stage = nil
        }
    }

    // 3. The filters

    func testEveryFilterIsWhole() async throws {
        for language in TextLanguage.allCases {
            stage = try await RoomStage(language, size: .accessibilityExtraExtraExtraLarge)
            room = try await stage.open(Records.timeline(rows(0..<5), version: 3))
            try await enter()
            try await give(threads(0..<1))
            let traits = UITraitCollection(preferredContentSizeCategory: .accessibilityExtraExtraExtraLarge)
            let font = UIFont.preferredFont(forTextStyle: .subheadline, compatibleWith: traits)
            var last = CGRect.zero
            for filter in ThreadListRules.filters {
                let place = try frame("threads.filter.\(filter)")
                let name = label(ThreadListRules.name(filter))
                XCTAssertEqual(part("threads.filter.\(filter)")?.label, name)
                let longest = name.split(separator: " ").map {
                    (String($0) as NSString).size(withAttributes: [.font: font]).width
                }.max()
                // It may be drawn half as large, and each word has at most one line.
                XCTAssertGreaterThanOrEqual(place.width, min((longest ?? 0) / 2, 300) + 20, "\(language): cut")
                let lines = CGFloat(name.split(separator: " ").count)
                XCTAssertLessThanOrEqual(place.height, lines * font.lineHeight + 24, "\(language): a word is broken")
                XCTAssertGreaterThanOrEqual(place.height, 44)
                XCTAssertLessThanOrEqual(place.maxX, stage.window.bounds.width - 15, "\(language)")
                XCTAssertFalse(place.insetBy(dx: 1, dy: 1).intersects(last), "\(language)")
                last = place
            }
            try await stage.close()
            stage = nil
        }
    }

    func testAFilterIsAListOfItsOwnThatBeginsAtItsTop() async throws {
        try await openList(threads(0..<40))
        func chosen() -> [String] {
            Ear.elements(stage.window).filter {
                $0.id.hasPrefix("threads.filter.") && $0.object.accessibilityTraits.contains(.selected)
            }.map(\.id)
        }
        XCTAssertEqual(chosen(), ["threads.filter.all"])
        let list = try XCTUnwrap(listView)
        let before = try frame("threads.filter.unread")
        list.contentOffset.y += 30
        page.scrollViewWillBeginDragging(list)
        page.scrollViewDidEndDragging(list, willDecelerate: false)
        try await settle()
        let place = try frame("threads.filter.following")
        try await tap(CGPoint(x: place.midX, y: place.midY))
        try await waitUntil("asked") { self.lists.count == 2 }
        XCTAssertEqual(lists[1].filter, .following)
        try await give(threads(50..<90), to: 2)
        XCTAssertEqual(list.contentOffset.y, -list.adjustedContentInset.top, accuracy: 1, "not at the top")
        XCTAssertEqual(chosen(), ["threads.filter.following"])
        XCTAssertEqual(try frame("threads.filter.unread"), before, "the names have moved")
    }

    /// Where the first line alone is higher than the screen, a short list does not bring its top back by itself.
    func testAnotherListBeginsAtItsTopUnderAHighFirstLine() async throws {
        try await openList(
            threads(0..<9), size: .accessibilityExtraExtraExtraLarge,
            header: Records.header(encrypted: true, search: .encrypted))
        let list = try XCTUnwrap(listView)
        list.contentOffset.y += 200
        try await settle()
        try XCTUnwrap(model).choose(.unread)
        try await give(threads(20..<29), to: 2)
        XCTAssertEqual(list.contentOffset.y, -list.adjustedContentInset.top, accuracy: 1, "not at the top")
    }

    // 4. The search

    func testTheFieldSearchesAndLetsTheKeyboardGo() async throws {
        try await openList(threads(0..<30))
        try await typeWords("plan")
        let field = try XCTUnwrap(field)
        XCTAssertEqual(field.autocorrectionType, .no)
        XCTAssertEqual(field.autocapitalizationType, UITextAutocapitalizationType.none)
        XCTAssertEqual(part("threads.search")?.label, label(L10n.room_panel_search_threads))
        try await waitUntil("the search") { self.lists.count == 2 }
        XCTAssertEqual(lists[1].words == "plan", true)
        try await give(threads(0..<30), to: 2)
        XCTAssertTrue(field.isFirstResponder, "the answer closes the keyboard")
        _ = field.delegate?.textFieldShouldReturn?(field)
        field.sendActions(for: .editingDidEndOnExit)
        try await waitUntil("Return closes it") { !field.isFirstResponder }
        XCTAssertEqual(model?.words == "plan", true)

        // A finger that the test makes drags no list.
        XCTAssertEqual(listView?.keyboardDismissMode, .onDrag)
        XCTAssertEqual(listView?.alwaysBounceVertical, true)
        try XCTUnwrap(listView).contentOffset.y = -(try XCTUnwrap(listView).adjustedContentInset.top)
        try await settle()
        try XCTUnwrap(part("threads.search.clear")).activate()
        try await waitUntil("no words") { self.model?.words.isEmpty == true && self.field?.text?.isEmpty == true }
        try await waitUntil("all at once") { self.lists.count == 3 }
        XCTAssertNil(part("threads.search.clear"))
    }

    /// Nobody could see the last row, nor reach it.
    func testTheKeyboardCoversNoRow() async throws {
        try await openList(threads(0..<30))
        let list = try XCTUnwrap(listView)
        let before = list.adjustedContentInset.bottom
        try await typeWords("p")
        try await waitUntil("room for the keyboard") { list.adjustedContentInset.bottom > before + 100 }
        try await give(threads(0..<30), to: 2)
        list.scrollToItem(
            at: IndexPath(item: list.numberOfItems(inSection: 0) - 1, section: 0), at: .bottom, animated: false)
        try await settle()
        let keyboard = page.view.keyboardLayoutGuide.layoutFrame
        let top = page.view.convert(keyboard, to: nil).minY
        XCTAssertLessThan(top, stage.window.bounds.height - 100)
        XCTAssertLessThanOrEqual(try frame("threads.row.t29").maxY, top + 1)
    }

    func testWhereNobodySearchesASentenceStandsInPlaceOfTheField() async throws {
        try await openList(threads(0..<3), header: Records.header(encrypted: true, search: .encrypted))
        XCTAssertEqual(part("threads.block")?.label, label(L10n.e2e_search_encrypted))
        XCTAssertNil(part("threads.search"))
        XCTAssertNotNil(part("threads.filter.all"))
        try room.publish(Records.timeline(rows(0..<20), version: 9))
        try await waitUntil("the field") { self.part("threads.search") != nil && self.part("threads.block") == nil }
    }

    // 5. The rows

    func testARowIsOneElementWithItsActions() async throws {
        let mark = ThreadMark(variant: .thread, filled: false)
        try await openList([
            Records.threadRow("a", replies: 4, followers: 2, count: 5, following: .following, unread: mark),
            Records.threadRow("b", following: .unknown),
        ])
        let row = try XCTUnwrap(part("threads.row.a"))
        XCTAssertEqual(row.label == model?.rows.first?.spoken, true)
        XCTAssertTrue(row.object.accessibilityTraits.contains(.button))
        XCTAssertEqual(row.actions.map(\.name), model?.rows.first?.actions.map(\.name))
        XCTAssertEqual(row.actions.count, 2)
        let ids = Ear.elements(try XCTUnwrap(listView)).map(\.id)
        XCTAssertEqual(
            ids,
            ["threads.filter.all", "threads.filter.following", "threads.filter.unread", "threads.search"]
                + ["threads.row.a", "threads.row.b"])
        row.actions[1].act()
        try await waitUntil("by ear") { self.lists[0].count("unfollow a") == 1 }
        try XCTUnwrap(part("threads.row.b")).activate()
        try await waitUntil("the thread") { self.stage.model?.chat.thread == "b" }
    }

    func testTheWholeRowOpensAndTheBellDoesNot() async throws {
        try await openList([
            Records.threadRow("a"), Records.threadRow("b"), Records.threadRow("c", following: .unknown),
        ])
        let gate = hold()
        lists[0].onFollow { _ in await gate.pass() }
        try await tap(bell("a"))
        try await waitUntil("asked") { self.lists[0].count("follow a") == 1 }
        try await waitUntil("busy") {
            self.part("threads.row.a")?.object.accessibilityValue == self.label(L10n.mobile_details_busy)
        }
        XCTAssertNil(stage.model, "the bell opens the thread")
        try await tap(bell("a"))
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(stage.model, "a busy bell lets the finger through")
        XCTAssertEqual(lists[0].calls.count { $0.hasSuffix("follow a") }, 1)
        gate.open()
        try await waitUntil("done") {
            self.part("threads.row.a")?.object.accessibilityValue != self.label(L10n.mobile_details_busy)
        }

        try await tap(bell("c"))
        try await waitUntil("the menu") { !self.menuItems.isEmpty }
        XCTAssertEqual(menuItems.count, 2)
        XCTAssertNil(stage.model)
        for interaction in menus { interaction.dismissMenu() }
        try await waitUntil("no menu") { self.menuItems.isEmpty }
        try await Task.sleep(for: .milliseconds(500))

        // The upper edge, beside the words, and under them.
        let place = try frame("threads.row.b")
        for point in [
            CGPoint(x: place.minX + 5, y: place.minY + 4), CGPoint(x: place.midX, y: place.maxY - 4),
            CGPoint(x: place.maxX - 80, y: place.midY),
        ] {
            try await tap(point)
            try await waitUntil("the thread") { self.stage.model?.chat.thread == "b" }
            try await waitUntil("its page") {
                self.pages.viewControllers.count == 4 && self.pages.transitionCoordinator == nil
            }
            try await goBack(to: 3)
        }
    }

    /// Also one that has a menu.
    func testABusyBellKeepsTheFingerAndDoesNothing() async throws {
        try await openList([Records.threadRow("a", following: .unknown), Records.threadRow("b")])
        let gate = hold()
        lists[0].onFollow { _ in await gate.pass() }
        try XCTUnwrap(model).ring(.follow, of: "a")
        try await waitUntil("busy") {
            self.part("threads.row.a")?.object.accessibilityValue == self.label(L10n.mobile_details_busy)
        }
        try await tap(bell("a"))
        try await Task.sleep(for: .milliseconds(700))
        XCTAssertTrue(menuItems.isEmpty, "a menu opens")
        XCTAssertNil(stage.model, "the row opens")
    }

    private var menus: [UIContextMenuInteraction] {
        func all(_ view: UIView) -> [UIContextMenuInteraction] {
            view.interactions.compactMap { $0 as? UIContextMenuInteraction } + view.subviews.flatMap(all)
        }
        return all(stage.window)
    }

    private var menuItems: [UIMenuElement] {
        for interaction in menus {
            var found: [UIMenuElement] = []
            interaction.updateVisibleMenu { menu in
                found = menu.children.flatMap { ($0 as? UIMenu)?.children ?? [$0] }
                return menu
            }
            if !found.isEmpty { return found }
        }
        return []
    }

    // 6. What stands after the rows

    func testWhatStandsInPlaceOfTheRowsAndIsHeard() async throws {
        try await openRoom()
        let gate = hold()
        room.onThreadList { _ in
            await gate.pass()
            throw FfiError.Network(reason: "")
        }
        try await enter()
        try await waitUntil("the ring") { self.part("threads.loading") != nil }
        try await waitUntil("a long wait is said") { self.said == [L10n.room_timeline_loading] }
        gate.open()
        try await waitUntil("it failed") { self.part("threads.retry") != nil && self.part("threads.loading") == nil }
        XCTAssertGreaterThanOrEqual(try frame("threads.retry").height, 44)
        let why = try XCTUnwrap(model?.footer.why)
        let sentence = "\(label(L10n.mobile_thread_list_failed)) \(label(why))"
        try await waitUntil("said") { self.words == [sentence] }
        try await tapRetry()
        try await waitUntil("the same twice is two") { self.words == [sentence, sentence] }
        room.onThreadList(nil)
        said = []
        try await tapRetry()
        try await give([])
        try await waitUntil("empty") { self.part("threads.empty") != nil && self.part("threads.retry") == nil }
        XCTAssertEqual(said, [L10n.room_panel_no_threads])
        try lists[0].publish(lists[0].next([]))
        try await settle()
        XCTAssertEqual(said, [L10n.room_panel_no_threads], "once for each list")
        XCTAssertEqual(words.count, 2)
    }

    private func tapRetry() async throws {
        let place = try frame("threads.retry")
        try await tap(CGPoint(x: place.midX, y: place.midY))
    }

    func testAFailureUnderAThreadIsSaidAtTheReturnAndAnOutcomeIsNot() async throws {
        try await openList(threads(0..<30), more: true)
        said = []
        let gate = hold()
        lists[0].onMore {
            await gate.pass()
            throw FfiError.Network(reason: "")
        }
        try scrollToEnd()
        try await waitUntil("a page is asked for") { self.lists[0].count("more") == 1 }
        stage.app.openThread("t29", from: try XCTUnwrap(model))
        try await waitUntil("the thread") {
            self.pages.viewControllers.count == 4 && self.pages.transitionCoordinator == nil
        }
        gate.open()
        try await waitUntil("it failed") { self.model?.failures == 1 }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(words, [], "said over the thread")
        try await goBack(to: 3)
        try await waitUntil("said") { self.words.count == 1 }
        XCTAssertEqual(lists[0].count("more"), 1, "it asks again by itself")
    }

    // 7. Paging and holding still

    private func scrollToEnd() throws {
        let list = try XCTUnwrap(listView)
        for _ in 0..<3 {
            list.scrollToItem(
                at: IndexPath(item: list.numberOfItems(inSection: 0) - 1, section: 0), at: .bottom, animated: false)
            list.layoutIfNeeded()
        }
    }

    private func y(_ id: String) -> CGFloat? {
        page.cell(ThreadCollectionLine.id(id)).map { $0.convert($0.bounds, to: nil).minY }
    }

    func testAPageIsAskedForAtTheEndAndNoRowMoves() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await openList(threads(0..<20), size: size, more: true)
            let first = lists[0]
            XCTAssertEqual(first.count("more"), 0, "the end is not in view")
            let gate = hold()
            first.onMore {
                await gate.pass()
                return true
            }
            try scrollToEnd()
            try await waitUntil("asked") { first.count("more") == 1 }
            try await waitUntil("the ring") { self.model?.footer == .loading }
            // Only what stands after the rows is in view, where they are high.
            let list = try XCTUnwrap(listView)
            list.contentOffset.y = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
            try await settle()
            let top = try XCTUnwrap(y("t19"), "the last row")
            first.set(first.next(threads(0..<40), more: true))
            gate.open()
            try await waitUntil("more rows") { self.model?.rows.count == 40 }
            try await settle()
            XCTAssertEqual(try XCTUnwrap(y("t19")), top, accuracy: 1.5, "the rows have moved")
            XCTAssertEqual(first.count("more"), 1, "one page brings the next one")
            try await stage.close()
            stage = nil
        }
    }

    /// The end stays in view, and nothing else tells of it.
    func testAPageWithoutANewRowIsFollowedByTheNext() async throws {
        try await openRoom()
        try await enter()
        try await waitUntil("the list") { self.lists.count == 1 }
        let list = lists[0]
        list.onMore { true }
        list.set(list.next(threads(0..<2), more: true))
        try await waitUntil("the row") { self.part("threads.loading") != nil }
        try list.publish(list.next(threads(0..<2), more: true))
        try await waitUntil("asked and asked again") { list.count("more") >= 3 }
        try list.publish(list.next(threads(0..<2)))
        try await waitUntil("the end") { self.model?.footer == ThreadListFooter.none }
    }

    func testTheRowsThatWaitDoNotComeUnderAFinger() async throws {
        try await openList(threads(0..<30))
        let fields = (try await composer(of: "t9"), try await composer(of: "t12"))
        try await settle()
        let place = try frame("threads.row.t3")
        let before = model?.rows.map(\.id)
        try await TestFinger.tap(CGPoint(x: place.midX, y: place.midY), in: stage.window) {
            fields.0.typed("words", base: fields.0.version)
            try await Task.sleep(for: .milliseconds(300))
            XCTAssertEqual(self.model?.rows.map(\.id), before, "it came under the finger")
        }
        try await waitUntil("the tapped one") { self.stage.model?.chat.thread == "t3" }
        try await waitUntil("its page") {
            self.pages.viewControllers.count == 4 && self.pages.transitionCoordinator == nil
        }
        try await goBack(to: 3)
        try await waitUntil("it stands first") { self.model?.rows.first?.id == "t9" }
        let list = try XCTUnwrap(listView)
        page.scrollViewWillBeginDragging(list)
        fields.1.typed("words", base: fields.1.version)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(model?.rows.first?.id, "t9", "it came while the list moved")
        page.scrollViewDidEndDragging(list, willDecelerate: false)
        try await waitUntil("it comes") { self.model?.rows.first?.id == "t12" }
    }

    /// The field of a thread, which has been open.
    private func composer(of thread: String) async throws -> ComposerModel {
        stage.app.openThread(thread, from: try XCTUnwrap(model))
        try await waitUntil("its page") {
            self.pages.viewControllers.count == 4 && self.pages.transitionCoordinator == nil
                && self.stage.model?.phase == .open
        }
        let composer = try XCTUnwrap(stage.model?.writing.composer)
        try await goBack(to: 3)
        return composer
    }

    // 8. The way back

    func testAThreadAndBackLeavesTheListAsItWas() async throws {
        try await openList(threads(0..<30))
        try await typeWords("plan")
        try await give(threads(0..<30), to: 2)
        let list = try XCTUnwrap(listView)
        list.contentOffset.y += 300
        try await settle()
        let (place, top) = (list.contentOffset.y, try XCTUnwrap(y("t8")))
        try await tapRow("t8")
        try await waitUntil("the thread") {
            self.stage.model?.chat.thread == "t8" && self.pages.viewControllers.count == 4
                && self.pages.transitionCoordinator == nil
        }
        heard = []
        try await goBack(to: 3)
        try await waitUntil("the ear") { !self.heard.isEmpty }
        XCTAssertTrue(heard.last === page.cell(ThreadCollectionLine.id("t8")), "not at the row")
        XCTAssertEqual(try XCTUnwrap(listView).contentOffset.y, place, accuracy: 1)
        XCTAssertEqual(try XCTUnwrap(y("t8")), top, accuracy: 1)
        XCTAssertTrue(model?.words == "plan")
        XCTAssertFalse(field?.isFirstResponder == true, "the keyboard comes with the page")
        XCTAssertEqual(lists.count, 2, "it is asked for anew")

        // The row has gone meanwhile.
        try await tapRow("t8")
        try await waitUntil("the thread") {
            self.pages.viewControllers.count == 4 && self.pages.transitionCoordinator == nil
        }
        try lists[1].publish(lists[1].next(threads(10..<30)))
        try await waitUntil("without it") { self.model?.rows.first?.id == "t10" }
        heard = []
        try await goBack(to: 3)
        try await waitUntil("the ear") { !self.heard.isEmpty }
        XCTAssertTrue(heard.last === page.cell(ThreadCollectionLine.id("t10")), "not at the first row")
        went = []
        try await goBack(to: 2)
        try await waitUntil("at the button") { self.went == ["room.threads"] }
    }

    // 9. What lies over it

    func testTheStripAndAShortMessageCoverNoRow() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await openList(threads(0..<3), size: size)
            try stage.connect(.offline)
            try await waitUntil("the strip") { self.part("strip.0") != nil }
            try await settle()
            let list = try XCTUnwrap(listView)
            list.contentOffset.y = -list.adjustedContentInset.top
            try await settle()
            XCTAssertLessThanOrEqual(try frame("strip.0").maxY, try frame("threads.filter.all").minY + 1)
            let before = list.adjustedContentInset.bottom
            stage.app.messages.post(L10n.mobile_thread_closed_gone)
            try await waitUntil("room for the message") { list.adjustedContentInset.bottom > before + 30 }
            try scrollToEnd()
            try await settle()
            XCTAssertLessThanOrEqual(try frame("threads.row.t2").maxY, try frame("message.text").minY + 1)
            try await stage.close()
            stage = nil
        }
    }
}
