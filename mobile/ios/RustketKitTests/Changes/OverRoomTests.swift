import Foundation
import Observation
import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

/// What lies over the messages of a room: one thing at a time, of one message, and no longer than that.
@MainActor
final class OverRoomTests: WritingAppTestCase {
    private func drawn(more: Bool = false) async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await open(Records.message("m", at: 1000, body: R.plain("words")))
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.view.lines.contains(where: \.isMessage) }
        return (model, room)
    }

    private let all: [(String, (RoomModel) -> Void)] = [
        ("the text", { $0.selectText("m") }), ("the menu", { $0.showMenu("m") }),
        ("the picker", { $0.showPicker("m") }),
        ("who reacted", { $0.showWho("m") }), ("the question", { $0.askDelete("m") }),
    ]

    func testEachIsClosedAndGoesWithItsMessageAndItsRoom() async throws {
        let (model, room) = try await drawn()
        var last = 0
        for (index, (what, show)) in all.enumerated() {
            show(model)
            let number = try XCTUnwrap(model.over?.number, what)
            XCTAssertGreaterThan(number, last, "\(what): another number each time")
            last = number
            XCTAssertTrue(app.isRoomCovered, what)
            model.closeOver(number - 1)
            XCTAssertNotNil(model.over, "\(what): the end of an earlier one")
            model.closeOver(number)
            XCTAssertNil(model.over, what)
            show(model)
            // Another revision takes nothing away.
            let version = UInt64(100 + index * 10)
            let row = Records.message("m", at: 1000, revision: version, body: R.plain("words"))
            try room.publish(Records.timeline([row], version: version))
            try await waitUntil("\(what): taken") { model.newest?.version == version }
            XCTAssertNotNil(model.over, what)
            let removed = Records.message("m", at: 1000, revision: version + 1, body: .removed)
            try room.publish(Records.timeline([removed], version: version + 1))
            try await waitUntil("\(what): deleted") { model.over == nil }
            try room.publish(Records.timeline([row], version: version + 2))
            try await waitUntil("\(what): back") { model.newest?.version == version + 2 }
        }
        for (what, show) in all.dropLast() {
            show(model)
            all.last?.1(model)
            guard case .delete? = model.over?.kind else { return XCTFail("\(what): the later one takes its place") }
        }
        leave()
        XCTAssertNil(model.over)
        for (what, show) in all {
            show(model)
            XCTAssertNil(model.over, "\(what): in a room that is gone")
        }
    }

    /// Each write makes the next layout, which may ask for the same again.
    func testToCloseNothingWritesNothing() async throws {
        let (model, _) = try await drawn()
        let written = Counted()
        withObservationTracking {
            _ = (model.over == nil, model.viewer == nil, model.files.handed == nil, model.isCovered, app.isRoomCovered)
        } onChange: {
            written.add()
        }
        model.closeOver()
        XCTAssertEqual(written.count, 0)
        model.selectText("m")
        XCTAssertEqual(written.count, 1, "nobody watches")
    }

    /// The question could not be shown, and what lies over a page that is covered would lie over the other one.
    func testEachGoesForTheQuestionAboutALinkAndUnderAnotherPage() async throws {
        let (model, _) = try await drawn()
        core.onLink { _ in .otherOrigin(serverId: "a", url: "http://a.example.com") }
        for (what, show) in all {
            show(model)
            XCTAssertNotNil(model.over, what)
            app.handleLink("rocketchat://x")
            try await waitUntil("\(what): the question") { app.warning != nil }
            XCTAssertNil(model.over, "\(what): under a question")
            app.dismissWarning()
            show(model)
            XCTAssertNotNil(model.over, what)
            app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .account])
            XCTAssertTrue(app.room("general") === model)
            XCTAssertNil(model.over, "\(what): under another page")
            app.setPath([.room(rid: "general")], for: "a")
        }
    }

    /// By the server's default nothing stays of a deleted message.
    func testEachGoesWithAMessageThatLeavesNoRow() async throws {
        let (model, room) = try await drawn()
        let row = Records.message("m", at: 1000, body: R.plain("words"))
        for (index, (what, show)) in all.enumerated() {
            show(model)
            XCTAssertNotNil(model.over, what)
            let version = UInt64(100 + index * 10)
            try room.publish(Records.timeline([Records.message("n", at: 2000)], version: version))
            try await waitUntil("\(what): gone") { model.newest?.version == version }
            XCTAssertNil(model.over, what)
            try room.publish(Records.timeline([row], version: version + 1))
            try await waitUntil("\(what): back") { model.newest?.version == version + 1 }
        }
    }

    /// After a gap in the connection the timeline begins anew without it. The core does nothing with it then.
    func testWhatAsksSomethingGoesWithTheRowAlone() async throws {
        let (model, room) = try await drawn()
        let stays: Set = ["the text", "who reacted"]
        for (index, (what, show)) in all.enumerated() {
            show(model)
            let version = UInt64(100 + index * 10)
            try room.publish(notLoaded(version))
            try await waitUntil("\(what): begun anew") { model.newest?.version == version }
            XCTAssertFalse(model.isDeleted("m", atMs: 1000))
            XCTAssertEqual(model.over != nil, stays.contains(what), what)
            model.closeOver()
            let row = Records.message("m", at: 1000, revision: version, body: R.plain("words"))
            try room.publish(Records.timeline([row], epoch: version, version: version + 1))
            try await waitUntil("\(what): back") { model.newest?.version == version + 1 }
            try await waitUntil("\(what): drawn") { model.view.epoch == version }
        }
    }

    private func notLoaded(_ version: UInt64) -> TimelineSnapshot {
        Records.timeline(
            [Records.message("z", at: 9000)], epoch: version, more: true, version: version, from: 9000)
    }

    func testNothingIsAskedOfAMessageThatIsNotLoaded() async throws {
        let (model, room) = try await drawn()
        try room.publish(notLoaded(60))
        try await waitUntil("begun anew") { model.newest?.version == 60 }
        func told() -> String? {
            defer { app.messages.current.map { app.messages.close($0.id) } }
            return app.messages.current.map { Texts.english.resolve($0.text) }
        }
        let changes: [(MessageChange, String)] = [
            (.delete, "Delete failed"), (.pin(true), "Pin failed"), (.star(false), "Remove star failed"),
            (.react(key: "x", emoji: nil, on: true), "Add reaction failed"),
        ]
        for (index, (change, said)) in changes.enumerated() {
            XCTAssertFalse(model.change("m", change, atMs: 1000), "change \(index)")
            XCTAssertEqual(told(), said, "change \(index)")
        }
        model.askDelete("m", atMs: 1000)
        XCTAssertEqual(told(), "Delete failed")
        model.showPicker("m", atMs: 1000)
        XCTAssertEqual(told(), "Add reaction failed")
        model.showMenu("m", atMs: 1000)
        XCTAssertNil(model.over)
        XCTAssertTrue(room.calls.allSatisfy { !$0.hasSuffix(" m") || $0 == "shown m" }, "something was asked")
        XCTAssertNil(app.account("a")?.lastDone)
        // The sheet of the menu has closed for these; the list may have none of its lines yet.
        try await waitUntil("drawn") { model.view.lines.contains { $0.id == "m:z" } }
        for (entry, said) in [(MenuEntry.copyText, "Copy text failed"), (.selectText, "Select text failed")] {
            XCTAssertTrue(model.saysLost(entry, "m", atMs: 1000))
            XCTAssertEqual(told(), said)
            XCTAssertFalse(model.saysLost(entry, "z", atMs: 9000), "it is there")
            XCTAssertFalse(model.saysLost(entry, "m", atMs: 9500), "it is deleted")
        }
        for entry in MenuEntry.allCases where ![.copyText, .selectText].contains(entry) {
            XCTAssertFalse(model.saysLost(entry, "m", atMs: 1000), "it says so itself")
        }
        XCTAssertNil(told())
        // Of one that is known to be deleted it is said as before.
        model.askDelete("m", atMs: 9500)
        XCTAssertEqual(told(), Texts.english.resolve(L10n.mobile_refusal_message_gone))
    }

    func testTheYesIsTakenOnceAndOnlyForItsOwnQuestion() async throws {
        let (model, room) = try await drawn()
        let gate = Gate()
        room.onChange { _ in await gate.pass() }
        model.askDelete("m")
        let first = try XCTUnwrap(model.over?.number)
        model.closeOver()
        model.confirmDelete(first)
        XCTAssertEqual(model.state(of: "m").changes, [], "a question that is gone")
        model.askDelete("m")
        let second = try XCTUnwrap(model.over?.number)
        model.confirmDelete(first)
        XCTAssertNotNil(model.over)
        model.confirmDelete(second)
        model.confirmDelete(second)
        XCTAssertNil(model.over)
        XCTAssertTrue(model.state(of: "m").isUnderWay(.delete))
        model.showPicker("m")
        model.confirmDelete(try XCTUnwrap(model.over?.number))
        XCTAssertNotNil(model.over, "the number of something else is no yes")
        gate.open()
        try await waitUntil("done") { model.state(of: "m").changes.isEmpty }
        XCTAssertEqual(room.calls.filter { $0.contains("delete") }.count, 1)
    }

    func testTheEndOfWhoReactedEndsItsModel() async throws {
        let (model, room) = try await drawn()
        room.onWho { _ in WhoReacted(reactions: [], moreReactions: 0) }
        model.showWho("m")
        let who = try XCTUnwrap(model.who)
        try await waitUntil("there") { who.phase != .loading }
        model.showPicker("m")
        who.take(revision: 1234)
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("who m"), 1, "nobody sees it any more")
        model.showWho("m")
        let last = try XCTUnwrap(model.who)
        try await waitUntil("there") { last.phase != .loading }
        leave()
        last.take(revision: 1234)
        try await quietWindow(0.05)
        XCTAssertEqual(room.count("who m"), 2, "its room is gone")
    }

    func testNothingOfItIsPrinted() async throws {
        let (model, _) = try await drawn()
        model.selectText("m")
        var text = "\(try XCTUnwrap(model.over))"
        dump(model.over, to: &text)
        XCTAssertFalse(text.contains("words"))
        XCTAssertFalse(text.contains("\"m\""))
    }

    // The answer about the menu

    func testALateAnswerIsForTheNextOpeningAndTheSheet() async throws {
        let (model, room) = try await drawn()
        let gate = Gate()
        room.onActions { _ in
            await gate.pass()
            return [.pin]
        }
        let first = model.openMenu("m")
        XCTAssertFalse(first.isAnswered)
        model.showMenu("m", with: first)
        guard case .entries(let shown)? = model.over?.kind else { return XCTFail("no sheet") }
        XCTAssertTrue(shown === first, "asked once more")
        gate.open()
        try await waitUntil("answered") { first.isAnswered }
        XCTAssertEqual(room.count("actions m"), 1)
        let hold = Gate()
        room.onActions { _ in
            await hold.pass()
            return [.unpin]
        }
        let next = model.openMenu("m")
        XCTAssertEqual(next.menu.groups.last, [.pin], "as it was answered last")
        XCTAssertFalse(next.isAnswered, "it is asked all the same")
        hold.open()
        try await waitUntil("anew") { next.isAnswered }
        XCTAssertEqual(next.menu.groups.last, [.unpin])
        // A change makes it another message.
        model.change("m", .pin(false))
        XCTAssertEqual(model.openMenu("m").menu.groups, [[.quote], [.copyText, .selectText]])
    }

    func testTheSheetAsksAgainAfterAnError() async throws {
        let (model, room) = try await drawn()
        room.onActions { _ in throw FfiError.NotConnected }
        let first = model.openMenu("m")
        try await waitUntil("refused") { first.isWhole }
        XCTAssertFalse(first.isAnswered)
        XCTAssertNotNil(first.failure)
        room.onActions { _ in [.pin] }
        model.showMenu("m", with: first)
        guard case .entries(let shown)? = model.over?.kind else { return XCTFail("no sheet") }
        try await waitUntil("answered") { shown.isAnswered }
        XCTAssertNil(shown.failure)
        XCTAssertEqual(room.count("actions m"), 2)
    }

    // The list of the sheet

    private func opening() -> MenuOpening {
        MenuOpening("m", MenuRules.menu([], own: RowChoices(quote: true, copy: true, more: true)))
    }

    private let whole = MenuRules.menu(
        [.react, .quote, .reactions, .copyLink, .pin, .delete], own: RowChoices(quote: true, copy: true, more: true))

    func testBeforeTheSheetHasComeItsListIsInOrder() async {
        let opening = opening()
        let list = MenuList(opening)
        XCTAssertTrue(list.isWaiting)
        opening.end(whole)
        XCTAssertFalse(list.isWaiting)
        XCTAssertEqual(list.sections, [.quick(whole.quick)] + whole.groups.map(MenuList.Section.entries))
    }

    func testWhatComesLaterStandsBelow() async {
        let opening = opening()
        let list = MenuList(opening)
        let before = list.sections
        list.seen()
        opening.end(whole)
        XCTAssertEqual(Array(list.sections.prefix(before.count)), before)
        XCTAssertEqual(
            Array(list.sections.dropFirst(before.count)),
            [.quick(whole.quick), .entries([.reactions]), .entries([.copyLink]), .entries([.pin]), .entries([.delete])])
    }

    func testAnErrorStandsInTheSheet() async {
        let opening = opening()
        let list = MenuList(opening)
        let before = list.sections
        list.seen()
        opening.end(failure: L10n.room_timeline_retry)
        XCTAssertEqual(list.failure, L10n.room_timeline_retry)
        XCTAssertEqual(list.sections, before)
        XCTAssertFalse(list.isWaiting)
    }

    /// Late, or ahead of the sheet. That more entries have come is not told.
    func testAnErrorInTheSheetIsToldOnce() async {
        for isLate in [true, false] {
            let opening = opening()
            let list = MenuList(opening)
            var told: [LocalizedText] = []
            if !isLate { opening.end(failure: L10n.room_timeline_retry) }
            // UIKit tells more than once that a page is there.
            for _ in 0..<2 { list.seen { told.append($0) } }
            if isLate { opening.end(failure: L10n.room_timeline_retry) }
            XCTAssertEqual(told, [L10n.room_timeline_retry], "late: \(isLate)")
        }
        let opening = opening()
        let list = MenuList(opening)
        list.seen { _ in XCTFail("nothing has failed") }
        opening.end(whole)
        XCTAssertFalse(list.isWaiting)
    }

    // The question of an edit

    private func edited() async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await drawn()
        model.edit("m")
        try await waitUntil("the edit") { model.writing.edit.isOpen }
        model.writing.edit.typed("new", base: model.writing.edit.version, withWord: nil)
        return (model, room)
    }

    private func isOfEdit(_ over: OverRoom?) -> Bool {
        if case .edit? = over?.kind { return true }
        return false
    }

    func testTheQuestionOfAnEditIsOneOfThem() async throws {
        let (model, _) = try await edited()
        model.endEdit()
        XCTAssertTrue(isOfEdit(model.over))
        XCTAssertTrue(app.isRoomCovered)
        let first = try XCTUnwrap(model.over)
        XCTAssertEqual(first.message, "m")
        // Closing it is a no, and the end of an earlier one is none.
        model.closeOver(first.number)
        XCTAssertNil(model.over)
        XCTAssertNil(model.writing.edit.question)
        XCTAssertTrue(model.writing.edit.isChanged)
        model.endEdit()
        XCTAssertNotEqual(model.over?.number, first.number)
        model.closeOver(first.number)
        XCTAssertNotNil(model.over)
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .account])
        XCTAssertNil(model.over, "under another page")
        XCTAssertNil(model.writing.edit.question)
        app.setPath([.room(rid: "general")], for: "a")
        model.endEdit()
        XCTAssertNotNil(model.over)
        leave()
        XCTAssertNil(model.over, "the page has gone")
    }

    func testTheQuestionOfAnEditWaitsForWhatIsThere() async throws {
        let (model, _) = try await edited()
        for (what, show) in all {
            show(model)
            let number = try XCTUnwrap(model.over?.number, what)
            model.endEdit()
            XCTAssertEqual(model.over?.number, number, what)
            XCTAssertFalse(isOfEdit(model.over), what)
            model.closeOver(number)
            XCTAssertTrue(isOfEdit(model.over), what)
            model.closeOver()
            XCTAssertNil(model.over, what)
        }
    }

    /// The same room was opened again, and has the edit, while the page before slides away.
    func testTheQuestionOfAnEditIsNotOverThePageThatSlidesAway() async throws {
        let (old, _) = try await edited()
        leave()
        let (model, _) = try await drawn()
        XCTAssertTrue(old !== model && old.writing.edit === model.writing.edit)
        model.endEdit()
        XCTAssertTrue(isOfEdit(model.over))
        XCTAssertNil(old.over)
        old.closeOver()
        XCTAssertTrue(isOfEdit(model.over), "its end is no answer")
    }

    /// The model stays until its page has slid away.
    func testARoomThatWasLeftIsNotOneThatHasEnded() async throws {
        let (model, _) = try await drawn()
        XCTAssertFalse(model.isLeft)
        leave()
        XCTAssertTrue(model.isLeft)
        let (other, room) = try await drawn()
        try room.end(.gone)
        try await waitUntil("the end") { other.phase != .open }
        XCTAssertFalse(other.isLeft)
    }

    // What is said of a change

    func testWhatIsSaidOfAChange() async {
        func said(_ change: MessageChange) -> String {
            Texts.english.resolve(ChangeDone(number: 1, rid: "r", message: "m", change: change).said)
        }
        XCTAssertEqual(said(.pin(true)), Texts.english.resolve(L10n.room_timeline_act_pin))
        XCTAssertEqual(said(.delete), Texts.english.resolve(L10n.room_timeline_act_delete))
        XCTAssertEqual(said(.edit("new", base: nil)), Texts.english.resolve(L10n.account_saved))
        XCTAssertNotEqual(
            said(.react(key: "x", emoji: "👍", on: true)), said(.react(key: "x", emoji: "👍", on: false)))
        XCTAssertTrue(said(.react(key: "x", emoji: "👍", on: true)).contains("👍"))
    }
}

private final class Counted: @unchecked Sendable {
    private let lock = NSLock()
    private var number = 0

    var count: Int { lock.withLock { number } }

    func add() { lock.withLock { number += 1 } }
}
