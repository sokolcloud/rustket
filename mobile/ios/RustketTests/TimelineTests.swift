import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The timeline keeps its place: watched in every frame, on a window, under a navigation bar.
@MainActor
final class TimelineTests: XCTestCase {
    /// The most that a line which stays may move, in points.
    private let most: CGFloat = 1

    private var window: UIWindow!
    private var room: MadeRoom!
    private var recorder: TimelineRecorder!
    /// How far the list was scrolled by hand before each frame of the recorder.
    private var scrolled: [CGFloat] = []

    override func tearDown() async throws {
        recorder?.stop()
        if window?.windowScene?.interfaceOrientation.isLandscape == true { try await turn(.portrait) }
        window?.leave()
        window = nil
        room = nil
        recorder = nil
    }

    private var list: UICollectionView { room.controller.view as! UICollectionView }

    private func open(
        _ numbers: Range<Int> = 100_000..<101_000, change: ((inout MadeRow) -> Void)? = nil
    ) async throws {
        recorder?.stop()
        window?.leave()
        room = MadeRoom(numbers, change: change)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.traitOverrides.preferredContentSizeCategory = .large
        window.rootViewController = UINavigationController(rootViewController: room.controller)
        window.isHidden = false
        recorder = TimelineRecorder(room.controller)
        recorder.start()
        try await waitUntil("the first lines") { !self.recorder.frames.isEmpty }
        try await frames(10)
        XCTAssertEqual(try end(), 0, accuracy: most, "it does not open at its end")
    }

    private func frames(_ count: Int) async throws {
        let end = recorder.ticks + count
        try await waitUntil("\(count) frames") { self.recorder.ticks >= end }
    }

    private func now() throws -> TimelineRecorder.Frame { try XCTUnwrap(TimelineRecorder.frame(of: room.controller)) }

    /// How far the end of the newest line is from the end of the free area.
    private func end() throws -> CGFloat {
        let frame = try now()
        let line = try XCTUnwrap(frame.lines[try XCTUnwrap(room.rows.last).id], "the newest line is not on screen")
        return line.upperBound - frame.free.upperBound
    }

    /// The first message that begins in the free area.
    private func anchor() throws -> String {
        let frame = try now()
        return try XCTUnwrap(
            frame.lines.filter { $0.key.hasPrefix("m:") && $0.value.lowerBound >= frame.free.lowerBound }.min {
                $0.value.lowerBound < $1.value.lowerBound
            }?.key)
    }

    private func after(_ id: String, _ by: Int = 1) throws -> String {
        let index = try XCTUnwrap(room.rows.firstIndex { $0.id == id })
        return room.rows[index + by].id
    }

    /// Into the middle, over lines that were never built.
    private func goToTheMiddle() async throws {
        let middle = room.rows.count / 2
        // Not into a line that fills the screen.
        let low = try XCTUnwrap(
            room.rows[middle...].indices.first { room.rows[$0...].prefix(12).allSatisfy { $0.lines < 5 } })
        let id = room.rows[low].id
        let item = try XCTUnwrap((0..<list.numberOfItems(inSection: 0)).first { room.controller.line($0)?.id == id })
        // The lines that come on screen by this get their height only then.
        for _ in 1...6 {
            let place = try XCTUnwrap(list.layoutAttributesForItem(at: IndexPath(item: item, section: 0))).frame.minY
            list.contentOffset.y = place - list.adjustedContentInset.top
            list.layoutIfNeeded()
        }
        try await frames(5)
    }

    /// Scrolls by hand before each frame, as a finger or a fling does; `each` runs before some frames.
    private func scroll(
        _ movement: TimelineController.Movement, by step: CGFloat, frames count: Int,
        each: ((Int) -> Void)? = nil
    ) async throws {
        room.controller.scrollViewWillBeginDragging(list)
        if movement == .fling { room.controller.scrollViewDidEndDragging(list, willDecelerate: true) }
        recorder.clear()
        scrolled = []
        var number = 0
        recorder.beforeFrame = { [unowned self] in
            guard number < count else {
                scrolled.append(0)
                return
            }
            each?(number)
            number += 1
            list.contentOffset.y += step
            scrolled.append(step)
        }
        try await waitUntil("the scroll", timeout: max(60, Double(count) / 10)) { number == count }
        recorder.beforeFrame = nil
        if movement == .finger {
            room.controller.scrollViewDidEndDragging(list, willDecelerate: false)
        } else {
            room.controller.scrollViewDidEndDecelerating(list)
        }
        XCTAssertEqual(recorder.frames.count, scrolled.count, accuracy: 1)
    }

