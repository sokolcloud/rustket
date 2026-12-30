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
                case .sent(let value): box.sent(value)
                }
                XCTAssertEqual(box.isOn, checked, "\(one.name), step \(number)")
            }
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
            "button": [], "filters": [], "list": [],
            "closed": [{"name": "gone", "key": "k", "room": true}]}
            """
        XCTAssertNoThrow(try ThreadsTable.read(Data(whole.utf8)))
        for (old, new) in [
            ("\"button\"", "\"knob\""), ("\"button\": [],", "\"button\": [], \"more\": [],"),
            ("\"delivery\": \"sent\"", "\"delivery\": \"lost\""), ("\"tmid\": null", "\"tmid\": null, \"x\": 1"),
            ("\"thread\": \"p\"", "\"thread\": \"p\", \"x\": 1"), ("\"name\": \"follow\"", "\"name\": \"ring\""),
            ("\"following\": null", "\"following\": \"maybe\""), ("\"says\"", "\"hears\""), ("[false]", "[]"),
            ("{\"says\": null}", "{\"set\": null}"), ("\"name\": \"gone\"", "\"name\": \"lost\""),
            ("\"room\": true", "\"room\": true, \"x\": 1"),
        ] {
            let other = whole.replacingOccurrences(of: old, with: new)
            XCTAssertNotEqual(other, whole, old)
            XCTAssertThrowsError(try ThreadsTable.read(Data(other.utf8)), new)
        }
    }
}
