import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A room of made messages with the field under it, on a window of its own, watched in every frame.
@MainActor
class WritingTestCase: XCTestCase {
    var window: UIWindow!
    var room: MadeRoom!
    var page: WritingController!
    var recorder: WritingRecorder!

    override func tearDown() async throws {
        page?.field.resignFirstResponder()
        // It waits for frames.
        if window?.windowScene?.interfaceOrientation.isLandscape == true { try await turn(.portrait) }
        recorder?.stop()
        window?.leave()
        window = nil
        room = nil
        page = nil
        recorder = nil
    }

    var list: UICollectionView { room.controller.view as! UICollectionView }
    var field: MessageField { page.field }

    func open(
        _ numbers: Range<Int> = 100_000..<101_000, size: UIContentSizeCategory = .large,
        change: ((inout MadeRow) -> Void)? = nil
    ) async throws {
        recorder?.stop()
        window?.leave()
        room = MadeRoom(numbers, change: change)
        page = WritingController(room.controller)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.traitOverrides.preferredContentSizeCategory = size
        window.rootViewController = UINavigationController(rootViewController: page)
        window.makeKeyAndVisible()
        recorder = WritingRecorder(page)
        recorder.start()
        try await waitUntil("the first lines") { !self.recorder.frames.isEmpty }
        try await rest()
    }

    func frames(_ count: Int) async throws {
        let end = recorder.ticks + count
        try await waitUntil("\(count) frames") { self.recorder.ticks >= end }
    }

    func now() throws -> WritingRecorder.Frame { try XCTUnwrap(WritingRecorder.frame(of: page)) }

    /// Until nothing moves for ten frames.
    func rest() async throws {
        var (still, last) = (0, -1)
        try await waitUntil("rest") {
            guard self.recorder.ticks != last else { return false }
            last = self.recorder.ticks
            still = self.page.isUnderWay ? 0 : still + 1
            return still >= 10
        }
    }

    var isKeyboardUp: Bool {
        page.view.keyboardLayoutGuide.layoutFrame.height > page.view.safeAreaInsets.bottom + 100
    }

    func openKeyboard() async throws {
        XCTAssertTrue(field.becomeFirstResponder())
        try await waitUntil("the keyboard") { self.isKeyboardUp }
        try await rest()
    }

    func closeKeyboard() async throws {
        field.resignFirstResponder()
        try await waitUntil("no keyboard") { !self.isKeyboardUp }
        try await rest()
    }

    /// Into the middle, over lines that were never built.
    func goToTheMiddle() async throws {
        let item = list.numberOfItems(inSection: 0) / 2
        for _ in 1...6 {
            let place = try XCTUnwrap(list.layoutAttributesForItem(at: IndexPath(item: item, section: 0))).frame.minY
            list.contentOffset.y = place - list.adjustedContentInset.top
            list.layoutIfNeeded()
        }
        try await frames(5)
    }

    /// The first message that begins in the free area.
    func anchor() throws -> String {
        let frame = try now()
        return try XCTUnwrap(
            frame.list.lines.filter { $0.key.hasPrefix("m:") && $0.value.lowerBound >= frame.top }.min {
                $0.value.lowerBound < $1.value.lowerBound
            }?.key)
    }

    func turn(_ to: UIInterfaceOrientationMask, rests: Bool = true) async throws {
        let scene = try XCTUnwrap(window.windowScene)
        scene.requestGeometryUpdate(.iOS(interfaceOrientations: to)) { _ in XCTFail("the phone was not turned") }
        try await waitUntil("the phone is turned") {
            scene.interfaceOrientation.isLandscape == (to != .portrait)
                && self.page.transitionCoordinator == nil
                && (self.page.view.bounds.width > self.page.view.bounds.height) == (to != .portrait)
        }
        if rests { try await rest() }
    }

    // What every frame has to show

    /// The most that a line may be from its place, in points.
    let most: CGFloat = 1

