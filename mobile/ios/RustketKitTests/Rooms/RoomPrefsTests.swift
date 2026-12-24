import RustketCore
import XCTest

@testable import RustketKit

/// "Room list display": its choices, and how a change reaches the core.
@MainActor
final class RoomPrefsTests: XCTestCase {
    private let core = FakeCore()
    private let tracker = CallTracker()
    private let usual = RoomListPrefs(groupByType: true, unreadOnTop: false, sort: .activity, realNames: nil)

    func testEachChoiceChangesItsOwnFieldAlone() async {
        var prefs = usual
        prefs.groupsByType = false
        XCTAssertEqual(
            prefs, RoomListPrefs(groupByType: false, unreadOnTop: false, sort: .activity, realNames: nil))
        prefs.unreadFirst = true
        XCTAssertEqual(prefs, RoomListPrefs(groupByType: false, unreadOnTop: true, sort: .activity, realNames: nil))
        prefs.order = .alphabetical
        XCTAssertEqual(
            prefs, RoomListPrefs(groupByType: false, unreadOnTop: true, sort: .alphabetical, realNames: nil))
        prefs.names = .real
        XCTAssertEqual(
            prefs, RoomListPrefs(groupByType: false, unreadOnTop: true, sort: .alphabetical, realNames: true))
        XCTAssertFalse(prefs.groupsByType)
        XCTAssertTrue(prefs.unreadFirst)
        XCTAssertEqual(prefs.order, .alphabetical)
    }

    func testNamesHaveThreeStates() async {
        var prefs = usual
        XCTAssertEqual(prefs.names, .server)
        for (mode, real) in [(NameMode.real, true), (.usernames, false), (.server, nil)] as [(NameMode, Bool?)] {
            prefs.names = mode
            XCTAssertEqual(prefs.realNames, real)
            XCTAssertEqual(prefs.names, mode)
        }
    }

    func testTheTextsInTheOrderOfTheSheet() async {
        XCTAssertEqual(
            PrefsRules.sorts.map(PrefsRules.text).map(\.key),
            ["settings.sort_newest", "settings.sort_oldest", "settings.sort_alpha"])
        XCTAssertEqual(
            PrefsRules.names.map(PrefsRules.text).map(\.key),
            ["settings.names_server", "settings.names_real", "settings.names_usernames"])
        XCTAssertEqual(Set(PrefsRules.names), Set(NameMode.allCases))
        assertResolvable(PrefsRules.sorts.map(PrefsRules.text) + PrefsRules.names.map(PrefsRules.text))
    }

    func testTheyAreReadAfterTheStartAndNotBefore() async throws {
        let gate = Gate()
        core.life.hold(.start, at: gate)
        core.setRoomListPrefs(RoomListPrefs(groupByType: false, unreadOnTop: true, sort: .activity, realNames: nil))
        let app = AppModel(core: core, log: { _ in })
        app.launch()
        app.roomPrefs.set { $0.order = .alphabetical }
        try await quietWindow(0.05)
        XCTAssertNil(app.roomPrefs.prefs)
        gate.open()
        try await waitUntil("read") { app.roomPrefs.prefs != nil }
        XCTAssertEqual(app.roomPrefs.prefs?.unreadFirst, true)
        XCTAssertEqual(core.savedPrefs.count, 1)
        try await closeInTime(app)
        app.roomPrefs.set { $0.order = .alphabetical }
        try await quietWindow(0.05)
        XCTAssertEqual(core.savedPrefs.count, 1)
    }

    func testOfABurstTheLastIsWritten() async throws {
        let model = RoomPrefsModel(calls: core, tracker: tracker)
        model.read()
        try await waitUntil("read") { model.prefs != nil }
        let busy = Busy()
        core.onPrefs { busy.enter() }
        model.set { $0.unreadFirst = true }
        XCTAssertEqual(model.prefs?.unreadFirst, true)
        try await waitUntil("the first write") { busy.entered == 1 }
        model.set { $0.order = .activityAsc }
        model.set { $0.names = .real }
        model.set { $0.order = .alphabetical }
        busy.open()
        try await waitUntil("written") { core.savedPrefs.count == 2 && tracker.running == 0 }
        try await quietWindow(0.05)
        XCTAssertEqual(
            core.savedPrefs,
            [
                RoomListPrefs(groupByType: true, unreadOnTop: true, sort: .activity, realNames: nil),
                RoomListPrefs(groupByType: true, unreadOnTop: true, sort: .alphabetical, realNames: true),
            ])
        XCTAssertEqual(busy.most, 1)
        XCTAssertFalse(busy.wasOnMain)
        // Nothing changed.
        model.set { $0.order = .alphabetical }
        try await quietWindow(0.05)
        XCTAssertEqual(core.savedPrefs.count, 2)
        model.close()
    }
}
