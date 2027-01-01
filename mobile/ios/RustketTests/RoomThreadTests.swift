import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A thread's page over the page of its room. No failure names a message.
final class RoomThreadTests: RoomReadingTestCase {
    private typealias R = RowRecords

    /// The room under the thread, once there is one.
    private var under: FakeRoom!
    private var heard: [UIView] = []
    private var gates: [Gate] = []

    override func setUp() async throws {
        try await super.setUp()
        Say.heard = { [unowned self] in heard.append($0) }
    }

    override func tearDown() async throws {
        for gate in gates { gate.open() }
        Say.told = nil
        stage?.page?.field.resignFirstResponder()
        try await super.tearDown()
        under = nil
    }

    private var page: WritingController { stage.page! }
    private var composer: ComposerView { page.composer }
    private var acts: TimelineActs { controller.drawing.acts }
    private var over: [UIViewController] { stage.window.rootViewController?.presentedOver ?? [] }
    private var alert: UIAlertController? { over.lazy.compactMap { $0 as? UIAlertController }.first }

    private func label(_ text: LocalizedText) -> String { stage.shown.texts.resolve(text) }

    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    private func hold() -> Gate {
        gates.append(Gate())
        return gates[gates.count - 1]
    }

    nonisolated private static let parent = Records.message(
        "p", at: 20_000, body: RowRecords.plain("the first message"))

    /// The room, whose last rows are "p" with its thread and a reply that the room shows too.
    private func openRoom(_ size: UIContentSizeCategory = .large, kind: RoomKind = .channel) async throws {
        let first = Records.message(
            "p", at: 20_000, body: R.plain("the first message"), thread: Records.summary(3))
        let reply = Records.message("r", at: 21_000, body: R.plain("a reply"), tmid: "p", inThread: "the plan")
        var timeline = Records.timeline(rows(0..<20) + [first, reply], version: 3)
        timeline = timeline.with(header: timeline.header.with(kind: kind))
        try await open(timeline, size)
        room.onActions { _ in [.react, .replyInThread, .edit, .quote, .copyLink, .pin, .delete] }
    }

    private func info(
        parent: MessageRow? = RoomThreadTests.parent, error: ErrorInfo? = nil,
        replies: UInt64 = 3, following: FollowState? = .notFollowing, also: Bool? = false
    ) -> ThreadInfo {
        Records.thread(
            "p", parent: parent, error: error, replies: replies, following: following, also: also)
    }

    private var version: UInt64 = 10

    private func timeline(
        _ thread: ThreadInfo, count: Int = 3, kind: RoomKind = .channel, more: Bool = false,
        error: ErrorInfo? = nil, send: SendAvailability = .allowed
    ) -> TimelineSnapshot {
        version += 1
        let replies = (0..<count).map {
            Records.message("a\($0)", at: Int64(21 + $0) * 1000, body: R.plain("reply \($0)"), tmid: "p")
        }
        let timeline = Records.timeline(
            replies, more: more, error: error, version: version, send: send, thread: thread)
        return timeline.with(header: timeline.header.with(kind: kind))
    }

    /// `room` is the thread's from here on.
    private func enter(_ timeline: TimelineSnapshot? = nil, line: UInt = #line) async throws {
        under = room
        try await waitUntil("the thread's page", line: line) {
            self.stage.model?.chat.thread == "p" && self.stage.model?.phase == .open && self.isStill
                && self.stage.window.rootViewController.flatMap { self.stack($0) }?.viewControllers.count == 3
        }
        room = try XCTUnwrap(stage.account.opened.last { $0.tmid() == "p" })
        room.onActions { _ in [.react, .edit, .quote, .reactions, .copyLink, .pin, .delete] }
        try await stage.publish(timeline ?? self.timeline(info()), in: room)
        try await rest()
        page.field.keyboardType = .asciiCapable
    }

    private func openThread(_ timeline: TimelineSnapshot? = nil) async throws {
        acts.openThread("p", 20_000)
        try await enter(timeline)
    }

    private func stack(_ from: UIViewController) -> UINavigationController? {
        from as? UINavigationController ?? from.children.lazy.compactMap { self.stack($0) }.first
    }

    private var pages: UINavigationController { stack(stage.window.rootViewController!)! }

    private var isStill: Bool { pages.transitionCoordinator == nil }

