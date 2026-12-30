import RustketCore
import XCTest

@testable import RustketKit

/// A person's card, what is done from it, a block and a report against `mobile/rules/people.json`, the table they share
/// with the Android app.
final class PeopleTableTests: XCTestCase {
    private func read() throws -> PeopleTable { try PeopleTable.read() }

    func testTheRowsOfTheCard() throws {
        for one in try read().rows {
            let offers = !MemberRules.offered(one.card, hasRoom: true, isGone: false).isEmpty
            XCTAssertEqual(offers, one.actions, one.name)
            XCTAssertEqual(CardRules.rows(one.card, offers: offers), one.shows, one.name)
        }
    }

    func testTheRoles() throws {
        for one in try read().roles {
            XCTAssertEqual(CardRules.roles(one.card).map(RolesCase.Shown.init), one.shows, one.name)
        }
    }

    func testTheTimeThere() throws {
        // The system may leave out the first nought of the table. The zone of the phone says nothing of it.
        for zone in [TimeZone.gmt, TimeZone(secondsFromGMT: -7 * 3600)!] {
            let formats = RowRecords.formats("en_GB", zone: zone)
            for one in try read().time {
                let given = CardRules.localTime(one.nowMs, offsetMin: one.offsetMin, formats)
                XCTAssertEqual(given.map { $0.count == 4 ? "0" + $0 : $0 }, one.shows, one.name)
            }
        }
    }

    func testWhatMessageOpens() throws {
        for one in try read().message { XCTAssertTrue(CardRules.message(one.card) == one.opens, one.name) }
    }

    func testTheActionsTheirLabelsAndColour() throws {
        let all = try read().actions
        for one in all {
            let action = one.action.action
            XCTAssertEqual(MemberRules.label(action).key, one.label, one.action.rawValue)
            XCTAssertEqual(MemberRules.label(action, inTeam: true).key, one.inTeam, one.action.rawValue)
            XCTAssertEqual(MemberRules.isDestructive(action), one.destructive, one.action.rawValue)
            XCTAssertEqual(MemberRules.done(action, "Sam").key, one.done, one.action.rawValue)
        }
        XCTAssertEqual(all.map(\.action), MemberWord.allCases)
    }

    func testWhichActionsAreOffered() throws {
        let all = try read().offered
        for one in all {
            let given = MemberRules.offered(one.card, hasRoom: one.room, isGone: one.gone)
            XCTAssertEqual(given, one.actions.map(\.action), one.name)
        }
        XCTAssertEqual(Set(all.flatMap(\.actions)), Set(MemberWord.allCases))
    }

    func testWhatIsAskedFirst() throws {
        for one in try read().question {
            let card = PeopleRecords.card(
                block: one.direct ? .block : .notOffered, blocking: .block, ignores: one.ignores)
            let named = MemberRules.question(one.action.action, card, user: "Sam", room: "office")
            let nameless = MemberRules.question(one.action.action, card, user: "Sam", room: nil)
            XCTAssertEqual(named?.key, one.asks, one.name)
            XCTAssertEqual(nameless?.key, one.asks, one.name)
            XCTAssertEqual(nameless?.nested("room"), one.noName, one.name)
            XCTAssertNil(named?.nested("room"), one.name)
        }
    }

    // The ends

    private func ends(_ errors: [ErrorCase]) -> [FfiError?] { errors.isEmpty ? [nil] : errors.map(\.error) }

    func testWhatTheEndOfAMembersActionSays() throws {
        for one in try read().memberEnd {
            for error in ends(one.errors) {
                let end = MemberRules.end(one.action.action, "Sam", error)
                XCTAssertEqual(end.line.key, one.says, one.name)
                XCTAssertEqual(
                    [end.isError, end.readsAgain, end.isGone, end.changesMembers],
                    [one.error, one.readAgain, one.actionsGone, one.membersChanged], one.name)
                XCTAssertNil(end.shown, one.name)
            }
        }
    }

    func testWhatTheEndOfABlockSays() throws {
        for one in try read().blockEnd {
            let action = one.action.action
            let all: [PersonEnd] =
                if let outcome = one.outcome {
                    ends(outcome.failed).map {
                        let outcome = BlockOutcome(ignore: outcome.ignore, failed: $0?.info())
                        return MemberRules.end(ofBlock: action, "Sam", outcome)
                    }
                } else {
                    one.errors.map { MemberRules.end(ofBlock: action, "Sam", error: $0.error) }
                }
            XCTAssertFalse(all.isEmpty, one.name)
            for end in all {
                XCTAssertEqual(end.line.key, one.says, one.name)
                XCTAssertEqual(end.line.nested("why"), one.why, one.name)
                XCTAssertEqual(end.shown?.key, one.shown, one.name)
                XCTAssertEqual(
                    [end.isError, end.readsAgain, end.isTold, end.isGone, end.changesMembers],
                    [one.error, one.readAgain, one.tell, false, false], one.name)
            }
        }
    }

