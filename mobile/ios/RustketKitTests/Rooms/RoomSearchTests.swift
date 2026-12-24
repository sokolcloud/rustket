import RustketCore
import XCTest

@testable import RustketKit

/// The search of one account's rooms, through the lists that its model gets.
@MainActor
final class RoomSearchTests: XCTestCase {
    private let account = FakeAccount()
    private let clock = ManualClock()
    private var model: AccountModel!
    private var revision: UInt64 = 10

    override func setUp() async throws {
        model = AccountModel(
            calls: account, tracker: CallTracker(), browser: .none, clock: clock.model, onShow: {}, onSignedIn: {},
            onNotice: { _ in }, onLink: { _, _ in }, tell: { _ in }, log: { _ in })
        model.scene(inFront: true)
        try await show(.signedIn, user: "alice")
        try await list(["design", "general"])
    }

    override func tearDown() async throws {
        model.close()
        model = nil
    }

    private var rooms: RoomListModel { model.rooms }
    private var ids: [String] { rooms.shown.items.map(\.id) }
    private var said: LocalizedText? { rooms.outcome?.text }

    private func show(_ phase: AccountPhase, user: String? = nil) async throws {
        revision += 1
        let next = revision
        account.set(Records.state(next, phase: phase, connection: .online, user: user))
        try account.observer?.onState(state: account.state())
        try await waitUntil("the state") { model.state.revision == next }
    }

    /// One section "channels" with these rooms.
    private func list(_ rids: [String], filter: String = "", loaded: Bool = true) async throws {
        try await list(rids.map { Records.row($0) }, filter: filter, loaded: loaded)
    }

    private func list(_ rows: [RoomRow], filter: String = "", loaded: Bool = true) async throws {
        revision += 1
        let next = revision
        let section = RoomSection(
            id: "channels", kind: nil, title: .verbatim(text: "channels"), rooms: rows, folded: nil)
        account.set(
            RoomListSnapshot(revision: next, filter: filter, loaded: loaded, sections: rows.isEmpty ? [] : [section]))
        try account.observer?.onRoomList(list: account.roomList())
        try await waitUntil("the list") { rooms.latest.revision == next }
    }

    /// Typed, and the pause is over: the core has it.
    private func search(_ text: String) async throws {
        let before = account.filters.count
        rooms.openSearch()
        rooms.type(text)
        try await waitUntil("the pause") { clock.waits.contains(FilterSender.pause) }
        clock.advance(by: FilterSender.pause)
        try await waitUntil("sent") { account.filters.count > before }
    }

    private func sent(_ filters: [String]) async throws {
        try await waitUntil("sent") { account.filters.count >= filters.count }
        XCTAssertEqual(account.filters, filters)
    }

    func testTheSearchSetsTheFilterAndClosingItClearsIt() async throws {
        XCTAssertNil(rooms.searchText)
        rooms.type("ignored")
        XCTAssertNil(rooms.searchText)
        rooms.openSearch()
        XCTAssertEqual(rooms.searchText, "")
        XCTAssertEqual(rooms.content, .rooms)
        rooms.type(" gen")
        XCTAssertEqual(rooms.searchText, " gen")
        XCTAssertEqual(rooms.content, .searching)
        try await waitUntil("the pause") { !clock.waits.isEmpty }
        clock.advance(by: FilterSender.pause)
        try await sent(["gen"])
        XCTAssertEqual(rooms.content, .searching)
        try await list([String](), filter: "gen")
        XCTAssertEqual(rooms.content, .nothingFound)
        rooms.openSearch()
        XCTAssertEqual(rooms.searchText, " gen")
        rooms.closeSearch()
        XCTAssertNil(rooms.searchText)
        try await sent(["gen", ""])
        rooms.closeSearch()
        try await quietWindow(0.05)
        XCTAssertEqual(account.filters, ["gen", ""])
    }