    /// The largest movement of the lines from one frame to the next that the scroll does not explain, by the
    /// edge that moved less.
    private func beside(_ ids: Set<String>? = nil) -> CGFloat {
        var worst: CGFloat = 0
        for index in recorder.frames.indices.dropFirst() where index < scrolled.count {
            let (one, two) = (recorder.frames[index - 1], recorder.frames[index])
            for (id, old) in one.lines where ids?.contains(id) ?? true {
                guard let new = two.lines[id] else { continue }
                let top = abs(new.lowerBound - old.lowerBound + scrolled[index])
                let bottom = abs(new.upperBound - old.upperBound + scrolled[index])
                worst = max(worst, min(top, bottom))
            }
        }
        return worst
    }

    /// The largest distance of a line's edge from its first place, in all frames while something changes.
    private func drift(
        _ id: String, _ edge: KeyPath<ClosedRange<CGFloat>, CGFloat> = \.lowerBound, frames count: Int = 20,
        _ change: () async throws -> Void
    ) async throws -> CGFloat {
        let first = try XCTUnwrap(try now().lines[id])[keyPath: edge]
        recorder.clear()
        try await change()
        try await frames(count)
        var worst: CGFloat = 0
        for frame in recorder.frames {
            guard let line = frame.lines[id] else { return .infinity }
            worst = max(worst, abs(line[keyPath: edge] - first))
        }
        XCTAssertGreaterThan(recorder.frames.count, count / 2)
        return worst
    }

    private func check(_ what: String, _ worst: CGFloat, file: StaticString = #filePath, line: UInt = #line) {
        print(String(format: "timeline: %@: %.2f pt", what, worst))
        XCTAssertLessThanOrEqual(worst, most, what, file: file, line: line)
    }

    // Older messages

    func testAPageAboveAtRest() async throws {
        try await open()
        try await goToTheMiddle()
        let id = try anchor()
        check("1 page above at rest", try await drift(id) { room.page() })
        XCTAssertEqual(room.rows.count, 1050)
    }

    func testAPageAboveWhileItMoves() async throws {
        for (movement, step) in [(TimelineController.Movement.finger, -7), (.fling, -60), (.fling, 60)] {
            try await open()
            try await goToTheMiddle()
            try await scroll(movement, by: CGFloat(step), frames: 60) { if $0 % 20 == 10 { self.room.page() } }
            check("2 page above, \(movement) \(step)", beside())
        }
    }

    /// The page comes while the finger has pulled the list past its top, or its end.
    func testAPageAboveAPulledList() async throws {
        for atEnd in [false, true] {
            try await open(100_000..<100_050)
            if !atEnd {
                for _ in 0..<10 {
                    list.contentOffset.y = -list.adjustedContentInset.top
                    list.layoutIfNeeded()
                }
            }
            room.controller.scrollViewWillBeginDragging(list)
            list.contentOffset.y += atEnd ? 80 : -80
            try await frames(3)
            let id = try after(try anchor())
            check("2 page above a list pulled past its \(atEnd ? "end" : "top")", try await drift(id) { room.page() })
            if atEnd {
                check("8 a new line below a pulled list", try await drift(id) { room.append() })
            }
        }
    }

