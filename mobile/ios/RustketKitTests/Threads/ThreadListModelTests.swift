import RustketCore
import XCTest

@testable import RustketKit

/// The list of a room's threads over a room whose answers the test gives. Most names are those of Android's
/// `ThreadListTest`. No failure prints a text.
@MainActor
final class ThreadListModelTests: XCTestCase {
    private let clock = ManualClock()
    private let tracker = CallTracker()
    private let log = FakeLog()
    private var changes: MessageChanges!
    private var room: FakeRoom!
    private var model: ThreadListModel!
    private var texts: [WaitingText] = []
    private var ends = 0
    private var told: [ChangeTold] = []

    private var lists: [FakeThreadList] { room.threadLists }

    override func setUp() async throws {
        room = FakeRoom("general", observer: RoomFeed().relay)
        changes = MessageChanges(tracker: tracker, clock: clock.model, log: { [log] in log.write($0) })
        changes.told = { [weak self] in self?.told.append($0) }
    }

    override func tearDown() async throws {
        model?.close()
        try await FakeLife.returns("the calls") { [tracker] in await tracker.idle() }
        for list in lists { XCTAssertEqual(list.count("detach"), 1, "a list is let go of once") }
        (model, room, changes) = (nil, nil, nil)
    }

    private func make(_ header: RoomHeader? = Records.header()) {
        model = ThreadListModel(
            rid: "general", room: room, header: header, tracker: tracker, clock: clock.model, changes: changes,
            texts: { [weak self] in self?.texts ?? [] }, goesOn: {}, onEnd: { [weak self] in self?.ends += 1 },
            log: { [log] in log.write($0) })
        model.draw(in: Records.setting())
    }

    /// The list of this number is there and shows these threads.
    @discardableResult
    private func list(
        _ number: Int = 1, _ ids: String..., total: UInt64? = nil, more: Bool = false, line: UInt = #line
    ) async throws -> FakeThreadList {
        try await waitUntil("the list, line \(line)") { lists.count == number }
        let list = lists[number - 1]
        try list.publish(list.next(ids.map { Records.threadRow($0) }, total: total, more: more))
        try await waitUntil("its rows, line \(line)") { self.ids == ids && model.footer != .loading }
        return list
    }

    private var ids: [String] { model.rows.map(\.id) }

    private func pause() async throws {
        try await waitUntil("the pause") { clock.waits.contains { $0 <= FilterSender.pause } }
        clock.advance(by: FilterSender.pause)
    }

    func testAListOpensWithItsFilterAndShowsItsSnapshots() async throws {
        make(Records.header(unreadThreads: ["p"]))
        XCTAssertEqual(model.filter, .unread)
        XCTAssertEqual(model.footer, .loading)
        let first = try await list(1, "p", "q")
        XCTAssertEqual([first.words], [""])
        XCTAssertEqual(first.filter, .unread)
        XCTAssertEqual(model.footer, .none)
        XCTAssertEqual(model.outcome?.text, L10n.mobile_find_found(count: 2))
        // What a row shows changes in place.
        try first.publish(first.next([Records.threadRow("p", replies: 7), Records.threadRow("q")]))
        try await waitUntil("changed") { model.rows.first?.replies == "Replies: 7" }
        XCTAssertEqual(ids, ["p", "q"])
        let said = model.outcome
        try first.publish(first.next([Records.threadRow("p")]))
        try await waitUntil("changed") { ids == ["p"] }
        XCTAssertEqual(model.outcome, said, "the end of a list is said once")
    }

    func testANewFilterIsANewListAndTheOldOnesLateWordsAreDropped() async throws {
        make()
        let old = try await list(1, "p")
        model.choose(.following)
        XCTAssertEqual(old.count("detach"), 1)
        // As on Android the old rows make room at once.
        XCTAssertEqual(ids, [])
        XCTAssertEqual(model.footer, .loading)
        try old.deliver(late: old.next([Records.threadRow("late")]))
        try await quietWindow(0.05)
        XCTAssertEqual(ids, [])
        let next = try await list(2, "q")
        XCTAssertEqual(next.filter, .following)
        XCTAssertEqual(model.listNumber, 2)
        model.choose(.following)
        XCTAssertEqual(model.footer, .none, "the same filter is no new list")
        XCTAssertEqual(room.calls, ["threads all", "threads following"])
    }

