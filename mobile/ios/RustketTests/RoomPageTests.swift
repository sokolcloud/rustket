import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What a room's page tells its model and hears from the phone, and what VoiceOver meets on it. No message names
/// a room.
@MainActor
final class RoomPageTests: XCTestCase {
    private typealias R = RowRecords

    private var stage: RoomStage!

    override func setUp() async throws {
        try Ear.listen()
    }

    override func tearDown() async throws {
        RowClock.phone = nil
        try await stage?.close()
        stage = nil
    }

    private func rows(_ numbers: Range<Int>) -> [MessageRow] {
        numbers.map { number in
            let words = String(repeating: "some words ", count: 1 + number % 7 * 3)
            return Records.message(
                "\(number)", at: Int64(number) * 1000, body: R.plain("\(number) \(words)"), follows: number % 3 != 0)
        }
    }

    private func element(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    private func find(_ id: String) async throws -> Ear.Element {
        try await waitUntil("the element \(id)") { self.element(id) != nil }
        return try XCTUnwrap(element(id))
    }

    /// The acts that the page gave to the rows on screen.
    private func acts() throws -> TimelineActs { try XCTUnwrap(stage.controller).drawing.acts }

    // What stays and what goes

    /// The model holds every message of the room.
    func testAPageThatIsGoneLeavesNoMessages() async throws {
        stage = try await RoomStage()
        for rid in [RoomStage.rid, "random"] {
            try await stage.open(Records.timeline(rows(0..<30), rid: rid), rid: rid)
            weak let model = stage.model
            weak let list = stage.controller
            XCTAssertNotNil(model)
            try acts().open(try XCTUnwrap(URL(string: "https://example.org/a")))
            stage.stopRecording()
            stage.app.setPath([], for: "a")
            try await waitUntil("the messages are gone") { model == nil && list == nil }
        }
    }

    /// Nor does the list of the rooms stay when another workspace comes, with a search open too.
    func testNothingOfTheRoomsStaysBehind() async throws {
        final class Weak {
            weak var controller: UIViewController?
            init(_ controller: UIViewController) { self.controller = controller }
        }
        func all(_ controller: UIViewController) -> [UIViewController] {
            [controller] + controller.children.flatMap(all)
        }
        stage = try await RoomStage(hasOther: true)
        try await waitUntil("the rooms") { Ear.elements(self.stage.window).contains { $0.id == "room.random" } }
        stage.app.selectedAccount?.rooms.openSearch()
        try await Task.sleep(for: .milliseconds(700))
        let left = all(try XCTUnwrap(stage.window.rootViewController)).map(Weak.init)
            .filter { $0.controller is RoomCollectionController }
        XCTAssertEqual(left.count, 1)
        stage.app.select("b")
        try await waitUntil("nothing is left") { left.allSatisfy { $0.controller == nil } }
    }

    func testARoomThatIsGoneSlidesAwayWithItsMessages() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(Records.timeline(rows(0..<30)))
        stage.recorder?.clear()
        try room.end(.gone)
        try await waitUntil("the page is gone") { self.stage.app.places.isEmpty && self.stage.controller == nil }
        let frames = try XCTUnwrap(stage.recorder).frames
        XCTAssertGreaterThan(frames.duration, 0.08, "the messages went before the page")
        XCTAssertFalse(frames.contains { $0.lines.isEmpty })
        XCTAssertEqual(stage.app.messages.current?.text, L10n.mobile_room_closed_gone)
    }

    /// While the workspaces change places the old page is still drawn.
    func testAPageNeverShowsTheRoomOfAnotherWorkspace() async throws {
        stage = try await RoomStage(hasOther: true)
        let app = stage.app
        try await stage.open(Records.timeline(rows(0..<30)))
        let (one, model) = (try XCTUnwrap(app.selectedAccount), stage.model)
        app.select("b")
        try await waitUntil("the other workspace") { app.selectedAccount?.id == "b" }
        app.open(.room(rid: RoomStage.rid))
        try await waitUntil("its room") { self.stage.model?.phase == .open && self.stage.model !== model }
        try XCTUnwrap(stage.other.opened.last).publish(Records.timeline(rows(50..<80)))
        try await waitUntil("its messages") { self.stage.model?.content == .lines }

        let host = UIHostingController(
            rootView: RoomScreen(app: app, account: one, chat: Chat(rid: RoomStage.rid)).environment(
                \.texts, stage.shown.texts))
        stage.window.rootViewController = host
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(stage.controller, "the messages of another workspace")
        XCTAssertNotNil(stage.model, "nothing to mix it up with")
    }

