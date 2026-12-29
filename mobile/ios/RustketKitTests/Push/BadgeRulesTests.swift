import RustketCore
import XCTest

@testable import RustketKit

/// The number on the icon, the iPhone's alone.
@MainActor
final class BadgeRulesTests: XCTestCase {
    func testTheNumber() async {
        typealias Account = BadgeRules.Account
        let (three, four) = (Account(phase: .signedIn, unread: .known(3)), Account(phase: .signedIn, unread: .known(4)))
        let left = Account(phase: .signedOut(reason: nil), unread: .awaited)
        let failed = Account(phase: .failed(error: ErrorInfo(kind: .internal, reason: nil)), unread: .awaited)
        let restoring = Account(phase: .restoring, unread: .awaited)
        let locked = Account(phase: .waitingForSecrets, unread: .awaited)
        let awaited = Account(phase: .signedIn, unread: .awaited)
        let most = Account(phase: .signedIn, unread: .known(.max))
        let cases: [(String, [Account], isOn: Bool, isAllowed: Bool, Int?)] = [
            ("nobody", [], true, true, 0), ("nobody signed in", [left, failed], true, true, 0),
            ("the switch is off", [three, awaited], false, true, 0), ("not allowed", [three], true, false, nil),
            ("not allowed and off", [], false, false, nil), ("two", [three, four], true, true, 7),
            ("one of them signed out", [three, left], true, true, 3),
            ("restoring", [three, restoring], true, true, nil), ("restoring alone", [restoring], true, true, nil),
            ("waiting for the keychain", [three, locked], true, true, nil),
            ("one may still answer", [three, awaited], true, true, nil),
            ("away", [Account(phase: .suspended, unread: .awaited)], true, true, nil),
            ("one does not answer", [three, Account(phase: .signedIn, unread: .last(4))], true, true, 7),
            ("and never did", [three, Account(phase: .signedIn, unread: .last(nil))], true, true, 3),
            ("many", [Account(phase: .signedIn, unread: .known(9_999)), three], true, true, 9_999),
            ("too many to add up", [most, most, most], true, true, 9_999),
        ]
        for (name, accounts, isOn, isAllowed, value) in cases {
            XCTAssertEqual(BadgeRules.value(accounts: accounts, isOn: isOn, isAllowed: isAllowed), value, name)
        }
    }

    /// The first try after a loss is told before it is made.
    func testAConnectionThatHasFailed() async {
        let error = ErrorInfo(kind: .network, reason: nil)
        for (connection, hasFailed) in [
            (.offline, false), (.connecting, false), (.online, false), (.failed(error: error), true),
            (.reconnecting(attempt: 1, retryInMs: 1000, reason: nil), false),
            (.reconnecting(attempt: 1, retryInMs: nil, reason: nil), false),
            (.reconnecting(attempt: 1, retryInMs: 1000, reason: error), true),
            (.reconnecting(attempt: 2, retryInMs: 1000, reason: nil), true),
        ] as [(Connection, Bool)] {
            XCTAssertEqual(BadgeRules.hasFailed(connection), hasFailed, "\(connection)")
        }
    }
}
