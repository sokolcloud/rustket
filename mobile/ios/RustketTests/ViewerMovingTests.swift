import ImageIO
import RustketCore
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures that move: the player by itself, and in the viewer.
@MainActor
final class ViewerMovingTests: ViewerTestCase {
    /// Each frame has a red of its own, by which it is known again.
    private static func gif(_ frames: Int, seconds: Double = 0.03, runs: Int = 0) -> Data {
        let data = NSMutableData()
        guard
            let file = CGImageDestinationCreateWithData(data, UTType.gif.identifier as CFString, frames, nil)
        else { return Data() }
        if runs != 1 {
            CGImageDestinationSetProperties(
                file, [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFLoopCount: runs]] as CFDictionary)
        }
        for number in 0..<frames {
            let color = UIColor(red: CGFloat(number * 40 + 20) / 255, green: 0, blue: 0, alpha: 1)
            guard let image = PictureStage.image(480, 300, color).cgImage else { continue }
            CGImageDestinationAddImage(
                file, image,
                [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFUnclampedDelayTime: seconds]] as CFDictionary)
        }
        CGImageDestinationFinalize(file)
        return data as Data
    }

    private static func number(_ image: UIImage?) -> Int? {
        guard let cg = image?.cgImage, let data = cg.dataProvider?.data as Data? else { return nil }
        let first = cg.bitmapInfo.contains(.byteOrder32Little) ? 2 : 0
        return Int((Double(data[first]) - 20) / 40 + 0.5)
    }

    private func player(_ data: Data) throws -> MovingPlayer {
        let path = files.folder.appendingPathComponent("moving")
        try FileManager.default.createDirectory(at: files.folder, withIntermediateDirectories: true)
        try data.write(to: path)
        return MovingPlayer(path.path, try XCTUnwrap(MovingPicture(data)))
    }

    // The player

    func testItPlaysInOrderAndGoesOnWhereItStood() async throws {
        let player = try player(Self.gif(5, seconds: 0.06))
        var seen: [Int?] = []
        var times: [CFTimeInterval] = []
        player.show = {
            seen.append(Self.number($0))
            times.append(CACurrentMediaTime())
        }
        XCTAssertFalse(player.isPlaying)
        player.play()
        try await waitUntil("twelve") { seen.count >= 12 }
        player.stop()
        let count = seen.count
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(seen.count, count, "it goes on after the stop")
        player.play()
        try await waitUntil("more") { seen.count >= count + 5 }
        player.stop()
        XCTAssertEqual(seen, (0..<seen.count).map { $0 % 5 })
        XCTAssertLessThanOrEqual(player.mostReady, MovingPlayer.ahead)
        XCTAssertGreaterThan(player.mostReady, 0)
        // Not faster than the file says: 0.6 s, of which the player may catch up 0.05 and a slow machine may tell the
        // first frame late. One frame at each refresh of the screen would take 0.17.
        XCTAssertGreaterThan(times[10] - times[0], 0.4)
    }

    func testItRunsAsOftenAsItsFileSays() async throws {
        let data = Self.gif(3, runs: 3)
        let runs = try XCTUnwrap(MovingPicture(data)?.runs)
        XCTAssertGreaterThan(runs, 1)
        let player = try player(data)
        var seen: [Int?] = []
        var hasEnded = false
        player.show = { seen.append(Self.number($0)) }
        player.ended = { hasEnded = true }
        player.play()
        try await waitUntil("the end") { hasEnded }
        XCTAssertEqual(seen, (0..<3 * runs).map { $0 % 3 })
        XCTAssertFalse(player.isPlaying)
        // Once more, by the person.
        player.play()
        try await waitUntil("from the start") { seen.count > 3 * runs }
        XCTAssertEqual(seen[3 * runs], 0)
        player.stop()
    }

    /// One that says nothing of it runs once.
    func testOneThatRunsOnceRunsAgain() async throws {
        let player = try player(Self.gif(4, runs: 1))
        var (seen, ends): ([Int?], Int) = ([], 0)
        player.show = { seen.append(Self.number($0)) }
        player.ended = { ends += 1 }
        for run in 1...3 {
            player.play()
            try await waitUntil("the end of run \(run)") { ends == run }
            XCTAssertEqual(seen, (0..<4 * run).map { $0 % 4 })
            XCTAssertFalse(player.isPlaying)
        }
    }

    func testNothingKeepsAPlayerThatPlays() async throws {
        weak var gone: MovingPlayer?
        var count = 0
        try await {
            let player = try player(Self.gif(4))
            player.show = { _ in count += 1 }
            player.play()
            gone = player
            try await waitUntil("it plays") { count > 2 }
        }()
        try await waitUntil("gone") { gone == nil }
        let last = count
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(count, last)
    }

    /// A file that is not there any more, or was another one: it ends, and asks for nothing without end.
    func testOneThatCannotBeReadEnds() async throws {
        let data = Self.gif(4)
        let player = MovingPlayer(files.folder.appendingPathComponent("none").path, try XCTUnwrap(MovingPicture(data)))
        var hasEnded = false
        player.ended = { hasEnded = true }
        player.show = { _ in XCTFail("a frame") }
        player.play()
        try await waitUntil("the end") { hasEnded }
        XCTAssertFalse(player.isPlaying)
    }

    /// The files of the trials, hostile ones among them, in the folder that `RUSTKET_MOVING_FILES` names. What the Kit's
    /// walk does not allow reaches no player; what plays keeps to its bounds.
    func testHostileFiles() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_MOVING_FILES"], !folder.isEmpty else {
            throw XCTSkip("no folder of moving pictures")
        }
        for name in try FileManager.default.contentsOfDirectory(atPath: folder).sorted() {
            let path = (folder as NSString).appendingPathComponent(name)
            let data = try Data(contentsOf: URL(fileURLWithPath: path), options: .mappedIfSafe)
            guard let picture = MovingPicture(data), picture.plays else {
                print("moving \(name): does not play")
                continue
            }
            let (player, base) = (MovingPlayer(path, picture), Self.megabytes())
            var (count, peak, longest, last) = (0, base, 0.0, CACurrentMediaTime())
            player.show = { _ in count += 1 }
            player.play()
            let begun = CACurrentMediaTime()
            while CACurrentMediaTime() - begun < 3 {
                try await Task.sleep(for: .milliseconds(5))
                longest = max(longest, CACurrentMediaTime() - last)
                (last, peak) = (CACurrentMediaTime(), max(peak, Self.megabytes()))
            }
            player.stop()
            print(
                "moving \(name): \(picture.width)x\(picture.height), \(picture.frames) frames, shown \(count) in 3 s,"
                    + " ahead \(player.mostReady), \(base) to \(peak) MB, main actor away \(Int(longest * 1000)) ms")
            XCTAssertGreaterThan(count, 0, name)
            XCTAssertLessThanOrEqual(player.mostReady, MovingPlayer.ahead)
        }
    }

    private static func megabytes() -> Int {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
        let read = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return read == KERN_SUCCESS ? Int(info.phys_footprint >> 20) : 0
    }

    // In the viewer

    private func openMoving() async throws -> ViewerPage {
        for id in ["p0", "p1"] { files.set("/large/\(id)", .bytes(Self.gif(5, seconds: 0.05), "image/gif")) }
        try await open(rows(2))
        return try await show("p1")
    }

    func testItPlaysByItselfAndItsNeighbourDoesNot() async throws {
        let page = try await openMoving()
        let texts = stage.shown.texts
        try await waitUntil("it plays") { (page.player?.framesShown ?? 0) > 6 }
        let button = try await waitElement("viewer.play")
        XCTAssertEqual(button.label, texts.resolve(L10n.mobile_viewer_pause))
        button.activate()
        try await waitUntil("it stands") { page.player?.isPlaying == false }
        let (count, number) = (page.player?.framesShown, Self.number(page.pane.shown))
        try await waitUntil("the button") {
            self.element("viewer.play")?.label == texts.resolve(L10n.mobile_viewer_play)
        }
        XCTAssertEqual(page.player?.framesShown, count)
        XCTAssertEqual(Self.number(page.pane.shown), number)
        // By ear.
        XCTAssertTrue(try XCTUnwrap(element("viewer.picture")).activate())
        try await waitUntil("it goes on") { (page.player?.framesShown ?? 0) > (count ?? 0) + 2 }
        // The neighbour under the finger stands, and the shown one goes on.
        weak var old = page.player
        var other: [Int?] = []
        try await drag(from: CGPoint(x: 60, y: 400), by: CGVector(dx: 60, dy: 0)) {
            let panes = page.pane.superview?.subviews.compactMap { $0 as? PicturePane } ?? []
            other += panes.filter { $0 !== page.pane }.map { Self.number($0.shown) }
        }
        XCTAssertFalse(other.isEmpty)
        XCTAssertEqual(Set(other).count, 1, "the neighbour moves")
        page.turn(.older)
        XCTAssertTrue(old == nil || old?.isPlaying == false)
        try await waitUntil("the other one plays") { page.player !== old && (page.player?.framesShown ?? 0) > 2 }
        try await waitUntil("the first has gone") { old == nil }
    }

    /// Its button stands at "Play" after the end, on the last frame, and begins it again.
    func testAfterItsEndItStandsUntilThePersonPlaysIt() async throws {
        files.set("/large/p0", .bytes(Self.gif(4, runs: 1), "image/gif"))
        try await open(rows(1))
        let page = try await show("p0")
        for run in 1...2 {
            try await waitUntil("the end") { page.player?.framesShown == 4 * run && page.player?.isPlaying == false }
            try await Task.sleep(for: .milliseconds(300))
            XCTAssertEqual(page.player?.framesShown, 4 * run, "it begins by itself")
            XCTAssertEqual(Self.number(page.pane.shown), 3)
            let button = try await waitElement("viewer.play")
            XCTAssertEqual(button.label, stage.shown.texts.resolve(L10n.mobile_viewer_play))
            if run == 1 { button.activate() }
        }
    }

    /// "Pause" is for one picture, and leaves the frame that stood there.
    func testAPauseKeepsTheFrameAndCountsForOnePicture() async throws {
        let page = try await openMoving()
        try await waitUntil("it plays") { page.player?.framesShown ?? 0 > 2 && Self.number(page.pane.shown) == 3 }
        element("viewer.play")?.activate()
        XCTAssertEqual(page.player?.isPlaying, false)
        let number = Self.number(page.pane.shown)
        XCTAssertNotEqual(number, 0)
        // There is none: the page is drawn again.
        page.turn(.newer)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(Self.number(page.pane.shown), number)
        page.turn(.older)
        try await waitUntil("the next one plays by itself") { page.player?.framesShown ?? 0 > 2 }
    }

    func testWithLessMotionItWaitsForThePerson() async throws {
        files.set("/large/p0", .held(done: 0, total: 0))
        try await open(rows(1))
        try await TestFinger.tap(try place("p0"), in: stage.window)
        try await waitUntil("the page") { self.page != nil }
        let page = try XCTUnwrap(page)
        page.reducesMotion = { true }
        files.set("/large/p0", .bytes(Self.gif(5), "image/gif"))
        try await waitUntil("there") { self.isUp && self.isThere }
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(page.player?.framesShown ?? 0, 0)
        let button = try await waitElement("viewer.play")
        XCTAssertEqual(button.label, stage.shown.texts.resolve(L10n.mobile_viewer_play))
        button.activate()
        try await waitUntil("it plays") { (page.player?.framesShown ?? 0) > 6 }
    }

    func testTheBackgroundAndAWarningEndIt() async throws {
        let page = try await openMoving()
        try await waitUntil("it plays") { (page.player?.framesShown ?? 0) > 2 }
        weak var old = page.player
        stage.app.scene(.background)
        try await waitUntil("no player") { page.player == nil && old == nil }
        XCTAssertFalse(page.pane.isEmpty, "the picture has gone")
        stage.app.scene(.active)
        try await waitUntil("it plays again") { (page.player?.framesShown ?? 0) > 2 }
        old = page.player
        stage.app.memoryIsShort()
        try await waitUntil("no player") { page.player == nil && old == nil }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(page.player, "it comes back by itself")
        XCTAssertFalse(page.pane.isEmpty)
        let button = try await waitElement("viewer.play")
        XCTAssertEqual(button.label, stage.shown.texts.resolve(L10n.mobile_viewer_play))
        button.activate()
        try await waitUntil("it plays by the person") { (page.player?.framesShown ?? 0) > 2 }
    }

    func testNothingPlaysOnceThePageHasGone() async throws {
        weak var player: MovingPlayer?
        weak var gone: ViewerPage?
        try await {
            let page = try await openMoving()
            try await waitUntil("it plays") { (page.player?.framesShown ?? 0) > 2 }
            (player, gone) = (page.player, page)
            page.accessibilityPerformEscape()
        }()
        // Before it has faded away, too.
        try await waitUntil("it stops") { player?.isPlaying != true }
        XCTAssertFalse(presented.isEmpty, "it plays while it goes")
        try await waitGone()
        try await waitUntil("all of it has gone") { player == nil && gone == nil }
    }
}