    /// The first answer comes last.
    func testTwoFiltersWhoseAnswersComeTheOtherWayRound() async throws {
        let gate = Gate()
        room.onThreadList { list in if list.filter == .all { await gate.pass() } }
        make()
        model.choose(.unread)
        try await waitUntil("the second") { lists.count == 1 }
        try lists[0].publish(lists[0].next([Records.threadRow("q")]))
        try await waitUntil("its rows") { ids == ["q"] }
        gate.open()
        try await waitUntil("the first") { lists.count == 2 }
        let late = lists[1]
        XCTAssertEqual(late.filter, .all)
        try await waitUntil("let go of") { late.count("detach") == 1 }
        XCTAssertEqual(lists[0].count("detach"), 0)
        XCTAssertEqual(ids, ["q"])
    }

    func testNothingIsOpenedWhileTypingGoesOnAndTheOldRowsStay() async throws {
        make()
        try await list(1, "p")
        model.type("pl")
        clock.advance(by: .milliseconds(200))
        model.type("pla")
        clock.advance(by: .milliseconds(200))
        try await quietWindow(0.05)
        XCTAssertEqual(lists.count, 1)
        XCTAssertEqual(ids, ["p"])
        try await pause()
        try await waitUntil("the search") { lists.count == 2 }
        XCTAssertTrue(lists[1].words == "pla")
        XCTAssertEqual(lists[0].count("detach"), 1)
    }

    func testTheSameTrimmedWordsAreNoNewList() async throws {
        make()
        try await list(1, "q")
        model.type("  plan ")
        try await pause()
        try await list(2, "p")
        XCTAssertTrue(lists[1].words == "plan")
        let count = lists.count
        model.type("plan")
        try await pause()
        try await quietWindow(0.05)
        XCTAssertEqual(lists.count, count)
        XCTAssertEqual(ids, ["p"])
        // Without words all threads are asked for at once.
        model.type("")
        try await waitUntil("all") { lists.count == count + 1 }
        XCTAssertEqual(lists.last?.words, "")
    }

    func testTheWordsAreCut() async throws {
        make()
        try await list(1, "p")
        model.type(String(repeating: "a", count: 1200))
        XCTAssertEqual(model.words.count, 1000)
        try await pause()
        try await waitUntil("the search") { lists.last?.words.count == 1000 }
    }

    func testAFilterWhileASearchWaitsIsOneNewListWithTheWordsTypedSoFar() async throws {
        make()
        try await list(1, "p")
        model.type("plan")
        model.choose(.following)
        try await waitUntil("one list") { lists.count == 2 }
        XCTAssertTrue(lists[1].words == "plan")
        XCTAssertEqual(lists[1].filter, .following)
        clock.advance(by: .seconds(1))
        try await quietWindow(0.05)
        XCTAssertEqual(lists.count, 2)
    }

    func testTheSameWordsAreSearchedForAgainAfterAFailure() async throws {
        make()
        try await list(1, "p")
        room.onThreadList { _ in throw FfiError.NotConnected }
        model.type("plan")
        try await pause()
        try await waitUntil("failed") { model.footer.isFailure }
        room.onThreadList(nil)
        model.type("plan ")
        try await pause()
        try await list(2, "p")
        XCTAssertTrue(lists[1].words == "plan")
        _ = log.taken()
    }

