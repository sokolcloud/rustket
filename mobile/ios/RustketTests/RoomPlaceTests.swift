import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The list of the rooms keeps its place: watched in every frame, on a window, under a navigation bar.
/// No message names a room.
@MainActor
final class RoomPlaceTests: XCTestCase {
    private struct Section {
        let id: String
        var rooms: [Int]
    }

    /// Where the list stands before a change.
    private struct Place: CustomStringConvertible {
        var nearEnd = false
        /// At once, into rows that were never built; otherwise past all rows above.
        var jumped = false
        /// The first line is half behind the bar.
        var cut = false
        var atTop = false
        /// The first line is a room with two lines, of which one is left when the phone is turned.
        var long = false

        /// Scrolled by less than what the bar covers.
        var little = false

        var description: String {
            if atTop { return "at the very top" }
            if little { return "scrolled a little" }
            return "\(nearEnd ? "near the end" : "in the middle"), \(jumped ? "jumped" : "scrolled")"
                + (cut ? ", cut" : "") + (long ? ", long" : "")
        }

        static let all = [false, true].flatMap { nearEnd in
            [false, true].flatMap { jumped in
                [false, true].map { Place(nearEnd: nearEnd, jumped: jumped, cut: $0) }
            }
        }
    }

    @Observable final class Stack {
        var path: [Int] = []
    }

    private struct Screens: View {
        @Bindable var stack: Stack
        let rooms: RoomCollection

        var body: some View {
            NavigationStack(path: $stack.path) {
                rooms
                    .ignoresSafeArea()
                    .navigationTitle(Text(verbatim: "Rooms"))
                    .navigationBarTitleDisplayMode(.inline)
                    .navigationDestination(for: Int.self) { _ in Color.clear }
            }
        }
    }

    private static let texts = Texts(directory: KitFiles.strings, language: .en) { _ in }
    /// The most that a line which stays may move, in points.
    private let most: CGFloat = 1

    private var window: UIWindow!
    private var bar: UINavigationController!
    private var controller: RoomCollectionController!
    /// Only of a list in SwiftUI.
    private var stack: Stack?
    private var rooms: RoomListModel!
    private var revision: UInt64 = 1
    private var sections: [Section] = []
    /// These have a preview of two lines whatever their number.
    private var grown: Set<Int> = []
    private var covered: CGFloat = 0
    private var coveredBelow: CGFloat = 0
    private var now = Date.now
    /// What the list was given last, and where its lines were before that.
    private var drawn: [RoomItem] = []
    private var before: ListRecorder.Frame?

    override func tearDown() async throws {
        if isLandscape { try await turn(.portrait) }
        close()
        rooms = nil
    }

    private var list: UICollectionView { controller.view as! UICollectionView }

    // The list

    /// A new list at its very top. All numbers have three digits, so that no name is a part of another.
    private func open(inSwiftUI: Bool = false) async throws {
        close()
        sections = [100..<180, 180..<260, 260..<340].enumerated().map { Section(id: "\($0)", rooms: Array($1)) }
        grown = []
        covered = 0
        coveredBelow = 0
        rooms = RoomListModel.alone()
        _ = rooms.take(.signedIn)
        take()
        drawn = rooms.shown.items
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        if inSwiftUI {
            let stack = Stack()
            self.stack = stack
            window.rootViewController = UIHostingController(rootView: Screens(stack: stack, rooms: input()))
        } else {
            controller = RoomCollectionController(input())
            controller.title = "Rooms"
            follow(rooms)
            bar = UINavigationController(rootViewController: controller)
            window.rootViewController = bar
        }
        window.isHidden = false
        if inSwiftUI {
            func find(_ controller: UIViewController) -> RoomCollectionController? {
                controller as? RoomCollectionController ?? controller.children.lazy.compactMap(find).first
            }
            try await waitUntil("the list in SwiftUI") {
                self.controller = self.window.rootViewController.flatMap(find)
                return self.controller?.navigationController != nil
            }
            bar = controller.navigationController
        }
        try await waitUntil("the first lines") {
            self.list.window != nil && ListRecorder.frame(of: self.list)?.seen.isEmpty == false
        }
    }

    private func close() {
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
        bar = nil
        controller = nil
        stack = nil
    }

    private func preview(_ number: Int) -> String {
        if number.isMultiple(of: 3) || grown.contains(number) {
            return "The deployment moved to Thursday evening, please look at the notes in the wiki before you answer"
        }
        // The second needs two lines only in a narrow window.
        return number % 3 == 1 ? "Thanks" : "Thanks, see you there in ten minutes"
    }

    private func take() {
        revision += 1
        let sections = sections.map { section in
            RoomSection(
                id: section.id, kind: nil, title: .verbatim(text: "Section"),
                rooms: section.rooms.map { RoomRow($0, preview: preview($0)) }, folded: nil)
        }
        rooms.take(RoomListSnapshot(revision: revision, filter: "", loaded: true, sections: sections))
    }

