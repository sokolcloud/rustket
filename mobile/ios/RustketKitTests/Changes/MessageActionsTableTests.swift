import RustketCore
import XCTest

@testable import RustketKit

/// The menu of a message, its quick reactions and the picker against `mobile/rules/message-actions.json`, the table
/// they share with the Android app.
final class MessageActionsTableTests: XCTestCase {
    /// Entries of the table that nothing here can do yet: an action of the core for one of them brings none. One that
    /// comes goes from here.
    private static let later: Set<String> = [
        "replyThread", "forward", "startDiscussion", "follow", "unfollow", "report", "reportUser",
    ]

    /// By the table's name.
    private static let entries = Dictionary(uniqueKeysWithValues: MenuEntry.allCases.map { ("\($0)", $0) })

    private func entry(_ name: String) throws -> MenuEntry? {
        if Self.later.contains(name) { return nil }
        guard let entry = Self.entries[name] else { throw Unknown(what: "entry") }
        return entry
    }

    func testTheQuickRow() throws {
        XCTAssertEqual(try MessageActionsTable.read().quick.map(\.emoji), QuickRules.emoji)
    }

    func testThePicker() throws {
        let wanted = try MessageActionsTable.read().picker
        XCTAssertEqual(PickerRules.groups.map(\.title.key), wanted.map(\.title))
        XCTAssertEqual(PickerRules.groups.map(\.emoji), wanted.map(\.emoji))
    }

    func testWhichOfARowIsGiven() throws {
        for one in try MessageActionsTable.read().given {
            let row = QuickRules.row(one.reactions, of: one.row)
            XCTAssertEqual(row.map(\.emoji), one.row, one.name)
            XCTAssertEqual(row.map(\.givenKey), one.given, one.name)
        }
    }

    func testWhatATapAsks() throws {
        for one in try MessageActionsTable.read().tap {
            let asks = QuickRules.row(one.reactions, of: [one.emoji]).map(\.change)
            XCTAssertEqual(asks, [.react(key: one.asks, emoji: one.emoji, on: one.on)], one.name)
        }
    }

    func testTheEntriesOfTheMenu() throws {
        let menu = try MessageActionsTable.read().menu
        for one in menu {
            let alone = one.action.map { action in
                let own = RowChoices(quote: action == .quote, copy: false, more: true)
                return MenuRules.menu([action.action], own: own, line: .field).groups
            }
            guard let entry = try entry(one.name) else {
                XCTAssertEqual(alone, [], one.name)
                continue
            }
            XCTAssertEqual(entry.name.key, one.key, one.name)
            XCTAssertEqual(entry.group, one.group, one.name)
            if let alone {
                XCTAssertEqual(alone, [[entry]], one.name)
            } else {
                XCTAssertTrue([.copyText, .selectText].contains(entry), one.name)
            }
        }
        XCTAssertEqual(Set(menu.map(\.name)), Self.later.union(Self.entries.keys))
        XCTAssertEqual(menu.count, Self.later.count + MenuEntry.allCases.count)
    }

    func testAWholeMenu() throws {
        let table = try MessageActionsTable.read()
        let groups = Dictionary(uniqueKeysWithValues: table.menu.map { ($0.name, $0.group) })
        for one in table.entries {
            let own = RowChoices(quote: one.actions.contains(.quote), copy: one.text, more: true)
            let menu = MenuRules.menu(one.actions.map(\.action), own: own, line: .field)
            XCTAssertEqual(Array(menu.groups.joined()), try one.entries.compactMap(entry), one.name)
            XCTAssertEqual(!menu.quick.isEmpty, one.quick, one.name)
            // A line stands wherever the group changes, and nowhere else.
            var last: Int?
            var lines = 0
            for name in one.entries where !Self.later.contains(name) {
                let group = try XCTUnwrap(groups[name], one.name)
                if group != last { lines += 1 }
                last = group
            }
            XCTAssertEqual(menu.groups.count, lines, one.name)
        }
        XCTAssertEqual(Set(table.entries.flatMap(\.actions)), Set(ActionWord.allCases))
    }
}