    /// The clock or the language of the phone is another one: the core's rows are the same.
    func testTheRowsAreMadeAnewForAnotherClockAndLanguage() async throws {
        make()
        try await waitUntil("the list") { lists.count == 1 }
        try lists[0].publish(lists[0].next([Records.threadRow("p", at: RowRecords.at, replies: 7)]))
        try await waitUntil("its rows") { ids == ["p"] }
        let before = model.rows[0]
        let zone = try XCTUnwrap(TimeZone(identifier: "Asia/Bangkok"))
        model.draw(in: Records.setting(RowRecords.context(formats: RowRecords.formats(zone: zone))))
        XCTAssertNotEqual(model.rows[0].time, before.time)
        XCTAssertEqual(model.rows[0].replies, before.replies)
        let texts = Texts(directory: KitFiles.strings, language: .ru) { _ in }
        model.draw(in: Records.setting(RowRecords.context(texts: texts)))
        XCTAssertEqual(model.rows[0].time, before.time)
        XCTAssertEqual(model.rows[0].replies, texts.resolve(L10n.room_panel_replies(count: "7")))
        XCTAssertNotEqual(model.rows[0].replies, before.replies)
    }

    // Pages

    /// Its answer comes while the next list stands there with a page of its own on its way.
    func testAPageOfTheListBeforeFailsWithoutAWord() async throws {
        make()
        let old = try await list(1, "p", more: true)
        let (first, second) = (Gate(), Gate())
        old.onMore {
            await first.pass()
            throw FfiError.NotConnected
        }
        model.endReached(model.number)
        try await waitUntil("asked") { old.count("more") == 1 }
        model.choose(.following)
        let next = try await list(2, "q", more: true)
        next.onMore {
            await second.pass()
            return true
        }
        model.endReached(model.number)
        try await waitUntil("asked") { next.count("more") == 1 }
        first.open()
        try await waitUntil("the old answer") { log.taken().contains { $0.hasPrefix("threads not loaded") } }
        try await quietWindow(0.05)
        XCTAssertEqual(model.footer, .loading, "the page of this list is on its way still")
        XCTAssertEqual(model.failures, 0)
        second.open()
        try await waitUntil("answered") { model.footer == .none }
        XCTAssertEqual(ids, ["q"])
    }

    /// The room hears of it by itself.
    func testAPageOfARoomThatIsGoneLeavesWithoutAWord() async throws {
        for error in [FfiError.UnknownRoom, .NotSignedIn] {
            ends = 0
            make()
            let list = try await list(lists.count + 1, "p", more: true)
            list.onMore { throw error }
            model.endReached(model.number)
            try await waitUntil("it leaves") { ends == 1 }
            XCTAssertFalse(model.footer.isFailure)
            XCTAssertEqual(model.failures, 0)
        }
        _ = log.taken()
    }

    func testTheNextPageIsAskedForAtTheEndOneAtATimeAndAFailedOneWaitsForRetry() async throws {
        make()
        let list = try await list(1, "p", total: 9, more: true)
        try await quietWindow(0.05)
        XCTAssertEqual(list.count("more"), 0, "nobody has seen the end")
        let gate = Gate()
        list.onMore { [weak list] in
            await gate.pass()
            guard let list else { return false }
            try list.publish(list.next([Records.threadRow("p"), Records.threadRow("q")], total: 9, more: true))
            return true
        }
        model.endReached(model.number - 1)
        XCTAssertEqual(model.footer, .none, "older lines")
        model.endReached(model.number)
        XCTAssertEqual(model.footer, .loading)
        model.endReached(model.number)
        model.endReached(model.number)
        try await waitUntil("asked") { list.count("more") == 1 }
        gate.open()
        try await waitUntil("the page") { ids == ["p", "q"] && model.footer == .none }
        XCTAssertEqual(list.count("more"), 1)
        // The next one fails.
        let error = ErrorInfo(kind: .network, reason: nil)
        list.onMore { [weak list] in
            guard let list else { return false }
            let rows = ["p", "q"].map { Records.threadRow($0) }
            list.set(list.next(rows, total: 9, more: true, error: error))
            throw FfiError.Timeout
        }
        model.endReached(model.number)
        try await waitUntil("failed") { model.footer == .error(why: Sentences.inRoom(error)) }
        XCTAssertEqual(model.failures, 1)
        model.endReached(model.number)
        try await quietWindow(0.05)
        XCTAssertEqual(list.count("more"), 2, "it waits for Retry")
        model.retry()
        XCTAssertEqual(model.footer, .loading)
        try await waitUntil("failed again") { model.failures == 2 }
        XCTAssertEqual(list.count("more"), 3)
        XCTAssertEqual(ids, ["p", "q"])
        _ = log.taken()
    }

