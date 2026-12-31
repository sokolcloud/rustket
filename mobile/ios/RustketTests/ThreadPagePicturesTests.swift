import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The pictures of messages on a thread's page and in the room under it, which have one loader. No failure names an
/// address.
final class ThreadPagePicturesTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private let server = FakePictures()
    private var pictures: PictureLoaders!
    private var version: UInt64 = 10

    override func tearDown() async throws {
        server.openAll()
        try await super.tearDown()
        pictures = nil
    }

    // The stage

    private func openRoom(_ rows: [MessageRow]) async throws {
        pictures = PictureLoaders()
        stage = try await RoomStage(pictures: pictures)
        stage.account.onAsset { [server] in try await server.fetch("a", $0) }
        room = try await stage.open(Records.timeline(rows, version: 3))
        try await rest()
    }

    private var pages: UINavigationController {
        func stack(_ from: UIViewController) -> UINavigationController? {
            from as? UINavigationController ?? from.children.lazy.compactMap(stack).first
        }
        return stack(stage.window.rootViewController!)!
    }

    private func arrive(at count: Int) async throws {
        try await waitUntil("the page") {
            self.pages.viewControllers.count == count && self.pages.transitionCoordinator == nil
                && self.stage.controller != nil
        }
    }

    /// The thread of "p", which this message has begun.
    private func openThread(_ parent: MessageRow, _ replies: [MessageRow]) async throws {
        stage.app.openThread(of: "p", in: try XCTUnwrap(stage.model))
        try await waitUntil("the thread") {
            self.stage.model?.chat.thread == "p" && self.stage.model?.phase == .open
                && self.stage.account.opened.last?.tmid() == "p"
        }
        version += 1
        try await stage.publish(
            Records.timeline(
                replies, version: version, thread: Records.thread("p", parent: parent, replies: UInt64(replies.count))),
            in: try XCTUnwrap(stage.account.opened.last))
        try await arrive(at: 3)
    }

    private func goBack() async throws {
        pages.popViewController(animated: true)
        try await arrive(at: 2)
    }

    private func answer(_ address: String, _ width: Int, _ height: Int) {
        server.answer(address, PictureStage.png(PictureStage.image(width, height)))
    }

    private func count(_ address: String) -> Int { server.asked.count { $0 == "a \(address)" } }

    private func message(_ id: String, _ addresses: [String], _ width: UInt32, _ height: UInt32) -> MessageRow {
        R.row(
            R.plain("words"), thread: id == "p" ? Records.summary(1) : nil,
            attachments: addresses.map { R.image(url: $0, width: width, height: height) }
        ).named(id, atMs: 20_000)
    }

    private func frame(_ id: String) throws -> CGRect {
        try XCTUnwrap(Ear.element("row.\(id)", in: stage.window), "no row").object.accessibilityFrame
    }

    /// How high each red picture of a row stands there, along a line down through all of them.
    private func drawn(_ id: String) throws -> [Int] {
        let frame = try frame(id)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        let window = try XCTUnwrap(stage.window)
        let image = try XCTUnwrap(
            UIGraphicsImageRenderer(bounds: window.bounds, format: format).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }.cgImage)
        var (heights, height) = ([Int](), 0)
        for y in Int(frame.minY)...Int(frame.maxY) {
            let pixel = try Pixel(image, x: Int(frame.minX) + 80, y: y)
            if pixel.red > 200 && pixel.green < 80 {
                height += 1
            } else if height > 0 {
                heights.append(height)
                height = 0
            }
        }
        return heights
    }

    private func expect(_ id: String, _ count: Int, high: Int, line: UInt = #line) async throws {
        try await waitUntil("the pictures of the row", line: line) {
            guard let heights = try? self.drawn(id) else { return false }
            return heights.count == count && heights.allSatisfy { abs($0 - high) <= 1 }
        }
    }

    // What is drawn

    /// Whether the room has it already or still waits for it when the thread comes.
    func testTheFirstMessageAndAReplyHaveTheirPictures() async throws {
        for isUnderWay in [false, true] {
            for address in ["/p", "/a"] { answer(address, 200, 100) }
            server.hold("/p")
            let before = (count("/p"), count("/a"))
            let first = message("p", ["/p"], 200, 100)
            try await openRoom(rows(0..<3) + [first])
            try await waitUntil("it is asked for") { self.count("/p") == before.0 + 1 }
            if !isUnderWay {
                server.open("/p")
                try await expect("p", 1, high: 100)
            }
            try await openThread(first, [message("a", ["/a"], 200, 100)])
            server.open("/p")
            try await expect("p", 1, high: 100)
            try await expect("a", 1, high: 100)
            try await goBack()
            try await expect("p", 1, high: 100)
            XCTAssertEqual(count("/p"), before.0 + 1, "one is fetched twice, under way: \(isUnderWay)")
            XCTAssertEqual(count("/a"), before.1 + 1)
            try await stage.close()
            stage = nil
        }
    }

    func testATapAsksAgainForOneThatFailed() async throws {
        answer("/p", 200, 100)
        answer("/a", 200, 100)
        server.fail("/a", FfiError.Timeout)
        let first = message("p", ["/p"], 200, 100)
        try await openRoom([first])
        try await openThread(first, [message("a", ["/a"], 200, 100)])
        let failed = stage.shown.texts.resolve(L10n.mobile_room_image_failed)
        func label() -> String? { Ear.element("row.a", in: stage.window)?.label }
        try await waitUntil("it failed") { label()?.contains(failed) == true }
        try await rest()
        XCTAssertEqual(count("/a"), 1)
        server.fail("/a", nil)
        let frame = try frame("a")
        try await TestFinger.tap(CGPoint(x: frame.minX + 160, y: frame.maxY - 52), in: stage.window)
        try await waitUntil("asked again") { self.count("/a") == 2 }
        try await expect("a", 1, high: 100)
        XCTAssertEqual(label()?.contains(failed), false)
        XCTAssertEqual(count("/p"), 1)
    }

    // Who asks

    /// Four are fetched at a time. What waits for its turn when its page goes is not asked for, and is once the page is
    /// there again.
    func testOnlyThePageInFrontAsksForPictures() async throws {
        let (own, others) = ((0..<6).map { "/r\($0)" }, (0..<6).map { "/t\($0)" })
        for address in own + others {
            answer(address, 60, 20)
            server.hold(address)
        }
        func asked(_ all: [String]) -> Int { all.reduce(0) { $0 + count($1) } }
        try await openRoom([message("p", own, 60, 20)])
        try await waitUntil("four of the room") { asked(own) == 4 }
        try await openThread(R.row(R.plain("words")).named("p"), [message("a", others, 60, 20)])
        try await Task.sleep(for: .milliseconds(500))
        for address in own { server.open(address) }
        try await waitUntil("four of the thread") { asked(others) == 4 }
        XCTAssertEqual(asked(own), 4, "the covered room asks")
        try await goBack()
        try await Task.sleep(for: .milliseconds(500))
        for address in others { server.open(address) }
        try await expect("p", 6, high: 20)
        XCTAssertEqual(asked(others), 4, "a thread that has gone asks")
        XCTAssertEqual(own.map(count), own.map { _ in 1 }, "one is fetched twice")
    }
}
