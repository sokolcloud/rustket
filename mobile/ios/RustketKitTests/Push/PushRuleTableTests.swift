import RustketCore
import XCTest

@testable import RustketKit

/// The rules of notifications against the table that holds Android's too (docs/mobile.md, "Rule tables").
final class PushRuleTableTests: XCTestCase {
    /// Each list has cases, each with a name of its own.
    private func named<Case>(_ list: KeyPath<PushTable, [Case]>, _ name: (Case) -> String) throws -> [Case] {
        let cases = try PushTable.read()[keyPath: list]
        XCTAssertFalse(cases.isEmpty)
        XCTAssertEqual(Set(cases.map(name)).count, cases.count, "two cases of one name")
        return cases
    }

    func testWhetherATokenIsWanted() throws {
        let cases = try named(\.wanted, \.name)
        for one in cases {
            XCTAssertEqual(
                PushRules.wanted(isOn: one.isOn, isAllowed: one.isAllowed, phases: one.phases.map(\.phase)),
                one.wanted, one.name)
        }
        XCTAssertEqual(Set(cases.flatMap(\.phases)), Set(WantedCase.Phase.allCases), "every phase has a case")
    }

    func testWhatIsShown() throws {
        let cases = try named(\.show, \.name)
        for one in cases where one.ios {
            XCTAssertEqual(
                PushRules.shows(kind: one.kind.kind, inForeground: one.foreground, isOn: one.isOn), one.shows, one.name)
        }
        XCTAssertEqual(Set(cases.filter(\.ios).map(\.kind)), Set(ShowCase.Kind.allCases), "every kind has a case")
        XCTAssertTrue(cases.allSatisfy { $0.ios == $0.foreground }, "in the background the system asks nobody")
    }

    func testWhatATapOpens() throws {
        for one in try named(\.target, \.name) {
            let target = PushRules.target(
                account: one.account, room: one.room, thread: one.thread, accounts: one.accounts)
            XCTAssertTrue(target == one.opens?.target, one.name)
        }
    }

    func testWhenThePermissionIsAskedFor() throws {
        let cases = try named(\.ask, \.name)
        for one in cases {
            XCTAssertEqual(
                PushRules.asks(
                    isOn: one.isOn, permission: one.system.permission, hasAsked: one.asked, termsAccepted: one.terms),
                one.asks, one.name)
        }
        XCTAssertEqual(Set(cases.map(\.system)), Set(AskCase.System.allCases), "every answer has a case")
    }

    func testWhatTheSectionSays() throws {
        let cases = try named(\.section, \.name)
        for one in cases {
            let push = PushState(status: one.status.status, officialGateway: one.officialGateway)
            let blocked = PushRules.blocked(isOn: one.isOn, permission: one.isAllowed ? .granted : .denied)
            let lines = [blocked].compactMap { $0 } + PushRules.lines(of: push, hasFailed: false)
            XCTAssertEqual(lines.map(\.key), one.lines, one.name)
        }
        XCTAssertEqual(Set(cases.map(\.status)), Set(SectionCase.Status.allCases), "every state has a case")
    }

    /// Not in the table: Android has no such answer.
    func testTheSentenceOfAFailureStandsInPlaceOfNoToken() {
        func keys(_ status: PushStatus, _ official: Bool? = nil) -> [LocalizedText] {
            PushRules.lines(of: PushState(status: status, officialGateway: official), hasFailed: true)
        }
        XCTAssertEqual(keys(.noToken), [L10n.mobile_push_no_address])
        XCTAssertEqual(keys(.noToken, true), [L10n.mobile_push_no_address, L10n.mobile_push_official_gateway])
        XCTAssertEqual(keys(.registered), [L10n.mobile_push_state_registered])
        XCTAssertNil(PushRules.blocked(isOn: true, permission: .never))
    }
}