    private func input() -> RoomCollection {
        RoomCollection(
            head: [], items: rooms.shown.items,
            drawing: RowDrawing(now: now, formats: RoomFormats(.en), presence: true), covered: covered,
            coveredBelow: coveredBelow, texts: Self.texts, rooms: rooms, retry: {}, act: { _ in })
    }

    private func show() {
        before = ListRecorder.frame(of: list)
        drawn = rooms.shown.items
        controller.show(input())
    }

    /// As SwiftUI does it: what the model shows is drawn a turn later.
    private func follow(_ rooms: RoomListModel) {
        withObservationTracking {
            _ = rooms.shown
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                guard let self, controller != nil, rooms === self.rooms else { return }
                show()
                follow(rooms)
            }
        }
    }

    /// Returns when the list has been given the change.
    private func change(_ edit: () throws -> Void) async throws {
        try edit()
        take()
        try await isDrawn()
    }

    private func isDrawn() async throws {
        try await waitUntil("the newest rooms") { self.drawn == self.rooms.shown.items }
    }

    private func toggle(_ section: String) async throws {
        rooms.toggle(section)
        try await isDrawn()
    }

    private func remove(_ number: Int) {
        for at in sections.indices { sections[at].rooms.removeAll { $0 == number } }
    }

    private func toTheTop(_ number: Int) {
        remove(number)
        sections[0].rooms.insert(number, at: 0)
    }

    private func move(_ number: Int, below other: Int) throws {
        remove(number)
        let section = try XCTUnwrap(sections.firstIndex { $0.rooms.contains(other) })
        let at = try XCTUnwrap(sections[section].rooms.firstIndex(of: other))
        sections[section].rooms.insert(number, at: at + 1)
    }

    // What is on screen

    private func number(_ item: Int) -> Int? {
        guard drawn.indices.contains(item), case .room(let row, _) = drawn[item] else { return nil }
        return Int(row.rid)
    }

    private func key(of number: Int) throws -> AnyHashable {
        let item = try XCTUnwrap(drawn.indices.first { self.number($0) == number })
        return try XCTUnwrap(list.key(at: IndexPath(item: item, section: 0)))
    }

    private func frameNow() throws -> ListRecorder.Frame { try XCTUnwrap(ListRecorder.frame(of: list)) }

    /// The first line of which something is seen, and it is a room.
    private func topRoom() throws -> Int { try XCTUnwrap(firstRooms(1).first) }

    private func firstRooms(_ count: Int) throws -> [Int] {
        let seen = try frameNow().seen
        let items = drawn.indices.filter { list.key(at: IndexPath(item: $0, section: 0)).map(seen.contains) == true }
        return items.prefix(count).compactMap(number)
    }

    /// The key of the first line of which something is seen.
    private func firstLine() throws -> AnyHashable {
        let seen = try frameNow().seen
        return try XCTUnwrap(
            drawn.indices.lazy.compactMap { self.list.key(at: IndexPath(item: $0, section: 0)) }
                .first(where: seen.contains))
    }

    /// The rooms below the screen, from top to bottom.
    private func roomsBelow() throws -> [Int] {
        let last = try XCTUnwrap(list.indexPathsForVisibleItems.max()).item
        let rooms = drawn.indices.filter { $0 > last }.compactMap(number)
        XCTAssertGreaterThan(rooms.count, 2, "too few rooms below the screen")
        return rooms
    }

    private func go(_ place: Place) throws {
        if place.atTop { return }
        if place.little {
            list.contentOffset.y += 100
            return list.layoutIfNeeded()
        }
        var item = place.nearEnd ? drawn.count - 18 : 120
        while place.long, number(item)?.isMultiple(of: 3) != true { item += 1 }
        let path = IndexPath(item: item, section: 0)
        if place.jumped {
            list.scrollToItem(at: path, at: .top, animated: false)
        } else {
            for _ in 0..<200 where !list.indexPathsForVisibleItems.contains(path) {
                list.contentOffset.y += list.bounds.height / 2
                list.layoutIfNeeded()
            }
        }
        // The lines around it get their real heights on the way.
        for _ in 0..<8 {
            list.layoutIfNeeded()
            let line = try XCTUnwrap(list.layoutAttributesForItem(at: path)).frame
            let y = (place.cut ? line.midY : line.minY) - list.adjustedContentInset.top
            if abs(list.contentOffset.y - y) < 0.5 { return }
            list.contentOffset.y = y
        }
        XCTFail("the list did not come to its place: \(place)")
    }

    // The watching

    /// Some frames before the change and what follows it.
    private func record(_ change: () async throws -> Void) async throws -> ListRecorder {
        let recorder = ListRecorder(list)
        recorder.start()
        defer { recorder.stop() }
        try await recorder.wait(3)
        try await change()
        try await recorder.wait(20)
        return recorder
    }

    private func check(
        _ what: String, _ movement: ListRecorder.Movement, file: StaticString = #filePath, line: UInt = #line
    ) {
        print("place: \(what): \(movement)")
        XCTAssertLessThanOrEqual(movement.drift, most, "\(what): \(movement)", file: file, line: line)
        XCTAssertEqual(movement.gone, 0, "\(what): \(movement)", file: file, line: line)
        XCTAssertGreaterThan(movement.frames, 10, "\(what): \(movement)", file: file, line: line)
        XCTAssertGreaterThan(movement.fewest, 0, "\(what): \(movement)", file: file, line: line)
    }

    /// All lines that are seen stay in their place, except the room `without`.
    private func stays(
        _ what: String, without: [Int] = [], file: StaticString = #filePath, line: UInt = #line,
        _ change: () async throws -> Void
    ) async throws {
        let old = drawn
        var lines = try frameNow().seen
        for number in without { lines.remove(try key(of: number)) }
        XCTAssertGreaterThan(lines.count, 3, what, file: file, line: line)
        let recorder = try await record(change)
        XCTAssertNotEqual(drawn, old, "\(what): nothing changed", file: file, line: line)
        check(what, recorder.movement(of: lines), file: file, line: line)
    }

    /// In each frame the uppermost line stands right under the bar and the strip. Returns the last frame.
    @discardableResult
    private func firstIsWhole(_ what: String, _ change: () async throws -> Void) async throws -> ListRecorder.Frame {
        let recorder = try await record(change)
        let places = recorder.frames.map { frame in (frame.lines.values.map(\.minY).min() ?? .infinity) - frame.top }
        let hidden = places.filter { $0 < -self.most }.count
        let last = try XCTUnwrap(recorder.frames.last)
        print("place: \(what): hidden in \(hidden) of \(places.count) frames, \(places.last ?? .nan) at the end")
        // The frame in which the change came may be one.
        XCTAssertLessThanOrEqual(hidden, 1, what)
        let first = try XCTUnwrap(list.key(at: IndexPath(item: 0, section: 0)))
        XCTAssertEqual(try XCTUnwrap(last.lines[first], what).minY, last.top, accuracy: most, what)
        return last
    }

    // The recorder itself

    func testTheRecorderSeesAJumpOfOneFrameAndAnAnimation() async throws {
        try await open()
        try go(Place())
        let lines = try frameNow().seen
        let jump = ListRecorder(list)
        jump.start()
        try await jump.wait(3)
        list.contentOffset.y += 40
        try await jump.wait(1)
        list.contentOffset.y -= 40
        try await jump.wait(3)
        jump.stop()
        let back = jump.movement(of: lines)
        XCTAssertEqual(back.drift, 40, accuracy: 1, "\(back)")
        XCTAssertEqual(back.scroll, 40, accuracy: 1, "\(back)")
        XCTAssertLessThanOrEqual(back.beside, 1, "\(back)")

        // The layout has the new place at once, the screen comes to it by and by.
        let cell = try XCTUnwrap(list.visibleCells.first { $0.frame.minY > list.contentOffset.y + 200 })
        let line = try XCTUnwrap(list.indexPath(for: cell).flatMap(list.key))
        let animation = try await record {
            UIView.animate(withDuration: 0.25) { cell.transform = CGAffineTransform(translationX: 0, y: 40) }
        }
        let moved = animation.movement(of: [line])
        XCTAssertEqual(moved.drift, 40, accuracy: 1, "\(moved)")
        XCTAssertLessThan(moved.step, 30, "\(moved)")
        XCTAssertGreaterThan(moved.beside, 1, "\(moved)")
    }

    // Changes above and below

    func testARoomGoesToTheTopOrFurtherDown() async throws {
        for place in Place.all {
            try await open()
            try go(place)
            try await stays("one from below, \(place)") {
                try await self.change { self.toTheTop(try self.roomsBelow()[1]) }
            }
            try await open()
            try go(place)
            try await stays("one from above, \(place)") {
                try await self.change { try self.move(105, below: try self.roomsBelow()[1]) }
            }
        }
    }

    func testARoomComesAndGoesAbove() async throws {
        for place in Place.all {
            try await open()
            try go(place)
            try await stays("a new one above, \(place)") {
                try await self.change { self.sections[0].rooms.insert(900, at: 0) }
            }
            try await stays("it goes, \(place)") { try await self.change { self.remove(900) } }
        }
    }

    func testASectionAboveIsFolded() async throws {
        for place in Place.all {
            try await open()
            try go(place)
            try await stays("a fold above, \(place)") { try await self.toggle("0") }
            try await stays("unfolded, \(place)") { try await self.toggle("0") }
        }
    }

    func testTwoChangesInAShortTimeAndTenRoomsAtOnce() async throws {
        for place in Place.all {
            try await open()
            try go(place)
            try await stays("two changes, \(place)") {
                let below = try self.roomsBelow()
                try await self.change { self.toTheTop(below[1]) }
                try await Task.sleep(for: .milliseconds(50))
                try await self.change { self.remove(110) }
            }
            try await open()
            try go(place)
            try await stays("ten rooms, \(place)") {
                let below = try self.roomsBelow()
                try await self.change {
                    for number in stride(from: 101, to: 164, by: 7) { try self.move(number, below: below[1]) }
                    self.toTheTop(below[0])
                }
            }
        }
    }

    func testTheTopRowGoesAndTheNextOneStays() async throws {
        for place in Place.all {
            try await open()
            try go(place)
            let moved = try topRoom()
            try await stays("the top row moves, \(place)", without: [moved]) {
                try await self.change { self.toTheTop(moved) }
            }
            try await open()
            try go(place)
            let removed = try topRoom()
            try await stays("the top row is removed, \(place)", without: [removed]) {
                try await self.change { self.remove(removed) }
            }
            // Rows that may never have been built come on screen above the one that stays.
            try await open()
            try go(place)
            let six = try firstRooms(6)
            try await stays("the six top rows are removed, \(place)", without: six) {
                try await self.change { six.forEach(self.remove) }
            }
        }
    }

    // The very top

    func testAtTheVeryTopWhatIsNewIsSeen() async throws {
        try await open()
        for (what, number) in [("a new room", 900), ("a room from below", 330)] {
            let last = try await firstIsWhole("\(what) at the top") {
                try await self.change { self.toTheTop(number) }
            }
            let header = try XCTUnwrap(list.key(at: IndexPath(item: 0, section: 0)).flatMap { last.lines[$0] })
            let room = try XCTUnwrap(last.lines[try key(of: number)])
            XCTAssertEqual(room.minY, header.maxY, accuracy: 1, what)
            XCTAssertLessThan(room.maxY, last.bottom, what)
        }
        try await firstIsWhole("a new section at the top") {
            try await self.change { self.sections.insert(Section(id: "new", rooms: [901]), at: 0) }
        }
    }

    // The strip

    func testTheStripMovesNothing() async throws {
        for place in Place.all {
            try await open()
            try go(place)
            let lines = try frameNow().seen
            for height in [60, 0] as [CGFloat] {
                let recorder = try await record {
                    self.covered = height
                    self.show()
                }
                XCTAssertEqual(list.contentInset.top, height)
                check("the strip \(height == 0 ? "goes" : "comes"), \(place)", recorder.movement(of: lines))
            }
        }
    }

    func testAtTheVeryTopTheRoomsComeAlongWithTheStrip() async throws {
        try await open()
        for (what, height) in [("the strip comes", 60), ("the strip goes", 0)] as [(String, CGFloat)] {
            try await firstIsWhole("\(what) at the top") {
                self.covered = height
                self.show()
            }
        }
        try await firstIsWhole("the strip and a section come at the top") {
            self.covered = 60
            try await self.change { self.sections.insert(Section(id: "new", rooms: [901]), at: 0) }
        }
    }

    /// The strip goes in the same update as a room under it gets a second line: what was seen stays.
    func testTheStripGoesTogetherWithAChangeUnderIt() async throws {
        try await open()
        try go(Place())
        covered = 110
        show()
        let hidden = try XCTUnwrap(
            drawn.indices.first { item in
                guard let number = number(item), !number.isMultiple(of: 3),
                    let line = list.layoutAttributesForItem(at: IndexPath(item: item, section: 0))?.frame
                else { return false }
                let top = list.contentOffset.y + list.adjustedContentInset.top
                return line.minY >= top - 110.5 && line.maxY <= top
            }.flatMap(number), "no short room is wholly under the strip")
        try await stays("the strip goes and a room under it grows") {
            self.covered = 0
            try await self.change { self.grown.insert(hidden) }
        }
    }

    func testAMessageGivesTheLastRowsRoomAndMovesNone() async throws {
        let card: CGFloat = 90
        try await open()
        try go(Place())
        for height in [card, 0] {
            let lines = try frameNow().seen
            let recorder = try await record {
                self.coveredBelow = height
                self.show()
            }
            check("a message, \(height) high", recorder.movement(of: lines))
        }

        // At the very end: it covers the last rows until they are scrolled up, and they go back when it goes.
        func distance() throws -> CGFloat {
            let last = IndexPath(item: drawn.count - 1, section: 0)
            let line = try XCTUnwrap(list.layoutAttributesForItem(at: last)).frame
            return list.convert(line, to: nil).maxY - list.convert(list.bounds, to: nil).maxY
        }
        func toTheEnd() {
            for _ in 0..<8 {
                list.contentOffset.y =
                    list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
                list.layoutIfNeeded()
            }
        }
        toTheEnd()
        let end = try distance()
        coveredBelow = card
        show()
        XCTAssertEqual(try distance(), end, accuracy: most)
        toTheEnd()
        XCTAssertEqual(try distance(), end - card, accuracy: most)
        coveredBelow = 0
        show()
        XCTAssertEqual(try distance(), end, accuracy: most)
    }

    // The scroll

    /// UIKit moves the list, but no finger: only the scroll's begin is told by hand. A fling cannot be
    /// started in a hosted test.
    func testAChangeDuringAScrollWaitsAndNothingJumps() async throws {
        try await changeDuringAScroll()
    }

    /// The scroll goes by the clock, whatever a frame takes: 0.3 s for any way.
    func testAChangeDuringAScrollOfASlowMachine() async throws {
        for seconds in [0.1, 0.4] {
            let brake = Brake(seconds)
            brake.start()
            defer { brake.stop() }
            try await changeDuringAScroll()
        }
    }

    /// Adds so many seconds to each frame.
    private final class Brake: NSObject {
        private let seconds: Double
        private var link: CADisplayLink?

        init(_ seconds: Double) { self.seconds = seconds }

        func start() {
            let link = CADisplayLink(target: self, selector: #selector(tick))
            link.add(to: .main, forMode: .common)
            self.link = link
        }

        /// The link keeps it until then.
        func stop() { link?.invalidate() }

        @objc private func tick() { Thread.sleep(forTimeInterval: seconds) }
    }

    private func changeDuringAScroll() async throws {
        // On a slow machine a scroll can be over in the frame that shows its begin: then the change comes before that.
        for atOnce in [false, true] {
            try await open()
            try go(Place())
            if try await change(duringAScrollBy: 1500, atOnce: atOnce) { return }
        }
    }

    /// False: the scroll was over before anything could change.
    private func change(duringAScrollBy way: CGFloat, atOnce: Bool) async throws -> Bool {
        let start = list.contentOffset.y
        let target = start + way
        // Behind its end the list would never come to the target.
        XCTAssertLessThan(target, list.contentSize.height - list.bounds.height, "no way inside the list")
        let recorder = ListRecorder(list)
        recorder.start()
        defer { recorder.stop() }
        controller.scrollViewWillBeginDragging(list)
        list.setContentOffset(CGPoint(x: 0, y: target), animated: true)
        if !atOnce {
            try await waitUntil("the scroll") { (try? self.frameNow().offset).map { $0 > start + 1 } ?? false }
            // What is drawn can be a frame behind.
            guard max(try frameNow().offset, list.contentOffset.y) < target - 1 else { return false }
        }
        let held = drawn
        remove(105)
        remove(106)
        take()
        // A new minute is drawn at once.
        now += 86400
        show()
        XCTAssertEqual(drawn, held)
        try await waitUntil("the change after the scroll") { self.drawn != held }
        let last = try XCTUnwrap(before)
        XCTAssertEqual(last.offset, target, accuracy: 1, "the scroll was stopped")
        try await recorder.wait(20)

        let during = recorder.frames.prefix { $0.time <= last.time }
        let after = recorder.movement(of: last.seen, from: during.count, since: last)
        check("a change after a scroll", after)
        var (beside, back) = (CGFloat(0), CGFloat(0))
        for (one, two) in zip(during, during.dropFirst()) {
            let scrolled = two.offset - one.offset
            back = min(back, scrolled)
            for (key, line) in two.lines {
                guard let old = one.lines[key] else { continue }
                beside = max(beside, abs(line.minY - old.minY + scrolled))
            }
        }
        print("place: during a scroll: beside \(beside) back \(back) frames \(during.count)")
        XCTAssertLessThanOrEqual(beside, most, "a line moved beside the scroll")
        XCTAssertGreaterThanOrEqual(back, -most, "the scroll went back")
        return true
    }

    /// The tap itself needs a finger.
    func testTheStatusBarsTapHoldsTheListUntilTheTop() async throws {
        try await open()
        XCTAssertFalse(controller.scrollViewShouldScrollToTop(list))
        try await change { self.remove(110) }
        try go(Place())
        XCTAssertTrue(controller.scrollViewShouldScrollToTop(list))
        let held = drawn
        remove(111)
        take()
        XCTAssertEqual(rooms.shown.items, held)
        try await stays("a change after the scroll to the top") {
            self.controller.scrollViewDidScrollToTop(self.list)
            try await self.isDrawn()
        }
    }

    // Out of sight

    /// `back` brings the list on screen again: from the first frame on its lines are where they were.
    private func away(
        _ what: String, leave: () async throws -> Void, change: () async throws -> Void, back: () -> Void
    ) async throws {
        let old = try frameNow()
        try await leave()
        let held = drawn
        try await change()
        XCTAssertNotEqual(drawn, held, what)
        let recorder = ListRecorder(list)
        recorder.start()
        defer { recorder.stop() }
        back()
        try await waitUntil("the return") { recorder.frames.count > 20 && self.bar.transitionCoordinator == nil }
        try await recorder.wait(5)
        check(what, recorder.movement(of: old.seen, since: old))
    }

    private func push() async throws {
        if let stack { stack.path = [1] } else { bar.pushViewController(UIViewController(), animated: true) }
        try await waitUntil("the other screen") {
            self.controller.view.window == nil && self.bar.transitionCoordinator == nil
        }
    }

    private func pop() {
        if let stack { stack.path = [] } else { bar.popViewController(animated: true) }
    }

    func testAChangeUnderAnotherScreen() async throws {
        for place in Place.all + [Place(little: true)] {
            try await open()
            try go(place)
            try await away("covered, \(place)", leave: push) {
                let below = try self.roomsBelow()
                try await self.change {
                    self.toTheTop(below[1])
                    // These two are on screen when the list is scrolled a little.
                    if !place.little {
                        self.remove(110)
                        self.remove(111)
                    }
                }
            } back: {
                self.pop()
            }
        }
    }

    func testAChangeAtTheVeryTopUnderAnotherScreen() async throws {
        try await open()
        try await push()
        try await firstIsWhole("covered at the top") {
            try await self.change { self.sections.insert(Section(id: "new", rooms: [901]), at: 0) }
            self.pop()
            try await waitUntil("the return") {
                self.controller.view.window != nil && self.bar.transitionCoordinator == nil
            }
        }
    }

    func testAChangeWhileTheWindowIsNotShown() async throws {
        for place in Place.all {
            try await open()
            try go(place)
            try await away("no window, \(place)") {
                self.window.isHidden = true
            } change: {
                let below = try self.roomsBelow()
                try await self.change {
                    self.toTheTop(below[1])
                    self.remove(110)
                    self.remove(111)
                }
            } back: {
                self.window.isHidden = false
            }
        }
    }

    // Other heights of the lines

    private var isLandscape: Bool { window.map { $0.bounds.width > $0.bounds.height } ?? false }

    /// Turns the phone and waits for it.
    private func turn(_ to: UIInterfaceOrientationMask) async throws {
        let scene = try XCTUnwrap(window.windowScene)
        scene.requestGeometryUpdate(.iOS(interfaceOrientations: to)) { _ in XCTFail("the phone was not turned") }
        try await waitUntil("the phone is turned") {
            self.isLandscape == (to != .portrait) && self.bar.transitionCoordinator == nil
        }
    }

    private func text(_ size: UIContentSizeCategory) { window.traitOverrides.preferredContentSizeCategory = size }

    /// The room is seen at the end, and in all frames but `most`. Returns the last frame.
    @discardableResult
    private func isSeen(
        _ room: AnyHashable, _ what: String, away most: Int, _ change: () async throws -> Void
    ) async throws -> ListRecorder.Frame {
        let recorder = try await record(change)
        let last = try XCTUnwrap(recorder.frames.last)
        let away = recorder.frames.filter { !$0.seen.contains(room) }.count
        let line = last.lines[room].map { String(format: "%.2f to %.2f", $0.minY - last.top, $0.maxY - last.top) }
        print("place: \(what): the first row away in \(away) of \(recorder.frames.count) frames, \(line ?? "gone")")
        XCTAssertTrue(last.seen.contains(room), "\(what): the first row is not on screen")
        XCTAssertLessThanOrEqual(away, most, what)
        return last
    }

    func testTheFirstRowStaysWhenTheTextGrows() async throws {
        for place in Place.all + [Place(atTop: true)] {
            try await open()
            text(.large)
            try go(place)
            for size in [.accessibilityExtraExtraExtraLarge, .large] as [UIContentSizeCategory] {
                let first = try firstLine()
                let height = list.contentSize.height
                let what = size == .large ? "large text again" : "the largest text"
                try await isSeen(first, "\(what), \(place)", away: 0) {
                    text(size)
                    try await waitUntil("other heights") { self.list.contentSize.height != height }
                }
            }
        }
    }

    /// Several sizes in a row, each settled or none. The first row stays where it was, or lower where the list
    /// ends before: then more is seen above it, and the next size keeps the row that is the first now.
    func testNearTheEndTheFirstRowStaysAsFarAsTheListGoes() async throws {
        let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
        let ways: [[UIContentSizeCategory]] = [
            [.large, .small, largest, .accessibilityMedium, largest], [largest, .large, largest],
            [largest, .small, .accessibilityMedium, largest, .extraSmall],
        ]
        for way in ways {
            for rows in [3, 9, 18] {
                for isSettled in [true, false] {
                    try await open()
                    text(way[0])
                    window.updateTraitsIfNeeded()
                    window.layoutIfNeeded()
                    try await toTheEnd(but: rows)
                    let steps = isSettled ? way.dropFirst().map { [$0] } : [Array(way.dropFirst())]
                    for (step, sizes) in steps.enumerated() {
                        let what = "\(rows) rows before the end, \(way.count) sizes, \(isSettled), step \(step)"
                        let first = try firstLine()
                        let old = try XCTUnwrap(try frameNow().lines[first])
                        let isCut = old.minY < (try frameNow().top) - 0.5
                        let last = try await isSeen(first, what, away: 0) {
                            for size in sizes {
                                let height = list.contentSize.height
                                text(size)
                                try await waitUntil("other heights") { self.list.contentSize.height != height }
                            }
                        }
                        let new = try XCTUnwrap(last.lines[first], what)
                        let moved = isCut ? new.maxY - old.maxY : new.minY - old.minY
                        let isAtEnd = abs(list.contentOffset.y - end) < 1
                        print("place: \(what): moved \(moved), at the end \(isAtEnd)")
                        if isAtEnd {
                            XCTAssertGreaterThanOrEqual(moved, -most, what)
                        } else {
                            XCTAssertEqual(moved, 0, accuracy: most, what)
                        }
                    }
                }
            }
        }
    }

    private var end: CGFloat { list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height }

    /// Its row so far before the last one is the first that is seen, or the list is at its end.
    private func toTheEnd(but rows: Int) async throws {
        let path = IndexPath(item: drawn.count - 1 - rows, section: 0)
        // A person scrolls there: nothing of an earlier text size holds the list.
        controller.scrollViewWillBeginDragging(list)
        controller.scrollViewDidEndDecelerating(list)
        list.scrollToItem(at: path, at: .top, animated: false)
        // The lines get their real heights only on screen.
        try await waitUntil("the place near the end") {
            guard let line = self.list.layoutAttributesForItem(at: path)?.frame else { return false }
            let y = min(line.minY + 10 - self.list.adjustedContentInset.top, self.end)
            defer {
                self.list.contentOffset.y = y
                self.list.layoutIfNeeded()
            }
            return abs(self.list.contentOffset.y - y) < 0.5
        }
    }

    /// In one turn, as SwiftUI can do it: the list is given them before it is laid out with the new size.
    func testRoomsOrTheStripComeTogetherWithAnotherTextSize() async throws {
        for place in Place.all {
            for what in ["rooms", "the strip", "the first row goes"] {
                try await open()
                text(.large)
                try go(place)
                let two = try firstRooms(2)
                let goes = what == "the first row goes"
                let line = try key(of: two[goes ? 1 : 0])
                let old = try XCTUnwrap(try frameNow().lines[line])
                let what = "text and \(what), \(place)"
                let last = try await isSeen(line, what, away: 0) {
                    text(.accessibilityMedium)
                    window.updateTraitsIfNeeded()
                    if goes {
                        remove(two[0])
                    } else if what.contains("rooms") {
                        remove(110)
                        toTheTop(150)
                    } else {
                        covered = 20
                    }
                    take()
                    drawn = rooms.shown.items
                    // Not `show`: it looks at the list, which lays it out.
                    controller.show(input())
                }
                // Of a line that is cut the lower edge stays, of a whole one the upper.
                let new = try XCTUnwrap(last.lines[line])
                let isCut = place.cut && !goes || covered > 0
                XCTAssertEqual(isCut ? new.maxY - old.maxY : new.minY - old.minY, 0, accuracy: most, what)
            }
        }
    }

    private enum Away: CaseIterable { case page, pageInSwiftUI, window }

    /// From the first frame of the return on. With the old size again the row is where it was.
    func testTheFirstRowStaysWhenTheTextChangesOutOfSight() async throws {
        let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
        for away in Away.allCases {
            for place in Place.all.filter({ !$0.jumped }) + [Place(little: true), Place(atTop: true)] {
                try await open(inSwiftUI: away == .pageInSwiftUI)
                text(.large)
                try go(place)
                for sizes in [[.small, largest, .accessibilityMedium, .large], [largest], [.large]] {
                    let first = try firstLine()
                    let old = try frameNow()
                    if away == .window { window.isHidden = true } else { try await push() }
                    for size in sizes {
                        text(size)
                        // Each may be laid out by itself.
                        try await Task.sleep(for: .milliseconds(50))
                    }
                    let last = sizes.last == .large ? "large" : "largest"
                    let what = "\(away), \(sizes.count) sizes, \(last), \(place)"
                    let recorder = ListRecorder(list)
                    recorder.start()
                    defer { recorder.stop() }
                    if away == .window { window.isHidden = false } else { pop() }
                    try await waitUntil("the return") {
                        recorder.frames.count > 20 && self.bar.transitionCoordinator == nil
                    }
                    let gone = recorder.frames.filter { !$0.seen.contains(first) }.count
                    XCTAssertEqual(gone, 0, "\(what): the first row away")
                    XCTAssertTrue(try frameNow().seen.contains(first), what)
                    guard sizes.count > 1 else { continue }
                    check(what, recorder.movement(of: [first], since: old))
                }
                // Nothing holds the list any more.
                let offset = list.contentOffset.y
                list.contentOffset.y = offset + 40
                let recorder = ListRecorder(list)
                recorder.start()
                defer { recorder.stop() }
                try await recorder.wait(3)
                XCTAssertEqual(list.contentOffset.y, offset + 40, accuracy: most, "\(away), \(place)")
            }
        }
    }

    /// There and back; at the end the row is where it was, but for its own height. The controller does nothing
    /// for it: UIKit keeps the place by itself. While the phone turns a row half behind the bar may be hidden.
    func testTheFirstRowStaysWhenThePhoneIsTurned() async throws {
        let long = Place.all.map { place in
            var place = place
            place.long = true
            return place
        }
        for place in Place.all + long + [Place(atTop: true)] {
            for isCovered in place.long || place.jumped ? [false] : [false, true] {
                try await open()
                try go(place)
                let old = try frameNow()
                let first = try firstLine()
                let line = try XCTUnwrap(old.lines[first])
                var last = old
                for to in [.landscapeRight, .portrait] as [UIInterfaceOrientationMask] {
                    let what = "\(to == .portrait ? "back" : "turned")\(isCovered ? " under a page" : ""), \(place)"
                    if isCovered {
                        try await push()
                        try await turn(to)
                    }
                    last = try await isSeen(first, what, away: isCovered ? 0 : 15) {
                        if isCovered {
                            pop()
                            try await waitUntil("the return") {
                                self.list.window != nil && self.bar.transitionCoordinator == nil
                            }
                        } else {
                            try await turn(to)
                        }
                    }
                    if place.atTop { XCTAssertEqual(last.lines[first]?.minY ?? 0, last.top, accuracy: most, what) }
                }
                let moved = (last.lines[first]?.minY ?? .infinity) - last.top - (line.minY - old.top)
                print("place: there and back\(isCovered ? " under a page" : ""), \(place): moved \(moved)")
                XCTAssertLessThanOrEqual(abs(moved), line.height, "\(place)")
            }
        }
    }

    // The cells

    /// How each seen room is drawn. (The label for VoiceOver is not there without VoiceOver.)
    private func pictures() throws -> [Int: Data] {
        CATransaction.flush()
        var pictures: [Int: Data] = [:]
        for path in list.indexPathsForVisibleItems {
            guard let number = number(path.item) else { continue }
            let content = try XCTUnwrap(list.cellForItem(at: path)).contentView
            pictures[number] = UIGraphicsImageRenderer(bounds: content.bounds).pngData {
                content.layer.render(in: $0.cgContext)
            }
        }
        // Each room is drawn in its own way: otherwise the pictures would tell nothing.
        XCTAssertEqual(Set(pictures.values).count, pictures.count)
        XCTAssertGreaterThan(pictures.count, 6)
        return pictures
    }

    private func same(_ what: String, _ one: [Int: Data], _ two: [Int: Data]) {
        let both = Set(one.keys).intersection(two.keys)
        XCTAssertGreaterThan(both.count, 6, "\(what): too few rooms to compare")
        XCTAssertEqual(both.filter { one[$0] != two[$0] }.count, 0, "\(what): cells that show another room")
    }

    /// Each cell looks as it does in a list that has shown nothing before.
    func testEachCellShowsItsOwnRoomAfterALongScroll() async throws {
        let far = Place(nearEnd: true, jumped: true)
        try await open()
        let top = try pictures()
        try go(far)
        let end = try pictures()

        try await open()
        let recorder = ListRecorder(list)
        recorder.start()
        defer { recorder.stop() }
        for _ in 0..<200 where list.indexPathsForVisibleItems.max()?.item ?? 0 < drawn.count - 10 {
            list.contentOffset.y += list.bounds.height / 2
            try await recorder.wait(1)
        }
        // The rooms change while most cells are off screen.
        try await change { self.remove(150) }
        try go(far)
        same("far down", end, try pictures())
        let first = -list.adjustedContentInset.top
        for _ in 0..<200 where list.contentOffset.y > first {
            list.contentOffset.y = max(first, list.contentOffset.y - list.bounds.height / 2)
            try await recorder.wait(1)
        }
        try await change { self.remove(330) }
        same("back", top, try pictures())
    }
}
