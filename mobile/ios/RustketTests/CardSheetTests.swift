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
        XCTAssertNil(element("card.message"))
        gate.open()
        try await waitUntil("the failure") { self.element("card.failure") != nil }
        XCTAssertNil(element("card.ring"))
        XCTAssertTrue(told == [label("card.failure")], "\(told.count) told")
        server.onCard { _ in
            await again.pass()
            return Self.everything()
        }
        try await waitUntil("it can be tried again") { self.isOn("card.retry") }
        // The rest begins with the ring.
        let clock = stopRests()
        try await press("card.retry")
        try await waitUntil("the ring again") { self.element("card.ring") != nil }
        again.open()
        try await waitUntil("read") { self.element("card.message") != nil }
        try await expectRest("card.message", clock)
        XCTAssertNil(element("card.ring"))
        XCTAssertNil(element("card.failure"))
        XCTAssertTrue(told.count == 2 && told[1] == "Bob", "\(told.count) told")
    }

    func testRetryIsOnlyWhereItHelpsAndOffWhileItWaits() async throws {
        let clock = ManualClock()
        try await openRoom(clock: clock.model)
        server.onCard { _ in throw FfiError.Refused(refusal: .unknownUser) }
        acts.person(.author("u-bob"), "29")
        try await waitUntil("the failure") { self.element("card.failure") != nil }
        XCTAssertNil(element("card.retry"))
        try XCTUnwrap(sheet).close()
        try await nothing("closed")
        server.onCard { _ in throw FfiError.RateLimited(retryAfterMs: 1500) }
        acts.person(.author("u-bob"), "29")
        try await waitUntil("Retry") { self.element("card.retry") != nil }
        XCTAssertFalse(isOn("card.retry"), "it is on too early")
        clock.advance(by: .milliseconds(1500))
        try await waitUntil("it works") { self.isOn("card.retry") }
    }

    /// It comes back under the finger that has tapped it.
    func testRetryRests() async throws {
        try await openRoom()
        server.onCard { _ in throw FfiError.Timeout }
        acts.person(.author("u-bob"), "29")
        try await waitUntil("the first one") { self.isOn("card.retry") }
        let clock = stopRests()
        try await press("card.retry")
        try await waitUntil("asked again") { self.server.cards == 2 && self.people.card?.failure != nil }
        try await waitUntil("Retry") { self.element("card.retry") != nil }
        try await expectRest("card.retry", clock)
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
        try expectAnEdge(try XCTUnwrap(scrollView(in: sheet.view)))
    }

    /// A hyphen of the system's own would read as one of the name's: then it is another person's.
    func testAUserNameIsBrokenWithoutAHyphen() async throws {
        try await openRoom(.accessibilityExtraExtraExtraLarge)
        func height(_ font: Font, _ text: String) -> CGFloat {
            let host = UIHostingController(
                rootView: Text(verbatim: text).font(font).environment(\.dynamicTypeSize, .accessibility5))
            host.safeAreaRegions = []
            return host.sizeThatFits(in: CGSize(width: stage.window.bounds.width - 40, height: 10_000)).height
        }
        /// As high as it is when it may be broken at any letter, which needs no hyphen.
        func free(_ font: Font, _ text: String) -> CGFloat {
            height(font, text.map(String.init).joined(separator: "\u{200B}"))
        }
        /// One that is higher with the system's hyphens.
        func name(_ font: Font, _ start: String) throws -> String {
            let more = "konstantinovna.international"
            let all = (0...more.count).map { "\(start)ekaterina.vorobyova\(more.prefix($0))" }
            return try XCTUnwrap(all.first { free(font, $0) < height(font, $0) }, "the system puts no hyphen here")
        }
        let (user, beside) = (try name(.body, "@"), try name(.title2.bold(), ""))
        try await card(PeopleRecords.card(username: String(user.dropFirst()), name: beside))
        for (text, font) in [(user, Font.body), (beside, .title2.bold())] {
            let shown = try XCTUnwrap(Ear.elements(try XCTUnwrap(sheet).view).first { $0.label == text })
            XCTAssertEqual(shown.object.accessibilityFrame.height, free(font, text), accuracy: 1)
        }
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
        try await waitUntil("it is on") { self.isOn("card.action.ignore") }
        let clock = stopRests()
        try await press("card.action.ignore")
        try await waitUntil("the other one") { self.element("card.action.unignore") != nil && model.takesTap }
        try await expectRest("card.action.unignore", clock)
    }

    /// The line of how it ended moves all that stands below it.
    func testTheButtonsRestWhenALineComes() async throws {
        try await openRoom()
        let model = try await card()
        ofRoom.onMember { _ in throw FfiError.NotConnected }
        try await waitUntil("it is on") { self.isOn("card.report") }
        let clock = stopRests()
        try await press("card.action.ignore")
        try await waitUntil("its end") { self.element("card.said") != nil }
        XCTAssertTrue(model.takesTap, "it is off for another reason")
        try await expectRest("card.report", clock)
    }

    /// Higher than the screen: what is read first is its beginning, also on a turned phone.
    func testALongEndShowsItsBeginning() async throws {
        try await openRoom(.accessibilityExtraExtraExtraLarge)
        try await card()
        ofRoom.onMember { _ in throw FfiError.NotConnected }
        try await press("card.action.ignore")
        try await waitUntil("its end") { self.element("card.said") != nil }
        func top() -> CGFloat? {
            guard let view = sheet?.view, let frame = element("card.said")?.object.accessibilityFrame else {
                return nil
            }
            return frame.minY - view.convert(CGPoint.zero, to: nil).y - view.safeAreaInsets.top
        }
        for turn in [UIInterfaceOrientationMask.portrait, .landscapeRight, .portrait] {
            if turn != .portrait || stage.window.bounds.width > stage.window.bounds.height {
                try await stage.turn(turn)
            }
            try await waitUntil("its beginning, turned \(turn.rawValue)") {
                top().map { (30...90).contains($0) } ?? false
            }
        }
        // Whoever reads something else is not brought there.
        try await stage.turn(.landscapeRight)
        let list = try XCTUnwrap(sheet.flatMap { scroll($0.view) })
        try await waitUntil("its end is out of sight") {
            list.contentOffset.y = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
            return top().map { $0 < -400 } ?? false
        }
        try await stage.turn(.portrait)
        try await Task.sleep(for: .milliseconds(700))
        XCTAssertLessThan(try XCTUnwrap(top()), 0)
    }

    private func scroll(_ view: UIView) -> UIScrollView? {
        if let view = view as? UIScrollView, !(view is UITextView) { return view }
        return view.subviews.lazy.compactMap(scroll).first
    }

    /// As it is drawn, at both heights: the system leaves out the ground of its own button at half height.
    func testTheButtonsHaveAGround() async throws {
        for style in [UIUserInterfaceStyle.light, .dark] {
            try await openRoom()
            stage.window.overrideUserInterfaceStyle = style
            server.onCard { _ in throw FfiError.Timeout }
            acts.person(.author("u-bob"), "29")
            try await waitUntil("Retry") { self.isThere("card.sheet") && self.isOn("card.retry") }
            let traits = UITraitCollection(userInterfaceStyle: style)
            let ground = UIColor(resource: .buttonGround).resolvedColor(with: traits)
            for words in [UIColor(resource: .accent), UIColor(resource: .errorText)] {
                XCTAssertGreaterThanOrEqual(Contrast.of(words.resolvedColor(with: traits), ground), 4.5)
            }
            for isWhole in [false, true] {
                let what = "style \(style.rawValue), whole: \(isWhole)"
                if isWhole {
                    sheet?.sheetPresentationController?.animateChanges {
                        sheet?.sheetPresentationController?.selectedDetentIdentifier = .large
                    }
                }
                try await Task.sleep(for: .seconds(1))
                let frame = try XCTUnwrap(element("card.retry")).object.accessibilityFrame
                let picture = stage.picture()
                let inside = try XCTUnwrap(picture.color(at: CGPoint(x: frame.minX + 40, y: frame.midY)))
                let beside = try XCTUnwrap(picture.color(at: CGPoint(x: frame.midX, y: frame.minY - 6)))
                XCTAssertGreaterThan(Contrast.of(inside, beside), 1.12, what)
                XCTAssertLessThan(Contrast.of(inside, ground), 1.06, what)
            }
            try await stage.close()
            stage = nil
        }
    }

    func testARedButtonThatIsOffIsPaler() async throws {
        try await openRoom()
        try await card()
        let page = try XCTUnwrap(sheet)
        page.sheetPresentationController?.animateChanges {
            page.sheetPresentationController?.selectedDetentIdentifier = .large
        }
        let list = try XCTUnwrap(scroll(page.view))
        try await waitUntil("in sight") {
            list.contentOffset.y = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
            return self.element("card.report").map {
                self.stage.window.bounds.contains($0.object.accessibilityFrame)
            } ?? false
        }
        try await Task.sleep(for: .milliseconds(600))
        /// Of the strongest red in it to its ground.
        func strength() throws -> Double {
            let frame = try XCTUnwrap(element("card.report")).object.accessibilityFrame
            let picture = stage.picture()
            let ground = try XCTUnwrap(picture.color(at: CGPoint(x: frame.minX + 40, y: frame.midY)))
            return stride(from: frame.midX - 40, to: frame.midX + 40, by: 0.5).compactMap {
                picture.color(at: CGPoint(x: $0, y: frame.midY)).map { Contrast.of($0, ground) }
            }.max() ?? 0
        }
        try await waitUntil("it is on") { self.isOn("card.report") }
        let on = try strength()
        XCTAssertGreaterThan(on, 3.5)
        let gate = self.gate()
        ofRoom.onMember { _ in await gate.pass() }
        element("card.action.ignore")?.activate()
        try await waitUntil("it is off") { !self.isOn("card.report") }
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertLessThan(try strength(), on * 0.7)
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
            try await waitUntil("it is on") { self.isOn("card.action.\(action)") }
            _ = stopRests()
            try await press("card.action.\(action)")
            try await waitUntil("asked") { self.alert != nil }
            let question = try XCTUnwrap(model.question)
            let alert = try XCTUnwrap(alert)
            XCTAssertTrue(alert.message == Texts.english.resolve(question.text))
            let yes = try XCTUnwrap(alert.actions.last)
            XCTAssertTrue(yes.title == Texts.english.resolve(question.offer.label))
            XCTAssertEqual(alert.actions.first?.title, Texts.english.resolve(L10n.room_panel_cancel))
            XCTAssertEqual(yes.style, style)
            // On its way to the screen it is off for that alone.
            try await waitUntil("it stands") { !alert.isBeingPresented }
            try await Task.sleep(for: .milliseconds(300))
            XCTAssertFalse(yes.isEnabled, "a second tap would be the yes")
            RestClock.goOn()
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