    func testBlanksAreNoSearch() async throws {
        rooms.openSearch()
        rooms.type("  ")
        rooms.type("   \n")
        XCTAssertEqual(rooms.content, .rooms)
        try await quietWindow(0.05)
        XCTAssertEqual(account.filters, [])
        XCTAssertEqual(clock.waits, [])
        // Blanks around the same text are no other search either.
        try await search("gen")
        try await list(["general"], filter: "gen")
        rooms.type(" gen ")
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(clock.waits, [])
    }

    func testAListForAnotherTextIsNeverTheAnswer() async throws {
        try await search("g")
        rooms.type("ge")
        try await list(["general", "gold"], filter: "g")
        XCTAssertEqual(rooms.content, .searching)
        XCTAssertNil(rooms.row("gold"))
        try await list([String](), filter: "g")
        XCTAssertEqual(rooms.content, .searching)
        // Nor the whole list.
        try await list(["design", "general"])
        XCTAssertEqual(rooms.content, .searching)
        try await list(["general"], filter: "ge")
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(ids, ["s:channels", "r:general"])
    }

    /// The core sends no list again for the filter that it has already.
    func testBackToATextWhoseListHasCome() async throws {
        try await search("g")
        rooms.type("ge")
        try await list(["general"], filter: "g")
        XCTAssertEqual(rooms.content, .searching)
        rooms.type("g")
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(ids, ["s:channels", "r:general"])
    }

    func testClosingShowsTheWholeListAtOnce() async throws {
        try await search("gen")
        try await list(["general"], filter: "gen")
        XCTAssertEqual(ids, ["s:channels", "r:general"])
        rooms.closeSearch()
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(ids, ["s:channels", "r:design", "r:general"])
        // A row of it can be opened before the core has answered.
        XCTAssertNotNil(rooms.row("design"))
        // One that was still on its way.
        try await list([String](), filter: "gen")
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(ids, ["s:channels", "r:design", "r:general"])
        try await list(["general"])
        XCTAssertEqual(ids, ["s:channels", "r:general"])
    }

    func testAnEmptiedFieldShowsTheWholeListAtOnceToo() async throws {
        try await search("gen")
        try await list(["general"], filter: "gen")
        rooms.type("")
        XCTAssertEqual(rooms.searchText, "")
        XCTAssertEqual(ids, ["s:channels", "r:design", "r:general"])
        try await sent(["gen", ""])
    }

    // The folds

    func testASearchFoldsOnlyForItselfAndStartsUnfolded() async throws {
        rooms.toggle("channels")
        XCTAssertEqual(ids, ["s:channels"])
        rooms.openSearch()
        // Nothing typed: it is the account's own list, and so are its folds.
        XCTAssertEqual(ids, ["s:channels"])
        rooms.toggle("channels")
        XCTAssertEqual(ids, ["s:channels", "r:design", "r:general"])
        rooms.toggle("channels")
        try await search("gen")
        try await list(["general"], filter: "gen")
        XCTAssertEqual(ids, ["s:channels", "r:general"])
        rooms.toggle("channels")
        XCTAssertEqual(ids, ["s:channels"])
        try await list(["general", "generic"], filter: "gen")
        XCTAssertEqual(ids, ["s:channels"])
        rooms.toggle("channels")
        rooms.closeSearch()
        XCTAssertEqual(ids, ["s:channels"])
        rooms.toggle("channels")
        XCTAssertEqual(ids, ["s:channels", "r:design", "r:general"])
    }

    func testTheFoldsOfASearchAreGoneAtTheNextOne() async throws {
        try await search("gen")
        try await list(["general"], filter: "gen")
        rooms.toggle("channels")
        rooms.closeSearch()
        XCTAssertEqual(ids, ["s:channels", "r:design", "r:general"])
        try await list(["design", "general"])
        try await search("gen")
        try await list(["general"], filter: "gen")
        XCTAssertEqual(ids, ["s:channels", "r:general"])
    }

    // The hold

