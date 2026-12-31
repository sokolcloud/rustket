import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A card and a report over the page of a thread. No failure names a person.
final class PersonThreadTests: PersonPageTestCase {
    private var under: FakeRoom!

    override func tearDown() async throws {
        try await super.tearDown()
        under = nil
    }

    private func stack(_ from: UIViewController) -> UINavigationController? {
        from as? UINavigationController ?? from.children.lazy.compactMap { self.stack($0) }.first
    }

    private var pages: UINavigationController { stack(stage.window.rootViewController!)! }

    /// `room` is the thread's from here on.
    private func openThread() async throws {
        let first = Records.message("p", at: 20_000, body: R.plain("the first message"), thread: Records.summary(3))
        try await open(Records.timeline(rows(0..<20) + [first], version: 3))
        acts.openThread("p", 20_000)
        try await waitUntil("the thread's page") {
            self.stage.model?.chat.thread == "p" && self.stage.model?.phase == .open
                && self.pages.viewControllers.count == 3 && self.pages.transitionCoordinator == nil
        }
        under = room
        room = try XCTUnwrap(stage.account.opened.last { $0.tmid() == "p" })
        room.onActions { _ in [.react, .quote, .reactions, .report, .reportUser] }
        let replies = (0..<3).map {
            Records.message("a\($0)", at: Int64(21 + $0) * 1000, body: R.plain("reply \($0)"), tmid: "p")
        }
        let parent = Records.message("p", at: 20_000, body: R.plain("the first message"))
        try await stage.publish(
            Records.timeline(replies, version: 10, thread: Records.thread("p", parent: parent, replies: 3)), in: room)
        try await rest()
    }

    private func tapPicture(_ id: String) async throws {
        let cell = try XCTUnwrap(controller.cell("m:\(id)"), "it is not on screen")
        let row = cell.convert(cell.bounds, to: nil)
        try await TestFinger.tap(CGPoint(x: 30, y: row.minY + 28), in: stage.window)
    }

    /// Closes what lies over the thread: VoiceOver comes back to the row, and the thread is as it was.
    private func closes(to id: String, _ heard: () -> UIView?) async throws {
        try await press("sheet.close")
        try await nothing(id)
        try await waitUntil("the ear is back at \(id)") {
            heard().map { $0 === self.controller.cell("m:\(id)") } ?? false
        }
        XCTAssertEqual(stage.model?.chat.thread, "p")
    }

    private func goBack() async throws {
        pages.popViewController(animated: true)
        try await waitUntil("back") {
            self.stage.model?.chat.thread == nil && self.pages.transitionCoordinator == nil
                && self.pages.viewControllers.count == 2
        }
        XCTAssertTrue(over.isEmpty && people.over == nil)
        room = under
    }

    func testACardOfAReplyAndOfTheFirstMessage() async throws {
        try await openThread()
        server.shows(Self.everything())
        var heard: [UIView] = []
        Say.heard = { heard.append($0) }
        for id in ["a0", "p"] {
            heard = []
            let before = server.cards
            try await tapPicture(id)
            try await waitUntil("the card of \(id)") { self.isThere("card.sheet") }
            XCTAssertEqual(server.cards, before + 1)
            XCTAssertTrue(server.calls.last == .card(.id(userId: "u"), RoomStage.rid))
            try await closes(to: id) { heard.last }
        }
        // The page of a thread has its own title, and that is nobody's.
        XCTAssertNil(Ear.element("room.title", in: stage.window))
        let title = try XCTUnwrap(Ear.element("thread.bar", in: stage.window))
        XCTAssertFalse(title.object.accessibilityTraits.contains(.button))
        XCTAssertFalse(title.activate())
        try await TestFinger.tap(title.object.accessibilityFrame.middle, in: stage.window)
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertTrue(over.isEmpty && server.cards == 2)
        try await goBack()
    }

    func testAReportOfAReplyAndOfTheFirstMessage() async throws {
        try await openThread()
        var heard: [UIView] = []
        Say.heard = { heard.append($0) }
        for id in ["a0", "p"] {
            heard = []
            acts.choose(.report, id, atMs: id == "p" ? 20_000 : 21_000)
            try await waitUntil("the report of \(id)") { self.isThere("report.sheet") }
            try await closes(to: id) { heard.last }
            acts.choose(.report, id, atMs: id == "p" ? 20_000 : 21_000)
            try await waitUntil("the report of \(id)") { self.isThere("report.sheet") }
            try field().insertText("words")
            try await press("report.send")
            try await nothing("sent")
        }
        XCTAssertTrue(ofRoom.deeds == [.reportMessage("a0"), .reportMessage("p")])
        XCTAssertTrue(under.people.deeds.isEmpty, "by the room's own handle")
        try await goBack()
    }
}