    func testTenPagesOnTheWayUp() async throws {
        for step in [-60, -110] {
            try await open(100_000..<100_050)
            // Into the tenth page, also where a narrow phone makes the lines higher.
            let frames = 100_000 / -step
            var pages = 0
            var seen: [String] = []
            try await scroll(.finger, by: CGFloat(step), frames: frames) { _ in
                if pages < 10, self.list.contentOffset.y < 1200 {
                    pages += 1
                    self.room.page()
                }
                let shown = self.list.indexPathsForVisibleItems.sorted().compactMap {
                    self.room.controller.line($0.item)?.id
                }
                seen += shown.filter { !seen.suffix(80).contains($0) }
            }
            check("3 ten pages, \(step) a frame", beside())
            XCTAssertEqual(pages, 10)
            // Every line came by once, in the order of the way.
            let numbers = seen.compactMap(MadeRow.number)
            XCTAssertEqual(Set(numbers).count, numbers.count, "a line twice")
            let (low, high) = (numbers.min() ?? 0, numbers.max() ?? 0)
            XCTAssertEqual(high - low + 1, numbers.count, "a line is missing")
            print(
                "timeline: 3 lines seen \(numbers.count), rows \(room.rows.count), the offset \(list.contentOffset.y) "
                    + "of \(list.contentSize.height)")
        }
    }

    func testThePageAboveTakesTheHeader() async throws {
        // Rows that are no start of a group by themselves.
        for movement in [TimelineController.Movement.none, .finger] {
            try await open(100_001..<100_101)
            list.contentOffset.y = -list.adjustedContentInset.top
            list.layoutIfNeeded()
            list.contentOffset.y = -list.adjustedContentInset.top
            try await frames(5)
            let id = try anchor()
            XCTAssertEqual(id, room.rows[0].id)
            XCTAssertTrue(room.rows[0].startsGroup)
            let below = try after(id)
            if movement == .none {
                let top = try XCTUnwrap(now().lines[below]).lowerBound
                check("4 header taken at rest, bottom edge", try await drift(id, \.upperBound) { room.page() })
                check("4 the row below, top edge", abs(try XCTUnwrap(now().lines[below]).lowerBound - top))
            } else {
                // It pulls the list past its top, or the line would not be the first that begins in sight.
                try await scroll(.finger, by: -3, frames: 20) { if $0 == 5 { self.room.page() } }
                XCTAssertEqual(room.rows.count, 150)
                check("4 header taken under a finger", beside())
            }
            XCTAssertEqual(room.rows.first { $0.id == id }?.startsGroup, false)
        }
    }

    /// Under another screen, and into a line that fills the list.
    func testAPageAboveElsewhere() async throws {
        try await open()
        try await goToTheMiddle()
        let id = try anchor()
        let place = try XCTUnwrap(now().lines[id]).lowerBound
        let bar = try XCTUnwrap(window.rootViewController as? UINavigationController)
        bar.pushViewController(UIViewController(), animated: false)
        try await waitUntil("another screen") { self.list.window == nil }
        room.page()
        room.change(try after(id, -2)) { $0.lines += 5 }
        bar.popViewController(animated: false)
        try await waitUntil("the way back") { self.list.window != nil }
        try await frames(10)
        check("1 page above under another screen", abs(try XCTUnwrap(now().lines[id]).lowerBound - place))

        room.change(id) { $0.lines = 80 }
        list.contentOffset.y += 400
        try await frames(5)
        let long = try now()
        XCTAssertEqual(long.lines.count, 1)
        check("1 page above a line that fills the list", try await drift(id) { room.page() })
        check("5 that line grows", try await drift(id) { room.change(id) { $0.lines += 10 } })
    }

    /// Another list of the same lines, as when a page is made anew.
    func testAnotherListBeginsWhereTheLastOneStood() async throws {
        try await open()
        try await goToTheMiddle()
        list.contentOffset.y += 10
        try await frames(3)
        let id = try anchor()
        let place = try XCTUnwrap(now().lines[id]).lowerBound
        let bar = try XCTUnwrap(window.rootViewController as? UINavigationController)
        bar.setViewControllers([UIViewController()], animated: false)
        try await waitUntil("the end of the list") { self.list.window == nil }
        let (hold, epoch) = try XCTUnwrap(room.left.last)
        XCTAssertEqual(epoch, room.epoch)

        let next = TimelineController(room.drawing, place: hold)
        next.show(room.view)
        bar.setViewControllers([next], animated: false)
        try await waitUntil("the other list") { TimelineRecorder.frame(of: next) != nil }
        try await frames(10)
        let line = try XCTUnwrap(TimelineRecorder.frame(of: next)?.lines[id], "another place")
        check("the same place in another list", abs(line.lowerBound - place))
    }