    // What the page gives its rows

    func testAnIgnoredMessageIsShownByATap() async throws {
        stage = try await RoomStage()
        let hidden = R.row(R.plain("hidden words"), collapsed: .ignoredAuthor).named("6", atMs: 7000)
        try await stage.open(Records.timeline(rows(0..<6) + [hidden]))
        let before = try await find("row.6")
        XCTAssertFalse(before.label.contains("hidden words"))
        let action = try XCTUnwrap(before.own.first, "no action to show it")
        XCTAssertEqual(before.own.count, 1)
        action.act()
        try await waitUntil("the message") { self.element("row.6")?.label.contains("hidden words") ?? false }
        XCTAssertEqual(element("row.6")?.own.count, 0)
    }

    func testASpoilerIsOpenedByATap() async throws {
        stage = try await RoomStage()
        let body = R.rich(R.block(.paragraph, R.span("before "), R.span("secret", spoiler: true)))
        let covered = ["6", "7"].map { R.row(body).named($0, atMs: 7000) }
        try await stage.open(Records.timeline(rows(0..<6) + covered))
        let row = try await find("row.7")
        XCTAssertFalse(row.label.contains("secret"))
        try XCTUnwrap(row.own.first, "no action to open it").act()
        try await waitUntil("the spoiler") { self.element("row.7")?.label.contains("secret") ?? false }
        XCTAssertEqual(element("row.6")?.label.contains("secret"), false, "that of another message")
        try acts().uncover("6")
        try await waitUntil("the other") { self.element("row.6")?.label.contains("secret") ?? false }
    }

    func testALinkLeadsOutOfTheApp() async throws {
        stage = try await RoomStage()
        let link = "https://example.org/notes"
        let row = R.row(R.rich(R.block(.paragraph, R.span("the notes", link: link)))).named("6", atMs: 7000)
        try await stage.open(Records.timeline(rows(0..<6) + [row]))
        let shown = try await find("row.6")
        try XCTUnwrap(shown.own.first, "no action to open it").act()
        try await waitUntil("the link") { !self.stage.shown.links.isEmpty }
        XCTAssertTrue(stage.shown.links.map(\.absoluteString) == [link], "\(stage.shown.links.count) links went out")
        XCTAssertNil(stage.app.messages.current)
        stage.shown.opensLinks = false
        try acts().open(try XCTUnwrap(URL(string: link)))
        try await waitUntil("the refusal") {
            self.stage.app.messages.current?.text == L10n.mobile_room_no_app_for_link
        }
        XCTAssertEqual(stage.shown.links.count, 2)
    }

    func testTheTopLineLoadsOlderMessages() async throws {
        stage = try await RoomStage()
        let room = try await stage.open(Records.timeline(rows(0..<3), more: true))
        try await waitUntil("a page by itself") { room.count("older") == 1 }
        try await find("timeline.older").activate()
        try await waitUntil("a page by the button") { room.count("older") == 2 }
        try await stage.publish(
            Records.timeline(rows(0..<3), more: true, error: ErrorInfo(kind: .network, reason: nil)), in: room)
        try await find("timeline.retry").activate()
        try await waitUntil("a page by Retry") { room.count("older") == 3 }
    }

    func testRetryOpensTheRoomAgain() async throws {
        stage = try await RoomStage()
        stage.account.onOpen { _ in throw FfiError.Internal(reason: "none") }
        stage.app.open(.room(rid: RoomStage.rid))
        let retry = try await find("timeline.retry")
        stage.account.onOpen { _ in }
        retry.activate()
        try await waitUntil("the room is open") { self.stage.model?.phase == .open }
    }