    /// The answer is there, and the list says nothing of a failure.
    func testAPageThatFailsWithoutAWordInTheListWaitsToo() async throws {
        make()
        let list = try await list(1, "p", more: true)
        list.onMore { throw FfiError.NotConnected }
        model.endReached(model.number)
        try await waitUntil("failed") { model.footer.isFailure }
        XCTAssertEqual(model.footer, .error(why: L10n.mobile_invite_not_connected))
        model.endReached(model.number)
        try await quietWindow(0.05)
        XCTAssertEqual(list.count("more"), 1)
        // The list loads by itself: the failure is over.
        try list.publish(list.next([Records.threadRow("p")], isLoading: true))
        try await waitUntil("loading") { model.footer == .loading }
        try list.publish(list.next([Records.threadRow("p")], more: true))
        try await waitUntil("no failure") { model.footer == .none }
        _ = log.taken()
    }

    /// Nothing looks different, and the end is still in view.
    func testAPageThatAddsNoRowIsAskedForAgain() async throws {
        make()
        let list = try await list(1, "p", more: true)
        list.onMore { true }
        let before = model.number
        model.endReached(before)
        try await waitUntil("answered") { model.footer == .none }
        XCTAssertGreaterThan(model.number, before)
        model.endReached(model.number)
        try await waitUntil("asked again") { list.count("more") == 2 }
        try await waitUntil("answered") { model.footer == .none }
    }

    /// The rows are the same, the end is in view, and only now there is more.
    func testTheEndIsAskedForAnewWhenThereIsMore() async throws {
        make()
        let list = try await list(1, "p")
        model.endReached(model.number)
        XCTAssertEqual(model.footer, .none)
        let before = model.number
        try list.publish(list.next([Records.threadRow("p")], more: true))
        try await waitUntil("told") { model.number > before }
        model.endReached(model.number)
        try await waitUntil("asked") { list.count("more") == 1 }
        try await waitUntil("answered") { model.footer == .none }
    }

    /// The answer to a page overtakes what the list told before it.
    func testAnOlderSnapshotThatComesLateIsDropped() async throws {
        make()
        let list = try await list(1, "p", more: true)
        let older = list.next([Records.threadRow("p")], more: true)
        list.onMore { [weak list] in
            guard let list else { return false }
            list.set(list.next([Records.threadRow("p"), Records.threadRow("q")]))
            return true
        }
        model.endReached(model.number)
        try await waitUntil("the page") { ids == ["p", "q"] }
        try list.publish(older)
        try await quietWindow(0.05)
        XCTAssertEqual(ids, ["p", "q"])
    }

    // The end

    /// The pause of the words that it was asked for with does not ask once more.
    func testAListThatFailsWaitsForRetry() async throws {
        make()
        try await list(1, "p")
        room.onThreadList { _ in throw FfiError.NotConnected }
        model.type("plan")
        model.choose(.following)
        try await waitUntil("failed") { model.footer.isFailure }
        clock.advance(by: .seconds(1))
        try await quietWindow(0.05)
        XCTAssertEqual(room.calls, ["threads all", "threads following"])
        XCTAssertTrue(model.footer.isFailure)
        _ = log.taken()
    }

    func testARefusedOpenShowsItsSentenceWithRetryAndALostRoomLeaves() async throws {
        room.onThreadList { _ in throw FfiError.Refused(refusal: .threadsOff) }
        make()
        let why = Sentences.inRoom(FfiError.Refused(refusal: .threadsOff))
        try await waitUntil("failed") { model.footer == .failed(why: why) }
        room.onThreadList(nil)
        model.retry()
        XCTAssertEqual(model.footer, .loading)
        try await list(1, "p")
        for error in [FfiError.UnknownRoom, .NotSignedIn] {
            model.close()
            ends = 0
            room.onThreadList { _ in throw error }
            make()
            try await waitUntil("it leaves") { ends == 1 }
            XCTAssertFalse(model.footer.isFailure)
        }
        _ = log.taken()
    }

