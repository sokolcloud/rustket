import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What lies below a card and a report, and what takes them away.
final class PersonOverTests: PersonPageTestCase {
    private var kinds: [(String, () async throws -> Void)] {
        [("the card", { try await self.card() }), ("the report", { try await self.report() })]
    }

    func testNothingBelowCountsAsSeenAndTheEarComesBack() async throws {
        try await openRoom()
        for (what, show) in kinds {
            try await waitUntil("\(what): read before") { self.room.calls.last != "hidden" }
            var heard: [UIView] = []
            Say.heard = { heard.append($0) }
            try await show()
            try await waitUntil("\(what): covered") { self.asked.last == "hidden" }
            try await Task.sleep(for: .milliseconds(1200))
            XCTAssertEqual(asked.last, "hidden", "\(what): read under it")
            XCTAssertTrue(heard.isEmpty, "\(what): the ear was sent below it")
            try await press("sheet.close")
            try await nothing(what)
            try await waitUntil("\(what): the ear is back at the row") {
                heard.last.map { $0 === self.controller.cell("m:29") } ?? false
            }
            try await waitUntil("\(what): read again") { self.room.calls.last?.hasPrefix("shown") ?? false }
        }
    }

    private func isCardComing() -> Bool { over.contains { $0 is HostedPage } }

    func testTheKeyboardComesBackOnlyWhereItWas() async throws {
        for isOpen in [true, false] {
            for index in 0..<2 {
                try await openRoom()
                let (what, show) = kinds[index]
                let page = try XCTUnwrap(stage.page)
                if isOpen {
                    page.field.keyboardType = .asciiCapable
                    try await stage.openKeyboard()
                }
                try await show()
                try await press("sheet.close")
                try await nothing(what)
                if isOpen {
                    try await waitUntil("\(what): the keyboard is back") { page.field.isFirstResponder }
                } else {
                    try await Task.sleep(for: .milliseconds(700))
                    XCTAssertFalse(page.field.isFirstResponder, "\(what): a keyboard that was not there")
                }
                page.field.resignFirstResponder()
                try await stage.close()
                stage = nil
            }
        }
    }

    /// Nearly at the newest message: the keyboard goes and comes back under the card, and no line moves for it.
    func testTheLinesStandStillWhileTheKeyboardIsAway() async throws {
        try await openRoom()
        let page = try XCTUnwrap(stage.page)
        page.field.keyboardType = .asciiCapable
        try await stage.openKeyboard()
        try await scroll(by: -10, frames: 15)
        try await rest()
        let list = controller
        func place(_ id: String) -> CGFloat? {
            list.cell(id).map { $0.convert($0.bounds, to: nil).minY }
        }
        let id = try XCTUnwrap((0..<30).map { "m:\($0)" }.first { (place($0) ?? 0) > 200 })
        let before = try XCTUnwrap(place(id))
        try await card()
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(try XCTUnwrap(place(id)), before, accuracy: 1, "under the card")
        try await press("sheet.close")
        try await nothing("the card")
        try await waitUntil("the keyboard is back") { page.field.isFirstResponder }
        try await Task.sleep(for: .milliseconds(700))
        XCTAssertEqual(try XCTUnwrap(place(id)), before, accuracy: 1, "after it")
        page.field.resignFirstResponder()
    }

    func testAnOpenEditStaysAsItWas() async throws {
        for index in 0..<2 {
            try await openRoom()
            let (what, show) = kinds[index]
            let page = try XCTUnwrap(stage.page)
            room.edits.onSource { _ in "the message" }
            stage.model?.edit("28")
            try await waitUntil("the edit") { page.composer.value.edit?.id == "m:28" && page.field.text != "" }
            page.field.insertText(" more")
            let text = page.field.text
            try await show()
            try await press("sheet.close")
            try await nothing(what)
            XCTAssertTrue(page.composer.value.edit?.id == "m:28" && page.field.text == text, what)
            page.field.resignFirstResponder()
            try await stage.close()
            stage = nil
        }
    }

