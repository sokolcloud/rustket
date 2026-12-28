import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The menu of a message by ear: its entries are actions of the row, and a long press changes nothing else of it.
final class MenuEarTests: WritingTestCase {
    override func setUp() async throws { try Ear.listen() }

    private var rows: [Ear.Element] { Ear.elements(list).filter { $0.id.hasPrefix("row.") } }

    private func heard() -> [String] {
        rows.map { row in
            "\(row.id) \(row.actions.map(\.name)) \(row.object.accessibilityTraits.rawValue) "
                + "\(row.object.accessibilityHint ?? "-") \(row.object.accessibilityActivationPoint)"
        }
    }

    func testTheMenuAddsNothingToTheRow() async throws {
        try await open(100_000..<100_050) { $0.isRich = true }
        let before = heard()
        XCTAssertFalse(before.isEmpty)
        let menus = list.interactions.filter { $0 is UIContextMenuInteraction }
        XCTAssertEqual(menus.count, 1)
        for menu in menus { list.removeInteraction(menu) }
        try await rest()
        XCTAssertEqual(heard(), before)
    }

    /// Before the links and the quotes of the row, and what each does is told with the message's id.
    func testTheEntriesAreActionsOfTheRow() async throws {
        try await open(100_000..<100_050) { $0.isRich = true }
        var done: [String] = []
        let acts = room.controller.drawing.acts
        acts.quote = { id, _ in done.append("quote \(id)") }
        acts.copy = { id, _ in done.append("copy \(id)") }
        acts.selectText = { id, _ in done.append("select \(id)") }
        let row = try XCTUnwrap(rows.last)
        XCTAssertEqual(row.actions.map(\.name).prefix(3), ["Quote", "Copy text", "Select text…"])
        XCTAssertGreaterThan(row.actions.count, 3, "it has a link")
        for action in row.actions.prefix(3) { action.act() }
        let id = String(row.id.dropFirst(4))
        XCTAssertEqual(done, ["quote \(id)", "copy \(id)", "select \(id)"])
    }
}
