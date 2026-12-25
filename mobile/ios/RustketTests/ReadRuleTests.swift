import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// "Mark rooms as read" in "My account".
@MainActor
final class ReadRuleTests: XCTestCase {
    private var stage: RoomStage!
    private var window: UIWindow!

    override func setUp() async throws { try Ear.listen() }

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
        window?.isHidden = true
        window = nil
    }

    private func element(_ id: String, _ window: UIWindow? = nil) throws -> Ear.Element {
        try XCTUnwrap(Ear.element(id, in: window ?? stage.window), "no \(id)")
    }

    private func chosen(_ window: UIWindow? = nil) throws -> [Bool] {
        try ["readrule.seen", "readrule.open"].map {
            try element($0, window).object.accessibilityTraits.contains(.selected)
        }
    }

    func testAChoiceHoldsAndTheLastTapWins() async throws {
        stage = try await RoomStage()
        stage.app.open(.account)
        try await waitUntil("the choice") {
            Ear.element("readrule.seen", in: self.stage.window)?.object.accessibilityTraits.contains(.selected) ?? false
        }
        XCTAssertEqual(try chosen(), [true, false])
        let texts = stage.shown.texts
        XCTAssertEqual(try element("readrule.seen").label, texts.resolve(L10n.mobile_settings_read_rule_on_seen))
        XCTAssertEqual(try element("readrule.open").label, texts.resolve(L10n.mobile_settings_read_rule_on_open))
        for words in [L10n.mobile_settings_read_rule, L10n.mobile_settings_read_rule_scope] {
            XCTAssertTrue(Ear.elements(stage.window).contains { $0.label == texts.resolve(words) })
        }
        try element("readrule.open").activate()
        try await waitUntil("the other") { (try? self.chosen()) == [false, true] }
        try await waitUntil("saved") { self.stage.core.savedRules == [true] }
        try element("readrule.seen").activate()
        try element("readrule.open").activate()
        try element("readrule.seen").activate()
        try await waitUntil("the last one") { (try? self.chosen()) == [true, false] }
        try await waitUntil("saved") { self.stage.core.savedRules.last == false }
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(stage.core.savedRules.last, false)
        XCTAssertEqual(try chosen(), [true, false])
    }

    /// Before it is read nothing is chosen, nothing can be, and all stands where it will.
    func testNothingMovesWhenItIsRead() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            let core = FakeCore()
            let rule = ReadRuleModel(calls: core, tracker: CallTracker())
            let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
            window = UIWindow(windowScene: try XCTUnwrap(scene))
            window.traitOverrides.preferredContentSizeCategory = size
            window.rootViewController = UIHostingController(rootView: ScrollView { ReadRuleChoice(rule: rule) })
            window.isHidden = false
            try await waitUntil("the rows") { Ear.element("readrule.open", in: self.window) != nil }
            func frames() -> [CGRect] { Ear.elements(window).map(\.object.accessibilityFrame) }
            let before = frames()
            XCTAssertEqual(before.count, 4)
            XCTAssertEqual(try chosen(window), [false, false])
            for id in ["readrule.seen", "readrule.open"] {
                let row = try element(id, window)
                XCTAssertTrue(row.object.accessibilityTraits.contains(.notEnabled))
                XCTAssertGreaterThanOrEqual(row.object.accessibilityFrame.height, 44)
                row.activate()
            }
            rule.read()
            try await waitUntil("it is read") { (try? self.chosen(self.window)) == [true, false] }
            XCTAssertEqual(frames(), before)
            XCTAssertEqual(core.savedRules, [], "a tap before it was read")
            rule.close()
            window.isHidden = true
        }
    }
}