    /// Each with the card, with its question and with a report.
    func testWhatTakesThemAway() async throws {
        let ends: [(String, () async throws -> Void)] = [
            ("the room is gone", { try self.room.end(.gone) }),
            ("left", { self.stage.app.setPath([], for: "a") }),
            (
                "a sign-out",
                {
                    self.stage.account.set(
                        Records.state(50, id: "a", phase: .signedOut(reason: nil), connection: .offline))
                    try self.stage.account.publish()
                }
            ),
            (
                "another workspace",
                {
                    self.stage.app.select("b")
                    try await waitUntil("the other one") { self.stage.app.selectedAccount?.id == "b" }
                }
            ),
            ("a notification", { self.stage.app.tapped(DeliveredPush(id: "p", date: .now, userInfo: "a random")) }),
            (
                "a link to a room",
                {
                    self.stage.core.onLink { _ in .openRoom(serverId: "a", rid: "random", path: nil, messageId: nil) }
                    self.stage.app.handleLink("rocketchat://x")
                }
            ),
            (
                "a question about a link",
                {
                    self.stage.core.onLink { _ in .otherOrigin(serverId: "a", url: "http://a.example.com") }
                    self.stage.app.handleLink("rocketchat://x")
                }
            ),
        ]
        let question = {
            try await self.card()
            try await self.press("card.action.block")
            try await waitUntil("asked") { self.alert.map { !$0.isBeingPresented } ?? false }
        }
        let shows = kinds + [("the question of a card", question)]
        for (reason, end) in ends {
            for (what, show) in shows {
                stage = try await RoomStage(hasOther: true, push: FakePush(.denied))
                stage.core.onNote { _ in Records.note("a", "random") }
                let rows = (0..<30).map { R.row(R.plain("\($0)")).named("\($0)", atMs: Int64($0) * 1000) }
                room = try await stage.open(Records.timeline(rows))
                try await rest()
                try await show()
                try await end()
                try await nothing("\(what), \(reason)")
                XCTAssertNil(people.over, "\(what), \(reason)")
                try await Task.sleep(for: .milliseconds(500))
                XCTAssertTrue(over.isEmpty, "\(what), \(reason): it comes again")
                XCTAssertTrue(server.deeds.isEmpty && ofRoom.deeds.isEmpty)
                if reason.hasPrefix("a link to") || reason.hasPrefix("a noti") {
                    try await waitUntil("\(reason): the room") {
                        self.stage.app.places.last == .room(rid: "random")
                    }
                }
                try await stage.close()
                stage = nil
            }
        }
    }

    /// The room is left while the sheet is still on its way.
    func testNoneComesAfterItsRoomWasLeft() async throws {
        for ask in [PersonAsk.author("u-bob"), .report] {
            try await openRoom()
            server.shows(Self.everything())
            acts.person(ask, "29")
            try await waitUntil("on its way") { self.isCardComing() }
            stage.app.setPath([], for: "a")
            try await waitUntil("the page is gone") { self.stage.page == nil }
            try await nothing("left")
            try await Task.sleep(for: .milliseconds(700))
            XCTAssertTrue(over.isEmpty, "it has come all the same")
            try await stage.close()
            stage = nil
        }
    }

    func testTheSecondTapOpensNothing() async throws {
        try await openRoom()
        server.shows(Self.everything())
        acts.person(.author("u-bob"), "29")
        acts.person(.author("u-bob"), "29")
        try await waitUntil("the card") { self.isThere("card.sheet") }
        XCTAssertEqual(server.cards, 1)
    }

    func testNothingPrintsThePerson() async throws {
        try await openRoom()
        try await card()
        var out = ""
        dump(try XCTUnwrap(sheet), to: &out)
        dump(people, to: &out)
        for word in ["Bob", "bob", "u-bob", "meeting", "about me"] { XCTAssertFalse(out.contains(word)) }
    }
}