    /// What is on screen of the newest message, in the frame that is noted.
    func newest(_ frame: WritingRecorder.Frame) -> ClosedRange<CGFloat>? {
        frame.list.lines.max { MadeRow.number($0.key) ?? 0 < MadeRow.number($1.key) ?? 0 }?.value
    }

    /// In every frame that was noted the newest message ends where the composer begins, and no line is missing.
    /// `isSentThere`: the list was sent there on the way. Then it goes by a copy made later than the composer's own
    /// movement, and where that one's first frame came late the two are some milliseconds apart: less than a frame.
    func checkEnd(_ what: String, moves: Bool = true, isSentThere: Bool = false, line: UInt = #line) throws {
        try check(what, moves, line, late: isSentThere ? steps() : nil) { frame in
            newest(frame).map { $0.upperBound - frame.composer.lowerBound }
        }
        let id = try XCTUnwrap(room.rows.last).id
        XCTAssertNotNil(try now().list.lines[id], "\(what): not the newest line", line: line)
    }

    func checkAnchor(
        _ what: String, _ id: String, at place: CGFloat, moves: Bool = true, line: UInt = #line
    ) throws {
        try check(what, moves, line) { frame in frame.list.lines[id].map { $0.lowerBound - place } }
    }

    /// How far the composer goes in a frame's time, for each frame: the longest way from the one before to the second
    /// one after. The next one can be noted right after a frame that took long, and shows nearly the same place.
    private func steps() -> [CGFloat] {
        let places = recorder.frames.map(\.composer.lowerBound)
        let ways = zip(places, places.dropFirst()).map { abs($0 - $1) }
        return places.indices.map { ways[max(0, $0 - 1)..<max($0, min($0 + 2, ways.count))].max() ?? 0 }
    }

    /// `away`: how far the line is from its place; nil: it is not on screen. `late`: how far it may be in each frame.
    func check(
        _ what: String, _ moves: Bool, _ line: UInt, late: [CGFloat]? = nil,
        away: (WritingRecorder.Frame) -> CGFloat?
    ) throws {
        let ways = recorder.frames.map(away)
        let gone = ways.filter { $0 == nil }.count
        let worst = ways.compactMap { $0 }.map(abs).max() ?? 0
        let hole = recorder.frames.map(\.hole).max() ?? 0
        let places = Set(recorder.frames.map { $0.composer.lowerBound.rounded() }).count
        print(
            String(
                format: "writing: %@: away %.2f pt, empty %.2f pt, gone in %d of %d frames, composer in %d places",
                what, worst, hole, gone, recorder.frames.count, places))
        XCTAssertEqual(gone, 0, "\(what): the line is not on screen", line: line)
        if let late {
            for (index, frame) in recorder.frames.enumerated() {
                let allowed = max(most, late[index])
                XCTAssertLessThanOrEqual(abs(ways[index] ?? 0), allowed, "\(what), frame \(index)", line: line)
                XCTAssertLessThanOrEqual(frame.hole, allowed, "\(what), frame \(index): an empty place", line: line)
            }
        } else {
            XCTAssertLessThanOrEqual(worst, most, what, line: line)
            XCTAssertLessThanOrEqual(hole, most, "\(what): an empty place", line: line)
        }
        if moves { XCTAssertGreaterThan(places, 5, "\(what): nothing was seen to move", line: line) }
    }

    func place(_ id: String) throws -> CGFloat { try XCTUnwrap(now().list.lines[id]).lowerBound }

    /// In the middle of the movement that begins now, by the composer's place.
    func midway(_ change: @escaping () -> Void) {
        let begin = page.composer.frame.minY
        var isDone = false
        recorder.beforeFrame = { [unowned self] in
            guard !isDone, let shown = page.composer.layer.presentation(), page.isUnderWay,
                abs(shown.frame.minY - begin) > 60
            else { return }
            isDone = true
            change()
        }
    }
}
