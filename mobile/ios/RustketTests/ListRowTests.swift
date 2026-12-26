import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The height at which the list has just its row: whether it is there must not hang on the bar over it, which comes and
/// goes with it. Were it so, both would come and go within one layout, for ever.
final class ListRowTests: WritingTestCase {
    func testTheBarDoesNotDecideWhetherTheListIsThere() async throws {
        try await open()
        page.isTopOptional = true
        page.cover(top: 0, bottom: 0)
        try await rest()
        let left =
            page.view.keyboardLayoutGuide.layoutFrame.minY - page.view.safeAreaInsets.top - page.place.least
            - LayoutRules.row
        var answers: Set<Bool> = []
        // By fractions of a pixel of a short message's height.
        for step in stride(from: CGFloat(-1.05), through: 1.05, by: 0.1) {
            var covered: [Bool] = []
            for top in [CGFloat(0), 52] {
                page.cover(top: top, bottom: left + step)
                page.view.layoutIfNeeded()
                try await rest()
                covered.append(room.controller.isCovered)
            }
            XCTAssertEqual(covered[0], covered[1], "\(step): the bar takes the list away")
            answers.formUnion(covered)
        }
        XCTAssertEqual(answers.count, 2, "there is no such height")
    }
}

/// The same in a room, whose bar goes by what is read.
final class ListRowInRoomTests: RoomReadingTestCase {
    private var page: WritingController { stage.page! }

    override func tearDown() async throws {
        stage?.page?.field.resignFirstResponder()
        try await super.tearDown()
    }

    private func postMessages() async throws {
        // One after another, each for ten seconds.
        for _ in 0..<12 {
            stage.app.messages.post(L10n.mobile_text(text: String(repeating: "so and so ", count: 12)))
        }
        try await waitUntil("the message") { Ear.element("message.text", in: self.stage.window) != nil }
        try await stage.frames(40)
    }

    /// So much more than its row the list has over the message.
    private var left: CGFloat {
        let view = page.view!
        let below = view.bounds.height - view.safeAreaInsets.bottom - page.composer.frame.minY
        let message = list.contentInset.bottom - below
        return view.keyboardLayoutGuide.layoutFrame.minY - view.safeAreaInsets.top - page.place.least
            - LayoutRules.row - message
    }

    func testTheListDoesNotComeAndGo() async throws {
        try await open(Records.timeline(rows(0..<60), divider: "10", reading: .firstUnread, first: "10"))
        try await waitUntil("the page is there") {
            self.page.view.window != nil && self.page.transitionCoordinator == nil
        }
        XCTAssertTrue(page.field.becomeFirstResponder())
        try await waitUntil("the keyboard") {
            self.page.view.keyboardLayoutGuide.layoutFrame.height > self.page.view.safeAreaInsets.bottom + 100
                && !self.page.isUnderWay
        }
        let whole = stage.window.frame
        func shrink(by less: CGFloat) {
            stage.window.frame = CGRect(
                x: whole.minX, y: whole.minY + less, width: whole.width, height: whole.height - less)
        }
        try await postMessages()
        var less: CGFloat = 0
        for _ in 0..<3 {
            less += (left - 3).rounded(.down)
            shrink(by: less)
            try await stage.frames(40)
        }
        XCTAssertFalse(controller.isCovered)
        XCTAssertLessThan(abs(left - 3), 2, "another height than the one that is looked for")
        var rounds: [String] = []
        for step in 1...18 {
            let now = less + CGFloat(step) / 3
            let passes = LayoutPasses(of: page, most: 300) { [stage] in
                stage?.window.frame = whole
                while let message = stage?.app.messages.current { stage?.app.messages.close(message.id) }
            }
            shrink(by: now)
            try await stage.frames(20)
            passes.stop()
            print("writing: \(now): \(passes.count) layouts, covered \(controller.isCovered), \(page.place)")
            guard passes.isOver else { continue }
            rounds.append("\(now)")
            break
        }
        XCTAssertEqual(rounds, [], "the layouts have no end")
        if rounds.isEmpty { XCTAssertTrue(controller.isCovered, "the height was never passed") }
    }
}
