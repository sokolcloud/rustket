import RustketCore
import XCTest

@testable import RustketKit

final class TimelineLinesTests: XCTestCase {
    private func lines(
        _ rows: [MessageRow], divider: String? = nil, zone: TimeZone = .gmt, now: Date = Records.noon
    ) -> TimelineLines {
        let values = rows.map { ($0.id, RowValue($0, in: Records.context())) }
        return TimelineLines.of(
            rows, divider: divider, zone: zone, now: now,
            values: Dictionary(values) { first, _ in first })
    }

    func testTheTablesLines() throws {
        let cases = try TimelineTable.read().lines
        XCTAssertFalse(cases.isEmpty)
        for test in cases {
            let rows = test.rows.map { Records.message($0.id, at: $0.atMs) }
            let made = lines(rows, divider: test.divider, zone: test.zone)
            XCTAssertEqual(made.lines.map(\.id), test.lines, test.name)
            // Each line but the top's comes with what it shows.
            XCTAssertEqual(Set(made.items.keys), Set(test.lines.dropFirst()), test.name)
        }
    }

    func testTheTablesTop() throws {
        let cases = try TimelineTable.read().top
        XCTAssertFalse(cases.isEmpty)
        for test in cases {
            let error = test.failed ? ErrorInfo(kind: .network, reason: nil) : nil
            let shows: TopCase.Shows =
                switch TopState.of(
                    Records.timeline(more: test.hasMoreBefore, loading: test.loadingBefore, error: error))
                {
                case .loading: .loading
                case .failed: .failed
                case .more: .more
                case .start: .start
                }
            XCTAssertEqual(shows, test.shows, test.name)
        }
    }

    /// The reason that the core gives for the server's error is no sentence for a person.
    func testAFailedPageSaysWhy() {
        func top(_ kind: ErrorKind, _ reason: String?) -> TopState {
            TopState.of(Records.timeline(error: ErrorInfo(kind: kind, reason: reason)))
        }
        XCTAssertEqual(top(.server, "HTTP 500"), .failed(L10n.mobile_error_server_generic))
        XCTAssertEqual(top(.timeout, nil), .failed(L10n.errors_timeout))
    }

    func testWhereAGroupStarts() throws {
        let minute: Int64 = 60_000
        // 23:59 and 00:01 in Moscow: two days, one in UTC.
        let night = Int64(Records.noon.timeIntervalSince1970 * 1000) + 9 * 60 * minute
        let rows = [
            Records.message("a", at: night - minute), Records.message("b", at: night + minute, follows: true),
            Records.message("c", at: night + 2 * minute, follows: true),
            Records.message("d", at: night + 3 * minute, follows: true),
            Records.message("e", at: night + 4 * minute),
        ]
        func starts(_ made: TimelineLines) -> [String] {
            made.lines.filter(\.startsGroup).map { String($0.id.dropFirst(2)) }
        }
        let moscow = try XCTUnwrap(TimeZone(identifier: "Europe/Moscow"))
        XCTAssertEqual(starts(lines(rows, zone: moscow)), ["a", "b", "e"])
        XCTAssertEqual(starts(lines(rows)), ["a", "e"])
        XCTAssertEqual(starts(lines(rows, divider: "c")), ["a", "c", "e"])
        XCTAssertFalse(lines(rows, divider: "c").lines.contains { !$0.isMessage && $0.startsGroup })
    }

    func testTheDaysNames() {
        let day: Int64 = 86_400_000
        let noon = Int64(Records.noon.timeIntervalSince1970 * 1000)
        let rows = [
            Records.message("a", at: noon - 2 * day), Records.message("b", at: noon - day),
            Records.message("c", at: noon), Records.message("d", at: noon + day),
        ]
        func labels(_ made: TimelineLines) -> [DayLabel] {
            made.lines.compactMap { if case .day(let label)? = made.items[$0.id] { label } else { nil } }
        }
        let made = lines(rows)
        XCTAssertEqual(
            labels(made),
            [.date(DayRules.date(noon - 2 * day)), .yesterday, .today, .date(DayRules.date(noon + day))])
        XCTAssertEqual(DayLabel.today.text { _ in "x" }, L10n.room_timeline_today)
        XCTAssertEqual(DayLabel.yesterday.text { _ in "x" }, L10n.room_timeline_yesterday)
        XCTAssertEqual(DayLabel.date(Records.noon).text { _ in "x" }, L10n.mobile_text(text: "x"))
        // After midnight the same lines differ, so the list draws them again.
        let later = lines(rows, now: Records.noon.addingTimeInterval(86_400))
        XCTAssertEqual(made.lines.map(\.id), later.lines.map(\.id))
        XCTAssertNotEqual(made.lines, later.lines)
        XCTAssertEqual(made.lines.filter(\.isMessage), later.lines.filter(\.isMessage))
    }

    /// A server may send any number as a time and any word as an id.
    func testWhatAServerMaySend() {
        let made = lines([
            Records.message("top", at: .min), Records.message("d:2026-12-21", at: 86_400_000),
            Records.message("m:top", at: .max),
            Records.message("top", at: 5),
        ])
        XCTAssertEqual(
            made.lines.map(\.id),
            [
                "top", "d:1970-01-01", "m:top", "d:1970-01-02", "m:d:2026-12-21", "d:9999-12-31", "m:m:top",
            ])
        XCTAssertEqual(made.lines.filter(\.isMessage).map(\.atMs), [.min, 86_400_000, .max])
    }

    func testTheDividerThatWent() {
        XCTAssertEqual(DividerRules.drawn("b", before: "a", sameEpoch: true), "b")
        XCTAssertEqual(DividerRules.drawn(nil, before: "a", sameEpoch: true), "a")
        XCTAssertNil(DividerRules.drawn(nil, before: "a", sameEpoch: false))
        // The app has shown the room anew by itself.
        XCTAssertEqual(DividerRules.drawn("b", before: "a", sameEpoch: true, stays: true), "a")
        XCTAssertEqual(DividerRules.drawn(nil, before: "a", sameEpoch: true, stays: true), "a")
        XCTAssertEqual(DividerRules.drawn("b", before: nil, sameEpoch: true, stays: true), "b")
        XCTAssertEqual(DividerRules.drawn("b", before: "a", sameEpoch: false, stays: true), "b")
    }

    func testWhatATapOpens() {
        let line = TimelineLine(id: "m:a", look: TimelineLine.look(ofRows: 3), atMs: 1)
        XCTAssertEqual(line.opened(spoilers: false, anyway: false), line)
        XCTAssertFalse(line.opensSpoilers || line.showsAnyway)
        let looks = [(true, false), (false, true), (true, true)].map { spoilers, anyway in
            let open = line.opened(spoilers: spoilers, anyway: anyway)
            XCTAssertEqual(open.opensSpoilers, spoilers)
            XCTAssertEqual(open.showsAnyway, anyway)
            return open.look
        }
        XCTAssertEqual(Set(looks + [line.look, TimelineLine.look(ofRows: 4)]).count, 5)
        // The name of a day has nothing to do with it.
        XCTAssertFalse(TimelineLine(id: "d", look: 3, atMs: 1, isMessage: false).opensSpoilers)
    }

    /// 3,000 messages are one page of work, not one for each message and day.
    func testTheLinesOfALongRoom() {
        let rows = (0..<3000).map { Records.message("\($0)", at: Int64($0) * 540_000) }
        XCTAssertEqual(lines(rows).lines.count, 3000 + 19 + 1)
    }
}