    // What VoiceOver is told

    private let failure = ErrorInfo(kind: .network, reason: nil)

    /// The sentences said from now on.
    private final class Told { var sentences: [LocalizedText] = [] }

    private func listen() -> Told {
        let told = Told()
        Say.said = { told.sentences.append($0) }
        addTeardownBlock { @MainActor in Say.said = nil }
        return told
    }

    func testARoomThatDoesNotOpenIsToldEachTime() async throws {
        stage = try await RoomStage()
        let told = listen()
        let gate = Gate()
        stage.account.onOpen { _ in
            await gate.pass()
            throw FfiError.Internal(reason: "none")
        }
        stage.app.open(.room(rid: RoomStage.rid))
        _ = try await find("room.opening")
        XCTAssertEqual(told.sentences.count, 0)
        gate.open()
        try await waitUntil("the sentence") { told.sentences.count == 1 }
        try await find("timeline.retry").activate()
        try await waitUntil("the sentence again") { told.sentences.count == 2 }
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(told.sentences.count, 2)
        guard case .failed(let sentence)? = stage.model?.phase else { return XCTFail("it is open") }
        XCTAssertTrue(told.sentences.allSatisfy { $0 == sentence }, "another sentence")
        stage.shown.phase = .inactive
        try await Task.sleep(for: .milliseconds(100))
        stage.model?.retry()
        try await waitUntil("the third failure") { self.stage.model?.failures == 3 }
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(told.sentences.count, 2, "said while the app is not in front")
        stage.shown.phase = .active
        try await waitUntil("told at the return") { told.sentences.count == 3 }
        // Once more on the way to the background, and it has opened by the time of the return.
        stage.shown.phase = .inactive
        try await Task.sleep(for: .milliseconds(100))
        stage.model?.retry()
        try await waitUntil("the fourth failure") { self.stage.model?.failures == 4 }
        // The page hears of it.
        try await Task.sleep(for: .milliseconds(200))
        stage.account.onOpen { _ in }
        stage.model?.retry()
        try await waitUntil("open") { self.stage.model?.phase == .open }
        try await Task.sleep(for: .milliseconds(100))
        stage.shown.phase = .active
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(told.sentences.count, 3, "it is over")
    }