    func testAListForAnOlderTextLeavesTheHoldAlone() async throws {
        try await search("g")
        try await list(["general"], filter: "g")
        rooms.touch(true)
        rooms.type("ge")
        try await list(["general", "gold"], filter: "g")
        XCTAssertEqual(rooms.content, .searching)
        try await list(["general"], filter: "ge")
        // Still held: the rows of the older text are not its answer.
        XCTAssertEqual(rooms.shown.filter, "g")
        XCTAssertEqual(rooms.content, .searching)
        XCTAssertNil(said)
        rooms.touch(false)
        XCTAssertEqual(rooms.shown.filter, "ge")
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(said, L10n.mobile_find_found(count: 1))
    }

    func testClosingUnderAFingerWaitsForIt() async throws {
        try await search("gen")
        try await list(["general"], filter: "gen")
        rooms.touch(true)
        rooms.closeSearch()
        XCTAssertEqual(rooms.shown.filter, "gen")
        XCTAssertEqual(rooms.content, .searching)
        rooms.touch(false)
        XCTAssertEqual(rooms.content, .rooms)
        XCTAssertEqual(ids, ["s:channels", "r:design", "r:general"])
    }

    // What is heard

    func testTheOutcomeIsSaidOncePerText() async throws {
        XCTAssertNil(said)
        try await search("g")
        XCTAssertNil(said)
        try await list(["general", "gold"], filter: "g")
        let first = try XCTUnwrap(rooms.outcome)
        XCTAssertEqual(first.text, L10n.mobile_find_found(count: 2))
        // A fold, and a newer list of the same text.
        rooms.toggle("channels")
        try await list(["general"], filter: "g")
        XCTAssertEqual(rooms.outcome, first)
        rooms.type("gx")
        XCTAssertNil(said)
        try await list([String](), filter: "gx")
        XCTAssertEqual(said, L10n.mobile_rooms_none_match)
        // The same words for another text.
        let none = rooms.outcome
        rooms.type("gxy")
        try await list([String](), filter: "gxy")
        XCTAssertEqual(said, L10n.mobile_rooms_none_match)
        XCTAssertNotEqual(rooms.outcome, none)
        rooms.closeSearch()
        XCTAssertNil(said)
        // The same text in the next search.
        try await search("gxy")
        try await list([String](), filter: "gxy")
        XCTAssertEqual(said, L10n.mobile_rooms_none_match)
        rooms.type("")
        XCTAssertNil(said)
    }

    func testAnOutcomeIsSaidOnceForWhatThePersonTyped() async {
        var watch = OutcomeWatch()
        XCTAssertFalse(watch.next(nil, known: true))
        XCTAssertFalse(watch.next("a", known: false))
        XCTAssertTrue(watch.next("a", known: true))
        XCTAssertFalse(watch.next("a", known: false))
        XCTAssertFalse(watch.next("a", known: true))
        // Another text and back before it answered.
        XCTAssertFalse(watch.next("ab", known: false))
        XCTAssertFalse(watch.next("a", known: false))
        XCTAssertTrue(watch.next("a", known: true))
        XCTAssertTrue(watch.next("b", known: true))
        // Cleared: the whole list is nothing to say.
        XCTAssertFalse(watch.next(nil, known: true))
        XCTAssertTrue(watch.next("b", known: true))
    }

    /// Nothing was loaded and nothing saved: nothing was searched.
    func testNothingIsFoundOnlyAfterSomethingWasLoaded() async throws {
        try await show(.signedIn, user: "bob")
        try await list([String](), loaded: false)
        try await search("gen")
        try await list([String](), filter: "gen", loaded: false)
        XCTAssertEqual(rooms.content, .searching)
        XCTAssertNil(said)
        try await list([String](), filter: "gen")
        XCTAssertEqual(rooms.content, .nothingFound)
        XCTAssertEqual(said, L10n.mobile_rooms_none_match)
    }

    func testSavedRoomsCanBeSearchedInVain() async throws {
        try await list(["design"], loaded: false)
        try await search("gen")
        try await list([String](), filter: "gen", loaded: false)
        XCTAssertEqual(rooms.content, .nothingFound)
        XCTAssertEqual(said, L10n.mobile_rooms_none_match)
    }

