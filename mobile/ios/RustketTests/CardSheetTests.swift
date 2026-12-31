import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The card of a person on screen, and what is done there.
final class CardSheetTests: PersonPageTestCase {
    private func label(_ id: String) -> String? { element(id)?.label }

    override func tearDown() async throws {
        RowClock.phone = nil
        (Say.told, Say.said) = (nil, nil)
        try await super.tearDown()
    }

    func testBeingReadThenFailedThenRead() async throws {
        try await openRoom()
        let (gate, again) = (self.gate(), self.gate())
        server.onCard { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        var told: [String] = []
        Say.told = { told.append($0) }
        acts.person(.author("u-bob"), "29")
        try await waitUntil("the ring") { self.isThere("card.sheet") && self.element("card.ring") != nil }
        XCTAssertEqual(label("card.ring"), Texts.english.resolve(L10n.mobile_details_busy))
        XCTAssertNil(element("card.retry"))
        gate.open()
        try await waitUntil("the failure") { self.element("card.failure") != nil }
        XCTAssertNil(element("card.ring"))
        XCTAssertTrue(told == [label("card.failure")], "\(told.count) told")
        server.onCard { _ in
            await again.pass()
            return Self.everything()
        }
        try await press("card.retry")
        try await waitUntil("the ring again") { self.element("card.ring") != nil }
        again.open()
        try await waitUntil("read") { self.element("card.message") != nil }
        XCTAssertNil(element("card.ring"))
        XCTAssertNil(element("card.failure"))
        XCTAssertTrue(told.count == 2 && told[1] == "Bob", "\(told.count) told")
    }

    func testRetryIsOnlyWhereItHelpsAndOffWhileItWaits() async throws {
        try await openRoom()
        server.onCard { _ in throw FfiError.Refused(refusal: .unknownUser) }
        acts.person(.author("u-bob"), "29")
        try await waitUntil("the failure") { self.element("card.failure") != nil }
        XCTAssertNil(element("card.retry"))
        try XCTUnwrap(sheet).close()
        try await nothing("closed")
        server.onCard { _ in throw FfiError.RateLimited(retryAfterMs: 1500) }
        acts.person(.author("u-bob"), "29")
        try await waitUntil("Retry") { self.element("card.retry") != nil }
        XCTAssertFalse(isOn("card.retry"))
        try await waitUntil("it works") { self.isOn("card.retry") }
    }

    func testEverythingStandsThereInItsOrder() async throws {
        try await openRoom()
        try await card()
        let sheet = try XCTUnwrap(sheet)
        let all = Ear.elements(sheet.view)
        let ids = all.map(\.id).filter { $0.hasPrefix("card.") }
        XCTAssertEqual(
            ids,
            ["card.time", "card.message"]
                + ["setOwner", "removeModerator", "setLeader", "mute", "remove", "ignore", "block"].map {
                    "card.action.\($0)"
                } + ["card.report"])
        let words = all.map(\.label)
        XCTAssertTrue(words.contains("Bob") && words.contains("@bob"))
        // Not by its colour alone.
        let online = Texts.english.resolve(L10n.status_menu_online)
        XCTAssertTrue(words.contains { $0.contains(online) && $0.contains("in a meeting") })
        let owner = Texts.english.resolve(L10n.room_panel_role_owner)
        XCTAssertTrue(words.contains { $0.contains(owner) })
    }

    func testAPartOfTheBioCanBeSelected() async throws {
        try await openRoom()
        try await card()
        func find(_ view: UIView) -> SelectableText? {
            (view as? SelectableText) ?? view.subviews.lazy.compactMap(find).first
        }
        let bio = try XCTUnwrap(sheet.flatMap { find($0.view) })
        XCTAssertTrue(bio.isSelectable && !bio.isEditable && !bio.isScrollEnabled)
        XCTAssertFalse(sequence(first: bio, next: { $0.superview }).contains { $0.accessibilityElementsHidden })
        XCTAssertTrue(bio.text == Self.everything().bio)
        XCTAssertGreaterThanOrEqual(bio.bounds.height, bio.contentSize.height - 0.5, "it is cut")
    }

    func testTheTimeMovesOnWhileTheAppIsInFront() async throws {
        let start = Date(timeIntervalSince1970: 1_767_225_598.5)
        RowClock.phone = .init(now: start)
        try await openRoom()
        try await card()
        let first = try XCTUnwrap(label("card.time"))
        RowClock.phone = .init(now: start + 2)
        try await waitUntil("the next minute") { self.label("card.time") != first }
        let second = label("card.time")
        // Half a second before the one after it.
        stage.shown.phase = .background
        try await Task.sleep(for: .milliseconds(200))
        RowClock.phone = .init(now: start + 61)
        stage.shown.phase = .active
        try await Task.sleep(for: .milliseconds(200))
        stage.shown.phase = .background
        try await Task.sleep(for: .milliseconds(200))
        RowClock.phone = .init(now: start + 62)
        try await Task.sleep(for: .milliseconds(900))
        XCTAssertEqual(label("card.time"), second, "a timer while nobody looks")
        stage.shown.phase = .active
        try await waitUntil("seen again") { self.label("card.time") != second }
    }

    // What is done

    func testOneAtATimeWithTheRingAtItAndTheEndInSight() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await openRoom(size)
            let model = try await card()
            let gate = self.gate()
            ofRoom.onMember { _ in await gate.pass() }
            try await press("card.action.ignore")
            try await waitUntil("under way") { model.underWay == .ignore }
            let busy = Texts.english.resolve(L10n.mobile_details_busy)
            try await waitUntil("the ring") { self.element("card.action.ignore")?.object.accessibilityValue == busy }
            for other in ["card.action.mute", "card.action.block", "card.report"] {
                try await waitUntil("\(other) is off") { !self.isOn(other) }
            }
            element("card.action.mute")?.activate()
            element("card.action.ignore")?.activate()
            try await waitUntil("asked") { !self.ofRoom.deeds.isEmpty }
            XCTAssertTrue(ofRoom.deeds == [.member("u-bob", "bob", .ignore)])
            server.shows(Self.everything(member: PeopleRecords.member(mute: .mute, ignore: .unignore)))
            gate.open()
            try await waitUntil("its end") { self.element("card.said") != nil }
            XCTAssertTrue(label("card.said") == model.said.map { Texts.english.resolve($0.text) })
            try await waitUntil("in sight") { self.isInSight("card.said") }
            try await waitUntil("read again") { self.element("card.action.unignore") != nil && !model.isReading }
            // It stands above what can be done.
            let ids = Ear.elements(try XCTUnwrap(sheet).view).map(\.id)
            let (said, first) = (ids.firstIndex(of: "card.said"), ids.firstIndex { $0.hasPrefix("card.action.") })
            XCTAssertLessThan(try XCTUnwrap(said), try XCTUnwrap(first))
            try await stage.close()
            stage = nil
        }
    }

    /// While the card is read again the person stands there as they were.
    func testThePersonStaysInSightWhileReadAgain() async throws {
        try await openRoom()
        try await card()
        let gate = self.gate()
        server.onCard { _ in
            await gate.pass()
            return Self.everything()
        }
        try await press("card.action.ignore")
        try await waitUntil("read again") { self.element("card.ring") != nil }
        XCTAssertNotNil(element("card.message"))
        XCTAssertFalse(isOn("card.action.ignore"))
        gate.open()
        try await waitUntil("read") { self.element("card.ring") == nil }
    }

    /// "Unignore" comes to the place of "Ignore".
    func testAButtonInTheOthersPlaceRests() async throws {
        try await openRoom()
        let model = try await card()
        server.shows(Self.everything(member: PeopleRecords.member(ignore: .unignore)))
        try await press("card.action.ignore")
        try await waitUntil("the other one") { self.element("card.action.unignore") != nil && model.takesTap }
        let start = ContinuousClock.now
        XCTAssertFalse(isOn("card.action.unignore"), "it takes the second tap")
        try await waitUntil("it works") { self.isOn("card.action.unignore") }
        XCTAssertGreaterThan(start.duration(to: .now), .milliseconds(400))
    }

    func testAFailureSaysSoWithoutItsColour() async throws {
        try await openRoom()
        try await card()
        ofRoom.onMember { _ in throw FfiError.NotConnected }
        try await press("card.action.ignore")
        try await waitUntil("its end") { self.people.card?.said?.isError == true && self.element("card.said") != nil }
        XCTAssertTrue(label("card.said") == people.card?.said.map { Texts.english.resolve($0.text) })
        try await waitUntil("in sight") { self.isInSight("card.said") }
    }

    // The question

    func testTheQuestionHasTheActionsNameAndIsOneTapOnly() async throws {
        try await openRoom()
        let model = try await card()
        for (action, style) in [(MemberAction.remove, UIAlertAction.Style.destructive), (.mute, .default)] {
            try await press("card.action.\(action)")
            try await waitUntil("asked") { self.alert != nil }
            let question = try XCTUnwrap(model.question)
            let alert = try XCTUnwrap(alert)
            XCTAssertTrue(alert.message == Texts.english.resolve(question.text))
            let yes = try XCTUnwrap(alert.actions.last)
            XCTAssertTrue(yes.title == Texts.english.resolve(question.offer.label))
            XCTAssertEqual(alert.actions.first?.title, Texts.english.resolve(L10n.room_panel_cancel))
            XCTAssertEqual(yes.style, style)
            XCTAssertFalse(yes.isEnabled, "a second tap would be the yes")
            try await say(yes: false)
            try await waitUntil("it has gone") { self.alert == nil }
            XCTAssertNil(model.question)
            XCTAssertTrue(server.deeds.isEmpty && ofRoom.deeds.isEmpty)
            XCTAssertTrue(isThere("card.sheet"))
        }
        try await press("card.action.remove")
        try await say(yes: true)
        try await waitUntil("done") { self.ofRoom.deeds == [.member("u-bob", "bob", .remove)] }
        try await waitUntil("it has gone") { self.alert == nil }
    }

    func testTheQuestionGoesWithItsCard() async throws {
        try await openRoom()
        try await card()
        try await press("card.action.block")
        try await waitUntil("asked") { self.alert.map { !$0.isBeingPresented } ?? false }
        stage.app.closePeople()
        try await nothing("the card has gone")
        XCTAssertTrue(server.deeds.isEmpty && ofRoom.deeds.isEmpty)
    }

    // The ways on

    func testMessageLeadsToTheRoomOnceTheCardHasGone() async throws {
        try await openRoom()
        try await card(PeopleRecords.card())
        server.onOpen { _ in Records.timeline(rid: "d-bob", kind: .direct) }
        try await press("card.message")
        try await waitUntil("the room") { self.stage.app.places.last == .room(rid: "d-bob") }
        try await nothing("the card")
        XCTAssertTrue(server.deeds == [.open("bob")])
    }

    func testOneselfHasNothingToTap() async throws {
        try await openRoom()
        try await card(PeopleRecords.card(isMe: true, canMessage: false))
        let buttons = Ear.elements(try XCTUnwrap(sheet).view).filter { $0.object.accessibilityTraits.contains(.button) }
        XCTAssertEqual(buttons.map(\.id), ["sheet.close"])
    }

    func testClosedByItsButton() async throws {
        try await openRoom()
        try await card()
        var heard: [UIView] = []
        Say.heard = { heard.append($0) }
        try await press("sheet.close")
        try await nothing("closed")
        XCTAssertNil(people.over)
        try await waitUntil("the ear is back at the row") {
            heard.last.map { $0 === self.controller.cell("m:29") } ?? false
        }
    }
}