    func testTheEndOfTheListMakesThePageLeaveAndCloseDetaches() async throws {
        make()
        let first = try await list(1, "p")
        try first.end(.gone)
        try await waitUntil("it leaves") { ends == 1 }
        XCTAssertEqual(first.count("detach"), 1)
        XCTAssertEqual(ids, ["p"], "the page slides away as it was")
        make()
        let next = try await list(2, "q")
        model.close()
        XCTAssertEqual(next.count("detach"), 1)
        try next.deliver(late: next.next([Records.threadRow("late")]))
        try await quietWindow(0.05)
        XCTAssertEqual(ids, ["q"])
        XCTAssertEqual(ends, 1)
    }

    func testAListThatComesAfterTheEndIsLetGoOf() async throws {
        let gate = Gate()
        room.onThreadList { _ in await gate.pass() }
        make()
        try await waitUntil("asked") { room.calls == ["threads all"] }
        model.close()
        gate.open()
        try await waitUntil("let go of") { lists.first?.count("detach") == 1 }
        XCTAssertEqual(ends, 0)
    }

    // The room under it

    func testAnotherHandleOfTheRoomIsAskedAnewWithoutAWord() async throws {
        make()
        try await list(1, "p")
        model.type("plan")
        model.choose(.following)
        try await waitUntil("one list") { lists.last?.words == "plan" }
        let old = try XCTUnwrap(lists.last)
        try old.publish(old.next([Records.threadRow("p")]))
        try await waitUntil("its rows") { ids == ["p"] }
        let (said, number, first) = (model.outcome, model.listNumber, room!)
        // Without a handle the list stays.
        model.roomChanged(nil)
        XCTAssertEqual(old.count("detach"), 0)
        let next = FakeRoom("general", observer: RoomFeed().relay)
        model.roomChanged(next)
        XCTAssertEqual(old.count("detach"), 1)
        try await waitUntil("asked") { next.threadLists.count == 1 }
        let new = next.threadLists[0]
        XCTAssertTrue(new.words == "plan")
        XCTAssertEqual(new.filter, .following)
        try await quietWindow(0.05)
        XCTAssertEqual(ids, ["p"], "the rows stay until it has something to show")
        XCTAssertEqual(model.footer, .none)
        try new.publish(new.next([Records.threadRow("p"), Records.threadRow("q")]))
        try await waitUntil("its rows") { ids == ["p", "q"] }
        XCTAssertEqual(model.outcome, said)
        XCTAssertEqual(model.listNumber, number, "it does not begin at its top")
        model.close()
        XCTAssertEqual(new.count("detach"), 1)
        XCTAssertTrue(first.threadLists.allSatisfy { $0.count("detach") == 1 })
    }

    /// The person stands at the end of the old rows, and a page of the old list is on its way.
    func testTheRowsOfTheListBeforeAskForNoPage() async throws {
        make()
        let old = try await list(1, "p", total: 9, more: true)
        let gate = Gate()
        old.onMore {
            await gate.pass()
            return true
        }
        model.endReached(model.number)
        try await waitUntil("asked") { old.count("more") == 1 }
        let next = FakeRoom("general", observer: RoomFeed().relay)
        model.roomChanged(next)
        try await waitUntil("asked anew") { next.threadLists.count == 1 }
        let new = next.threadLists[0]
        try new.publish(new.next(isLoading: true))
        // As the view does after each layout.
        let number = model.number
        for _ in 0..<20 {
            model.endReached(model.number)
            try await quietWindow(0.005)
        }
        XCTAssertEqual(new.count("more"), 0)
        XCTAssertEqual(model.number, number, "a change that nobody sees is one more layout")
        try new.publish(new.next([Records.threadRow("p")], total: 9, more: true))
        try await waitUntil("its rows") { model.number > number && model.footer == .none }
        model.endReached(model.number)
        try await waitUntil("asked") { new.count("more") == 1 }
        gate.open()
        model.close()
        XCTAssertEqual(new.count("detach"), 1)
    }

