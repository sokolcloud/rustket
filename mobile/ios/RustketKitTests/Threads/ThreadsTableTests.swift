import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The rules of threads against `mobile/rules/threads.json`, the table they share with the Android app.
final class ThreadsTableTests: XCTestCase {
    func testWhatOpensAThread() throws {
        let cases = try ThreadsTable.read().opening
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            let row = Records.message(one.id, delivery: one.delivery, tmid: one.tmid)
            XCTAssertEqual(ThreadRules.opening(row), one.opens, one.name)
        }
    }

    func testTheWordsOfFollowing() throws {
        let cases = try ThreadsTable.read().follow
        XCTAssertEqual(Set(cases.map(\.name)), Set(FollowWord.allCases))
        for one in cases {
            XCTAssertEqual(one.name.entry.name.key, one.key)
            XCTAssertEqual(MessageChange.follow(one.name == .follow).name.key, one.key)
        }
    }

    func testTheBell() throws {
        let cases = try ThreadsTable.read().bell
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            let bell = ThreadRules.bell(one.following, isBusy: one.busy.contains("p1"))
            XCTAssertEqual(bell == nil, one.shows == nil, one.name)
            XCTAssertEqual(bell?.label?.key, one.shows?.label, one.name)
            XCTAssertEqual(bell?.isBusy, one.shows?.busy, one.name)
            XCTAssertEqual(bell?.offers, one.shows?.offers.map(\.entry), one.name)
        }
    }

    func testAlsoSendToChannel() throws {
        let cases = try ThreadsTable.read().alsoSend
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            var box = AlsoSendBox()
            for (number, (step, checked)) in zip(one.steps, one.checked).enumerated() {
                switch step {
                case .says(let value): box.says(value)
                case .set(let on): box.set(on)
                case .tap(let goes): XCTAssertEqual(box.tap(), goes, "\(one.name), step \(number)")
                case .sent(let value): box.sent(value)
                }
                XCTAssertEqual(box.isOn, checked, "\(one.name), step \(number)")
            }
        }
    }

    func testTheWordsOfAlsoSend() throws {
        let cases = try ThreadsTable.read().alsoSendTo
        XCTAssertEqual(Set(cases.map(\.kind)), Set(RoomKindWord.allCases.map(Optional.some) + [nil]))
        for one in cases { XCTAssertEqual(ThreadRules.alsoSend(one.kind?.kind).key, one.key, one.name) }
    }

    func testTheButtonOfTheRoom() throws {
        let cases = try ThreadsTable.read().button
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            let header = Records.header(
                threads: one.threads, unreadThreads: (0..<one.unread).map { "p\($0)" }, mark: one.indicator?.indicator)
            let button = ThreadListRules.button(header)
            XCTAssertEqual(button == nil, one.shows == nil, one.name)
            XCTAssertEqual(
                button?.badge, one.shows?.badge.map { Badge(count: $0.count, tone: $0.tone.tone) }, one.name)
            XCTAssertEqual(button?.dot, one.shows?.dot?.tone, one.name)
            XCTAssertEqual(button?.opens, one.shows?.opens.filter, one.name)
            XCTAssertNil(button?.mark, one.name)
        }
        XCTAssertNil(ThreadListRules.button(nil))
    }

    func testTheFilters() throws {
        let cases = try ThreadsTable.read().filters
        XCTAssertEqual(ThreadListRules.filters, cases.map(\.name.filter))
        XCTAssertEqual(ThreadListRules.filters.map { ThreadListRules.name($0).key }, cases.map(\.key))
    }

    func testTheStatesOfTheList() throws {
        let cases = try ThreadsTable.read().list
        XCTAssertFalse(cases.isEmpty)
        for one in cases {
            XCTAssertEqual(ThreadListRules.showsRows(one.state), one.rows, one.name)
            XCTAssertEqual(ThreadListRules.asksMore(one.state), one.asksMore, one.name)
            let footer: ListCase.Footer =
                switch ThreadListRules.footer(one.state) {
                case .none: .none
                case .loading: .loading
                case .error: .error
                case .empty: .empty
                case .failed: .failed
                }
            XCTAssertEqual(footer, one.footer, one.name)
            let outcome = ThreadListRules.outcome(one.state)
            XCTAssertEqual(outcome?.key, one.spoken?.key, one.name)
            if let count = one.spoken?.count { XCTAssertEqual(outcome, L10n.mobile_find_found(count: count), one.name) }
        }
    }

    func testTheEndOfAPage() throws {
        let cases = try ThreadsTable.read().closed
        XCTAssertEqual(Set(cases.map(\.name)), Set(ClosedCase.Word.allCases))
        for one in cases {
            let (sentence, isOfRoom) = ThreadRules.closed(one.name.reason)
            XCTAssertEqual(sentence.key, one.key)
            XCTAssertEqual(isOfRoom, one.room, one.key)
        }
    }

    func testAnUnknownMemberOrWordFails() throws {
        let whole = """
            {"opening": [{"name": "n", "id": "p", "tmid": null, "delivery": "sent", "opens": {"id": "p", "thread": "p"}}],
            "follow": [{"name": "follow", "key": "k"}],
            "bell": [{"name": "n", "following": null, "busy": [], "shows": null}],
            "alsoSend": [{"name": "n", "steps": [{"says": null}], "checked": [false]}],
            "alsoSendTo": [{"name": "n", "kind": "direct", "key": "k"}],
            "button": [{"name": "n", "threads": true, "unread": 1,
            "indicator": {"count": 1, "variant": "mention", "dot": false},
            "shows": {"badge": {"count": 1, "tone": "thread"}, "dot": null, "opens": "unread"}}],
            "filters": [{"name": "following", "key": "k"}],
            "list": [{"name": "n", "failed": false, "paging": false,
            "list": {"rows": 1, "total": 1, "hasMore": false, "loading": false, "error": false},
            "rows": true, "footer": "none", "asksMore": false, "spoken": {"key": "k", "count": 1}}],
            "closed": [{"name": "gone", "key": "k", "room": true}]}
            """
        XCTAssertNoThrow(try ThreadsTable.read(Data(whole.utf8)))
        for (old, new) in [
            ("\"button\"", "\"knob\""), ("\"filters\": [", "\"more\": [], \"filters\": ["),
            ("\"unread\": 1", "\"unread\": 1, \"x\": 1"), ("\"variant\": \"mention\"", "\"variant\": \"loud\""),
            ("\"dot\": false", "\"dot\": false, \"x\": 1"), ("\"tone\": \"thread\"", "\"tone\": \"loud\""),
            ("\"dot\": null", "\"dot\": \"loud\""), ("\"opens\": \"unread\"", "\"opens\": \"some\""),
            ("\"opens\": \"unread\"", "\"opens\": \"unread\", \"x\": 1"),
            ("\"name\": \"following\"", "\"name\": \"some\""), ("\"footer\": \"none\"", "\"footer\": \"some\""),
            ("\"paging\": false", "\"paging\": false, \"x\": 1"), ("\"hasMore\": false,", ""),
            ("\"count\": 1}}],", "\"count\": 1, \"x\": 1}}],"),
            ("\"delivery\": \"sent\"", "\"delivery\": \"lost\""), ("\"tmid\": null", "\"tmid\": null, \"x\": 1"),
            ("\"thread\": \"p\"", "\"thread\": \"p\", \"x\": 1"), ("\"name\": \"follow\"", "\"name\": \"ring\""),
            ("\"following\": null", "\"following\": \"maybe\""), ("\"says\"", "\"hears\""), ("[false]", "[]"),
            ("\"kind\": \"direct\"", "\"kind\": \"crowd\""), ("\"kind\": \"direct\"", "\"kind\": \"direct\", \"x\": 1"),
            ("{\"says\": null}", "{\"set\": null}"),
            ("{\"says\": null}", "{\"tap\": null}"), ("\"name\": \"gone\"", "\"name\": \"lost\""),
            ("\"room\": true", "\"room\": true, \"x\": 1"),
        ] {
            let other = whole.replacingOccurrences(of: old, with: new)
            XCTAssertNotEqual(other, whole, old)
            XCTAssertThrowsError(try ThreadsTable.read(Data(other.utf8)), new)
        }
    }
}