    /// Another language draws every line anew, those too that UIKit has made before they were on screen.
    func testAnotherLanguageMovesNothing() async throws {
        try await open()
        try await goToTheMiddle()
        let id = try anchor()
        check("another language", try await drift(id) { room.draw(in: .made(.ru)) })
    }

    /// The top is told of when it is seen, and only then, with the number of the lines that are laid out.
    func testTheTopIsToldOfWhenItIsOnScreen() async throws {
        try await open(100_000..<100_050)
        XCTAssertEqual(room.tops, [], "told while the list opens at its end")
        list.contentOffset.y = -list.adjustedContentInset.top
        try await waitUntil("the top") { !self.room.tops.isEmpty }
        XCTAssertEqual(Set(room.tops), [room.view.number])
        // It stands above the screen after the page.
        room.page()
        let told = room.tops.count
        try await frames(10)
        XCTAssertEqual(room.tops.count, told)
        try await scroll(.fling, by: -30, frames: 5)
        XCTAssertEqual(room.tops.count, told, "told of lines far from the top")

        try await open(100_000..<100_002)
        XCTAssertEqual(Set(room.tops), [room.view.number], "lines that do not fill the list")
        room.append()
        try await frames(3)
        XCTAssertEqual(room.tops.last, room.view.number, "not told again of newer lines")
    }

    /// Of an error with "Retry" the height stays while it loads again.
    func testTheTopLineKeepsItsHeightWhileItLoadsAgain() async throws {
        try await open(100_000..<100_004)
        room.top = .failed(L10n.mobile_error_server_generic)
        room.show()
        try await frames(5)
        let failed = try XCTUnwrap(now().lines[TimelineLines.top])
        let first = room.rows[0].id
        room.top = .loading
        check("Retry", try await drift(first) { room.show() })
        let loading = try XCTUnwrap(now().lines[TimelineLines.top])
        check("Retry, the line", abs(loading.upperBound - loading.lowerBound - failed.upperBound + failed.lowerBound))
    }

    func testAnotherEpochOpensAtTheEnd() async throws {
        try await open()
        try await goToTheMiddle()
        room.epoch += 1
        room.change { $0.removeFirst(20) }
        try await frames(5)
        check("another epoch", abs(try end()))
    }

    /// Text wraps at the width of the list, and nothing of it is cut.
    func testLinesAreAsHighAsTheirText() async throws {
        // The walks count on every size, see the README's ceilings.
        let sizes: [UIContentSizeCategory] = [
            .extraSmall, .small, .medium, .large, .extraLarge, .extraExtraLarge, .extraExtraExtraLarge,
            .accessibilityMedium, .accessibilityLarge, .accessibilityExtraLarge, .accessibilityExtraExtraLarge,
            .accessibilityExtraExtraExtraLarge,
        ]
        for (size, isRich) in [(.large, false)] + sizes.map({ ($0, true) }) {
            try await open { $0.isRich = isRich }
            window.traitOverrides.preferredContentSizeCategory = size
            try await frames(70)
            var worst: CGFloat = 0
            var (measured, thai) = (0, 0)
            for _ in 0..<8 {
                for (id, place) in try now().lines {
                    guard let row = room.rows.first(where: { $0.id == id }) else { continue }
                    let host = UIHostingController(
                        rootView: TimelineLineView(
                            line: row.line, item: .message(room.value(row)), drawing: room.drawing
                        )
                        // Out of a window it takes no trait.
                        .environment(\.dynamicTypeSize, DynamicTypeSize(size) ?? .large))
                    // The window's own edges are no part of a row.
                    host.safeAreaRegions = []
                    let height = host.sizeThatFits(in: CGSize(width: list.bounds.width, height: 1_000_000)).height
                    XCTAssertGreaterThan(height, 15)
                    worst = max(worst, abs(place.upperBound - place.lowerBound - height))
                    measured += 1
                    if isRich, row.number % 4 == 0 { thai += 1 }
                }
                list.contentOffset.y -= 500
                try await frames(5)
            }
            XCTAssertGreaterThan(measured, 8)
            if isRich { XCTAssertGreaterThan(thai, 1) }
            check("heights at \(size.rawValue), rich \(isRich)", worst)
        }
    }