    func testAListWaitsForTheRoom() async throws {
        model = ThreadListModel(
            rid: "general", room: nil, header: nil, tracker: tracker, clock: clock.model, changes: changes,
            texts: { [] }, goesOn: {}, onEnd: {}, log: { _ in })
        model.draw(in: Records.setting())
        XCTAssertEqual(model.footer, .loading)
        XCTAssertEqual(model.filter, .all)
        model.headerChanged(Records.header())
        model.roomChanged(room)
        try await list(1, "p")
    }

    /// Android's `block`: the words of a search never go to a server that must not have them.
    func testASearchThatIsRefusedForEncryption() async throws {
        make()
        try await list(1, "p")
        model.type("plan")
        try await pause()
        try await waitUntil("the search") { lists.last?.words == "plan" }
        let count = lists.count
        model.headerChanged(Records.header(search: .encrypted))
        XCTAssertEqual(model.block, L10n.e2e_search_encrypted)
        XCTAssertEqual(model.words, "")
        try await waitUntil("without words") { lists.count == count + 1 }
        XCTAssertEqual(lists.last?.words, "")
        model.type("late")
        XCTAssertEqual(model.words, "")
        // Until it is known the words wait.
        model.headerChanged(Records.header())
        XCTAssertNil(model.block)
        model.type("plan")
        model.headerChanged(Records.header(search: .unknown))
        XCTAssertTrue(model.words == "plan")
        clock.advance(by: .seconds(1))
        try await quietWindow(0.05)
        XCTAssertEqual(lists.count, count + 1)
        model.headerChanged(Records.header())
        try await waitUntil("the search") { lists.last?.words == "plan" && lists.count == count + 2 }
    }

    // The bell

    func testTheBellOfARowCallsOnceAtATimeAndSaysAFailureOfTheListShown() async throws {
        make()
        let list = try await list(1, "p", "q")
        let gate = Gate()
        list.onFollow { _ in
            await gate.pass()
            throw FfiError.Refused(refusal: .notAllowed)
        }
        model.ring(.unfollow, of: "p")
        XCTAssertEqual(changes.count, 0, "it is not offered")
        model.ring(.follow, of: "p")
        model.ring(.follow, of: "p")
        XCTAssertEqual(changes.count, 1)
        let row = try XCTUnwrap(model.rows.first)
        XCTAssertEqual(model.bell(of: row)?.isBusy, true)
        XCTAssertEqual(model.bell(of: row)?.offers, [.follow], "nothing is shown before it is so")
        XCTAssertEqual(model.bell(of: model.rows[1])?.isBusy, false)
        // The thread's own page finds it on its way.
        XCTAssertFalse(changes.begin(.follow(true), of: "p", in: room, named: "x"))
        // Another filter does not break it off.
        model.choose(.unread)
        try await waitUntil("called") { list.calls == ["follow p"] }
        gate.open()
        try await waitUntil("told") { told.count == 1 }
        XCTAssertEqual(list.calls, ["follow p", "detach"])
        XCTAssertTrue(told[0].isOfList)
        guard case .failed(let isCertain, let sentence) = told[0].end else { return XCTFail("it was done") }
        XCTAssertTrue(isCertain)
        XCTAssertEqual(
            sentence,
            ChangeFailure.text(.follow(true), FfiError.Refused(refusal: .notAllowed), send: .allowed))
        _ = log.taken()
    }

    // What waits

    private func waiting(_ thread: String, _ text: String = "words") -> WaitingText {
        WaitingText(thread: thread, text: text, isFailed: false)
    }

