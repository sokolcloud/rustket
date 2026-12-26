import UIKit
import XCTest

@testable import RustketApp

/// What SwiftUI hands to a page is shown by the page's next layout, not within SwiftUI's update.
@MainActor
final class AfterUpdateTests: XCTestCase {
    private final class Page: UIViewController {
        let update = AfterUpdate()
        var shown: [Int] = []

        func hand(_ number: Int) { update.show(in: self) { [weak self] in self?.shown.append(number) } }

        override func viewWillLayoutSubviews() {
            super.viewWillLayoutSubviews()
            update.now()
        }
    }

    private var window: UIWindow?

    override func tearDown() async throws {
        window?.leave()
        window = nil
    }

    private func onScreen() async throws -> Page {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let (window, page) = (UIWindow(windowScene: try XCTUnwrap(scene)), Page())
        self.window = window
        window.rootViewController = page
        window.isHidden = false
        window.layoutIfNeeded()
        return page
    }

    func testTheNextLayoutShowsTheNewest() async throws {
        let page = try await onScreen()
        page.hand(1)
        page.hand(2)
        XCTAssertEqual(page.shown, [], "shown within the update")
        page.view.layoutIfNeeded()
        XCTAssertEqual(page.shown, [2])
        page.view.setNeedsLayout()
        page.view.layoutIfNeeded()
        XCTAssertEqual(page.shown, [2], "shown twice")
    }

    func testTheLayoutComesByItself() async throws {
        let page = try await onScreen()
        page.hand(1)
        try await waitUntil("the layout") { page.shown == [1] }
    }

    func testWithoutAWindowAtOnce() async throws {
        let page = Page()
        page.hand(1)
        XCTAssertEqual(page.shown, [1], "a page that is not loaded")
        page.loadViewIfNeeded()
        page.hand(2)
        XCTAssertEqual(page.shown, [1, 2], "a page that is not on screen")
    }

    func testAPageThatLeftTheWindowKeepsNothingOld() async throws {
        let page = try await onScreen()
        page.hand(1)
        window?.rootViewController = nil
        page.view.removeFromSuperview()
        page.hand(2)
        XCTAssertEqual(page.shown, [2])
        window?.rootViewController = page
        window?.layoutIfNeeded()
        XCTAssertEqual(page.shown, [2], "the older one came after the newer one")
    }

    func testAPageThatGoesShowsNothing() async throws {
        let page = try await onScreen()
        page.hand(1)
        page.update.drop()
        page.view.layoutIfNeeded()
        XCTAssertEqual(page.shown, [])
    }
}