    // What changes on screen

    func testALineGetsAnotherHeight() async throws {
        try await open()
        try await goToTheMiddle()
        // A line is cut by the upper edge.
        list.contentOffset.y += 10
        try await frames(3)
        let id = try anchor()
        let (above, far, below) = (try after(id, -1), try after(id, -20), try after(id, 1))
        for (what, other) in [("the line above", above), ("one far above", far), ("the line below", below)] {
            check("5 \(what) grows", try await drift(id) { room.change(other) { $0.lines += 6 } })
            check("5 \(what) shrinks", try await drift(id) { room.change(other) { $0.lines -= 6 } })
        }
        check("5 the anchor opens", try await drift(id) { room.toggle(id) })
        check("5 the anchor closes", try await drift(id) { room.toggle(id) })
        XCTAssertLessThan(try XCTUnwrap(now().lines[above]).lowerBound, try now().free.lowerBound)
        check("5 a tapped line that is cut above opens", try await drift(above) { room.toggle(above) })
        room.toggle(above)
        try await frames(5)
        // At the end the newest line grows upwards, but not under a tap.
        list.contentOffset.y = 1_000_000
        room.controller.scrollViewDidEndDecelerating(list)
        for _ in 0..<10 {
            list.contentOffset.y = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
            list.layoutIfNeeded()
        }
        try await frames(5)
        let newest = try XCTUnwrap(room.rows.last).id
        check(
            "5 the newest line grows at the end",
            try await drift(newest, \.upperBound) { room.change(newest) { $0.lines += 5 } })
        check("5 the newest line opens under a tap", try await drift(newest) { room.toggle(newest) })
    }

    func testTheAnchorGoes() async throws {
        try await open()
        try await goToTheMiddle()
        let id = try anchor()
        let next = try after(id)
        check("6 the anchor goes", try await drift(next) { room.change { $0.removeAll { $0.id == id } } })
        // The line above has come into sight.
        let one = try anchor()
        let (two, three) = (try after(one), try after(one, 2))
        check(
            "6 the anchor and the line below go",
            try await drift(three) { room.change { $0.removeAll { $0.id == one || $0.id == two } } })
        let third = try anchor()
        let fourth = try after(third)
        check(
            "6 the line above and the anchor go",
            try await drift(fourth) {
                room.change { rows in
                    let index = rows.firstIndex { $0.id == third }!
                    rows.removeSubrange(index - 1...index)
                }
            })
        // All that is on screen.
        let shown = Set(try now().lines.keys)
        room.change { $0.removeAll { shown.contains($0.id) } }
        try await frames(10)
        let frame = try now()
        let first = try XCTUnwrap(shown.compactMap(MadeRow.number).min())
        XCTAssertTrue(frame.lines.keys.compactMap(MadeRow.number).contains { abs($0 - first) < 40 }, "another place")
    }

    // The size of the list

    private func turn(_ to: UIInterfaceOrientationMask) async throws {
        let scene = try XCTUnwrap(window.windowScene)
        scene.ask(toTurn: to)
        try await waitUntil("the phone is turned") {
            scene.interfaceOrientation.isLandscape == (to != .portrait)
                && self.room.controller.transitionCoordinator == nil
                && (self.list.bounds.width > self.list.bounds.height) == (to != .portrait)
        }
        try await frames(70)
    }

    private func isOnScreen(_ id: String) throws -> Bool {
        let frame = try now()
        guard let line = frame.lines[id] else { return false }
        return line.upperBound >= frame.free.lowerBound + 10 && line.lowerBound <= frame.free.upperBound - 10
    }

