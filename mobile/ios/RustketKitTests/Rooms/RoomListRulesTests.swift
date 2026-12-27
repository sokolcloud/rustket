import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The rules of the room list against the table that holds Android's too.
final class RoomListRulesTests: XCTestCase {
    private func unique(_ names: [String]) {
        XCTAssertFalse(names.isEmpty)
        XCTAssertEqual(names.count, Set(names).count)
    }

    func testWhatTheAreaShows() throws {
        let cases = try RoomListTable.read().content
        unique(cases.map(\.name))
        for test in cases {
            let rooms = (0..<test.rooms).map { Records.row("R\($0)") }
            let section = RoomSection(
                id: "channels", kind: nil, title: .verbatim(text: "channels"), rooms: rooms, folded: nil)
            let list = RoomListSnapshot(
                revision: test.revision, filter: test.filter, loaded: test.loaded,
                sections: rooms.isEmpty ? [] : [section])
            let shows: ContentCase.Shows =
                switch ListRules.content(RoomListView(list, folded: []), wanted: test.wanted) {
                case .searching: .searching
                case .loading: .loading
                case .rooms: .rooms
                case .nothingFound: .nothingFound
                case .noRooms: .noRooms
                }
            XCTAssertEqual(shows, test.shows, test.name)
        }
    }

    func testWhenTheStripShowsAndWhatItSays() throws {
        let cases = try RoomListTable.read().strip
        unique(cases.map(\.name))
        for test in cases {
            let state = Records.state(
                phase: test.phase, connection: test.connection, sync: test.sync,
                saved: test.saved.map { _ in SavedData(atMs: nil) })
            let lines = ListRules.strip(state, elapsedMs: test.elapsedMs, saved: test.saved)
            XCTAssertEqual(ListRules.stripDelay(state), .milliseconds(test.delayMs), test.name)
            XCTAssertEqual(lines.map(StripCase.Line.init), test.lines, test.name)
            let times = lines.flatMap(\.text.args).filter { $0.name == "time" }.map(\.value)
            for time in times { XCTAssertEqual(time, .text(value: test.saved?.time ?? "none"), test.name) }
            assertResolvable(lines.map(\.text) + lines.compactMap(\.detail))
        }
    }

    func testHowARoomsTimeIsShown() throws {
        let cases = try RoomListTable.read().time
        unique(cases.map(\.name))
        for test in cases {
            func word(_ word: String) -> (Date) -> String {
                { at in
                    XCTAssertEqual(at, test.at, test.name)
                    return word
                }
            }
            let time = RoomTime(
                zone: test.zone, time: word("time"), dayMonth: word("dayMonth"), full: word("full"))
            let shown = time.format(test.at, now: test.now)
            var shows = String(shown.key.dropFirst("app.".count))
            if shown.key == "mobile.text", case .text(let text)? = shown.args.first?.value { shows = text }
            XCTAssertEqual(shows, test.shows, test.name)
            assertResolvable([shown])
        }
    }

    func testWhichRoomALinkOpens() throws {
        let cases = try RoomListTable.read().link
        unique(cases.map(\.name))
        for test in cases {
            let rooms = test.rows.map { Records.row($0.rid, name: $0.name, roomName: $0.roomName, kind: $0.kind) }
            // In two sections: the order goes through both.
            let sections = [Array(rooms.prefix(1)), Array(rooms.dropFirst())].enumerated().map {
                RoomSection(
                    id: "\($0.offset)", kind: nil, title: .verbatim(text: "x"), rooms: $0.element, folded: nil)
            }
            let list = RoomListSnapshot(revision: 1, filter: test.filter, loaded: test.loaded, sections: sections)
            let request = RoomRequest(server: "s", rid: test.rid, path: test.path)
            let then: LinkCase.Then =
                switch RoomLinks.decide(request, list: list, loaded: test.loaded, signedIn: test.signedIn) {
                case .wait: .wait
                case .notFound: .notFound
                case .open(let row): .open(row.rid)
                }
            XCTAssertEqual(then, test.then, test.name)
        }
    }

    func testWhichMarkOfWhatWasTypedShows() throws {
        let cases = try RoomListTable.read().typed
        XCTAssertFalse(cases.isEmpty)
        for test in cases {
            XCTAssertEqual(RowRules.typedMark(test.unsent, hasDraft: test.draft), test.shows, test.name)
        }
    }

    /// A table that says more than is read here is not passed over.
    func testAnUnknownMemberOrWordFails() throws {
        let good = """
            {"name": "n", "filter": "", "revision": 1, "rooms": 0, "loaded": true, "wanted": "", "shows": "noRooms"}
            """
        func read(_ json: String) throws { _ = try JSONDecoder().decode(ContentCase.self, from: Data(json.utf8)) }
        XCTAssertNoThrow(try read(good))
        XCTAssertThrowsError(try read(good.replacingOccurrences(of: "\"noRooms\"", with: "\"nothing\"")))
        XCTAssertThrowsError(try read(good.replacingOccurrences(of: "\"n\",", with: "\"n\", \"more\": 1,")))
        XCTAssertThrowsError(try read(good.replacingOccurrences(of: "\"rooms\": 0,", with: "")))
        func strip(_ connection: String, _ sync: String = "\"idle\"") throws {
            let json = """
                {"name": "n", "phase": "signedIn", "connection": \(connection), "sync": \(sync), "saved": null,
                 "elapsedMs": 0, "delayMs": 0, "lines": []}
                """
            _ = try JSONDecoder().decode(StripCase.self, from: Data(json.utf8))
        }
        XCTAssertNoThrow(try strip("{\"failed\": \"tls\"}"))
        for wrong in ["\"lost\"", "{\"failed\": \"other\"}", "{\"gone\": \"tls\"}", "{\"failed\": \"tls\", \"x\": 1}"] {
            XCTAssertThrowsError(try strip(wrong))
        }
        XCTAssertThrowsError(try strip("\"online\"", "\"done\""))
        func link(_ then: String, _ row: String = "") throws {
            let json = """
                {"name": "n", "rid": null, "path": null, "signedIn": true, "filter": "", "loaded": true,
                 "rows": [\(row)], "then": \(then)}
                """
            _ = try JSONDecoder().decode(LinkCase.self, from: Data(json.utf8))
        }
        let row = "{\"rid\": \"R\", \"kind\": \"team\", \"roomName\": \"r\", \"name\": \"r\"}"
        func typed(_ unsent: String, _ shows: String) throws {
            let json = "{\"name\": \"n\", \"unsent\": \(unsent), \"draft\": false, \"shows\": \(shows)}"
            _ = try JSONDecoder().decode(TypedCase.self, from: Data(json.utf8))
        }
        XCTAssertNoThrow(try typed("\"failed\"", "null"))
        XCTAssertThrowsError(try typed("\"sent\"", "null"))
        XCTAssertThrowsError(try typed("null", "\"muted\""))
        XCTAssertNoThrow(try link("{\"open\": \"R\"}", row))
        for wrong in ["\"open\"", "{\"close\": \"R\"}", "{\"open\": \"R\", \"x\": 1}", "{\"open\": null}"] {
            XCTAssertThrowsError(try link(wrong))
        }
        for (known, wrong) in [
            ("\"team\"", "\"crew\""), ("\"kind\": \"team\", ", ""), ("\"kind\"", "\"more\": 1, \"kind\""),
            ("\"roomName\": \"r\", ", ""),
        ] {
            XCTAssertThrowsError(try link("\"wait\"", row.replacingOccurrences(of: known, with: wrong)))
        }
    }
}
