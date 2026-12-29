import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// "Notifications" in "My account".
@MainActor
final class PushSectionTests: XCTestCase {
    private var stage: RoomStage!

    override func setUp() async throws { try Ear.listen() }

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
    }

    private func element(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    func testWhatItSaysAndWhatTheSwitchDoes() async throws {
        let push = FakePush(.denied)
        stage = try await RoomStage(hasOther: true, push: push)
        stage.app.open(.account)
        try await waitUntil("blocked") { self.element("push.blocked") != nil }
        let texts = stage.shown.texts
        let toggle = try XCTUnwrap(element("push.switch"))
        XCTAssertEqual(toggle.label, texts.resolve(L10n.mobile_push_switch))
        XCTAssertGreaterThanOrEqual(toggle.object.accessibilityFrame.height, 44)
        XCTAssertFalse(toggle.object.accessibilityTraits.contains(.notEnabled))
        XCTAssertEqual(element("push.blocked")?.label, texts.resolve(L10n.mobile_push_blocked))
        XCTAssertNotNil(element("push.settings"))
        for account in stage.app.accounts {
            let label = try XCTUnwrap(element("push.account.\(account.id)")?.label)
            XCTAssertTrue(label.contains(stage.app.label(account)), label)
            XCTAssertTrue(label.contains(texts.resolve(L10n.mobile_push_state_no_token)), label)
        }
        toggle.activate()
        try await waitUntil("off") { self.stage.core.savedNotifications == [false] }
        try await waitUntil("no block any more") { self.element("push.blocked") == nil }
        XCTAssertNil(element("push.settings"))
        XCTAssertNil(element("push.missing"))
    }

    /// The switch stands below its words then, and by ear it is still one switch.
    func testTheSwitchAtTheLargestText() async throws {
        let push = FakePush(.granted, answer: .token(FakePush.bytes()))
        stage = try await RoomStage(.ru, size: .accessibilityExtraExtraExtraLarge, push: push)
        stage.app.open(.account)
        try await waitUntil("the switch") { self.element("push.switch") != nil }
        try await waitUntil("read") {
            self.element("push.switch")?.object.accessibilityTraits.contains(.notEnabled) == false
        }
        let toggle = try XCTUnwrap(element("push.switch"))
        XCTAssertEqual(toggle.label, stage.shown.texts.resolve(L10n.mobile_push_switch))
        XCTAssertTrue(toggle.object.accessibilityTraits.contains(.toggleButton))
        XCTAssertEqual(toggle.object.accessibilityValue, "1")
        // All of the row, with the words and the switch.
        XCTAssertGreaterThan(toggle.object.accessibilityFrame.width, stage.window.bounds.width / 2)
        toggle.activate()
        try await waitUntil("off") { self.stage.core.savedNotifications == [false] }
        try await waitUntil("its value") { self.element("push.switch")?.object.accessibilityValue == "0" }
    }

    func testABuildThatCannotReceive() async throws {
        stage = try await RoomStage()
        stage.app.open(.account)
        try await waitUntil("the sentence") { self.element("push.missing") != nil }
        XCTAssertEqual(element("push.missing")?.label, stage.shown.texts.resolve(L10n.mobile_push_not_in_build))
        XCTAssertTrue(try XCTUnwrap(element("push.switch")).object.accessibilityTraits.contains(.notEnabled))
        XCTAssertNil(element("push.account.a"))
    }
}