    func testWhatWaitsStandsFirstAndNotTwice() async throws {
        texts = [waiting("q"), waiting("far")]
        room.onThreadList { [weak room] _ in if room == nil { throw FfiError.UnknownRoom } }
        make()
        // Before the first page.
        XCTAssertEqual(ids, ["q", "far"])
        XCTAssertEqual(model.footer, .loading)
        try await waitUntil("the list") { lists.count == 1 }
        try lists[0].publish(lists[0].next(["p", "q", "o"].map { Records.threadRow($0) }))
        try await waitUntil("its rows") { ids == ["q", "far", "p", "o"] }
        XCTAssertNotNil(model.rows[0].preview)
        XCTAssertNotNil(model.rows[0].waits)
        XCTAssertNil(model.rows[1].preview)
        // Whoever searches sees what is found, with its mark.
        model.type("x")
        XCTAssertEqual(ids, ["p", "q", "o"])
        XCTAssertNotNil(model.rows[1].waits)
        model.type("")
        XCTAssertEqual(ids, ["q", "far", "p", "o"])
    }

    /// The filter has none, and the row of a text that waits stands there.
    func testNobodySaysNoThreadsUnderARow() async throws {
        texts = [waiting("q")]
        make()
        try await waitUntil("the list") { lists.count == 1 }
        try lists[0].publish(lists[0].next())
        try await waitUntil("its end") { model.footer == .none }
        XCTAssertEqual(ids, ["q"])
        XCTAssertEqual(model.outcome?.text, L10n.mobile_find_found(count: 1))
        // The search has none, and the row is not there.
        model.type("x")
        XCTAssertEqual(model.footer, .empty)
        try await pause()
        try await waitUntil("the search") { lists.count == 2 }
        try lists[1].publish(lists[1].next())
        try await waitUntil("its end") { model.outcome?.text == L10n.room_panel_no_threads }
        XCTAssertEqual(model.footer, .empty)
        model.type("")
        XCTAssertEqual(ids, ["q"])
        try await waitUntil("the list") { lists.count == 3 }
        try lists[2].publish(lists[2].next())
        try await waitUntil("its end") { model.footer == .none }
        texts = []
        model.textsChanged()
        XCTAssertEqual(model.footer, .empty)
    }

    func testWhatWaitsIsThereWithoutANetwork() async throws {
        texts = [waiting("q")]
        room.onThreadList { _ in throw FfiError.NotConnected }
        make()
        try await waitUntil("failed") { model.footer.isFailure }
        XCTAssertEqual(ids, ["q"])
        _ = log.taken()
    }

    /// The rows below would jump under the finger.
    func testNothingMovesWhileAFingerIsOnTheList() async throws {
        texts = [waiting("q")]
        make()
        try await waitUntil("the list") { lists.count == 1 }
        try lists[0].publish(lists[0].next(["p", "q"].map { Records.threadRow($0) }))
        try await waitUntil("its rows") { ids == ["q", "p"] }
        model.touch(true)
        texts = []
        model.textsChanged()
        XCTAssertEqual(ids, ["q", "p"])
        model.scroll(true)
        model.touch(false)
        XCTAssertEqual(ids, ["q", "p"], "it moves still")
        texts = [waiting("p")]
        model.textsChanged()
        model.scroll(false)
        XCTAssertEqual(ids, ["p", "q"])
        XCTAssertNil(model.rows[1].waits)
        model.touch(true)
        texts = []
        model.textsChanged()
        // Another page came over it: no end of the touch comes.
        model.letGo()
        XCTAssertEqual(ids, ["p", "q"])
        XCTAssertNil(model.rows[0].waits)
    }

    func testNothingOfTheListIsPrinted() async throws {
        texts = [waiting("secret-thread", "secret words")]
        make()
        model.type("secret search")
        XCTAssertEqual(ids.count, 0)
        model.type("")
        var printed = "\(model!)"
        let feed = ThreadListFeed()
        let query = ThreadListQuery(filter: .all, words: "secret")
        let values: [Any] = [model!, model.rows, texts, feed, feed.relay, query]
        for value in values {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("secret"))
        feed.close()
    }
}
