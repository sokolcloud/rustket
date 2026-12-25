import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The way of the list to a message that a link or a quote names, and the light on its line. No failure names a
/// message.
final class RoomWayTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private var reading: ReadingModel { get throws { try XCTUnwrap(stage.model).reading } }

    /// Every third line has a header, and the one that is gone to has grey words too.
    private func timeline(_ count: Int = 200, edited: String? = nil, version: UInt64 = 1) -> TimelineSnapshot {
        var rows = rows(0..<count)
        if let edited, let index = rows.firstIndex(where: { $0.id == edited }) {
            rows[index] = Records.message(
                edited, at: rows[index].tsMs, revision: version, body: R.plain("other words"), follows: false)
        }
        return unread(rows, version: version)
    }

    private func cell(_ id: String) -> UICollectionViewCell? {
        (0..<list.numberOfItems(inSection: 0)).first { controller.line($0)?.id == id }
            .flatMap { list.cellForItem(at: IndexPath(item: $0, section: 0)) }
    }

    private struct Colour: Equatable {
        let red, green, blue: Int
        func isNear(_ other: Colour) -> Bool {
            abs(red - other.red) <= 3 && abs(green - other.green) <= 3 && abs(blue - other.blue) <= 3
        }
    }

    /// Of the ground at the left and right edge of each message on screen, in the picture of the window.
    private func grounds() throws -> [String: [Colour]] {
        let picture = stage.picture()
        let image = try XCTUnwrap(picture.cgImage)
        let frame = try stage.now()
        return try frame.lines.filter { id, line in
            id.hasPrefix("m:") && line.lowerBound > frame.free.lowerBound && line.upperBound < frame.free.upperBound
        }.mapValues { line in
            try [3, stage.window.bounds.width - 6].map { x in
                let pixel = try Pixel(
                    image, x: Int(x * picture.scale), y: Int((line.lowerBound + line.upperBound) / 2 * picture.scale))
                return Colour(red: Int(pixel.red), green: Int(pixel.green), blue: Int(pixel.blue))
            }
        }
    }

    private static func lit(_ style: UIUserInterfaceStyle) throws -> Colour {
        let ground = Contrast.mix(
            UIColor(resource: .accent), TimelineCell.strength, over: .systemBackground,
            UITraitCollection(userInterfaceStyle: style))
        let parts = try XCTUnwrap(ground.cgColor.components).map { Int(($0 * 255).rounded()) }
        return Colour(red: parts[0], green: parts[1], blue: parts[2])
    }

    /// The lines whose ground is the lit one, from edge to edge.
    private func litLines(_ style: UIUserInterfaceStyle = .light) throws -> Set<String> {
        let (grounds, lit) = (try grounds(), try Self.lit(style))
        XCTAssertGreaterThan(grounds.count, 3, "no lines to compare")
        return Set(grounds.filter { $0.value.allSatisfy { $0.isNear(lit) } }.keys)
    }

    private func goTo(_ id: String, line: UInt = #line) async throws {
        try reading.show(id)
        try await waitUntil("the light", line: line) { (try? self.reading.lit) == "m:\(id)" }
        try await rest()
    }

    // The way

    func testNothingBetweenIsToldAndTheLineHasTheFocus() async throws {
        try await open(timeline(500))
        var heard: [UIView] = []
        Say.heard = { heard.append($0) }
        let before = toldEver
        XCTAssertFalse(before.contains("100"), "it stands there already")
        stage.recorder?.clear()
        try await goTo("100")
        try await expectTold("a message far above")
        XCTAssertTrue(toldEver.subtracting(before).subtracting(try seen()).isEmpty, "told on its way")
        let drawn = try XCTUnwrap(stage.recorder).frames.reduce(into: Set<String>()) { $0.formUnion($1.lines.keys) }
        XCTAssertFalse(drawn.contains("m:300"), "it came by")
        XCTAssertEqual(heard.count, 1)
        XCTAssertTrue(heard.first === cell("m:100"), "the focus is elsewhere")
    }

    func testAMessageOnScreenIsGoneToWithoutAMovement() async throws {
        try await open(timeline())
        let frame = try stage.now()
        let whole = frame.lines.filter {
            $0.key.hasPrefix("m:") && $0.value.lowerBound >= frame.free.lowerBound
                && $0.value.upperBound <= frame.free.upperBound
        }
        let ids = whole.sorted { $0.value.lowerBound < $1.value.lowerBound }.map { String($0.key.dropFirst(2)) }
        XCTAssertGreaterThan(ids.count, 2)
        for id in [try XCTUnwrap(ids.first), try XCTUnwrap(ids.last), ids[ids.count / 2]] {
            var heard: [UIView] = []
            Say.heard = { heard.append($0) }
            stage.recorder?.clear()
            try await goTo(id)
            let offsets = Set(try XCTUnwrap(stage.recorder).frames.map(\.offset))
            XCTAssertEqual(offsets, [frame.offset], "the list has moved")
            XCTAssertTrue(heard.count == 1 && heard.first === cell("m:\(id)"), "the focus is elsewhere")
        }
        // The one above them is cut: it is brought.
        let cut = String(try XCTUnwrap(Int(ids[0])) - 1)
        try await goTo(cut)
        let line = try XCTUnwrap(stage.now().lines["m:\(cut)"])
        XCTAssertGreaterThanOrEqual(line.lowerBound, frame.free.lowerBound - 1)
    }

    func testAFingerThatRestsIsWaitedFor() async throws {
        try await open(timeline())
        let place = list.contentOffset.y
        let hidden = room.count("hidden")
        controller.witness.finger = { 400 }
        try reading.show("100")
        try await waitUntil("the target") { (try? self.reading.target) ?? nil != nil }
        // Longer than the list is watched while nothing changes.
        try await Task.sleep(for: .milliseconds(1500))
        XCTAssertEqual(list.contentOffset.y, place, accuracy: 0.5, "taken from under the finger")
        XCTAssertNotNil(try reading.target, "its end is told, and it has not begun")
        XCTAssertNil(try reading.lit)
        XCTAssertFalse(toldEver.contains("100"))
        controller.witness.finger = { nil }
        try await waitUntil("the message") { (try? self.reading.lit) == "m:100" }
        try await expectTold("once the finger is lifted")
        XCTAssertTrue(told.contains("100"))
        XCTAssertNotEqual(list.contentOffset.y, place)
        XCTAssertLessThanOrEqual(room.count("hidden"), hidden + 1)
    }

    func testAFingerThatDragsEndsTheWay() async throws {
        try await open(timeline())
        controller.witness.finger = { 400 }
        try reading.show("100")
        try await waitUntil("the target") { (try? self.reading.target) ?? nil != nil }
        controller.scrollViewWillBeginDragging(list)
        try await scroll(by: -4, finger: 4, frames: 20)
        letGo()
        try await waitUntil("its end") { (try? self.reading.target) ?? nil == nil }
        try await expectTold(before: toldEver, "where the finger let go")
        XCTAssertFalse(toldEver.contains("100"))
        XCTAssertNil(try reading.lit)
        // The next one is not kept.
        try await goTo("50")
        XCTAssertTrue(told.contains("50"))
    }

    // The light

    func testTheLitLineByItsColour() async throws {
        for style in [UIUserInterfaceStyle.light, .dark] {
            stage = try await RoomStage(style: style)
            room = try await stage.open(timeline())
            try await rest()
            XCTAssertEqual(try litLines(style), [])
            // On screen already: nothing moves, so each line can be compared.
            let middle = try XCTUnwrap(Int(try grounds().keys.sorted().first?.dropFirst(2) ?? "")) + 1
            let before = try stage.now().lines
            try await goTo("\(middle)")
            XCTAssertEqual(try litLines(style), ["m:\(middle)"])
            XCTAssertEqual(try stage.now().lines, before, "a line has moved")
            try await waitUntil("the end of the light", timeout: 6) { (try? self.reading.lit) ?? nil == nil }
            try await Task.sleep(for: .milliseconds(700))
            XCTAssertEqual(try litLines(style), [])
            XCTAssertEqual(try stage.now().lines, before, "a line has moved")
            try await stage.close()
            stage = nil
        }
    }

    /// An edit makes the row anew.
    func testAnEditLeavesTheLight() async throws {
        // Its time does not pass: a slow machine needs longer to look.
        try await open(timeline(), clock: ManualClock().model)
        try await goTo("100")
        XCTAssertEqual(try litLines(), ["m:100"])
        try await stage.publish(timeline(edited: "100", version: 2), in: room)
        try await waitUntil("the edit") {
            Ear.element("row.100", in: self.stage.window)?.label.contains("other words") ?? false
        }
        XCTAssertEqual(try reading.lit, "m:100")
        XCTAssertEqual(try litLines(), ["m:100"])
    }

    /// Cells go from line to line.
    func testNoOtherLineIsLitByTheSameCell() async throws {
        try await open(timeline(), clock: ManualClock().model)
        try await goTo("100")
        let cell = try XCTUnwrap(cell("m:100"))
        var others = 0
        beginFling()
        try await scroll(by: 60, frames: 60) {
            guard let path = self.list.indexPath(for: cell), let line = self.controller.line(path.item) else { return }
            if line.id != "m:100" {
                others += 1
                XCTAssertEqual(cell.backgroundView?.alpha, 0, "another line in the cell is lit")
            }
        }
        controller.scrollViewDidEndDecelerating(list)
        XCTAssertGreaterThan(others, 0, "the cell was not used again")
        XCTAssertEqual(try reading.lit, "m:100")
        XCTAssertEqual(try litLines(), [])
        list.contentOffset.y -= 3600
        try await stage.frames(5)
        XCTAssertEqual(try litLines(), ["m:100"], "back again")
    }

    /// The light ends, or comes, while the line is off the screen.
    func testTheLightOfALineThatIsNotOnScreen() async throws {
        func litCells() -> [String] {
            list.visibleCells.filter { ($0.backgroundView?.alpha ?? 0) > 0.01 }.compactMap { cell in
                list.indexPath(for: cell).flatMap { controller.line($0.item)?.id }
            }
        }
        func fling(_ distance: CGFloat) async throws {
            beginFling()
            try await scroll(by: distance / 20, frames: 20)
            controller.scrollViewDidEndDecelerating(list)
        }
        for distance in [300, 1500, -300, -1500] as [CGFloat] {
            try await open(timeline())
            try await goTo("100")
            try await fling(distance)
            try await waitUntil("the end of the light", timeout: 8) { (try? self.reading.lit) ?? nil == nil }
            try await Task.sleep(for: .milliseconds(600))
            try await fling(-distance)
            try await rest()
            XCTAssertNotNil(try stage.now().lines["m:100"], "\(distance): it is not back")
            XCTAssertEqual(litCells(), [], "\(distance): lit for ever")
            try await fling(distance)
            controller.lit = "m:100"
            try await fling(-distance)
            try await stage.frames(10)
            XCTAssertEqual(litCells(), ["m:100"], "\(distance): dark")
            try await stage.close()
            stage = nil
        }
    }

    /// The message comes with an older page.
    func testAWayInARoomWhoseFirstPageFailed() async throws {
        stage = try await RoomStage()
        let error = ErrorInfo(kind: .notConnected, reason: nil)
        room = try await stage.open(Records.timeline([], more: true, loaded: false, error: error))
        let all = timeline(60, version: 2)
        room.onReveal { [weak room] _ in
            try room?.publish(all)
            return .shown
        }
        try reading.show("10")
        try await waitUntil("the light") { (try? self.reading.lit) == "m:10" }
        XCTAssertFalse(stage.app.isOnTheWay)
    }

    func testTheLightGoesAtOnceOnlyWithLessMotion() async {
        let cell = TimelineCell(frame: CGRect(x: 0, y: 0, width: 100, height: 40))
        stageWindow(cell) { ground in
            cell.light(true)
            XCTAssertEqual(ground.alpha, 1)
            XCTAssertNil(ground.layer.animationKeys())
            cell.light(false, fades: false)
            XCTAssertNil(ground.layer.animationKeys())
            cell.light(true)
            cell.light(false, fades: true)
            XCTAssertNotNil(ground.layer.animationKeys())
            // Drawn anew for the same line it goes on.
            cell.light(false)
            XCTAssertNotNil(ground.layer.animationKeys())
            cell.prepareForReuse()
            XCTAssertNil(ground.layer.animationKeys())
            XCTAssertEqual(ground.alpha, 0)
        }
    }

    private func stageWindow(_ cell: UICollectionViewCell, _ look: (UIView) -> Void) {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        guard let scene, let ground = cell.backgroundView else { return XCTFail("nothing to look at") }
        let window = UIWindow(windowScene: scene)
        window.addSubview(cell)
        window.isHidden = false
        CATransaction.flush()
        look(ground)
        window.isHidden = true
    }

    /// Also grey ones, and an error's.
    func testWordsCanBeReadOnTheLitGround() async {
        for style in [UIUserInterfaceStyle.light, .dark] {
            for contrast in [UIAccessibilityContrast.normal, .high] {
                let traits = UITraitCollection {
                    $0.userInterfaceStyle = style
                    $0.accessibilityContrast = contrast
                }
                let ground = Contrast.mix(
                    UIColor(resource: .accent), TimelineCell.strength, over: .systemBackground, traits)
                let words: [(String, UIColor)] = [
                    ("words", .label), ("grey", UIColor(resource: .secondaryText)),
                    ("link", UIColor(resource: .accent)), ("error", UIColor(resource: .errorText)),
                ]
                for (what, color) in words {
                    XCTAssertGreaterThanOrEqual(
                        Contrast.of(color.resolvedColor(with: traits), ground), 4.5, "\(what), style \(style.rawValue)")
                }
            }
        }
    }
}