    func testAShortMessageIsToldWhenTheAppIsInFront() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline(rows(0..<3)))
        let told = listen()
        stage.shown.phase = .inactive
        try await stage.frames(5)
        stage.app.messages.post(L10n.mobile_room_no_app_for_link)
        _ = try await find("message.text")
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(told.sentences, [], "said while the app is not in front")
        stage.shown.phase = .active
        try await waitUntil("told") { !told.sentences.isEmpty }
        stage.shown.phase = .inactive
        try await stage.frames(5)
        stage.shown.phase = .active
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(told.sentences, [L10n.mobile_room_no_app_for_link], "once")
    }

    func testAPageThatDoesNotComeIsToldEachTime() async throws {
        // The first page of the room, and one above messages.
        for loaded in [false, true] {
            stage = try await RoomStage()
            let rows = loaded ? rows(0..<3) : []
            // It grows with every change, as the core's.
            var version: UInt64 = 0
            func timeline(loading: Bool = false, typing: LocalizedText? = nil) -> TimelineSnapshot {
                version += 2
                let timeline = Records.timeline(
                    rows, more: true, loading: loading, loaded: loaded, error: loading ? nil : failure,
                    version: version)
                return typing.map { timeline.with(typing: $0) } ?? timeline
            }
            let room = try await stage.open()
            let told = listen()
            try room.publish(timeline(loading: true))
            try await waitUntil("the ring") { self.stage.model?.top == .loading }
            try room.publish(timeline())
            try await waitUntil("the sentence") { told.sentences.count == 1 }
            // The same state once more.
            let typing = L10n.mobile_text(text: "Leo is typing")
            try room.publish(timeline(typing: typing))
            try await waitUntil("the update") { self.stage.model?.typing == typing }
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertEqual(told.sentences.count, 1, "told again of the same failure")

            // The core answers after it has told how the page ended.
            let page = Gate()
            room.onOlder {
                await page.pass()
                return false
            }
            try await find("timeline.retry").activate()
            try await waitUntil("a page by Retry") { room.count("older") > 0 }
            try room.publish(timeline(loading: true))
            // Above messages, or alone on the page.
            try await waitUntil("the ring again") {
                self.stage.model?.top == .loading && self.stage.model?.content == (loaded ? .lines : .loading)
            }
            // The answer can be here before the timeline that ends the ring.
            let last = timeline()
            room.set(last)
            page.open()
            try await Task.sleep(for: .milliseconds(100))
            try room.publish(last)
            try await waitUntil("the sentence again") { told.sentences.count == 2 }
            XCTAssertEqual(stage.model?.failures, 2, "a failure counted twice")
            XCTAssertTrue(told.sentences.allSatisfy { $0 == Sentences.inRoom(failure) }, "another sentence")

            stage.shown.phase = .inactive
            try await Task.sleep(for: .milliseconds(100))
            try room.publish(timeline(loading: true))
            try await waitUntil("the third ring") { self.stage.model?.top == .loading }
            try room.publish(timeline())
            try await waitUntil("the third failure") { self.stage.model?.failures == 3 }
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertEqual(told.sentences.count, 2, "said while the app is not in front")
            stage.shown.phase = .active
            try await waitUntil("told at the return") { told.sentences.count == 3 }
            XCTAssertTrue(told.sentences.allSatisfy { $0 == Sentences.inRoom(failure) }, "another sentence")
            try await stage.close()
            stage = nil
        }
    }

    // What VoiceOver meets

    func testMessagesComeBeforeTheLineBelowThem() async throws {
        stage = try await RoomStage()
        let timeline = Records.timeline(rows(0..<3), body: .waitingKeys)
        try await stage.publish(
            timeline.with(typing: L10n.mobile_text(text: "Leo is typing")), in: try await stage.open(timeline))
        try stage.connect(.offline, saved: SavedData(atMs: 1_000_000))
        stage.app.messages.post(L10n.mobile_room_no_app_for_link)
        _ = try await find("strip.0")
        _ = try await find("message.text")
        try await stage.frames(20)
        let wanted = [
            "strip.0", "timeline.state", "row.0", "row.1", "row.2", "room.typing", "room.bottom",
            "message.text",
        ]
        XCTAssertEqual(Ear.elements(stage.window).map(\.id).filter(wanted.contains), wanted)
    }

    /// A line that has no room is not there for VoiceOver either.
    func testALineWithoutRoomIsNotRead() async throws {
        stage = try await RoomStage(size: .extraExtraExtraLarge)
        try await stage.open(Records.timeline(rows(0..<30), body: .waitingKeys))
        try stage.connect(.offline, saved: SavedData(atMs: 1_000_000))
        _ = try await find("strip.0")
        let note = try await find("timeline.state")
        // The page ends where the note does, whatever the phone: nothing is left for a message.
        let frame = stage.window.frame
        stage.window.frame.size.height = note.object.accessibilityFrame.maxY
        try await waitUntil("the note is read where nobody sees it") {
            self.element("strip.0") != nil && self.element("timeline.state") == nil
        }
        stage.window.frame = frame
        _ = try await find("timeline.state")
    }

    /// As over the rooms, also when their list was live before.
    func testSavedMessagesHaveTheirWord() async throws {
        stage = try await RoomStage()
        let texts = stage.shown.texts
        let saved = Records.timeline(rows(0..<30), loading: true, loaded: false, saved: true)
        let room = try await stage.open(saved)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(element("strip.0"), "while the workspace is online the messages are on their way")
        try stage.connect(.offline)
        let line = try await find("strip.1")
        XCTAssertEqual(line.label, texts.resolve(L10n.mobile_cache_saved))
        try await stage.publish(Records.timeline(rows(0..<30)), in: room)
        try await waitUntil("no word of messages that the server has sent") { self.element("strip.1") == nil }
        XCTAssertNotNil(element("strip.0"))
    }

    func testTheLineBelowSaysThatEncryptedMessagesCannotBeUnlocked() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityLarge] {
            stage = try await RoomStage(size: size)
            let sentence = stage.shown.texts.resolve(L10n.mobile_room_encryption_later)
            let room = try await stage.open(Records.timeline(rows(0..<3)))
            XCTAssertNil(element("composer.line"))
            let locked = R.row(.encrypted(reason: .locked)).named("3", atMs: 3000)
            try await stage.publish(Records.timeline(rows(0..<3) + [locked]), in: room)
            try await waitUntil("the sentence") { self.element("composer.line")?.label == sentence }
            try await stage.close()
            stage = nil
        }
    }

    /// With less room than for one row there is no list, and it asks for nothing.
    func testAListWithoutRoomIsCovered() async throws {
        stage = try await RoomStage()
        try await stage.open(Records.timeline(rows(0..<3)))
        let controller = try XCTUnwrap(stage.controller)
        XCTAssertFalse(controller.isCovered)
        let frame = stage.window.frame
        stage.window.frame.size.height = 190
        try await waitUntil("no list") { controller.isCovered }
        stage.window.frame = frame
        try await waitUntil("the list") { !controller.isCovered }
    }

    func testTheButtonOfAnIgnoredMessageShowsIt() async throws {
        stage = try await RoomStage()
        var shown = 0
        let row = RowValue(R.row(R.plain("words"), collapsed: .ignoredAuthor), in: TimelineDrawing.made().context())
        let part = try XCTUnwrap(
            row.face(startsGroup: true, showsAnyway: false, showsSpoilers: false).parts.first {
                if case .collapsed = $0 { return true } else { return false }
            })
        stage.window.rootViewController = UIHostingController(rootView: PartView(part: part) { shown += 1 })
        func button() -> Ear.Element? {
            Ear.elements(stage.window).first { $0.object.accessibilityTraits.contains(.button) }
        }
        try await waitUntil("the button") { button() != nil }
        button()?.activate()
        XCTAssertEqual(shown, 1)
    }

    // What the phone tells

    /// Each of them alone draws the rows anew; without one a clock that went on does not.
    func testThePhoneTellsOfAnotherTime() async throws {
        let noon = Date(timeIntervalSince1970: 1_797_595_200)
        RowClock.phone = RowClock.Phone(now: noon)
        stage = try await RoomStage()
        let row = R.row(R.plain("words")).named("0", atMs: Int64(noon.timeIntervalSince1970 - 3600) * 1000)
        try await stage.open(Records.timeline([row]))
        var day = try await day()
        var time = try await find("row.0").label
        func tell(_ name: Notification.Name) { NotificationCenter.default.post(name: name, object: nil) }

        RowClock.phone?.now = noon + 86_400
        try await stage.frames(10)
        XCTAssertEqual(dayNow(), day)
        tell(UIApplication.significantTimeChangeNotification)
        try await waitUntil("a new day") { self.dayNow() != day }
        day = try await self.day()

        RowClock.phone?.zone = try XCTUnwrap(TimeZone(secondsFromGMT: 7200))
        tell(.NSSystemTimeZoneDidChange)
        try await waitUntil("another zone") { self.element("row.0")?.label != time }
        time = try await find("row.0").label

        RowClock.phone?.region = Locale(identifier: "en_US")
        tell(NSLocale.currentLocaleDidChangeNotification)
        try await waitUntil("12 hours") { self.element("row.0")?.label != time }

        stage.shown.phase = .inactive
        try await stage.frames(10)
        RowClock.phone?.now = noon + 2 * 86_400
        try await stage.frames(10)
        XCTAssertEqual(dayNow(), day)
        stage.shown.phase = .active
        try await waitUntil("the return on another day") { self.dayNow() != day }
    }

    private func dayNow() -> String? {
        Ear.elements(stage.window).first { $0.id.hasPrefix("day.") }?.label
    }

    private func day() async throws -> String {
        try await waitUntil("a day") { self.dayNow() != nil }
        return try XCTUnwrap(dayNow())
    }
}
