import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The sheets and the question over the real page of a room. No failure names a message.
final class RoomOverTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private var copies: [(words: String, staysHere: Bool)] = []

    override func setUp() async throws {
        try await super.setUp()
        Clipboard.heard = { [unowned self] in copies.append(($0.words, $0.staysHere)) }
    }

    override func tearDown() async throws {
        Clipboard.heard = nil
        try await super.tearDown()
    }

    private var acts: TimelineActs { controller.drawing.acts }
    private var over: [UIViewController] { stage.window.rootViewController?.presentedOver ?? [] }
    private var alert: UIAlertController? { over.lazy.compactMap { $0 as? UIAlertController }.first }

    private func openRoom(_ size: UIContentSizeCategory = .large) async throws {
        let last = R.row(R.plain("words"), reactions: [R.reaction("👍", key: ":+1:")])
        try await open(Records.timeline(rows(0..<29) + [last.named("29", atMs: 29_000)]), size)
        room.onActions { _ in [.react, .quote, .reactions, .copyLink, .pin, .markUnread, .delete] }
        room.onWho { _ in WhoReacted(reactions: [Self.users("👍", 40)], moreReactions: 0) }
    }

    nonisolated private static func users(
        _ emoji: String, _ count: Int, mine: Bool = false, key: String? = nil, more: UInt32 = 0
    ) -> ReactionUsers {
        ReactionUsers(
            key: key ?? ":\(emoji):", emoji: emoji, imageUrl: nil, count: UInt32(count), mine: mine,
            users: (0..<count).map { Reactor(username: "user\($0)", name: "Person \($0)", avatarUrl: "") },
            moreUsers: more)
    }

    private func isThere(_ id: String) -> Bool {
        over.contains {
            $0.viewIfLoaded?.accessibilityIdentifier == id && $0.view.window != nil && !$0.isBeingPresented
                && !$0.isBeingDismissed
        }
    }

    private func element(_ id: String) -> Ear.Element? {
        over.last.flatMap { Ear.element(id, in: $0.view) }
    }

    private func press(_ id: String, line: UInt = #line) async throws {
        try await waitUntil(id, line: line) {
            if self.element(id) != nil { return true }
            // The list makes only the rows that are on screen.
            if let list = self.over.last.flatMap({ Self.scroll($0.view) }) {
                list.contentOffset.y = max(0, list.contentSize.height - list.bounds.height)
            }
            return false
        }
        element(id)?.activate()
    }

    private func nothing(_ what: String, line: UInt = #line) async throws {
        try await waitUntil("\(what): nothing lies over it", line: line) { self.over.isEmpty }
    }

    /// Goes on in the turn in which it is so: a wait that sleeps would come too late.
    private func atOnce(_ isSo: () -> Bool) async {
        let end = ContinuousClock.now + .seconds(10)
        while !isSo(), .now < end { await Task.yield() }
    }

    private var kinds: [(String, () -> Void, () -> Bool)] {
        [
            ("the menu", { self.acts.more("29", 29_000, nil) }, { self.isThere("sheet.menu") }),
            ("the picker", { self.acts.pick("29", 29_000) }, { self.isThere("sheet.picker") }),
            ("who reacted", { self.acts.showWho("29") }, { self.isThere("sheet.reacted") }),
            (
                "the question", { self.acts.choose(.delete, "29", atMs: 29_000) },
                { self.alert.map { $0.view.window != nil && !$0.isBeingPresented } ?? false }
            ),
        ]
    }

    func testTheListIsCoveredUnderEachAndReadAgainAfterIt() async throws {
        try await openRoom()
        for (what, show, isThere) in kinds {
            try await waitUntil("\(what): read before") { self.room.calls.last != "hidden" }
            show()
            try await waitUntil(what) { isThere() }
            try await waitUntil("\(what): covered") { self.asked.last == "hidden" }
            // Longer than the page waits between two looks at itself.
            try await Task.sleep(for: .milliseconds(1200))
            XCTAssertEqual(asked.last, "hidden", "\(what): read under it")
            var heard: [UIView] = []
            Say.heard = { heard.append($0) }
            stage.model?.closeOver()
            try await nothing(what)
            try await waitUntil("\(what): the ear is back at the row") {
                heard.last.map { $0 === self.controller.cell("m:29") } ?? false
            }
            try await waitUntil("\(what): read again") { self.room.calls.last?.hasPrefix("shown") ?? false }
        }
    }

    func testEachGoesWithItsMessage() async throws {
        for index in 0..<4 {
            try await openRoom()
            let (what, show, isThere) = kinds[index]
            show()
            try await waitUntil(what) { isThere() }
            try await stage.publish(Records.timeline(rows(0..<29), version: 9), in: room)
            try await nothing(what)
            XCTAssertNotNil(stage.controller, "the room has gone too")
            try await stage.close()
            stage = nil
        }
    }

    func testEachGoesWithItsRoomAndForAWarning() async throws {
        let ends: [(String, () throws -> Void)] = [
            ("the room is gone", { try self.room.end(.gone) }),
            ("left", { self.stage.app.setPath([], for: "a") }),
            (
                "a question about a link",
                {
                    self.stage.core.onLink { _ in .otherOrigin(serverId: "a", url: "http://a.example.com") }
                    self.stage.app.handleLink("rocketchat://x")
                }
            ),
        ]
        for (reason, end) in ends {
            for index in 0..<4 {
                try await openRoom()
                let (what, show, isThere) = kinds[index]
                show()
                try await waitUntil(what) { isThere() }
                try end()
                try await nothing("\(what), \(reason)")
                try await stage.close()
                stage = nil
            }
        }
    }

    /// The room is left while it is still on its way: it would lie over the rooms.
    func testNoneComesAfterItsRoomWasLeft() async throws {
        for index in 0..<4 {
            try await openRoom()
            let (what, show, _) = kinds[index]
            show()
            XCTAssertEqual(over.map(\.isBeingPresented), [true], "\(what): it is on its way")
            stage.app.setPath([], for: "a")
            try await waitUntil("\(what): the page is gone") { self.stage.page == nil }
            try await nothing(what)
            try await Task.sleep(for: .milliseconds(700))
            XCTAssertTrue(over.isEmpty, "\(what): it has come all the same")
            try await stage.close()
            stage = nil
        }
    }

    /// Another room takes the place of this one without a slide. An alert that is on its way takes no word to go.
    func testAQuestionOnItsWayGoesWithARoomThatIsReplaced() async throws {
        try await openRoom()
        let page = try XCTUnwrap(stage.page)
        acts.choose(.delete, "29", atMs: 29_000)
        let question = try XCTUnwrap(alert)
        stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")])
        await atOnce { stage.page !== page }
        XCTAssertTrue(question.isBeingPresented, "it was there before the room went")
        try await waitUntil("it is gone") { question.presentingViewController == nil }
        try await Task.sleep(for: .milliseconds(700))
        XCTAssertNil(question.presentingViewController)
        XCTAssertTrue(over.isEmpty)
    }

    func testNothingOpensOverSomethingElse() async throws {
        try await openRoom()
        acts.pick("29", 29_000)
        try await waitUntil("the picker") { self.isThere("sheet.picker") }
        let number = stage.model?.over?.number
        for (what, show, _) in kinds {
            show()
            XCTAssertEqual(stage.model?.over?.number, number, what)
        }
        acts.selectText("29", 29_000)
        acts.chip(ReactionChip(key: ":+1:", emoji: "👍", isCustom: false, count: "1", isMine: false), "29")
        XCTAssertEqual(stage.model?.over?.number, number)
        XCTAssertEqual(stage.model?.state(of: "29").changes, [])
        XCTAssertTrue(isThere("sheet.picker"))
    }

    /// By ear, without a menu before it. Near its end the list would be moved there without the keyboard.
    func testTheListKeepsItsPlaceUnderEach() async throws {
        try await openRoom()
        try await stage.openKeyboard()
        controller.scrollViewWillBeginDragging(list)
        list.contentOffset.y -= 30
        letGo()
        try await rest()
        XCTAssertFalse(controller.followsNewest)
        let page = try XCTUnwrap(stage.page)
        func isKeyboardUp() -> Bool {
            page.view.keyboardLayoutGuide.layoutFrame.height > page.view.safeAreaInsets.bottom + 100
        }
        for (what, show, isThere) in kinds {
            let before = try stage.now().lines
            show()
            try await waitUntil(what) { isThere() }
            try await stage.frames(20)
            stage.model?.closeOver()
            try await nothing(what)
            try await waitUntil("\(what): the keyboard") { isKeyboardUp() && !page.isUnderWay }
            try await rest()
            let after = try stage.now().lines
            let moved = before.compactMap { id, place in after[id].map { abs($0.lowerBound - place.lowerBound) } }
            XCTAssertGreaterThan(moved.count, 2, what)
            XCTAssertLessThan(moved.max() ?? 0, 1.5, "\(what): the lines have moved")
        }
        page.field.resignFirstResponder()
    }

    /// Of the largest words half a screen has hardly a line.
    func testASheetIsHighForLargeWords() async throws {
        for (size, isWhole) in [(UIContentSizeCategory.large, false), (.accessibilityExtraExtraExtraLarge, true)] {
            try await openRoom(size)
            for (what, show, isThere) in kinds.dropLast() {
                show()
                try await waitUntil(what) { isThere() }
                let height = try XCTUnwrap(over.last?.view).bounds.height / stage.window.bounds.height
                XCTAssertEqual(height > 0.75, isWhole, "\(what), \(size.rawValue)")
                stage.model?.closeOver()
                try await nothing(what)
            }
            try await stage.close()
            stage = nil
        }
    }

    /// Its yes comes under the finger that has just chosen "Delete".
    func testTheYesToDeleteWaitsAndIsTakenOnce() async throws {
        try await openRoom()
        let clock = stopRests()
        acts.choose(.delete, "29", atMs: 29_000)
        try await waitUntil("the question") { self.alert.map { !$0.isBeingPresented } ?? false }
        let yes = try XCTUnwrap(alert?.actions.last)
        XCTAssertEqual(alert?.actions.map(\.title), ["Cancel", "Delete"])
        XCTAssertEqual(yes.style, .destructive)
        XCTAssertFalse(yes.isEnabled)
        clock.advance(by: QuestionGate.delay - .milliseconds(1))
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertFalse(yes.isEnabled, "it works too early")
        RestClock.goOn()
        try await waitUntil("it works") { yes.isEnabled }
        let number = try XCTUnwrap(stage.model?.over?.number)
        stage.model?.confirmDelete(number)
        stage.model?.confirmDelete(number)
        try await waitUntil("deleted") { self.room.calls.contains { $0.hasPrefix("delete") } }
        try await nothing("the question")
        XCTAssertEqual(room.calls.count { $0.hasPrefix("delete") }, 1)
    }

    /// Something else lies over the question meanwhile.
    func testTheYesWorksOnlyInSight() async throws {
        try await openRoom()
        acts.choose(.delete, "29", atMs: 29_000)
        let question = try XCTUnwrap(alert)
        try await waitUntil("the question") { question.view.window != nil && !question.isBeingPresented }
        let yes = try XCTUnwrap(question.actions.last)
        try await waitUntil("it works") { yes.isEnabled }
        let other = UIViewController()
        other.modalPresentationStyle = .overFullScreen
        question.present(other, animated: false)
        try await waitUntil("something over it") { question.presentedViewController === other }
        try await waitUntil("it rests") { !yes.isEnabled }
        try await Task.sleep(for: QuestionGate.delay + .milliseconds(400))
        XCTAssertFalse(yes.isEnabled, "nobody has seen it")
        _ = stopRests()
        other.dismiss(animated: false)
        try await waitUntil("in sight again") { question.presentedViewController == nil }
        XCTAssertFalse(yes.isEnabled)
        RestClock.goOn()
        try await waitUntil("it works again") { yes.isEnabled }
    }

    // Where VoiceOver goes after "Delete"

    /// As the finger does it.
    private func sayYes() throws {
        let yes = try XCTUnwrap(alert?.actions.last)
        typealias Handler = @convention(block) (UIAlertAction) -> Void
        let handler = try XCTUnwrap(yes.value(forKey: "handler")) as AnyObject
        unsafeBitCast(handler, to: Handler.self)(yes)
    }

    /// The lines that VoiceOver is sent to. `standsOn`: where it is when the message goes; `isQuick`: that goes while
    /// the question is still on screen; `waits`: longer than VoiceOver needs to arrive where it was sent.
    private func deletion(standsOn line: String?, isQuick: Bool = false, waits: Bool = true) async throws -> [String] {
        try await openRoom()
        let (room, gate, left) = (room!, Gate(), rows(0..<29))
        defer { gate.open() }
        room.onChange { call in
            guard call.hasPrefix("delete") else { return }
            await gate.pass()
            try room.publish(Records.timeline(left, version: 60))
        }
        var heard: [String] = []
        Say.heard = { [unowned self] view in
            heard.append((0..<30).first { view === self.controller.cell("m:\($0)") }.map(String.init) ?? "nothing")
        }
        Say.standing = { [unowned self] in line.flatMap { Ear.element("row.\($0)", in: self.stage.window)?.object } }
        if !waits {
            let now = ContinuousClock.now
            acts.now = { now }
        }
        acts.choose(.delete, "29", atMs: 29_000)
        try await waitUntil("the question") { self.alert.map { !$0.isBeingPresented } ?? false }
        if isQuick {
            gate.open()
            // The question takes ten times as long to go: a slow machine looks in time.
            stage.window.layer.speed = 0.1
        }
        try sayYes()
        if isQuick {
            try await waitUntil("it has gone") { self.controller.cell("m:29") == nil }
            XCTAssertFalse(over.isEmpty, "not under the question")
            stage.window.layer.speed = 1
        }
        try await nothing("the question")
        if !isQuick {
            try await waitUntil("back at its row") { heard == ["29"] }
            if waits { try await Task.sleep(for: .milliseconds(1100)) }
            gate.open()
            try await waitUntil("it has gone") { self.controller.cell("m:29") == nil }
        }
        try await stage.frames(30)
        // Whatever comes and goes later.
        try await stage.publish(Records.timeline(rows(0..<28), version: 61), in: room)
        try await stage.frames(30)
        try await stage.close()
        stage = nil
        return heard
    }

    func testAfterADeletionTheEarGoesToTheNeighbour() async throws {
        let slow = try await deletion(standsOn: "29")
        XCTAssertEqual(slow, ["29", "28"])
        let elsewhere = try await deletion(standsOn: "27")
        XCTAssertEqual(elsewhere, ["29"], "it had gone on")
        let onItsWay = try await deletion(standsOn: nil, waits: false)
        XCTAssertEqual(onItsWay, ["29", "28"], "it had not arrived at the row")
    }

    /// The row goes while the question is still on its way off the screen.
    func testAfterAQuickDeletionTheEarGoesToTheNeighbour() async throws {
        let quick = try await deletion(standsOn: nil, isQuick: true)
        XCTAssertEqual(quick, ["28"])
    }

    // The sheet of the menu

    func testTheMoreOfTheRowOpensTheMenuAndAnEntryClosesItFirst() async throws {
        try await openRoom()
        let more = try XCTUnwrap(
            Ear.element("row.29", in: stage.window)?.actions.first { $0.name == "More" }, "the row has no such action")
        more.act()
        try await waitUntil("the sheet") { self.isThere("sheet.menu") }
        try await waitUntil("answered") { self.element("quick.0") != nil }
        for id in ["quick.0", "quick.more", "menu.quote", "menu.reactions", "menu.copyText"] {
            let element = try XCTUnwrap(element(id), id).object
            XCTAssertGreaterThanOrEqual(element.accessibilityFrame.height, 43.5, id)
            XCTAssertGreaterThanOrEqual(element.accessibilityFrame.width, 43.5, id)
        }
        try await press("menu.pin")
        XCTAssertEqual(stage.model?.state(of: "29").changes.count, 0, "before the sheet has gone")
        try await waitUntil("pinned") { self.room.calls.contains { $0.hasPrefix("pin") } }
        try await nothing("an entry")
    }

    /// Something of the app has come over the page just then: what was chosen would be done under it. The page may have
    /// heard of the sheet's end before the other one is there, and rightly does then what was chosen: the scene begins
    /// anew.
    func testAChoiceIsNotDoneUnderSomethingElse() async throws {
        for round in 1...6 {
            try await openRoom()
            acts.more("29", 29_000, nil)
            try await waitUntil("the sheet") { self.isThere("sheet.menu") && self.element("quick.0") != nil }
            let sheet = try XCTUnwrap(over.first)
            let root = try XCTUnwrap(stage.window.rootViewController)
            let other = UIViewController()
            other.modalPresentationStyle = .overFullScreen
            try await press("menu.pin")
            // In the same turn in which the sheet has left the screen.
            await atOnce { sheet.presentingViewController == nil }
            root.present(other, animated: false)
            XCTAssertTrue(other.presentingViewController === root)
            let isDoneBefore =
                stage.model?.state(of: "29").changes.isEmpty != true || room.calls.contains { $0.hasPrefix("pin") }
            if !isDoneBefore { try await Task.sleep(for: .milliseconds(500)) }
            other.dismiss(animated: false)
            try await nothing("the other")
            if !isDoneBefore {
                try await Task.sleep(for: .milliseconds(300))
                XCTAssertTrue(room.calls.allSatisfy { !$0.hasPrefix("pin") })
                return
            }
            print("the choice was done before the other page came, round \(round)")
            try await stage.close()
            stage = nil
        }
        XCTFail("each time the choice was done before the other page came")
    }

    /// The room begins anew while the sheet closes, and has no list yet.
    func testAChoiceThatFindsNoListIsNotLostWithoutAWord() async throws {
        for (entry, said) in [
            ("menu.pin", "Pin failed"), ("menu.delete", "Delete failed"), ("menu.reactions", "Who reacted failed"),
            ("menu.copyText", "Copy text failed"), ("menu.selectText", "Select text failed"),
            ("menu.edit", "Edit failed"), ("quick.0", "Add reaction failed"), ("quick.more", "Add reaction failed"),
        ] {
            try await openRoom()
            if entry == "menu.edit" { room.onActions { _ in [.react, .edit] } }
            acts.more("29", 29_000, nil)
            try await waitUntil("the sheet") { self.isThere("sheet.menu") && self.element("quick.0") != nil }
            try await press(entry)
            // The server refuses the first page of the new timeline.
            try room.publish(
                Records.timeline(
                    [], epoch: 2, loaded: false, body: .waitingKeys, version: 90, encrypted: true))
            try await waitUntil("\(entry): no list") { self.stage.page != nil && self.stage.page?.timeline == nil }
            try await nothing(entry)
            try await waitUntil("\(entry): told") { self.stage.app.messages.current != nil }
            XCTAssertEqual(
                stage.app.messages.current.map { stage.shown.texts.resolve($0.text) }, said, entry)
            XCTAssertNil(stage.model?.over, entry)
            try await stage.close()
            stage = nil
        }
    }

    /// An error is told when it comes, and not once the sheet has gone.
    func testAnErrorInTheSheetOfTheMenuIsTold() async throws {
        for isClosed in [false, true] {
            try await openRoom()
            let gate = Gate()
            defer { gate.open() }
            room.onActions { _ in
                await gate.pass()
                throw FfiError.NotConnected
            }
            var said: [LocalizedText] = []
            Say.said = { said.append($0) }
            acts.more("29", 29_000, nil)
            try await waitUntil("the sheet") { self.isThere("sheet.menu") }
            try await stage.frames(10)
            XCTAssertEqual(said, [])
            if isClosed { stage.model?.closeOver() }
            gate.open()
            if !isClosed { try await waitUntil("told") { !said.isEmpty } }
            try await stage.frames(30)
            XCTAssertEqual(said, isClosed ? [] : [Sentences.inRoom(FfiError.NotConnected)])
            try await stage.close()
            stage = nil
        }
    }

    func testTheSheetGrowsDownwards() async throws {
        try await openRoom()
        let gate = Gate()
        defer { gate.open() }
        room.onActions { _ in
            await gate.pass()
            return [.react, .quote, .pin]
        }
        acts.more("29", 29_000, nil)
        try await waitUntil("the sheet") { self.isThere("sheet.menu") && self.element("menu.selectText") != nil }
        try await stage.frames(10)
        let ids = ["menu.quote", "menu.copyText", "menu.selectText"]
        let before = ids.map { element($0)?.object.accessibilityFrame }
        gate.open()
        try await waitUntil("the rest") { self.element("menu.pin") != nil || self.element("quick.0") != nil }
        try await stage.frames(20)
        XCTAssertEqual(ids.map { element($0)?.object.accessibilityFrame }, before)
        let first = try XCTUnwrap(element("quick.0")).object.accessibilityFrame
        XCTAssertGreaterThan(first.minY, try XCTUnwrap(before[2]).maxY)
    }

    func testFromTheMenuToTheNextSheetAndTheQuestion() async throws {
        try await openRoom()
        for (entry, isThere) in [
            ("menu.reactions", { self.isThere("sheet.reacted") }), ("quick.more", { self.isThere("sheet.picker") }),
            ("menu.selectText", { self.stage.model?.selecting != nil && self.over.count == 1 }),
            ("menu.delete", { self.alert != nil }),
        ] as [(String, () -> Bool)] {
            acts.more("29", 29_000, nil)
            try await waitUntil("the sheet") { self.isThere("sheet.menu") }
            try await press(entry)
            try await waitUntil(entry) { isThere() }
            XCTAssertEqual(over.count, 1)
            stage.model?.closeOver()
            try await nothing(entry)
        }
    }

    private static func scroll(_ view: UIView) -> UIScrollView? {
        (view as? UIScrollView) ?? view.subviews.lazy.compactMap(scroll).first
    }

    // The picker

    func testWhatIsGivenIsSelectedInThePicker() async throws {
        let last = R.row(R.plain("words"), reactions: [R.reaction("😃", mine: true, key: ":smiley:")])
        try await open(Records.timeline(rows(0..<29) + [last.named("29", atMs: 29_000)]))
        acts.pick("29", 29_000)
        try await waitUntil("the picker") { self.isThere("sheet.picker") && self.element("emoji.0.3") != nil }
        let given = try (0..<4).map {
            try XCTUnwrap(element("emoji.0.\($0)")).object.accessibilityTraits.contains(.selected)
        }
        XCTAssertEqual(given, [false, true, false, false])
    }

    func testOneTapInThePickerReactsAndCloses() async throws {
        try await openRoom()
        acts.pick("29", 29_000)
        try await waitUntil("the picker") { self.isThere("sheet.picker") && self.element("emoji.0.3") != nil }
        let one = try XCTUnwrap(element("emoji.0.3")).object
        XCTAssertGreaterThanOrEqual(min(one.accessibilityFrame.width, one.accessibilityFrame.height), 43.9)
        let headings = Ear.elements(try XCTUnwrap(over.last).view).filter {
            $0.object.accessibilityTraits.contains(.header)
        }
        XCTAssertGreaterThan(headings.count, 0)
        element("emoji.0.3")?.activate()
        element("emoji.0.4")?.activate()
        try await nothing("the picker")
        try await waitUntil("reacted") { self.room.calls.contains { $0.contains("react ") } }
        XCTAssertEqual(room.calls.count { $0.contains("react ") }, 1)
    }

    // Who reacted

    func testWhoReactedWaitsFailsAndComes() async throws {
        try await openRoom()
        room.onWho { _ in throw FfiError.NotConnected }
        acts.showWho("29")
        try await press("reacted.retry")
        room.onWho { _ in WhoReacted(reactions: [Self.users("👍", 3)], moreReactions: 0) }
        try await waitUntil("asked twice") { self.room.count("who 29") == 2 }
        if element("reacted.0") == nil {
            try await waitUntil("there or refused again") {
                self.element("reacted.0") != nil || self.element("reacted.retry") != nil
            }
            if element("reacted.0") == nil { try await press("reacted.retry") }
        }
        try await waitUntil("there") { self.element("reacted.0") != nil }
        let head = try XCTUnwrap(element("reacted.0"))
        XCTAssertTrue(head.object.accessibilityTraits.contains([.header, .button]))
        try await waitUntil("all of it") { self.isThere("sheet.reacted") }
        head.activate()
        try await waitUntil("reacted") { self.room.calls.contains { $0.contains("react ") } }
        try await stage.frames(30)
        XCTAssertTrue(isThere("sheet.reacted"), "it closes")
    }

    /// ":+1:" and ":thumbsup:" are two reactions with one picture, and one person gave both.
    func testTwoReactionsWithOneEmojiStandThereWithTheirPeople() async throws {
        try await openRoom()
        room.onWho { _ in
            WhoReacted(
                reactions: [
                    Self.users("👍", 3, mine: true, key: ":+1:"), Self.users("👍", 2, key: ":thumbsup:"),
                    Self.users("🎉", 1),
                ], moreReactions: 0)
        }
        acts.showWho("29")
        try await waitUntil("there") { self.isThere("sheet.reacted") && self.element("reacted.2") != nil }
        try await stage.frames(20)
        let all = Ear.elements(try XCTUnwrap(over.last).view)
            .filter { $0.id.hasPrefix("reacted.") || $0.label.hasPrefix("Person") }
        XCTAssertEqual(
            all.map { $0.id.isEmpty ? String($0.label.prefix(8)) : $0.id },
            [
                "reacted.0", "Person 0", "Person 1", "Person 2", "reacted.1", "Person 0", "Person 1", "reacted.2",
                "Person 0",
            ])
        let places = all.map(\.object.accessibilityFrame.minY)
        XCTAssertEqual(places, places.sorted())
        element("reacted.1")?.activate()
        try await waitUntil("asked") { self.room.calls.contains { $0.contains("react ") } }
        XCTAssertEqual(room.calls.filter { $0.contains("react ") }, ["react :thumbsup: 29"])
    }

    func testThoseWhoAreNotListedAreCounted() async throws {
        try await openRoom()
        room.onWho { _ in WhoReacted(reactions: [Self.users("👍", 1, more: 9)], moreReactions: 5) }
        acts.showWho("29")
        try await waitUntil("there") { self.isThere("sheet.reacted") && self.element("reacted.0") != nil }
        let labels = Ear.elements(try XCTUnwrap(over.last).view).map(\.label)
        XCTAssertEqual(labels.filter { $0.hasPrefix("+") }, ["+9", "+5"])
    }

    func testAHeadWhoseChangeIsOnItsWayIsOff() async throws {
        try await openRoom()
        let gate = Gate()
        defer { gate.open() }
        room.onChange { _ in await gate.pass() }
        room.onWho { _ in WhoReacted(reactions: [Self.users("👍", 1), Self.users("🎉", 1)], moreReactions: 0) }
        acts.showWho("29")
        try await waitUntil("there") { self.isThere("sheet.reacted") && self.element("reacted.1") != nil }
        func isOff(_ id: String) throws -> Bool {
            try XCTUnwrap(element(id)).object.accessibilityTraits.contains(.notEnabled)
        }
        XCTAssertEqual([try isOff("reacted.0"), try isOff("reacted.1")], [false, false])
        element("reacted.0")?.activate()
        try await stage.frames(10)
        XCTAssertEqual([try isOff("reacted.0"), try isOff("reacted.1")], [true, false])
        gate.open()
        try await waitUntil("done") { self.stage.model?.state(of: "29").changes.isEmpty == true }
        try await stage.frames(10)
        XCTAssertFalse(try isOff("reacted.0"))
    }

    /// Two taps under one finger, with a server that answers between them.
    func testADoubleTapOnAHeadIsOneChange() async throws {
        try await openRoom()
        let room = room!
        room.onWho { _ in WhoReacted(reactions: [Self.users("👍", 2, key: ":+1:")], moreReactions: 0) }
        let row = R.row(R.plain("words"), reactions: [R.reaction("👍", count: 3, mine: true, key: ":+1:")])
            .named("29", revision: 20, atMs: 29_000)
        let all = rows(0..<29)
        room.onChange { _ in
            room.onWho { _ in WhoReacted(reactions: [Self.users("👍", 3, mine: true, key: ":+1:")], moreReactions: 0) }
            try room.publish(Records.timeline(all + [row], version: 20))
        }
        acts.showWho("29")
        try await waitUntil("there") { self.isThere("sheet.reacted") && self.element("reacted.0") != nil }
        let start = ContinuousClock.now
        element("reacted.0")?.activate()
        try await waitUntil("it is the person's") { self.element("reacted.0")?.label.contains("you") == true }
        element("reacted.0")?.activate()
        let isInTime = ContinuousClock.now - start < .milliseconds(450)
        try await stage.frames(20)
        try XCTSkipUnless(isInTime, "a slow machine")
        XCTAssertEqual(room.calls.filter { $0.contains("react ") }, ["react :+1: 29"])
    }

    /// Of what comes late, once, and nothing once the sheet has gone.
    func testWhatComesLateIsTold() async throws {
        let list = L10n.mobile_room_reaction(count: "2", emoji: "👍")
        for (isRefused, isClosed) in [(false, false), (true, false), (false, true), (true, true)] {
            try await openRoom()
            let gate = Gate()
            defer { gate.open() }
            room.onWho { _ in
                await gate.pass()
                if isRefused { throw FfiError.NotConnected }
                return WhoReacted(reactions: [Self.users("👍", 2)], moreReactions: 0)
            }
            var said: [LocalizedText] = []
            Say.said = { said.append($0) }
            acts.showWho("29")
            try await waitUntil("the sheet") { self.isThere("sheet.reacted") }
            try await stage.frames(10)
            XCTAssertEqual(said, [])
            if isClosed { stage.model?.closeOver() }
            gate.open()
            if !isClosed { try await waitUntil("told") { !said.isEmpty } }
            try await stage.frames(30)
            XCTAssertEqual(said, isClosed ? [] : [isRefused ? Sentences.inRoom(FfiError.NotConnected) : list])
            try await stage.close()
            stage = nil
        }
    }

    func testAHeadIsNoButtonWhereNobodyCanReact() async throws {
        try await openRoom()
        try room.publish(Records.changed(room.snapshot(), header: Records.header(canReact: false)))
        try await waitUntil("taken") { self.stage.model?.canReact == false }
        acts.showWho("29")
        try await waitUntil("there") { self.element("reacted.0") != nil }
        let traits = try XCTUnwrap(element("reacted.0")).object.accessibilityTraits
        XCTAssertTrue(traits.contains(.header))
        XCTAssertFalse(traits.contains(.button))
    }

    func testANewAnswerMovesNothing() async throws {
        try await openRoom()
        acts.showWho("29")
        try await waitUntil("there") { self.element("reacted.0") != nil }
        try await waitUntil("its list") { self.over.last.flatMap { Self.scroll($0.view) } != nil }
        let list = try XCTUnwrap(over.last.flatMap { Self.scroll($0.view) })
        list.contentOffset.y = 600
        try await stage.frames(20)
        func places() -> [String: CGFloat] {
            Dictionary(
                Ear.elements(over[0].view).filter { $0.label.hasPrefix("Person") }.map {
                    ($0.label, $0.object.accessibilityFrame.minY)
                }, uniquingKeysWith: { one, _ in one })
        }
        let before = places()
        let height = list.contentSize.height
        XCTAssertGreaterThan(before.count, 2)
        // Another reaction comes above it.
        room.onWho { _ in WhoReacted(reactions: [Self.users("🎉", 3), Self.users("👍", 40)], moreReactions: 0) }
        let row = Records.message("29", at: 29_000, revision: 7, body: R.plain("words"))
        try await stage.publish(Records.timeline(rows(0..<29) + [row], version: 9), in: room)
        try await waitUntil("asked anew") { self.room.count("who 29") == 2 }
        try await waitUntil("the new ones") {
            guard case .ready(let groups, _)? = self.stage.model?.who?.phase else { return false }
            return groups.count == 2
        }
        try await stage.frames(30)
        XCTAssertNotEqual(list.contentSize.height, height, "nothing has come")
        let after = places()
        let same = before.filter { name, y in after[name].map { abs($0 - y) < 1.5 } ?? false }
        XCTAssertGreaterThanOrEqual(same.count, before.count - 1, "\(before.count - same.count) people moved")
    }

    // The link and "Mark unread"

    func testCopyLink() async throws {
        try await openRoom()
        room.onLink { _ in "https://a.example/channel/general?msg=29" }
        acts.choose(.copyLink, "29", atMs: 29_000)
        try await waitUntil("copied") { self.copies.count == 1 }
        XCTAssertTrue(copies.first?.words == "https://a.example/channel/general?msg=29")
        XCTAssertEqual(copies.first?.staysHere, false)
        XCTAssertEqual(stage.app.messages.current?.text, L10n.room_timeline_link_copied)
    }

    func testMarkUnreadLeavesThePageAfterTheCall() async throws {
        try await openRoom()
        let gate = Gate()
        defer { gate.open() }
        room.onChange { _ in await gate.pass() }
        let model = try XCTUnwrap(stage.model)
        acts.choose(.markUnread, "29", atMs: 29_000)
        XCTAssertTrue(stage.app.places.isEmpty, "it waits for the answer")
        XCTAssertTrue(model.state(of: "29").isUnderWay(.markUnread))
        try await waitUntil("asked") { self.room.calls.contains { $0.contains("nread") } }
        try await waitUntil("the page is gone") { self.stage.page == nil }
    }

    func testAPageOfThisKindPrintsNothing() async throws {
        try await openRoom()
        acts.pick("29", 29_000)
        try await waitUntil("the picker") { self.isThere("sheet.picker") }
        var text = "\(over)"
        dump(over, to: &text)
        dump(stage.model?.over, to: &text)
        XCTAssertFalse(text.contains("words"))
        XCTAssertFalse(text.contains("\"29\""))
    }
}
