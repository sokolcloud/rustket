import RustketCore
import XCTest

@testable import RustketKit

/// What the page of a thread shows of its messages, and what of them is reported.
@MainActor
final class ThreadReadingTests: ThreadTestCase {
    private func lines(_ page: Page) -> [String] { page.model.view.lines.map(\.id) }

    private func messageLine(_ id: String) -> String { TimelineLines.id(ofMessage: id) }

    private func replies(_ numbers: ClosedRange<Int>) -> [MessageRow] {
        numbers.map { Records.message("n\($0)", at: Int64($0) * 1000, tmid: "p") }
    }

    func testAThreadReportsItsRowsAsARoomDoesAndNeverMarksItself() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        XCTAssertEqual(thread.seen, ["p", "r1", "r2"])
        XCTAssertNil(thread.model.reading.bar)
        thread.model.reading.markRead()
        thread.model.reading.jumpToFirstUnread()
        try await quietWindow(0.05)
        XCTAssertFalse(thread.room.calls.contains { $0.hasPrefix("markRead") })
        XCTAssertFalse(thread.model.reading.isJumping)
        // Behind a pull of Notification Center nothing is seen, and what is there afterwards is reported anew.
        app.scene(.inactive)
        try await publish([first, second, Records.message("new", at: 60, tmid: "p")], in: thread)
        thread.list.toEnd()
        thread.list.lay()
        XCTAssertEqual(thread.seen, [])
        app.scene(.active)
        try await waitUntil("shown") { thread.room.isShown }
        try await thread.list.stand()
        XCTAssertEqual(thread.seen, ["p", "r1", "r2", "new"])
    }

    /// Whatever the timeline says: these are a room's.
    func testAThreadHasNeitherDividerNorBarNorBeginning() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let marked = Records.timeline(
            [first, second], rid: "general", divider: "r2", reading: .olderMessages, first: "r2", version: 5000,
            thread: Records.thread("p", parent: parent))
        try thread.room.publish(marked)
        try await waitUntil("taken") { thread.model.newest?.version == 5000 }
        for line in thread.model.view.lines {
            switch thread.model.view.item(line.id) {
            case .divider, .top: XCTFail("a line of a room")
            default: break
            }
        }
        XCTAssertNil(thread.model.reading.bar)
    }

    func testTheParentIsAboveTheRepliesWithThePagingRowBetween() async throws {
        let room = try await enterRoom()
        app.openThread(of: "p", in: room.model)
        let model = try XCTUnwrap(app.room(Self.thread))
        let thread = try await page(Self.thread, replies(51...60))
        let all = lines(thread)
        XCTAssertEqual(all.first, messageLine("p"))
        XCTAssertEqual(all[1], TimelineLines.top)
        XCTAssertEqual(model.view.topIndex, 1)
        XCTAssertEqual(all.last, messageLine("n60"))
        // Neither its own thread's line nor where a reply is from.
        for line in model.view.lines {
            guard case .message(let row)? = model.view.item(line.id) else { continue }
            let isMarked = row.face(startsGroup: true, showsAnyway: false, showsSpoilers: false).parts.contains {
                part in
                switch part {
                case .thread, .inThread: true
                default: false
                }
            }
            XCTAssertFalse(isMarked, line.id)
        }
        // An older page comes under the first message.
        try await publish(replies(31...60), in: thread, more: true)
        XCTAssertEqual(Array(lines(thread).prefix(2)), [messageLine("p"), TimelineLines.top])
    }

    func testTheTitleTheRepliesAndTheRoomsLine() async throws {
        let room = try await enterRoom()
        XCTAssertNil(room.model.thread)
        let line = try XCTUnwrap(room.model.view.item(messageLine("p")))
        guard case .message(let row) = line else { return XCTFail("no message") }
        let parts = row.face(startsGroup: true, showsAnyway: false, showsSpoilers: false).parts
        XCTAssertTrue(parts.contains { if case .thread = $0 { true } else { false } })
        let thread = try await enterThread(from: room)
        XCTAssertEqual(thread.model.thread?.title, L10n.mobile_text(text: "The plan"))
        XCTAssertEqual(thread.model.thread?.replies, L10n.room_panel_thread_replies(count: 1))
        XCTAssertEqual([room.model.isUnderPage, thread.model.isUnderPage], [true, false])
    }

    /// The list draws a line again only for a new revision.
    func testTheLineOverTheRepliesHasTheirNumber() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        func line() -> TimelineLine? { thread.model.view.lines.first { $0.id == TimelineLines.top } }
        XCTAssertEqual(
            thread.model.view.item(TimelineLines.top),
            .replies(.start, offersOlder: false, count: L10n.room_panel_thread_replies(count: 1)))
        let before = try XCTUnwrap(line()).revision
        let more = Records.thread("p", parent: parent, replies: 2)
        try await publish([first, second], in: thread, thread: more)
        XCTAssertGreaterThan(try XCTUnwrap(line()).revision, before)
        XCTAssertEqual(
            thread.model.view.item(TimelineLines.top),
            .replies(.start, offersOlder: false, count: L10n.room_panel_thread_replies(count: 2)))
        let same = try XCTUnwrap(line()).revision
        try await publish([first], in: thread, thread: more)
        XCTAssertEqual(line()?.revision, same)
    }

    /// It is waited for, it fails, and "Retry" is the one way to it.
    func testAParentThatIsNotThere() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        // Without a connection nothing asks for it.
        try await publish([first, second], in: thread, thread: Records.thread("p", hides: true))
        XCTAssertNil(thread.model.parent)
        let waiting = Records.thread("p", waiting: true)
        let early = Records.timeline([first], loaded: false, version: 6000, thread: waiting)
        try thread.room.publish(early)
        try await waitUntil("taken") { thread.model.newest?.version == 6000 }
        XCTAssertEqual(thread.model.parent, .loading)
        XCTAssertEqual(Array(lines(thread).prefix(2)), [TimelineLines.parent, TimelineLines.top])
        let error = ErrorInfo(kind: .timeout, reason: nil)
        let failed = Records.timeline([first, second], version: 6001, thread: Records.thread("p", error: error))
        try thread.room.publish(failed)
        try await waitUntil("taken") { thread.model.newest?.version == 6001 }
        guard case .failed(let sentence)? = thread.model.parent else { return XCTFail("not failed") }
        XCTAssertEqual(sentence, Sentences.inRoom(error))
        XCTAssertTrue(thread.model.isFailing)
        XCTAssertEqual(thread.model.lastFailure, sentence)
        let gate = Gate()
        thread.room.onOlder {
            await gate.pass()
            return true
        }
        let failures = thread.model.failures
        thread.model.loadOlder()
        thread.model.loadOlder()
        XCTAssertEqual(thread.model.parent, .loading)
        try await waitUntil("asked") { thread.room.count("older") > 0 }
        XCTAssertEqual(thread.room.count("older"), 1)
        // The core takes the error back while it asks.
        let asked = Records.thread("p", waiting: true, title: nil, following: nil)
        try thread.room.publish(Records.timeline([first, second], version: 6002, thread: asked))
        try await waitUntil("taken") { thread.model.newest?.version == 6002 }
        XCTAssertEqual(thread.model.parent, .loading)
        XCTAssertEqual(lines(thread).first, TimelineLines.parent)
        try thread.room.publish(Records.timeline([first, second], version: 6003, thread: failed.thread))
        gate.open()
        try await waitUntil("failed again") { thread.model.parent == .failed(sentence) }
        XCTAssertEqual(thread.model.failures, failures + 1)
        try await publish([first, second], in: thread)
        XCTAssertNil(thread.model.parent)
        XCTAssertEqual(lines(thread).first, messageLine("p"))
    }

    /// The core has it and shows none: nothing is waited for.
    func testAParentThatTheRoomHides() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let quiet = Records.header(threads: false)
        let removed = ThreadInfo(
            tmid: "p", parent: nil, parentError: nil, title: L10n.sidebar_thread_removed, replies: 2, following: nil,
            alsoSendDefault: false)
        let asked = Records.thread("p", waiting: true, title: nil, following: nil)
        let hidden = Records.thread("p", hides: true, title: nil, following: nil)
        let table: [(ThreadInfo, RoomHeader?, ThreadParent?)] = [
            (asked, nil, .loading), (hidden, nil, nil), (asked, nil, .loading), (removed, nil, nil),
            (asked, quiet, .loading), (hidden, quiet, nil),
        ]
        for (index, (info, header, parent)) in table.enumerated() {
            let version = 7000 + UInt64(index) * 2
            let plain = Records.timeline([first, second], version: version, thread: info)
            let timeline = header.map { Records.changed(plain, header: $0) } ?? plain
            try thread.room.publish(timeline)
            try await waitUntil("taken") { thread.model.newest?.version == timeline.version }
            XCTAssertEqual(thread.model.parent, parent, "\(index)")
            XCTAssertEqual(lines(thread).first == TimelineLines.parent, parent != nil, "\(index)")
        }
    }

    // The reply one came for

    private func openAt(
        _ id: String, _ rows: [MessageRow], _ reveal: @escaping @Sendable () async throws -> Reveal
    ) async throws -> Page {
        let room = try await enterRoom()
        a.onLink { _ in LinkTarget(target: .room(rid: "general"), messageId: id) }
        room.room.onLocate { _ in MessagePlace(threadId: "p", tsMs: 20_000) }
        a.onOpened { opened in
            guard opened.tmid() != nil else { return }
            opened.onReveal { _ in try await reveal() }
        }
        _ = await app.follow(link: "x", in: room.model)
        try await waitUntil("the thread") { app.places.count == 2 }
        let model = try XCTUnwrap(app.room(Self.thread))
        model.draw(in: Records.setting())
        try await waitUntil("open") { model.phase == .open }
        let handle = try XCTUnwrap(a.opened.last { $0.tmid() != nil })
        let thread = Page(model: model, room: handle, list: ScreenList(model))
        try await publish(rows, in: thread, more: true)
        thread.list.toEnd()
        thread.list.lay()
        return thread
    }

    func testAReplyIsPagedToWithNothingReportedUntilTheListIsThere() async throws {
        let gate = Gate()
        let older = replies(1...60)
        let thread = try await openAt("n20", replies(41...60)) {
            await gate.pass()
            return .shown
        }
        try await waitUntil("asked") { thread.room.count("reveal n20") == 1 }
        XCTAssertFalse(thread.room.calls.contains { $0.hasPrefix("locate") })
        for _ in 0..<3 {
            thread.list.lay()
            try await quietWindow(0.02)
        }
        XCTAssertFalse(thread.room.calls.contains { $0.hasPrefix("shown") })
        try await publish(older, in: thread)
        gate.open()
        try await waitUntil("the way") { thread.model.reading.target != nil }
        XCTAssertFalse(thread.room.calls.contains { $0.hasPrefix("shown") })
        try await thread.list.go()
        XCTAssertEqual(thread.model.reading.lit, messageLine("n20"))
        XCTAssertTrue(thread.seen.contains("n20"))
        XCTAssertFalse(thread.room.calls.contains("shown n60"))
    }

    func testAReplyThatIsNeverFoundShowsTheNewestRepliesReportedFromThen() async throws {
        let ends: [(String, Result<Reveal, FfiError>, LocalizedText?)] = [
            ("gone", .success(.gone), L10n.mobile_show_gone),
            ("the beginning", .success(.notLoaded), L10n.room_timeline_jump_not_loaded),
            ("a failure", .failure(.Timeout), Sentences.inRoom(FfiError.Timeout)),
        ]
        for (what, end, sentence) in ends {
            let gate = Gate()
            let thread = try await openAt("n20", replies(41...60)) {
                await gate.pass()
                return try end.get()
            }
            try await waitUntil("asked") { thread.room.count("reveal n20") == 1 }
            XCTAssertFalse(thread.room.calls.contains { $0.hasPrefix("shown") }, what)
            gate.open()
            try await waitUntil("the end") { !thread.model.reading.isSeeking }
            XCTAssertNil(thread.model.reading.target, what)
            try await thread.list.stand()
            XCTAssertTrue(thread.seen.contains("n60"), what)
            XCTAssertEqual(messages(), sentence.map { [$0] } ?? [], what)
            leave()
        }
        _ = log.taken()
    }

    func testAPersonWhoScrollsReadsFromThere() async throws {
        let gate = Gate()
        let thread = try await openAt("n20", replies(41...60)) {
            await gate.pass()
            return .shown
        }
        try await waitUntil("asked") { thread.room.count("reveal n20") == 1 }
        thread.model.reading.touched()
        try await thread.list.stand()
        XCTAssertTrue(thread.seen.contains("n60"))
        gate.open()
        try await quietWindow(0.05)
        XCTAssertNil(thread.model.reading.target)
        XCTAssertEqual(messages(), [])
    }

    /// A message that a quote or a link in the thread names: a reply here, one of the room on the room's page.
    func testAMessageOfTheRoomThatAThreadNames() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        a.onLink { url in LinkTarget(target: .room(rid: "general"), messageId: url) }
        let places = ["r1": "p", "p": nil, "q": nil] as [String: String?]
        for page in [room, thread] {
            page.room.onLocate { MessagePlace(threadId: places[$0] ?? nil, tsMs: 40) }
        }
        // The core brings the first message of the thread as well.
        for id in ["r1", "p"] {
            thread.model.reading.show(id)
            try await waitUntil("the way") { thread.model.reading.target != nil }
            try await thread.list.go()
            XCTAssertEqual(thread.model.reading.lit, messageLine(id))
            isAt(Self.general, Self.thread)
        }
        thread.model.reading.show("q")
        try await waitUntil("the room") { app.places.count == 1 }
        XCTAssertTrue(app.room(Self.general) === room.model)
        try await waitUntil("shown") { room.room.isShown }
        try await waitUntil("the way") { room.model.reading.target != nil }
        try await room.list.go()
        XCTAssertEqual(room.model.reading.lit, messageLine("q"))
        XCTAssertFalse(room.room.calls.contains { $0.hasPrefix("locate") }, "it was found already")
        XCTAssertEqual(messages(), [])
    }

    func testTheButtonToTheNewestReply() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room, "p", replies(1...40))
        XCTAssertNil(thread.model.reading.toNewest)
        try await thread.list.drag(to: "n10")
        XCTAssertNotNil(thread.model.reading.toNewest)
        try await publish(replies(1...42), in: thread)
        try await waitUntil("counted") {
            thread.model.reading.toNewest == L10n.room_panel_thread_new_replies(count: "2")
        }
        XCTAssertEqual(messages(), [])
    }

    /// Its first message is longer than the screen, and there was nothing else to see.
    func testTheFirstRepliesOfAThreadAreCountedToo() async throws {
        app.open(.chat(Self.general))
        let first = Records.message("start", at: 10)
        let room = try await page(Self.general, [first, question])
        let info = Records.thread("start", parent: first, replies: 0)
        app.openThread(of: "start", in: room.model)
        let thread = try await page(Chat(rid: "general", thread: "start"), [], thread: info)
        let reading = thread.model.reading
        func lay(end: CGFloat) {
            let view = thread.model.view
            let lines = [(end - 940, end - 40), (end - 40, end)].enumerated().map { index, place in
                TimelineStanding.Line(view.lines[index], top: place.0, bottom: place.1)
            }
            reading.laidOut(
                RoomLayout(
                    number: view.number, viewing: view.viewing,
                    standing: TimelineStanding(lines: lines, free: 0...500, isAtBottom: end == 500), isSettled: true,
                    list: thread.list.place))
        }
        XCTAssertEqual(thread.model.view.lines.count, 2)
        lay(end: 500)
        XCTAssertNil(reading.toNewest)
        lay(end: 900)
        XCTAssertEqual(reading.toNewest, L10n.room_timeline_jump_to_latest)
        let mine = Records.message("n2", at: 2000, mine: true, tmid: "start")
        let replies = [1, 3].map { Records.message("n\($0)", at: Int64($0) * 1000, tmid: "start") }
        try await publish([replies[0], mine, replies[1]], in: thread, thread: info)
        XCTAssertEqual(reading.toNewest, L10n.room_panel_thread_new_replies(count: "2"))
    }

    /// They were there before, and come a little later than the first message.
    func testRepliesThatAreStillToLoadAreNoNewOnes() async throws {
        let room = try await enterRoom()
        app.openThread(of: "p", in: room.model)
        let model = try XCTUnwrap(app.room(Self.thread))
        model.draw(in: Records.setting())
        try await waitUntil("open") { model.phase == .open }
        let handle = try XCTUnwrap(a.opened.last)
        let info = Records.thread("p", parent: parent)
        try handle.publish(Records.timeline([], loading: true, loaded: false, version: 8000, thread: info))
        try await waitUntil("drawn") { model.view.lines.first?.id == TimelineLines.id(ofMessage: "p") }
        XCTAssertEqual(model.view.lines.count, 2)
        let list = ScreenList(model)
        try await list.stand()
        try handle.publish(Records.timeline(replies(1...40), version: 8001, thread: info))
        try await waitUntil("drawn") { model.view.lines.count > 40 }
        list.lay()
        XCTAssertEqual(model.reading.toNewest, L10n.room_timeline_jump_to_latest)
    }

    /// Older replies come under the first message: held by it they would push down what one reads.
    func testWhatStaysWhenOlderRepliesCome() async {
        func line(_ id: String, _ at: Int64, isMessage: Bool = true) -> TimelineLine {
            TimelineLine(id: id, atMs: at, isMessage: isMessage)
        }
        let (first, top) = (line("m:p", 1), line(TimelineLines.top, 0, isMessage: false))
        let (a, b) = (line("m:a", 50), line("m:b", 60))
        func standing(_ lines: [TimelineLine]) -> TimelineStanding {
            TimelineStanding(
                lines: lines.enumerated().map { index, line in
                    .init(line, top: CGFloat(index) * 50, bottom: CGFloat(index + 1) * 50)
                }, free: 0...500, isAtBottom: false)
        }
        let next = [first, top, line("m:z", 40), a, b]
        XCTAssertEqual(
            TimelineAnchor.hold(standing([first, top, a, b]), new: next), .line(id: "m:a", edge: .top, at: 100))
        // Without one it is all there is.
        XCTAssertEqual(TimelineAnchor.hold(standing([first, top]), new: next), .line(id: "m:p", edge: .top, at: 0))
        // In a room the first line is none of a message.
        XCTAssertEqual(
            TimelineAnchor.hold(standing([top, a, b]), new: [top, line("m:z", 40), a, b]),
            .line(id: "m:a", edge: .top, at: 50))
    }

    // The first message, asked for again

    private func withoutParent() async throws -> Page {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let error = ErrorInfo(kind: .timeout, reason: nil)
        try await publish([first, second], in: thread, thread: Records.thread("p", error: error))
        try await waitUntil("failed") { thread.model.parent?.isFailed == true }
        return thread
    }

    /// Its timeline can come with the answer, and the lines of many rows a while after it.
    func testARetryOfTheParentThatSucceedsSaysNoFailure() async throws {
        for count in [2, 800] {
            let thread = try await withoutParent()
            let failures = thread.model.failures
            let good = Records.timeline(
                replies(1...count), version: 9000, thread: Records.thread("p", parent: parent))
            thread.room.onOlder { [room = thread.room] in
                try room.publish(good)
                return true
            }
            thread.model.loadOlder()
            try await waitUntil("there") { thread.model.newest?.version == 9000 && thread.model.parent == nil }
            XCTAssertEqual(thread.model.failures, failures, "\(count) rows")
            leave()
        }
    }

    /// Below the first message, and it changes there: the list draws it anew only with another revision.
    func testThePagingRowOfAThreadIsDrawnAnewBelowTheFirstMessage() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        try await publish([first, second], in: thread, more: true)
        try await waitUntil("drawn") { thread.model.top == .more }
        func line() throws -> TimelineLine {
            let line = thread.model.view.lines[1]
            XCTAssertEqual(line.id, TimelineLines.top)
            return line
        }
        let before = try line()
        let error = ErrorInfo(kind: .timeout, reason: nil)
        let now = Records.timeline(
            [first, second], more: true, error: error, version: 9000, thread: Records.thread("p", parent: parent))
        try thread.room.publish(now)
        try await waitUntil("failed") { thread.model.top.isFailed }
        let failed = try line()
        XCTAssertNotEqual(failed.revision, before.revision)
        let gate = Gate()
        thread.room.onOlder {
            await gate.pass()
            return true
        }
        thread.model.loadOlder()
        XCTAssertEqual(thread.model.top, .loading)
        XCTAssertNotEqual(try line().revision, failed.revision)
        gate.open()
    }

    /// Before the first page only the first message, or what stands for it, is something to be shown.
    func testWhatAThreadShowsBeforeItsFirstPage() async throws {
        let room = try await enterRoom()
        let thread = try await enterThread(from: room)
        let error = ErrorInfo(kind: .timeout, reason: nil)
        let table: [(ThreadInfo, Bool, RoomContent)] = [
            (Records.thread("p", waiting: true), false, .loading), (Records.thread("p", parent: parent), false, .lines),
            (Records.thread("p", error: error), false, .lines), (Records.thread("p", waiting: true), true, .lines),
        ]
        for (index, (info, loaded, content)) in table.enumerated() {
            let version = 9000 + UInt64(index)
            try thread.room.publish(Records.timeline(loaded: loaded, version: version, thread: info))
            try await waitUntil("taken") { thread.model.newest?.version == version }
            try await waitUntil("number \(index)") { thread.model.content == content }
        }
    }
}