    func testWhatTheEndOfAReportSays() throws {
        for one in try read().reportEnd {
            let about: ReportAbout =
                switch one.about {
                case .message: .message("m1")
                case .author: .author("m1", name: "sam")
                case .user: .person("u-sam", name: "sam")
                }
            for error in ends(one.errors) {
                let end = ReportRules.end(about, error, sendable: one.sendable)
                XCTAssertEqual(end.line.text.key, one.says, one.name)
                XCTAssertEqual(end.line.text.nested("failed"), one.failed, one.name)
                XCTAssertEqual(end.line.text.nested("why"), one.why, one.name)
                XCTAssertEqual([end.closes, end.line.isUnsure], [one.closes, one.unsure], one.name)
                XCTAssertEqual(end.later.key, one.later, one.name)
            }
        }
    }

    /// No kind of error whose request may have been done is missing in the lists.
    func testEveryDoubtStandsInTheTable() throws {
        let table = try read()
        let doubts = Set(ErrorCase.words.filter { $0.value.mayHaveHappened() }.keys)
        XCTAssertFalse(doubts.isEmpty)
        func check(_ errors: [ErrorCase], _ what: String) {
            XCTAssertEqual(doubts.subtracting(errors.map(\.word)), [], what)
        }
        check(
            table.memberEnd.filter { $0.says == L10n.mobile_member_may_have_happened.key }.flatMap(\.errors),
            "a member")
        check(table.reportEnd.filter { $0.says == L10n.mobile_report_maybe_sent.key }.flatMap(\.errors), "a report")
        check(
            table.blockEnd.filter { $0.says == L10n.mobile_block_unknown(user: "").key }.flatMap(\.errors), "a block")
        check(
            table.blockEnd.filter { $0.says == L10n.mobile_block_half_unknown(user: "").key }
                .flatMap { $0.outcome?.failed ?? [] }, "half a block")
    }

    // The report's field

    func testWhatTheFieldTakes() throws {
        for one in try read().fit {
            let (text, cursor) = ReportRules.fitted(one.old, one.new, most: one.max)
            // By their scalars: equal strings can differ in them.
            XCTAssertEqual(Array(text.unicodeScalars), Array(one.text.unicodeScalars), one.name)
            XCTAssertEqual(cursor, one.cursor?.utf16.count, one.name)
            guard let cursor, let before = one.cursor else { continue }
            XCTAssertEqual(Array(text.utf16.prefix(cursor)), Array(before.utf16), one.name)
        }
    }

    func testWhatIsLeft() throws {
        for one in try read().left { XCTAssertEqual(ReportRules.left(one.text, most: one.max), one.left, one.name) }
    }

    func testWhatMayBeSent() throws {
        for one in try read().sendable {
            XCTAssertEqual(ReportRules.sendable(one.text, most: one.max), one.takes, one.name)
        }
    }

    // The table itself

    /// Neither a member nor a word that is new passes unseen.
    func testWhatTheTableHoldsBesideWhatIsReadFails() throws {
        let data = try PeopleTable.data()
        func broken(_ list: String, _ change: (inout [String: Any]) -> Void) throws -> Data {
            var all = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            var cases = try XCTUnwrap(all[list] as? [[String: Any]])
            change(&cases[0])
            all[list] = cases
            return try JSONSerialization.data(withJSONObject: all)
        }
        var all = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        for list in all.keys {
            XCTAssertNoThrow(try PeopleTable.read(broken(list) { _ in }), list)
            XCTAssertThrowsError(try PeopleTable.read(broken(list) { $0["more"] = 1 }), "\(list): a member")
        }
        for (list, member) in [
            ("offered", "block"), ("question", "action"), ("reportEnd", "about"), ("actions", "name"),
        ] {
            XCTAssertThrowsError(try PeopleTable.read(broken(list) { $0[member] = "new" }), "\(list): \(member)")
        }
        XCTAssertThrowsError(try PeopleTable.read(broken("rows") { $0["shows"] = ["new"] }))
        XCTAssertThrowsError(try PeopleTable.read(broken("memberEnd") { $0["errors"] = ["new"] }))
        XCTAssertThrowsError(try PeopleTable.read(broken("memberEnd") { $0["errors"] = [["refused": "new"]] }))
        all["more"] = [Any]()
        XCTAssertThrowsError(try PeopleTable.read(JSONSerialization.data(withJSONObject: all)))
    }
}

extension LocalizedText {
    /// The key of the text that stands in for this argument.
    func nested(_ name: String) -> String? {
        guard case .localized(let text)? = args.first(where: { $0.name == name })?.value else { return nil }
        return text.key
    }
}