    func testAnotherSizeKeepsTheAnchor() async throws {
        for atEnd in [false, true] {
            try await open()
            if !atEnd { try await goToTheMiddle() }
            let id = atEnd ? try XCTUnwrap(room.rows.last).id : try anchor()
            let steps: [(String, () async throws -> Void)] = [
                ("landscape", { try await self.turn(.landscapeRight) }),
                ("portrait", { try await self.turn(.portrait) }),
                (
                    "the largest text",
                    { self.window.traitOverrides.preferredContentSizeCategory = .accessibilityExtraExtraExtraLarge }
                ),
                ("large text", { self.window.traitOverrides.preferredContentSizeCategory = .large }),
            ]
            for (what, step) in steps {
                recorder.clear()
                try await step()
                try await frames(70)
                let away = recorder.frames.filter { $0.lines[id] == nil }.count
                let place = try now().lines[id].map { "\($0)" } ?? "gone"
                print("timeline: 7 \(what), at the end \(atEnd): away in \(away) of \(recorder.frames.count), \(place)")
                XCTAssertTrue(try isOnScreen(id), "7 \(what), at the end \(atEnd): the anchor is not on screen")
                if atEnd { check("7 \(what), the end", abs(try end())) }
                let edges = list.safeAreaInsets
                XCTAssertTrue(
                    list.visibleCells.allSatisfy {
                        $0.frame.minX >= edges.left && $0.frame.maxX <= list.bounds.width - edges.right
                    }, "7 \(what): under the camera")
            }
        }
    }

    /// The line that lies over the upper edge, or begins there, and its place.
    private func reading() throws -> (id: String, top: CGFloat) {
        let frame = try now()
        let line = try XCTUnwrap(
            frame.lines.filter { $0.value.upperBound > frame.free.lowerBound + 1 }.min {
                $0.value.lowerBound < $1.value.lowerBound
            })
        return (line.key, line.value.lowerBound - frame.free.lowerBound)
    }

    /// Another text size and back: what lay over the upper edge does so again. On the way the lines can be higher than
    /// the list.
    func testAnotherSizeAndBack() async throws {
        let sizes: [(at: UIContentSizeCategory, between: UIContentSizeCategory)] = [
            (.accessibilityExtraExtraExtraLarge, .extraSmall), (.large, .accessibilityExtraExtraExtraLarge),
        ]
        for (at, between) in sizes {
            try await open()
            window.traitOverrides.preferredContentSizeCategory = at
            room.controller.additionalSafeAreaInsets.bottom = 300
            try await frames(70)
            for round in [1, 4, 7, 10] {
                try await goToTheMiddle()
                list.contentOffset.y += CGFloat(round) * 83
                try await frames(5)
                let old = try reading()
                for size in [between, at] {
                    window.traitOverrides.preferredContentSizeCategory = size
                    try await frames(70)
                }
                let new = try reading()
                print("timeline: 7 there and back, \(at.rawValue), \(round): \(old) to \(new)")
                XCTAssertEqual(new.id, old.id, "\(at.rawValue), \(round)")
                XCTAssertEqual(new.top, old.top, accuracy: 3, "\(at.rawValue), \(round)")
            }
        }
    }

    /// The same when a day lies over the edge, and with another width.
    func testAnotherSizeAndBackWithADayAtTheEdge() async throws {
        func size(_ size: UIContentSizeCategory) -> () async throws -> Void {
            { self.window.traitOverrides.preferredContentSizeCategory = size }
        }
        let ways: [(what: String, there: () async throws -> Void, back: () async throws -> Void)] = [
            ("the largest text", size(.accessibilityExtraExtraExtraLarge), size(.large)),
            ("the smallest", size(.extraSmall), size(.large)),
            ("turned", { try await self.turn(.landscapeRight) }, { try await self.turn(.portrait) }),
        ]
        try await open()
        room.hasDays = true
        window.traitOverrides.preferredContentSizeCategory = .large
        try await frames(70)
        let middle = room.rows[room.rows.count / 2].number / 5 * 5
        for (number, over) in [("d:\(middle)", true), ("d:\(middle + 10)", true), ("m:\(middle + 3)", false)] {
            for way in ways {
                let item = try XCTUnwrap(
                    (0..<list.numberOfItems(inSection: 0)).first { room.controller.line($0)?.id == number })
                // The lines that come on screen by this get their height only then.
                for _ in 1...6 {
                    let place = IndexPath(item: item, section: 0)
                    let line = try XCTUnwrap(list.layoutAttributesForItem(at: place)).frame
                    list.contentOffset.y = (over ? line.midY : line.minY) - list.adjustedContentInset.top
                    list.layoutIfNeeded()
                }
                try await frames(5)
                let old = try reading()
                XCTAssertEqual(old.id, number)
                for step in [way.there, way.back] {
                    try await step()
                    try await frames(70)
                }
                let new = try reading()
                print("timeline: 7 there and back, \(way.what), \(number): \(old) to \(new)")
                XCTAssertEqual(new.id, old.id, "\(way.what), \(number)")
                XCTAssertEqual(new.top, old.top, accuracy: 3, "\(way.what), \(number)")
            }
        }
    }

