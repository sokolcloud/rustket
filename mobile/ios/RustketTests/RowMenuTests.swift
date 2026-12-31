import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The menu of a message over the real page: what is read under it, and what moves. No failure names a message.
final class RowMenuTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private func menu(_ number: Int) throws -> MadeMenu {
        try XCTUnwrap(MadeMenu(controller, on: "m:\(number)"), "no menu")
    }

    /// At its end, with sixty messages.
    private func openRoom() async throws {
        try await open(Records.timeline(rows(0..<60)))
        try await expectTold("before")
    }

    private func publish(_ numbers: Range<Int>) async throws {
        try await stage.publish(Records.timeline(rows(numbers), version: room.snapshot().version + 1), in: room)
    }

    private var hidden: Int { room.count("hidden") }

    /// Longer than the page waits between two looks at itself: what must not be told meanwhile would be.
    private func wait() async throws { try await Task.sleep(for: .milliseconds(1200)) }

    // What is read

    /// Without a "hidden" the core keeps the line above the first unread message where it is.
    func testUnderTheMenuNothingIsReadAndTheRoomStaysShown() async throws {
        for isPresented in [true, false] {
            try await openRoom()
            let menu = try menu(59)
            try await menu.open(over: isPresented ? stage.page : nil)
            let calls = asked.count
            try await publish(0..<61)
            XCTAssertTrue(try seen().contains("60"), "it does not stand there")
            try await wait()
            XCTAssertEqual(asked.count, calls, "told under the menu")
            try await menu.close()
            try await waitUntil("told again") { self.told.contains("60") }
            XCTAssertEqual(asked[calls], "renewed")
            XCTAssertEqual(hidden, 0)
            try await expectTold("after the menu")
            try await stage.close()
            stage = nil
        }
    }

    /// The page of "Select text…" is there long before the menu's end is told.
    func testASheetInTheMenusPlaceHidesTheRoom() async throws {
        try await openRoom()
        let menu = try menu(59)
        try await menu.open(over: stage.page)
        try await wait()
        XCTAssertEqual(hidden, 0)
        try await menu.fades()
        let sheet = UIViewController()
        try XCTUnwrap(stage.page).present(sheet, animated: false)
        try await waitUntil("hidden") { self.asked.last == "hidden" }
        let calls = asked.count
        menu.ends()
        try await publish(0..<61)
        try await wait()
        XCTAssertEqual(asked.count, calls, "told under a sheet")
        sheet.dismiss(animated: false)
        try await waitUntil("shown again") { self.told.contains("60") }
        try await expectTold("after the sheet")
    }

    /// The sheet comes in the very turn in which the end is told.
    func testNoViewingBeginsUnderASheet() async throws {
        try await openRoom()
        let menu = try menu(59)
        try await menu.open()
        try await menu.fades()
        let calls = asked.count
        let sheet = UIViewController()
        try XCTUnwrap(stage.page).present(sheet, animated: false)
        menu.ends()
        XCTAssertEqual(Array(asked[calls...]), ["hidden"])
        sheet.dismiss(animated: false)
        try await waitUntil("shown again") { self.told.contains("59") }
    }

    /// Of another message, and of the same one again.
    func testTheLateEndOfOneMenuEndsNoOther() async throws {
        try await openRoom()
        for second in [58, 59] {
            let one = try menu(59)
            try await one.open(over: stage.page)
            try await one.fades()
            let other = try menu(second)
            try await other.open(over: stage.page)
            let calls = asked.count
            one.ends()
            try await wait()
            XCTAssertEqual(asked.count, calls, "the end of the first one was taken for the second one's")
            try await other.close()
            try await waitUntil("told again") { self.told.contains("59") }
        }
        XCTAssertEqual(hidden, 0)
    }

    func testAMovementThatEndsUnderTheMenuDoesNotEndThePause() async throws {
        try await openRoom()
        XCTAssertTrue(controller.scrollViewShouldScrollToTop(list))
        let menu = try menu(59)
        try await menu.open()
        let calls = asked.count
        controller.scrollViewDidScrollToTop(list)
        try await publish(0..<61)
        try await wait()
        XCTAssertEqual(asked.count, calls)
        try await menu.close()
        try await waitUntil("told again") { self.told.contains("60") }
    }

    // A menu whose end nobody tells

    /// The room would never be marked as read again.
    func testTheListIsTakenAwayWithTheMenuOpen() async throws {
        try await openRoom()
        let menu = try menu(59)
        try await menu.open(over: stage.page)
        try room.publish(Records.timeline(version: 10))
        try await waitUntil("no list") { self.stage.controller == nil }
        try await menu.fades()
        try await publish(0..<61)
        try await waitUntil("told again") { self.told.contains("60") }
        try await expectTold("a new list")
        let calls = asked.count
        menu.ends()
        try await wait()
        XCTAssertEqual(asked.count, calls, "a late end changes something")
    }

    func testThePageGoesUnderAnotherWithTheMenuOpen() async throws {
        try await openRoom()
        try await menu(59).open()
        let over = UIViewController()
        over.modalPresentationStyle = .fullScreen
        try XCTUnwrap(stage.window.rootViewController).present(over, animated: false)
        try await waitUntil("hidden") { self.asked.last == "hidden" }
        over.dismiss(animated: false)
        try await waitUntil("told again") { self.told.contains("59") }
        try await expectTold("back again")
    }

    func testTheRoomIsLeftWithTheMenuOpen() async throws {
        try await openRoom()
        try await menu(59).open()
        stage.app.setPath([], for: "a")
        try await waitUntil("the page is gone") { self.stage.controller == nil }
        room = try await stage.open(Records.timeline(rows(0..<60)))
        try await waitUntil("told") { self.told.contains("59") }
    }

    /// It was on screen and is not any more, and the system has said nothing.
    func testAnEndThatIsNeverTold() async throws {
        try await openRoom()
        let menu = try menu(59)
        try await menu.open(over: stage.page)
        try await menu.fades()
        let calls = asked.count
        try await waitUntil("told again") { self.told.contains("59") && self.asked.count > calls }
        XCTAssertEqual(asked[calls], "renewed")
    }

    /// Nothing was presented for it, or nobody told that it had come. No finger moves a list under a menu.
    func testAFingerOnTheListEndsAMenuThatWasNeverSeen() async throws {
        try await openRoom()
        for comes in [true, false] {
            try await menu(59).open(comes: comes)
            try await waitUntil("it lies over nothing") { !self.controller.witness.isMenuUp }
            let calls = asked.count
            controller.scrollViewWillBeginDragging(list)
            letGo()
            try await waitUntil("told again") { self.told.contains("59") && self.asked.count > calls }
            XCTAssertEqual(asked[calls], "renewed")
        }
        XCTAssertEqual(hidden, 0)
    }

    /// The list went while the finger was down.
    func testAMenuOfAListThatIsGonePausesNothing() async throws {
        try await openRoom()
        let menu = try menu(59)
        let old = controller
        try room.publish(Records.timeline(version: 10))
        try await waitUntil("no list") { self.stage.controller == nil }
        try await menu.open()
        try await publish(0..<61)
        XCTAssertFalse(controller === old)
        try await waitUntil("told") { self.told.contains("60") }
    }

    // What moves

    private func goToTheMiddle() async throws {
        controller.scrollViewWillBeginDragging(list)
        list.contentOffset.y /= 2
        letGo()
        try await rest()
    }

    private func anchor() throws -> (line: String, place: CGFloat) {
        let frame = try stage.now()
        let line = try XCTUnwrap(
            frame.lines.filter { $0.key.hasPrefix("m:") && $0.value.lowerBound > frame.free.lowerBound }
                .min { $0.value.lowerBound < $1.value.lowerBound })
        return (line.key, line.value.lowerBound)
    }

    private func expectStill(_ before: (line: String, place: CGFloat), _ what: String, line: UInt = #line) throws {
        let now = try XCTUnwrap(stage.now().lines[before.line], "\(what): it is not there", line: line)
        XCTAssertEqual(now.lowerBound, before.place, accuracy: 0.5, what, line: line)
    }

    func testAMessageThatGoesOutMovesNothingUnderTheMenu() async throws {
        try await openRoom()
        try await goToTheMiddle()
        let (reading, before) = (try XCTUnwrap(stage.model).reading, try anchor())
        reading.sends()
        let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
        try await menu.open()
        reading.sent()
        try await stage.frames(20)
        try expectStill(before, "sent")
        try await menu.close()
        try await stage.frames(20)
        try expectStill(before, "after the menu")
    }

    func testAJumpEndsWithTheMenu() async throws {
        let gate = Gate()
        try await open(Records.timeline(rows(30..<90), more: true, reading: .olderMessages))
        try await rest()
        XCTAssertTrue(told.contains("89"))
        room.onOlder([Records.timeline(rows(0..<90), reading: .firstUnread, first: "5", version: 5)], at: gate)
        let (reading, before) = (try XCTUnwrap(stage.model).reading, try anchor())
        reading.jumpToFirstUnread()
        XCTAssertTrue(reading.isJumping)
        let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
        try await menu.open()
        XCTAssertFalse(reading.isJumping)
        gate.open()
        try await waitUntil("the page") { self.stage.model?.view.lines.contains { $0.id == "m:5" } ?? false }
        try await stage.frames(20)
        try expectStill(before, "a page has come")
        try await menu.close()
        try await stage.frames(20)
        try expectStill(before, "after the menu")
    }

    /// A target that the list had not taken yet, or takes under the menu. Once a choice has closed it the next one counts.
    func testNoTargetIsGoneToUnderTheMenu() async throws {
        try await openRoom()
        try await goToTheMiddle()
        let before = try anchor()
        // A finger rests on the list: what it is to go to waits.
        controller.witness.finger = { 300 }
        controller.go(to: ScrollTarget(number: 900, place: .newest))
        let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
        try await menu.open(over: stage.page)
        controller.witness.finger = { nil }
        try await stage.frames(20)
        try expectStill(before, "one that waited")
        controller.go(to: ScrollTarget(number: 901, place: .newest))
        try await stage.frames(20)
        try expectStill(before, "a new one")
        try await menu.fades()
        controller.go(to: ScrollTarget(number: 902, place: .newest))
        try await stage.frames(20)
        XCTAssertTrue(controller.followsNewest, "a wish after the choice was dropped")
        menu.ends()
    }

    // The menu itself

    func testNoMenuWithoutChoices() async throws {
        let removed = Records.message("60", at: 60_000, body: .removed)
        let hidden = R.row(R.plain("words"), collapsed: .ignoredAuthor).named("61", atMs: 61_000)
        let file = R.row(R.rich(), attachments: [R.file()]).named("62", atMs: 62_000)
        try await open(Records.timeline(rows(0..<60) + [removed, hidden, file]))
        XCTAssertNil(try MadeMenu(controller, on: "m:60"), "a removed message")
        XCTAssertNil(try MadeMenu(controller, on: "m:61"), "one of an ignored author")
        XCTAssertNotNil(try MadeMenu(controller, on: "m:62"))
        XCTAssertNil(try MadeMenu(controller, at: CGPoint(x: 100, y: list.contentSize.height + 50)), "no line")
        expect(try await entries("62"), ["Quote", "Share file"], "it has no text")
        expect(try await entries("59"), ["Quote", "Copy text", "Select text…"])
        try await stage.publish(
            Records.timeline(rows(0..<20), version: 9, send: .readOnly, encrypted: false), in: room)
        try await rest()
        expect(try await entries("19"), ["Copy text", "Select text…"], "nobody can write")
        for line in stage.model?.view.lines ?? [] where !line.isMessage {
            guard controller.cell(line.id) != nil else { continue }
            XCTAssertNil(try MadeMenu(controller, on: line.id), "a line that is no message")
        }
    }

    private func expect(_ entries: [String], _ expected: [String], _ why: String = "", line: UInt = #line) {
        XCTAssertEqual(entries, expected, why, line: line)
    }

    /// Once the core has said that it has nothing more.
    private func entries(_ id: String) async throws -> [String] {
        let menu = try XCTUnwrap(MadeMenu(controller, on: "m:\(id)"))
        let opening = try XCTUnwrap(menu.configuration.identifier as? RowMenu.Opening)
        try await waitUntil("answered") { opening.core.isAnswered }
        let entries = try menu.actions()
        for entry in entries { XCTAssertNotNil(entry.image, "a picture that iOS has not") }
        return entries.map(\.title)
    }

    func testTheMenuKeepsItsMessage() async throws {
        let gate = Gate()
        try await open(Records.timeline(rows(50..<110), more: true))
        try await goToTheMiddle()
        let number = try XCTUnwrap(Int(try anchor().line.dropFirst(2)))
        let menu = try menu(number)
        var chosen: [String] = []
        let acts = controller.drawing.acts
        let quote = acts.quote
        acts.quote = {
            chosen.append($0)
            quote($0, $1)
        }
        try await menu.open(over: stage.page)
        room.onOlder([Records.timeline(rows(0..<110), version: 5)], at: gate)
        gate.open()
        stage.model?.loadOlder()
        try await waitUntil("the page") { self.stage.model?.view.lines.contains { $0.id == "m:5" } ?? false }
        try await stage.frames(5)
        try menu.choose(0)
        XCTAssertEqual(chosen, ["\(number)"])
        let composer = try XCTUnwrap(stage.model).writing.composer
        XCTAssertEqual(composer.quotes.map(\.id), ["\(number)"])
        composer.removeQuote("\(number)")
        // Its cell is another message's by now.
        let left = rows(0..<110).filter { $0.id != "\(number)" }
        try await stage.publish(Records.timeline(left, version: 9), in: room)
        try await stage.frames(5)
        XCTAssertFalse(menu.isClosed, "it is to say that the message is gone")
        try menu.choose(0)
        XCTAssertEqual(chosen, ["\(number)", "\(number)"])
        XCTAssertEqual(composer.quotes.count, 0)
        XCTAssertEqual(stage.app.messages.current?.text, L10n.mobile_refusal_message_gone)
        try await menu.close()
    }

    // Its message is not loaded any more

    /// The timeline begins anew with its newest page, as after a gap in the connection.
    func testTheMenuGoesWithAMessageThatIsNotLoadedAnyMore() async throws {
        for isAnother in [true, false] {
            try await open(Records.timeline(rows(0..<60), more: true))
            try await goToTheMiddle()
            let menu = try menu(try XCTUnwrap(Int(try anchor().line.dropFirst(2))))
            try await menu.open(over: stage.page)
            try await stage.publish(
                Records.timeline(
                    rows(50..<61), epoch: isAnother ? 2 : 1, more: true, version: room.snapshot().version + 1,
                    from: 50_000), in: room)
            XCTAssertTrue(menu.isClosed, "it offers what does nothing")
            // The system has taken the choice already.
            var copies = 0
            Clipboard.heard = { _, _ in copies += 1 }
            defer { Clipboard.heard = nil }
            try menu.choose(1)
            try menu.choose(2)
            XCTAssertEqual(copies, 0)
            XCTAssertNil(stage.model?.selecting)
            XCTAssertNil(stage.app.messages.current, "it is not gone")
            try menu.choose(0)
            XCTAssertNil(stage.app.messages.current)
            let quote = try XCTUnwrap(stage.model?.writing.composer.quotes.first)
            XCTAssertNotNil(quote.atMs)
            XCTAssertNil(quote.words)
            try await menu.close()
            try await stage.close()
            stage = nil
        }
    }

    /// Between the press and the menu.
    func testAMenuThatComesForAMessageThatIsNotLoadedAnyMore() async throws {
        try await open(Records.timeline(rows(0..<60), more: true))
        try await goToTheMiddle()
        let menu = try menu(try XCTUnwrap(Int(try anchor().line.dropFirst(2))))
        try await stage.publish(Records.timeline(rows(50..<60), more: true, version: 5, from: 50_000), in: room)
        try await menu.open()
        XCTAssertTrue(menu.isClosed)
    }

    func testAnOpeningPrintsNothing() async throws {
        try await open(Records.timeline(rows(0..<30) + rows(7_654_321..<7_654_322)))
        let opening = try XCTUnwrap(menu(7_654_321).configuration.identifier as? RowMenu.Opening)
        var text = "\(opening)" + String(reflecting: opening)
        dump(opening, to: &text)
        XCTAssertFalse(text.contains("7654321"))
    }

    // The keyboard goes for the menu and comes back

    private var isKeyboardUp: Bool {
        stage.page.map { $0.view.keyboardLayoutGuide.layoutFrame.height > $0.view.safeAreaInsets.bottom + 100 } ?? false
    }

    private func keyboard(_ isUp: Bool) async throws {
        let field = try XCTUnwrap(stage.page?.field)
        if isUp { XCTAssertTrue(field.becomeFirstResponder()) } else { field.resignFirstResponder() }
        try await waitUntil("the keyboard") { self.isKeyboardUp == isUp && self.stage.page?.isUnderWay == false }
        try await stage.frames(10)
    }

    /// With the keyboard, 120 pt above its end, and message 60 comes below.
    private func openNearTheEnd() async throws -> (line: String, place: CGFloat) {
        try await openRoom()
        try await stage.openKeyboard()
        controller.scrollViewWillBeginDragging(list)
        list.contentOffset.y -= 120
        letGo()
        try await publish(0..<61)
        try await rest()
        XCTAssertFalse(controller.followsNewest)
        XCTAssertFalse(try seen().contains("60"))
        return try anchor()
    }

    /// The list would be moved to its end, and go on with it when the keyboard is back.
    func testNearItsEndTheListKeepsItsPlace() async throws {
        for (what, entry, isMore) in [
            ("no choice", nil, false), ("a message comes", nil, true),
            ("Quote", 0, false), ("Quote, a message", 0, true),
            ("Copy text", 1, false), ("Copy text, a message", 1, true),
        ] as [(String, Int?, Bool)] {
            let before = try await openNearTheEnd()
            let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
            try await menu.open(over: stage.page)
            try await keyboard(false)
            try expectStill(before, "\(what): under the menu")
            if isMore { try await publish(0..<62) }
            if let entry { try menu.choose(entry) }
            try await menu.fades()
            try await keyboard(true)
            try expectStill(before, "\(what): the keyboard is back")
            menu.ends()
            try await expectTold(what)
            try expectStill(before, what)
            XCTAssertFalse(controller.followsNewest, what)
            XCTAssertTrue(toldEver.isDisjoint(with: ["60", "61"]), "\(what): told, and nobody saw it")
            if entry == 0 { XCTAssertEqual(stage.page?.composer.value.quotes.count, 1) }
            stage.page?.field.resignFirstResponder()
            try await stage.close()
            stage = nil
        }
    }

    /// The keyboard is back for a moment, and the page of "Select text…" takes it away again.
    func testThePageOfAChoiceTakesTheKeyboardAgain() async throws {
        let before = try await openNearTheEnd()
        let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
        try await menu.open(over: stage.page)
        try await keyboard(false)
        try await menu.fades()
        try await keyboard(true)
        let sheet = UIViewController()
        try XCTUnwrap(stage.page).present(sheet, animated: false)
        try await keyboard(false)
        menu.ends()
        try await wait()
        try expectStill(before, "under the page of a choice")
        // The keyboard comes with the page's way off the screen.
        sheet.dismiss(animated: true)
        try await keyboard(true)
        try await waitUntil("the page is gone") { sheet.presentingViewController == nil }
        try await expectTold("the page is gone")
        try expectStill(before, "the keyboard is back")
        XCTAssertFalse(controller.followsNewest)
        XCTAssertFalse(toldEver.contains("60"), "told, and nobody saw it")
        stage.page?.field.resignFirstResponder()
    }

    /// By ear there is no menu before it.
    func testThePageOfTheTextKeepsThePlaceWithoutAMenu() async throws {
        let before = try await openNearTheEnd()
        let covered = list.contentInset.bottom
        let id = String(before.line.dropFirst(2))
        controller.drawing.acts.choose(.selectText, id, atMs: try XCTUnwrap(Int64(id)) * 1000)
        XCTAssertNotNil(stage.model?.selecting)
        let page = try XCTUnwrap(stage.page)
        try await waitUntil("the page") {
            page.presentedOver.contains { $0.view.window != nil && !$0.isBeingPresented }
        }
        try await keyboard(false)
        try await wait()
        XCTAssertEqual(list.contentInset.bottom, covered)
        try expectStill(before, "under the page")
        stage.model?.closeOver()
        try await waitUntil("the page is gone") { page.presentedOver.isEmpty }
        try await keyboard(true)
        try await expectTold("the page is gone")
        try expectStill(before, "the keyboard is back")
        XCTAssertFalse(controller.followsNewest)
        XCTAssertFalse(toldEver.contains("60"), "told, and nobody saw it")
        page.field.resignFirstResponder()
        try await waitUntil("its place") { self.list.contentInset.bottom < covered - 100 }
    }

    /// The timeline begins anew under the menu and opens at its end. When the keyboard is back, all lines would drop by
    /// its height and ride up again.
    func testAListThatGoesToItsEndUnderTheMenuKeepsNothing() async throws {
        let before = try await openNearTheEnd()
        let covered = list.contentInset.bottom
        let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
        try await menu.open(over: stage.page)
        try await keyboard(false)
        XCTAssertEqual(list.contentInset.bottom, covered)
        try await stage.publish(
            Records.timeline(rows(0..<61), epoch: 2, version: room.snapshot().version + 1), in: room)
        XCTAssertTrue(controller.followsNewest)
        let page = try XCTUnwrap(stage.page)
        let own = page.view.bounds.height - page.view.safeAreaInsets.bottom - page.composer.frame.minY
        XCTAssertLessThan(own, covered - 100)
        try await waitUntil("the composer's own height") { abs(self.list.contentInset.bottom - own) < 0.5 }
        XCTAssertTrue(controller.witness.isMenuUp && !menu.isClosed, "the menu has gone")
        XCTAssertTrue(controller.followsNewest)
        try await menu.fades()
        try await keyboard(true)
        menu.ends()
        XCTAssertEqual(list.contentInset.bottom, covered)
        XCTAssertTrue(controller.followsNewest)
        page.field.resignFirstResponder()
    }

    /// Nothing stays empty where it was.
    func testWithoutAKeyboardAfterTheMenuTheListTakesItsPlace() async throws {
        for isSheet in [false, true] {
            let before = try await openNearTheEnd()
            let covered = list.contentInset.bottom
            let menu = try menu(try XCTUnwrap(Int(before.line.dropFirst(2))))
            // Over no page: with its end UIKit would give the field the keyboard back.
            try await menu.open()
            try await keyboard(false)
            XCTAssertEqual(list.contentInset.bottom, covered)
            try await menu.fades()
            let sheet = UIViewController()
            if isSheet { try XCTUnwrap(stage.page).present(sheet, animated: false) }
            menu.ends()
            if isSheet {
                try await wait()
                try expectStill(before, "under the page of a choice")
                sheet.dismiss(animated: false)
            }
            try await waitUntil("its place") { self.list.contentInset.bottom < covered - 100 }
            try await expectTold("at its end")
            XCTAssertTrue(controller.followsNewest)
            XCTAssertTrue(told.contains("60"))
            try await stage.close()
            stage = nil
        }
    }

    /// At its end it goes with the composer, as without a menu.
    func testAtItsEndTheListGoesWithTheKeyboard() async throws {
        try await openRoom()
        try await stage.openKeyboard()
        try await rest()
        let covered = list.contentInset.bottom
        let menu = try menu(59)
        try await menu.open(over: stage.page)
        try await keyboard(false)
        XCTAssertLessThan(list.contentInset.bottom, covered - 100)
        XCTAssertTrue(controller.followsNewest)
        try await menu.fades()
        try await keyboard(true)
        menu.ends()
        XCTAssertEqual(list.contentInset.bottom, covered)
        XCTAssertTrue(controller.followsNewest)
        stage.page?.field.resignFirstResponder()
    }

    // A link from outside

    /// The person went to another app with the menu open and taps a link to a message of this very room.
    func testALinkToThisRoomUnderTheMenu() async throws {
        try await openRoom()
        let menu = try menu(59)
        try await menu.open(over: stage.page)
        let (old, model) = (room, stage.model)
        stage.core.onLink { _ in .openRoom(serverId: "a", rid: RoomStage.rid, path: nil, messageId: "5") }
        stage.app.handleLink("rocketchat://room")
        try await waitUntil("opened anew") { self.stage.account.opened.last !== old && self.stage.model !== model }
        try await waitUntil("told to close") { menu.isClosed }
        try await menu.close()
        room = try XCTUnwrap(stage.account.opened.last)
        try await waitUntil("open") { self.stage.model?.phase == .open }
        try await stage.publish(Records.timeline(rows(0..<60)), in: room)
        try await waitUntil("the list is there") { (try? self.seen().contains("5")) == true }
        try await waitUntil("read") { self.told.contains("5") }
    }

    /// What is lifted is a picture of what is on screen: the cell may be another message's in a moment, and all of a
    /// high row would be many screens.
    func testAPictureOfTheRowIsLifted() async throws {
        try await open(Records.timeline(rows(0..<20) + rows(20..<21, lines: 400)))
        let menu = try menu(20)
        let preview = try XCTUnwrap(menu.preview)
        let cell = try XCTUnwrap(controller.cell("m:20"))
        XCTAssertGreaterThan(cell.bounds.height, 2 * list.bounds.height)
        XCTAssertFalse(preview.view.isDescendant(of: cell) || cell.isDescendant(of: preview.view))
        XCTAssertLessThanOrEqual(preview.view.bounds.height, list.bounds.height)
        XCTAssertGreaterThan(preview.view.bounds.height, 100)
        XCTAssertTrue(preview.target.container === list)
    }
}
