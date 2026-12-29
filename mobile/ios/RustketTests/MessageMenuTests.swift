import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The menu of a message with what the core lists, over the real page of a room. No failure names a message.
final class MessageMenuTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private let all: [MessageAction] = [
        .react, .quote, .reactions, .copyLink, .pin, .star, .markUnread, .delete,
    ]

    private func openRoom(_ size: UIContentSizeCategory = .large) async throws {
        try await open(Records.timeline(rows(0..<30)), size)
    }

    private func menu(_ id: String = "29") throws -> MadeMenu {
        try XCTUnwrap(MadeMenu(controller, on: "m:\(id)"), "there is no menu")
    }

    private func opening(_ menu: MadeMenu) throws -> MenuOpening {
        try XCTUnwrap(menu.configuration.identifier as? RowMenu.Opening).core
    }

    private func names(_ menu: MadeMenu) throws -> [String] { try menu.actions().map(\.title) }

    private let own = ["Quote", "Copy text", "Select text…"]

    func testAnAnswerInTimeIsTheWholeMenu() async throws {
        try await openRoom()
        room.onActions { [all] _ in all }
        let menu = try menu()
        try await waitUntil("answered") { try! self.opening(menu).isAnswered }
        let groups = try menu.made().children.map { try XCTUnwrap($0 as? UIMenu) }
        XCTAssertTrue(
            groups.allSatisfy { $0.options.contains(.displayInline) && !$0.options.contains(.displayAsPalette) })
        XCTAssertEqual(groups.map(\.children.count), [4, 3, 2, 3, 3, 1])
        XCTAssertEqual(groups.map { $0.preferredElementSize == .small }, [true, true, false, false, false, false])
        let entries = groups.dropFirst(2).map { MadeMenu.actions($0) }
        XCTAssertEqual(
            entries.map { $0.map(\.title) },
            [
                ["Quote", "Who reacted"], ["Copy text", "Select text…", "Copy link"],
                ["Pin", "Star", "Mark as unread"],
                ["Delete"],
            ])
        XCTAssertEqual(
            entries.joined().map { $0.attributes.contains(.destructive) }, Array(repeating: false, count: 8) + [true])
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(room.count("actions 29"), 1, "asked for with each opening once")
        for entry in MenuEntry.allCases { XCTAssertNotNil(UIImage(systemName: entry.symbol), "\(entry)") }
        XCTAssertNotNil(UIImage(systemName: MenuEntry.moreSymbol))
        XCTAssertNotNil(UIImage(systemName: MenuEntry.pickerSymbol))
    }

    func testWithoutAnAnswerMoreIsTheLastEntryAndOpensTheSheetWithIt() async throws {
        try await openRoom()
        let gate = Gate()
        defer { gate.open() }
        room.onActions { [all] _ in
            await gate.pass()
            return all
        }
        let menu = try menu()
        try await menu.open(over: stage.page)
        let before = try menu.made()
        XCTAssertEqual(MadeMenu.actions(before).map(\.title), own + ["More"])
        try menu.choose(3)
        try await menu.close()
        try await sheet("sheet.menu")
        try await waitUntil("its own") { self.has("menu.selectText") }
        XCTAssertFalse(has("menu.copyLink"))
        gate.open()
        try await waitUntil("the rest") { self.has("quick.0") }
        XCTAssertEqual(room.count("actions 29"), 1, "asked once more")
        XCTAssertEqual(MadeMenu.actions(before).count, 4, "nothing is added to a menu that is open")
        stage.model?.closeOver()
        try await waitUntil("closed") { self.stage.page?.presentedOver.isEmpty ?? false }
        // Now it is known in time.
        XCTAssertEqual(try names(self.menu()).suffix(2), ["Delete", "More"])
    }

    func testAnErrorLeavesTheOwnEntriesAndMore() async throws {
        try await openRoom()
        room.onActions { _ in throw FfiError.NotConnected }
        let menu = try menu()
        try await waitUntil("refused") { try! self.opening(menu).isWhole }
        XCTAssertEqual(try names(menu), own + ["More"])
        try menu.choose(3)
        try await sheet("sheet.menu")
        try await waitUntil("asked again") { self.room.count("actions 29") == 2 }
        let why = stage.shown.texts.resolve(ChangeFailure.why(FfiError.NotConnected, send: .allowed))
        try await waitUntil("why") {
            self.stage.page?.presentedOver.last.map { Ear.elements($0.view).contains { $0.label.contains(why) } }
                ?? false
        }
    }

    func testTwoOpeningsWhoseAnswersCross() async throws {
        try await openRoom()
        let gates = ["28": Gate(), "29": Gate()]
        defer { for gate in gates.values { gate.open() } }
        room.onActions { id in
            await gates[id]?.pass()
            return id == "28" ? [.pin] : [.star]
        }
        let (first, second) = (try menu("28"), try menu("29"))
        gates["29"]?.open()
        try await waitUntil("the second") { try! self.opening(second).isAnswered }
        gates["28"]?.open()
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(try names(first), own + ["More"])
        XCTAssertEqual(try names(second), own + ["Star"])
    }

    func testTheQuickReactionsSayWhatATapDoes() async throws {
        let row = R.row(R.plain("words"), reactions: [R.reaction("👍", mine: true, key: ":+1:")])
        try await open(Records.timeline(rows(0..<29) + [row.named("29", atMs: 29_000)]))
        room.onActions { _ in [.react] }
        let menu = try menu()
        try await waitUntil("answered") { try! self.opening(menu).isAnswered }
        let quick = try menu.actions().prefix(7)
        XCTAssertEqual(quick.map { $0.state == .on }, [false, true, false, false, false, false, false])
        XCTAssertEqual(quick[1].accessibilityLabel, "Remove your reaction 👍")
        XCTAssertEqual(quick[0].accessibilityLabel, "React with 👏")
        XCTAssertEqual(quick[6].title, "Add reaction")
        XCTAssertTrue(quick.prefix(6).allSatisfy { $0.image?.renderingMode == .alwaysOriginal })
        try menu.choose(1)
        try await waitUntil("taken back") { self.room.count("unreact :+1: 29") == 1 }
        try menu.choose(6)
        try await sheet("sheet.picker")
    }

    func testThePicturesGrowWithTheText() {
        let sides = [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge].map {
            EmojiPicture.of("👍", UITraitCollection(preferredContentSizeCategory: $0)).size
        }
        XCTAssertEqual(sides[0], CGSize(width: 28, height: 28))
        XCTAssertGreaterThan(sides[1].width, 50)
        XCTAssertLessThanOrEqual(sides[1].width, 60)
    }

    /// It finds the message by its id; one that was deleted meanwhile says so.
    func testAChoiceAboutAMessageThatIsGone() async throws {
        try await openRoom()
        room.onActions { [all] _ in all }
        let menu = try menu("28")
        try await waitUntil("answered") { try! self.opening(menu).isAnswered }
        let actions = try menu.actions()
        try await stage.publish(Records.timeline(rows(0..<30).filter { $0.id != "28" }, version: 5), in: room)
        for action in actions where !["Copy text", "Select text…", "Quote"].contains(action.title) {
            action.performWithSender(nil, target: nil)
            XCTAssertEqual(stage.app.messages.current?.text, L10n.mobile_refusal_message_gone)
            if let id = stage.app.messages.current?.id { stage.app.messages.close(id) }
        }
        XCTAssertNil(stage.model?.over)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertTrue(
            room.calls.allSatisfy { !$0.hasSuffix(" 29") || $0.hasPrefix("shown") || $0.hasPrefix("actions") })
    }

    func testTheMenuHasNoNameOfItsMessage() async throws {
        try await openRoom()
        let opening = try opening(menu("28"))
        var text = "\(opening)"
        dump(opening, to: &text)
        XCTAssertFalse(text.contains("28"))
    }

    // What the test sees of a sheet

    private func sheet(_ id: String) async throws {
        try await waitUntil(id) {
            self.stage.page?.presentedOver.contains {
                $0.viewIfLoaded?.accessibilityIdentifier == id && $0.view.window != nil && !$0.isBeingPresented
            } ?? false
        }
    }

    private func has(_ id: String) -> Bool {
        stage.page?.presentedOver.last.map { Ear.element(id, in: $0.view) != nil } ?? false
    }
}