    private func goBack() async throws {
        pages.popViewController(animated: true)
        try await waitUntil("back") { self.stage.model?.chat.thread == nil && self.isStill }
        try await waitUntil("the room's list") { self.stage.controller != nil && self.pages.viewControllers.count == 2 }
        room = under
    }

    private func tap(_ id: String, line: UInt = #line) async throws {
        let frame = try XCTUnwrap(part(id), "it is not there", line: line).object.accessibilityFrame
        try await TestFinger.tap(CGPoint(x: frame.midX, y: frame.midY), in: stage.window)
    }

    /// By ear: on iOS 26 a finger that a test makes does not get through to a button of the bar.
    private func ring(line: UInt = #line) throws { try XCTUnwrap(part("thread.bell"), line: line).activate() }

    private var isKeyboardUp: Bool {
        page.field.isFirstResponder
            && page.view.keyboardLayoutGuide.layoutFrame.height > page.view.safeAreaInsets.bottom + 100
            && !page.isUnderWay
    }

    /// Nothing is encrypted there, and the person has said yes to that.
    func testTheEmptyFieldOfAReadableThread() async throws {
        try await openRoom()
        let first = timeline(info())
        try await openThread(first.with(header: Records.header(sending: .agreed)))
        XCTAssertEqual(part("composer.field")?.label, label(L10n.room_composer_placeholder_thread_readable))
    }

    // The bar

    func testTheBarSaysTheTitleAndHowManyReplies() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await openRoom(size)
            try await openThread()
            let bar = try XCTUnwrap(part("thread.bar"))
            XCTAssertEqual(bar.label, "The plan")
            XCTAssertEqual(bar.object.accessibilityValue, label(L10n.room_panel_thread_replies(count: 3)))
            XCTAssertTrue(bar.object.accessibilityTraits.contains(.header))
            XCTAssertNil(part("room.title"))
            XCTAssertEqual(pages.viewControllers.dropLast().last?.navigationItem.title, "Lounge", "the way back")
            XCTAssertLessThanOrEqual(bar.object.accessibilityFrame.height, 45)
            try await stage.publish(timeline(info(replies: 4)), in: room)
            try await waitUntil("one more") {
                self.part("thread.bar")?.object.accessibilityValue
                    == self.label(L10n.room_panel_thread_replies(count: 4))
            }
            try await stage.close()
            stage = nil
        }
    }

    // The bell

    func testABellWithOneOfferIsATap() async throws {
        try await expectATap(info(), then: info(following: .following))
    }

    /// Then no row has the state of the change.
    func testTheBellSaysThatItIsBusyWithoutTheFirstMessage() async throws {
        let error = ErrorInfo(kind: .timeout, reason: nil)
        try await expectATap(info(error: error), then: info(error: error, following: .following))
    }

    private func expectATap(_ before: ThreadInfo, then after: ThreadInfo) async throws {
        try await openRoom()
        try await openThread(timeline(before))
        let gate = hold()
        room.onChange { _ in await gate.pass() }
        let bell = try XCTUnwrap(part("thread.bell"))
        XCTAssertEqual(bell.label, label(L10n.mobile_thread_follow_bell))
        XCTAssertEqual(bell.object.accessibilityValue, label(L10n.room_panel_thread_not_following))
        try ring()
        try await waitUntil("asked") { self.room.count("follow p") == 1 }
        try await waitUntil("it says that it is busy") {
            self.part("thread.bell")?.object.accessibilityValue?.contains(self.label(L10n.mobile_details_busy)) == true
        }
        XCTAssertTrue(try XCTUnwrap(part("thread.bell")).object.accessibilityTraits.contains(.notEnabled))
        try ring()
        try await stage.frames(20)
        XCTAssertEqual(room.calls.count { $0.hasSuffix("follow p") }, 1, "a tap while it is on its way")
        gate.open()
        try await stage.publish(timeline(after), in: room)
        try await waitUntil("followed") {
            self.part("thread.bell")?.object.accessibilityValue == self.label(L10n.room_panel_thread_following)
        }
        try ring()
        try await waitUntil("asked") { self.room.count("unfollow p") == 1 }
    }

    func testABellWithTwoOffersIsAMenuAndWithNoneIsNotThere() async throws {
        try await openRoom()
        try await openThread(timeline(info(following: .unknown)))
        XCTAssertEqual(stage.model?.bell?.offers.count, 2)
        try await tap("thread.bell")
        try await waitUntil("the menu") { !self.menuItems.isEmpty }
        XCTAssertEqual(menuItems.count, 2)
        XCTAssertEqual(room.calls.count { $0.hasSuffix("follow p") }, 0, "nothing is chosen yet")
        for interaction in menus { interaction.dismissMenu() }
        try await waitUntil("no menu") { self.menuItems.isEmpty }
        try await stage.publish(timeline(info(following: nil)), in: room)
        try await waitUntil("no bell") { self.part("thread.bell") == nil }
    }

    private var menus: [UIContextMenuInteraction] {
        func all(_ view: UIView) -> [UIContextMenuInteraction] {
            view.interactions.compactMap { $0 as? UIContextMenuInteraction } + view.subviews.flatMap(all)
        }
        return all(stage.window)
    }

    /// Of the menu that is open.
    private var menuItems: [UIMenuElement] {
        for interaction in menus {
            var found: [UIMenuElement] = []
            interaction.updateVisibleMenu { menu in
                found = menu.children.flatMap { ($0 as? UIMenu)?.children ?? [$0] }
                return menu
            }
            if !found.isEmpty { return found }
        }
        return []
    }

    func testAFailedBellIsTold() async throws {
        try await openRoom()
        try await openThread()
        room.onChange { _ in throw FfiError.Network(reason: "") }
        try ring()
        try await waitUntil("the message") { self.stage.app.messages.current != nil }
        try await waitUntil("it takes a tap again") { self.stage.model?.bell?.isBusy == false }
    }

    // The first message and the replies

    func testTheFirstMessageStandsOverTheCountAndTheReplies() async throws {
        try await openRoom()
        try await openThread()
        let ids = Ear.elements(controller.view).map(\.id).filter { !$0.hasPrefix("day.") }
        XCTAssertEqual(ids, ["row.p", "thread.replies", "row.a0", "row.a1", "row.a2"])
        XCTAssertEqual(part("thread.replies")?.label, label(L10n.room_panel_thread_replies(count: 3)))
        XCTAssertNil(part("divider"))
        XCTAssertNil(part("bar.unread"))
        XCTAssertNil(part("row.p.thread"), "no way from the page to itself")
        try await stage.publish(timeline(info(replies: 9)), in: room)
        try await waitUntil("the new count") {
            self.part("thread.replies")?.label == self.label(L10n.room_panel_thread_replies(count: 9))
        }
    }

    /// Before the first page the page itself has the ring.
    func testTheFirstMessageFailedAndIsTriedAgain() async throws {
        try await openRoom()
        try await openThread(timeline(info(error: ErrorInfo(kind: .timeout, reason: nil))))
        let ids = Ear.elements(controller.view).map(\.id)
        XCTAssertLessThan(
            try XCTUnwrap(ids.firstIndex(of: "thread.parent.retry")),
            try XCTUnwrap(ids.firstIndex(of: "thread.replies")))
        XCTAssertNil(part("thread.parent.loading"))
        let height = try XCTUnwrap(controller.cell("parent")).bounds.height
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(part("thread.parent.retry")).object.accessibilityFrame.height, 44)
        let (gate, asked) = (hold(), room.count("older"))
        room.onOlder {
            await gate.pass()
            return true
        }
        try await tap("thread.parent.retry")
        try await waitUntil("asked again") { self.room.count("older") == asked + 1 }
        try await waitUntil("the ring") { self.part("thread.parent.loading") != nil }
        XCTAssertNil(part("thread.parent.retry"))
        XCTAssertNotNil(part("row.a0"), "the replies stay")
        try await rest()
        XCTAssertEqual(try XCTUnwrap(controller.cell("parent")).bounds.height, height, "the lines have moved")
        try await stage.publish(timeline(info()), in: room)
        gate.open()
        try await waitUntil("the message") { self.part("row.p") != nil && self.part("thread.parent.loading") == nil }
    }

    /// Below the count, in the same place.
    func testOlderRepliesAreAskedForUnderTheCount() async throws {
        try await openRoom()
        try await openThread(timeline(info(), more: true, error: ErrorInfo(kind: .timeout, reason: nil)))
        let ids = Ear.elements(controller.view).map(\.id)
        let count = try XCTUnwrap(ids.firstIndex(of: "thread.replies"))
        let retry = try XCTUnwrap(ids.firstIndex(of: "timeline.retry"))
        XCTAssertLessThan(try XCTUnwrap(ids.firstIndex(of: "row.p")), count)
        XCTAssertLessThan(count, retry)
        XCTAssertLessThan(retry, try XCTUnwrap(ids.firstIndex(of: "row.a0")))
    }

    // The ways from the room

    /// A row is one element by ear: its lines are found by the words that are drawn, near the row's lower or upper end.
    func testTheLineUnderAMessageOpensItsThread() async throws {
        try await openRoom()
        let row = try XCTUnwrap(part("row.p"))
        let words = label(L10n.room_panel_thread_replies(count: 3))
        XCTAssertEqual(row.own.map(\.name), [words])
        let frame = row.object.accessibilityFrame
        try await TestFinger.tap(CGPoint(x: frame.midX + 60, y: frame.maxY - 40), in: stage.window)
        try await enter()
        try await goBack()
        try XCTUnwrap(part("row.p")?.own.first).act()
        try await enter()
        XCTAssertFalse(page.field.isFirstResponder)
        XCTAssertFalse(page.isFieldAwaited, "only who comes to write gets the keyboard")
    }

    func testTheLinesTakeAFingerInTheirWholeHeight() async throws {
        try await openRoom()
        for (line, id) in [("m:p", "p"), ("m:r", "r")] {
            let cell = try XCTUnwrap(controller.cell(line))
            let frame = cell.convert(cell.bounds, to: nil)
            // Every fourth point of the row: where a finger opens the thread.
            var taken: [CGFloat] = []
            for y in stride(from: frame.minY + 2, to: frame.maxY, by: 4) {
                var asked = false
                let old = keeperOpen { asked = true }
                try await TestFinger.tap(CGPoint(x: frame.midX + 60, y: y), in: stage.window)
                old()
                if asked { taken.append(y) }
            }
            let height = (taken.last ?? 0) - (taken.first ?? 0) + 4
            XCTAssertGreaterThanOrEqual(height, 40, id)
        }
    }

    /// Takes the way to a thread for itself; what it returns gives it back.
    private func keeperOpen(_ open: @escaping () -> Void) -> () -> Void {
        let acts = acts
        let old = acts.openThread
        acts.openThread = { _, _ in open() }
        return { acts.openThread = old }
    }

    func testRepliedInAThreadGoesToThatReply() async throws {
        try await openRoom()
        let row = try XCTUnwrap(part("row.r"))
        XCTAssertEqual(row.own.map(\.name), [label(L10n.room_timeline_in_thread_of(text: "the plan"))])
        room.onLocate { _ in MessagePlace(threadId: "p", tsMs: 21_000) }
        try XCTUnwrap(row.own.first).act()
        try await waitUntil("the thread") { self.stage.model?.chat.thread == "p" && self.stage.model?.phase == .open }
        let thread = try XCTUnwrap(stage.account.opened.last { $0.tmid() == "p" })
        try await waitUntil("the reply is looked for") { thread.calls.contains { $0.hasSuffix(" r") } }
    }

    // "Reply in thread"

    func testReplyInThreadOpensTheKeyboard() async throws {
        for fromSheet in [false, true] {
            try await openRoom()
            let row = controller.cell("m:p")
            if fromSheet {
                acts.more("p", 20_000, nil)
                func entry() -> Ear.Element? { over.last.flatMap { Ear.element("menu.replyThread", in: $0.view) } }
                try await waitUntil("the entry") { entry() != nil }
                entry()?.activate()
            } else {
                acts.choose(.replyThread, "p", atMs: 20_000)
            }
            try await enter()
            try await waitUntil("the keyboard") { self.isKeyboardUp && !self.page.isFieldAwaited }
            XCTAssertEqual(stage.model?.writing.wantsField, false)
            XCTAssertTrue(over.isEmpty)
            try await Task.sleep(for: .milliseconds(600))
            XCTAssertTrue(heard.last === page.field, "sheet: \(fromSheet): the ear is not at the field")
            XCTAssertFalse(heard.contains { $0 === row }, "the ear was sent to the covered room")
            // Hidden by the person, it stays so.
            page.hideButton.sendActions(for: .primaryActionTriggered)
            try await waitUntil("no keyboard") { !self.page.field.isFirstResponder }
            try await stage.publish(timeline(info(replies: 5)), in: room)
            try await Task.sleep(for: .milliseconds(700))
            XCTAssertFalse(page.field.isFirstResponder)
            try await stage.close()
            (stage, heard) = (nil, [])
        }
    }

    func testTheKeyboardIsNotOpenedAfterTheBackground() async throws {
        try await openRoom()
        acts.choose(.replyThread, "p", atMs: 20_000)
        try await waitUntil("the page") { self.stage.model?.chat.thread == "p" && self.stage.model?.phase == .open }
        XCTAssertEqual(stage.model?.writing.wantsField, true)
        stage.app.scene(.background)
        stage.app.scene(.active)
        try await enter()
        try await Task.sleep(for: .seconds(1))
        XCTAssertFalse(page.field.isFirstResponder)
    }

    // "Also send to channel"

    func testTheBoxIsAToggleOfTheWholeLine() async throws {
        try await openRoom()
        XCTAssertNil(part("composer.also"), "in a room")
        try await openThread()
        let box = try XCTUnwrap(part("composer.also"))
        XCTAssertEqual(box.label, label(L10n.room_panel_thread_also_send))
        XCTAssertEqual(box.object.accessibilityValue, "0")
        XCTAssertTrue(box.object.accessibilityTraits.contains(.toggleButton))
        XCTAssertGreaterThanOrEqual(composer.also.frame.height, 44)
        let stops = Ear.elements(composer).map(\.id)
        XCTAssertLessThan(
            try XCTUnwrap(stops.firstIndex(of: "composer.also")), try XCTUnwrap(stops.firstIndex(of: "composer.field")))
        composer.now = { .now + QuestionGate.delay }
        let frame = composer.also.convert(composer.also.bounds, to: nil)
        for (place, isOn) in [
            (CGPoint(x: frame.maxX - 6, y: frame.minY + 3), true), (CGPoint(x: frame.minX + 20, y: frame.midY), false),
        ] {
            try await TestFinger.tap(place, in: stage.window)
            try await waitUntil("the box") { self.composer.value.also?.isOn == isOn }
        }
        try XCTUnwrap(part("composer.also")).activate()
        try await waitUntil("by ear") { self.stage.model?.alsoToRoom == true }
        try await waitUntil("on by ear") { self.part("composer.also")?.object.accessibilityValue == "1" }
        page.field.insertText("words")
        try await waitUntil("the button is on") { self.page.sendButton.isEnabled }
        page.sendButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("sent") { self.room.alsoToRoom == [true] }
    }

    func testADirectChatIsNoChannel() async throws {
        try await openRoom(kind: .direct)
        try await openThread(timeline(info(), kind: .direct))
        XCTAssertEqual(part("composer.also")?.label, label(L10n.mobile_thread_also_send_direct))
    }

    /// The cross of the edit's bar stood where the box comes.
    func testTheBoxGoesForAnEditAndRestsAfterIt() async throws {
        try await openRoom()
        try await openThread()
        var now = ContinuousClock.now
        composer.now = { now }
        now += QuestionGate.delay
        acts.choose(.edit, "a1", atMs: 22_000)
        try await waitUntil("the edit") { self.composer.value.edit != nil }
        try await waitUntil("no box") { self.part("composer.also") == nil }
        XCTAssertEqual(composer.fitted > 0, true)
        stage.model?.endEdit()
        try await waitUntil("the box") { self.part("composer.also") != nil }
        try XCTUnwrap(part("composer.also")).activate()
        try await stage.frames(10)
        XCTAssertEqual(stage.model?.alsoToRoom, false, "the finger was meant for the cross")
        now += QuestionGate.delay
        try XCTUnwrap(part("composer.also")).activate()
        try await waitUntil("on") { self.stage.model?.alsoToRoom == true }
    }

    func testTheListStaysAtItsEndWhenTheBoxComes() async throws {
        try await openRoom()
        try await openThread(timeline(info(), count: 40))
        XCTAssertTrue(controller.followsNewest)
        acts.choose(.edit, "a39", atMs: 60_000)
        try await waitUntil("the keyboard") { self.isKeyboardUp && !self.page.isFieldAwaited }
        stage.model?.endEdit()
        try await waitUntil("the box") { self.composer.value.also != nil }
        try await rest()
        XCTAssertTrue(try seen().contains("a39"))
    }

    /// A box that is on and has no room: the text stays, and the box is seen before the next tap.
    func testNothingGoesToTheRoomUnseen() async throws {
        try await openRoom()
        try await openThread()
        composer.now = { .now + QuestionGate.delay }
        stage.model?.sendAlsoToRoom(true)
        try await waitUntil("on") { self.composer.value.also?.isOn == true }
        page.field.insertText("words")
        try await waitUntil("the button is on") { self.page.sendButton.isEnabled }
        let frame = stage.window.frame
        var told: [String] = []
        Say.told = { told.append($0) }
        // The field alone has room.
        stage.window.frame.size.height = 160
        stage.window.layoutIfNeeded()
        try await waitUntil("no room for the box") { self.composer.also.isHidden }
        page.sendButton.sendActions(for: .primaryActionTriggered)
        try await stage.frames(10)
        XCTAssertEqual(room.count("send"), 0, "sent unseen")
        XCTAssertTrue(page.field.text == "words", "the text has gone")
        XCTAssertEqual(told, [])
        stage.window.frame = frame
        try await waitUntil("the box") { !self.composer.also.isHidden }
        XCTAssertEqual(told, [label(L10n.room_panel_thread_also_send)], "nobody hears why nothing went out")
        // It comes again, and nobody has waited for it. The tap has closed the keyboard, which took the room.
        page.field.becomeFirstResponder()
        try await waitUntil("the keyboard") { self.isKeyboardUp }
        stage.window.frame.size.height = 160
        stage.window.layoutIfNeeded()
        try await waitUntil("no room for the box") { self.composer.also.isHidden }
        stage.window.frame = frame
        try await waitUntil("the box") { !self.composer.also.isHidden }
        XCTAssertEqual(told.count, 1, "said again")
        page.sendButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("sent") { self.room.alsoToRoom == [true] }
    }

    /// The box is on in the model, and "Send" is tapped before the page shows it.
    func testNothingGoesToTheRoomBeforeTheBoxIsDrawnOn() async throws {
        try await openRoom()
        try await openThread()
        composer.now = { .now + QuestionGate.delay }
        page.field.insertText("words")
        try await waitUntil("the button is on") { self.page.sendButton.isEnabled }
        stage.model?.sendAlsoToRoom(true)
        XCTAssertEqual(composer.value.also?.isOn, false)
        page.sendButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("drawn on") { self.composer.value.also?.isOn == true }
        try await stage.frames(20)
        XCTAssertEqual(room.count("send"), 0, "sent unseen")
        XCTAssertTrue(page.field.text == "words", "the text has gone")
        try await waitUntil("the button is on") { self.page.sendButton.isEnabled }
        page.sendButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("sent") { self.room.alsoToRoom == [true] }
    }

    /// It moves the lines above it: "Retry" comes under a finger that was meant for something else.
    func testNoButtonOfAMessageRightAfterTheBoxCame() async throws {
        try await openRoom()
        let failed = Records.message(
            "a3", at: 24_000, body: R.plain("words"), mine: true,
            delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)), tmid: "p")
        func timeline(_ send: SendAvailability) -> TimelineSnapshot {
            let base = self.timeline(info(), send: send)
            return base.with(rows: base.rows + [failed])
        }
        try await openThread(timeline(.askUnencrypted(why: .roomOff, keyLocked: false)))
        try await waitUntil("the question") { self.part("composer.question") != nil }
        XCTAssertNil(composer.value.also)
        var (now, done) = (ContinuousClock.now, 0)
        let acts = acts
        acts.now = { now }
        acts.retry = { _ in done += 1 }
        func retry() throws {
            let row = try XCTUnwrap(Ear.elements(list).last { $0.id == "row.a3" })
            try XCTUnwrap(row.actions.first { $0.name != label(L10n.room_timeline_discard) }).act()
        }
        now += QuestionGate.delay
        try await stage.publish(timeline(.allowed), in: room)
        try await waitUntil("the box") { self.composer.value.also != nil }
        try retry()
        XCTAssertEqual(done, 0, "right after the box came")
        now += QuestionGate.delay
        try retry()
        XCTAssertEqual(done, 1)
    }

    // What lies over it

    func testWhatLiesOverARoomLiesOverAThread() async throws {
        try await openRoom()
        let long = Records.message(
            "a2", at: 23_000, body: R.plain("reply"), mine: true, reactions: [R.reaction("👍", key: ":+1:")], tmid: "p")
        let base = timeline(info())
        try await openThread(base.with(rows: Array(base.rows.dropLast()) + [long]))
        room.onWho { _ in WhoReacted(reactions: [], moreReactions: 0) }
        func sheet(_ id: String) -> Bool {
            over.contains { $0.viewIfLoaded?.accessibilityIdentifier == id && $0.view.window != nil }
        }
        // The first message has them as well as a reply.
        for id in ["p", "a2"] {
            let kinds: [(String, () -> Void, () -> Bool)] = [
                ("the menu", { self.acts.more(id, 23_000, nil) }, { sheet("sheet.menu") }),
                ("the picker", { self.acts.pick(id, 23_000) }, { sheet("sheet.picker") }),
                ("the question", { self.acts.choose(.delete, id, atMs: 23_000) }, { self.alert != nil }),
                ("the text", { self.acts.selectText(id, 23_000) }, { !self.over.isEmpty }),
            ]
            for (what, show, isThere) in kinds {
                show()
                try await waitUntil("\(what) of \(id)") {
                    isThere() && !self.over.contains(where: \.isBeingPresented)
                }
                try await waitUntil("\(what): covered") { !self.room.isShown }
                XCTAssertFalse(under.isShown)
                stage.model?.closeOver()
                try await waitUntil("\(what): gone") { self.over.isEmpty }
                try await waitUntil("\(what): back at the row") { self.heard.last === self.controller.cell("m:\(id)") }
                try await waitUntil("\(what): read again") { self.room.isShown }
            }
        }
        acts.showWho("a2")
        try await waitUntil("who reacted") { sheet("sheet.reacted") }
        stage.model?.closeOver()
        try await waitUntil("gone") { self.over.isEmpty }
        // An edit with changes asks before it goes.
        acts.choose(.edit, "a2", atMs: 23_000)
        try await waitUntil("the keyboard") { self.isKeyboardUp && !self.page.isFieldAwaited }
        page.field.insertText("er")
        stage.model?.endEdit()
        try await waitUntil("the question of the edit") { self.alert.map { !$0.isBeingPresented } ?? false }
        stage.model?.answer(try XCTUnwrap(stage.model?.writing.edit.question).id, yes: true)
        try await waitUntil("the end") { self.composer.value.edit == nil && self.over.isEmpty }
    }

    func testAThreadThatAsksOrIsClosedSaysSoInPlaceOfTheField() async throws {
        try await openRoom()
        try await openThread(timeline(info(), send: .askUnencrypted(why: .roomOff, keyLocked: false)))
        try await waitUntil("the question") { self.part("composer.question") != nil }
        XCTAssertNil(part("composer.also"))
        XCTAssertEqual(composer.also.isHidden, true)
        try await stage.publish(timeline(info(), send: .readOnly), in: room)
        try await waitUntil("closed") { self.part("room.bottom") != nil }
        XCTAssertNil(part("composer.also"))
        XCTAssertNotNil(part("thread.bell"), "it can be followed all the same")
        try stage.connect(.offline)
        try await waitUntil("the strip") {
            Ear.elements(self.stage.window).contains { $0.id.hasPrefix("strip.") }
        }
    }

    // The room under it

    func testNothingOfTheCoveredRoomIsSeenOrComesUp() async throws {
        try await openRoom()
        let below = controller.drawing.acts
        let model = try XCTUnwrap(stage.model)
        try await openThread()
        try await waitUntil("covered") { !self.under.isShown }
        let count = under.calls.count { $0.hasPrefix("shown ") }
        try under.publish(Records.timeline(rows(0..<20) + [Self.parent] + rows(30..<33), version: 9))
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(under.calls.count { $0.hasPrefix("shown ") }, count, "read under the thread")
        below.pick("p", 20_000)
        try await Task.sleep(for: .milliseconds(700))
        XCTAssertTrue(over.isEmpty, "a sheet of the room lies over the thread")
        XCTAssertNil(model.over)
        XCTAssertFalse(Ear.elements(stage.window).contains { $0.id == "row.30" })
    }

    func testBackInTheRoomItStandsWhereItWasAndTheEarIsAtTheLine() async throws {
        for toWrite in [false, true] {
            try await openRoom()
            controller.scrollViewWillBeginDragging(list)
            list.contentOffset.y -= 40
            letGo()
            try await rest()
            let place = try stage.now().lines
            if toWrite { acts.choose(.replyThread, "p", atMs: 20_000) } else { acts.openThread("p", 20_000) }
            try await enter()
            if toWrite { try await waitUntil("the keyboard") { self.isKeyboardUp && !self.page.isFieldAwaited } }
            heard = []
            try await goBack()
            _ = try await stage.list()
            try await waitUntil("the ear") { self.heard.last === self.controller.cell("m:p") }
            try await rest()
            let now = try stage.now().lines
            let moved = place.compactMap { id, line in now[id].map { abs($0.lowerBound - line.lowerBound) } }
            XCTAssertGreaterThan(moved.count, 2)
            XCTAssertLessThan(moved.max() ?? 0, 1.5, "to write: \(toWrite): the lines have moved")
            try await stage.close()
            (stage, heard) = (nil, [])
        }
    }

    // How it ends

    func testAThreadThatIsGoneIsToldOverItsRoom() async throws {
        for isRoom in [false, true] {
            try await openRoom()
            try await openThread()
            let bar = part("thread.bar")?.label
            let gone = page
            XCTAssertEqual(bar, "The plan")
            if isRoom {
                try under.end(.gone)
                try room.end(.gone)
            } else {
                try room.end(.threadGone)
            }
            await Task.yield()
            var isSame = true
            try await waitUntil("the page goes") {
                if gone.view.window != nil, gone.timeline?.view.isHidden != false || gone.composer.value.also == nil {
                    isSame = false
                }
                return gone.view.window == nil && self.isStill
            }
            XCTAssertTrue(isSame, "it changed on its way")
            XCTAssertEqual(stage.app.places.count, isRoom ? 0 : 1)
            XCTAssertEqual(pages.viewControllers.count, isRoom ? 1 : 2)
            XCTAssertNotNil(stage.app.messages.current)
            let sentence = isRoom ? L10n.mobile_room_closed_gone : L10n.mobile_thread_closed_gone
            XCTAssertEqual(stage.app.messages.current?.text, sentence)
            try await stage.close()
            stage = nil
        }
    }

    // How it opens

    func testAThreadThatOpensShowsTheRing() async throws {
        try await openRoom()
        let gate = hold()
        stage.account.onOpenChat { if $0.thread != nil { await gate.pass() } }
        acts.openThread("p", 20_000)
        try await waitUntil("the page") { self.stage.model?.chat.thread == "p" && self.isStill }
        try await waitUntil("the ring") { self.part("room.opening") != nil }
        XCTAssertEqual(stage.model?.phase, .opening)
        XCTAssertNil(part("timeline"))
        gate.open()
        try await enter()
        XCTAssertNil(part("room.opening"))
    }

    func testAThreadThatIsRefusedGoesAndSaysWhy() async throws {
        try await openRoom()
        stage.account.onOpenChat { if $0.thread != nil { throw FfiError.Refused(refusal: .threadsOff) } }
        acts.openThread("p", 20_000)
        try await waitUntil("why") { self.stage.app.messages.current != nil }
        XCTAssertEqual(stage.app.messages.current?.text, L10n.mobile_refusal_threads_off)
        try await waitUntil("back in the room") {
            self.stage.model?.chat.thread == nil && self.isStill && self.pages.viewControllers.count == 2
        }
        XCTAssertNotNil(part("room.title"))
    }

    func testAThreadFromALinkStandsAtItsReplyAndLightsIt() async throws {
        try await openRoom()
        let found = FoundElsewhere(message: "a5", atMs: 26_000, thread: "p")
        stage.app.goes(to: found, from: Chat(rid: RoomStage.rid), of: "a")
        try await waitUntil("the page") { self.stage.model?.chat.thread == "p" && self.stage.model?.phase == .open }
        under = room
        room = try XCTUnwrap(stage.account.opened.last { $0.tmid() == "p" })
        try room.publish(timeline(info(), count: 60))
        try await waitUntil("lit") { self.stage.model?.reading.lit != nil }
        _ = try await stage.list()
        try await rest()
        XCTAssertTrue(try seen().contains("a5"), "the reply does not stand there")
        XCTAssertFalse(page.field.isFirstResponder)
        XCTAssertFalse(page.isFieldAwaited)
    }
}
