import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The field grows in a room where the bar over unread messages has just had room: the page comes to rest.
final class RoomGrownFieldTests: RoomReadingTestCase {
    private var page: WritingController { stage.page! }
    private var field: MessageField { page.field }

    override func tearDown() async throws {
        stage?.page?.field.resignFirstResponder()
        try await super.tearDown()
    }

    private func openKeyboard() async throws {
        try await waitUntil("the page is there") {
            self.page.view.window != nil && self.page.transitionCoordinator == nil
        }
        XCTAssertTrue(field.becomeFirstResponder())
        try await waitUntil("the keyboard") {
            self.page.view.keyboardLayoutGuide.layoutFrame.height > self.page.view.safeAreaInsets.bottom + 100
                && !self.page.isUnderWay
        }
        try await stage.frames(30)
    }

    /// Up to four lines, and the list stays where the bar is.
    private func typeLines(_ what: String, line: UInt = #line) async throws {
        field.insertText("a")
        try await stage.frames(30)
        XCTAssertFalse(controller.isCovered, "\(what): no list from the beginning", line: line)
        for number in 2...4 {
            let passes = LayoutPasses(of: page, most: 300) { [field] in field.text = "" }
            field.insertText("\na")
            try await stage.frames(60)
            passes.stop()
            print("writing: \(what), line \(number): \(passes.count) layouts")
            XCTAssertFalse(passes.isOver, "\(what), line \(number): the layouts have no end", line: line)
            if passes.isOver { return }
            XCTAssertFalse(controller.isCovered, "\(what), line \(number): the list has gone", line: line)
        }
    }

    private var unread: TimelineSnapshot {
        Records.timeline(rows(0..<60), divider: "10", reading: .firstUnread, first: "10")
    }

    func testWithoutAServer() async throws {
        try await open(unread, .accessibilityExtraLarge)
        try stage.connect(.offline)
        try await openKeyboard()
        try await typeLines("offline")
    }

    func testInSpanish() async throws {
        let row = Records.row(
            RoomStage.rid, kind: .direct,
            indicator: Indicator(count: 12, variant: nil, dot: false, highlighted: false, marked: false))
        stage = try await RoomStage(.es, rooms: [row], size: .accessibilityExtraLarge)
        room = try await stage.open(unread)
        try await openKeyboard()
        try await typeLines("Spanish")
    }

    /// As much room as on an iPhone SE.
    func testOnASmallPhone() async throws {
        try await open(unread, .accessibilityLarge)
        stage.window.frame = CGRect(x: 0, y: 62, width: 375, height: 812)
        try await openKeyboard()
        for _ in 1...2 {
            let more = page.view.keyboardLayoutGuide.layoutFrame.minY - page.view.safeAreaInsets.top - 343
            stage.window.frame.origin.y += more
            stage.window.frame.size.height -= more
            try await stage.frames(20)
        }
        try await typeLines("small")
    }
}

/// Counts the layouts of a page. More than `most` of them: `end` is called, which has to change what goes round.
@MainActor
private final class LayoutPasses {
    private(set) var count = 0
    private(set) var isOver = false
    private let method: Method
    private let own: IMP

    init(of page: UIViewController, most: Int, end: @escaping () -> Void) {
        let selector = #selector(UIViewController.viewWillLayoutSubviews)
        method = class_getInstanceMethod(UIViewController.self, selector)!
        own = method_getImplementation(method)
        let old = unsafeBitCast(own, to: (@convention(c) (UIViewController, Selector) -> Void).self)
        let new: @convention(block) (UIViewController) -> Void = { [weak self, weak page] controller in
            old(controller, selector)
            guard let self, controller === page else { return }
            count += 1
            guard count > most, !isOver else { return }
            isOver = true
            end()
        }
        method_setImplementation(method, imp_implementationWithBlock(new))
    }

    func stop() { method_setImplementation(method, own) }
}