    // The page of a room

    func testAPageOpenedFromTheSearchKeepsItsName() async throws {
        try await search("des")
        try await list(["design"], filter: "des")
        rooms.open(try XCTUnwrap(rooms.row("design")))
        let renamed = Records.row("design", name: "designers")
        try await list([renamed], filter: "des")
        // Renamed again, to what the filter leaves out.
        try await list([String](), filter: "des")
        XCTAssertEqual(rooms.place("design"), .shown(renamed))
        rooms.closeSearch()
        XCTAssertEqual(rooms.place("design"), .shown(renamed))
        let last = Records.row("design", name: "sketches")
        try await list([last])
        XCTAssertEqual(rooms.place("design"), .shown(last))
        try await list(["general"])
        XCTAssertEqual(rooms.place("design"), .gone)
    }

    // The ends

    func testASignOutEndsTheSearch() async throws {
        try await search("gen")
        try await list(["general"], filter: "gen")
        rooms.toggle("channels")
        try await show(.signedOut(reason: .forceLogout))
        XCTAssertNil(rooms.searchText)
        XCTAssertNil(said)
        XCTAssertEqual(rooms.shown, .empty)
        try await sent(["gen", ""])
        rooms.openSearch()
        rooms.type("x")
        XCTAssertNil(rooms.searchText)
        try await show(.signedIn, user: "bob")
        // The core had not taken the new filter yet.
        try await list(["his"], filter: "gen")
        XCTAssertEqual(rooms.content, .loading)
        XCTAssertNil(rooms.row("his"))
        try await list(["his", "general"])
        XCTAssertEqual(ids, ["s:channels", "r:his", "r:general"])
        XCTAssertNil(rooms.row("design"))
    }

    func testAnotherUserStartsWithoutTheSearch() async throws {
        try await search("gen")
        account.set(Records.list(revision + 1))
        revision += 1
        try await show(.signedIn, user: "bob")
        XCTAssertNil(rooms.searchText)
        XCTAssertEqual(rooms.shown.items, [])
    }

    /// The next user opens and closes a search before the first list without a filter.
    func testTheWholeListOfTheLastUserNeverComesBack() async throws {
        revision += 1
        account.set(Records.list(revision, filter: "x"))
        try await show(.signedIn, user: "bob")
        try await waitUntil("the list") { rooms.latest.filter == "x" }
        rooms.openSearch()
        rooms.type("x")
        rooms.closeSearch()
        XCTAssertNil(rooms.row("design"))
        XCTAssertEqual(rooms.shown.roomCount, 0)
    }

    func testTheSearchStaysInTheBackground() async throws {
        try await search("gen")
        try await list(["general"], filter: "gen")
        model.scene(inFront: false)
        try await show(.suspended, user: "alice")
        model.scene(inFront: true)
        try await show(.signedIn, user: "alice")
        XCTAssertEqual(rooms.searchText, "gen")
        XCTAssertEqual(ids, ["s:channels", "r:general"])
        XCTAssertEqual(account.filters, ["gen"])
    }

    func testNothingIsSentAfterClose() async throws {
        rooms.openSearch()
        rooms.type("gen")
        try await waitUntil("the pause") { !clock.waits.isEmpty }
        model.close()
        XCTAssertEqual(clock.waits, [])
        rooms.type("other")
        rooms.closeSearch()
        rooms.openSearch()
        try await quietWindow(0.05)
        XCTAssertEqual(account.filters, [])
        XCTAssertNil(rooms.searchText)
    }

    func testNothingTypedIsPrinted() async throws {
        try await search("typed-7Hq")
        try await list(["room-7Hq"], filter: "typed-7Hq")
        let sender = FilterSender(calls: account, tracker: CallTracker(), clock: clock.model)
        sender.send("typed-7Hq")
        var watch = OutcomeWatch()
        _ = watch.next("typed-7Hq", known: false)
        for value in [rooms, sender, watch] as [Any] {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq"), "\(type(of: value))")
        }
        sender.close()
    }
}