    func testBarsMoveNothing() async throws {
        for atEnd in [false, true] {
            try await open()
            if !atEnd { try await goToTheMiddle() }
            let ids = try now().lines.keys.sorted()
            let id = try atEnd ? XCTUnwrap(room.rows.last).id : ids[ids.count / 2]
            for (what, top, bottom) in [
                ("the strip comes", 40, 0), ("the bar too", 100, 0), ("both go", 0, 0),
            ] as [(String, CGFloat, CGFloat)] {
                check(
                    "7 \(what), at the end \(atEnd)",
                    try await drift(id) { room.controller.cover(top: top, bottom: bottom) })
            }
            for (what, bottom) in [("a message comes below", 80), ("it goes", 0)] as [(String, CGFloat)] {
                let worst = try await drift(id) { room.controller.cover(top: 0, bottom: bottom) }
                if atEnd { check("7 \(what), the end", abs(try end())) } else { check("7 \(what)", worst) }
            }
            for (what, bottom) in [("the safe area grows below", 80), ("and shrinks", 0)] as [(String, CGFloat)] {
                let worst = try await drift(id) { room.controller.additionalSafeAreaInsets.bottom = bottom }
                if atEnd { check("7 \(what), the end", abs(try end())) } else { check("7 \(what)", worst) }
            }
        }
    }

    // New messages

    func testANewMessage() async throws {
        try await open()
        for _ in 0..<5 {
            room.append()
            try await frames(5)
            check("8 a new line at the end", abs(try end()))
        }
        list.contentOffset.y -= 200
        try await frames(5)
        let id = try anchor()
        check("8 a new line, scrolled up", try await drift(id) { room.append() })
        try await goToTheMiddle()
        let middle = try anchor()
        check("8 a new line, in the middle", try await drift(middle) { room.append() })
    }

    func testFewLinesStandAtTheEnd() async throws {
        try await open(100_000..<100_005) {
            $0.lines = 1
            $0.hasFile = false
        }
        check("9 five lines", abs(try end()))
        let first = room.rows[0].id
        for (what, top) in [("the strip", 40), ("the bar", 100), ("neither", 0)] as [(String, CGFloat)] {
            check("9 \(what)", try await drift(first) { room.controller.cover(top: top, bottom: 0) })
            let frame = try now()
            XCTAssertGreaterThanOrEqual(try XCTUnwrap(frame.lines[first]).lowerBound, frame.free.lowerBound - 1)
        }
        room.append()
        try await frames(5)
        check("9 a sixth line", abs(try end()))
        for _ in 0..<40 { room.append() }
        try await frames(5)
        check("9 more than fit", abs(try end()))
        room.controller.cover(top: 0, bottom: 80)
        try await frames(5)
        check("9 a message below", abs(try end()))
    }

    // What it costs

    /// A page above costs nothing of what is on screen, however many lines there are.
    func testAPageAboveDrawsNoLineOnScreen() async throws {
        room = nil
        try await open(100_000..<103_000)
        for _ in 0..<5 {
            try await goToTheMiddle()
            let before = room.controller.cellsDrawn
            room.page()
            list.layoutIfNeeded()
            try await frames(10)
            XCTAssertEqual(room.controller.cellsDrawn, before)
        }
    }
}
