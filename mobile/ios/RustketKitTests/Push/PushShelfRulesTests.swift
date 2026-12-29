import RustketCore
import XCTest

@testable import RustketKit

/// Which notifications go from the Notification Center by themselves.
@MainActor
final class PushShelfRulesTests: XCTestCase {
    private static let failed = AccountPhase.failed(error: ErrorInfo(kind: .internal, reason: "x"))

    func testTheRoomTakesItsOwnAndItsThreads() async {
        let room = SeenRoom(server: "a", chat: Chat(rid: "general"), showsAll: true)
        let cases: [(PushNote, Bool)] = [
            (Records.note("a", "general"), true), (Records.note("a", "general", thread: "t"), true),
            (Records.note("a", "general", kind: .idOnly), true), (Records.note("a", "random"), false),
            (Records.note("b", "general"), false), (Records.note("a", kind: .idOnly), false),
            (Records.note(nil, kind: .plain), false),
        ]
        for (number, (note, isSeen)) in cases.enumerated() {
            XCTAssertEqual(PushRules.isSeen(note, in: room), isSeen, "case \(number)")
        }
    }

    /// Of one in which the core reads nothing.
    func testWhatIsOfNobodyHere() async {
        let theirs = #"{"ejson":"{}","userId":"user-a"}"#
        let nameless = #"{"ejson":"{}"}"#
        typealias One = (AccountPhase, String?)
        let (left, lost) = (AccountPhase.signedOut(reason: nil), AccountPhase.signedOut(reason: .rejected))
        let cases: [(String, String, [One], isKept: Bool, isNobodys: Bool)] = [
            ("nobody is here", theirs, [], false, true),
            ("signed out", theirs, [(left, nil)], false, true),
            ("the server ended it", theirs, [(lost, nil)], false, true),
            ("another one is here", theirs, [(.signedIn, "user-b"), (left, nil)], false, true),
            ("another one is away", theirs, [(.suspended, "user-b")], false, true),
            // Added under another address than the server's own.
            ("they are here", theirs, [(.signedIn, "user-b"), (.signedIn, "user-a")], false, false),
            ("they are away", theirs, [(.suspended, "user-a")], false, false),
            ("restoring", theirs, [(.restoring, nil), (left, nil)], false, false),
            ("restoring, known", theirs, [(.restoring, "user-b")], false, true),
            ("waiting for the keychain", theirs, [(.waitingForSecrets, nil)], false, false),
            ("failed", theirs, [(Self.failed, nil)], false, false),
            ("not known yet who", theirs, [(.signedIn, nil)], false, false),
            ("waits for a new sign-in", theirs, [(left, nil)], true, false),
            ("nameless, nobody is here", nameless, [(left, nil)], false, true),
            ("nameless, somebody is here", nameless, [(left, nil), (.signedIn, "user-b")], false, false),
            ("nameless, somebody is away", nameless, [(.suspended, "user-b")], false, false),
            ("nameless, restoring", nameless, [(.restoring, "user-b")], false, false),
            ("nameless, waiting for the keychain", nameless, [(.waitingForSecrets, nil)], false, false),
            ("nameless, failed", nameless, [(Self.failed, "user-b")], false, false),
            ("nameless, waits for a new sign-in", nameless, [(left, nil)], true, false),
            ("the administrator's test", #"{"aps":{"alert":"Test"}}"#, [], false, false),
            ("a test for somebody", #"{"userId":"user-a"}"#, [], false, false),
            ("not to be read", "{", [], false, false),
        ]
        for (name, info, accounts, isKept, isNobodys) in cases {
            let accounts = accounts.map { Records.account("a", phase: $0.0, user: $0.1) }
            XCTAssertEqual(
                PushRules.isNobodys(PushOrigin(info), accounts: accounts, isKept: isKept), isNobodys, name)
        }
    }

    func testWhatANotificationSaysOfItsOwner() async {
        for (info, isOfRoom, user) in [
            (#"{"ejson":"{}","userId":"u"}"#, true, "u"), (#"{"ejson":7,"userId":7}"#, true, nil),
            (#"{"ejson":"{}","userId":""}"#, true, nil), (#"{"userId":"u"}"#, false, "u"), ("[]", false, nil),
            ("", false, nil),
        ] as [(String, Bool, String?)] {
            let origin = PushOrigin(info)
            XCTAssertEqual(origin.isOfRoom, isOfRoom, info)
            XCTAssertEqual(origin.user, user, info)
            XCTAssertEqual("\(origin)", "PushOrigin")
        }
    }

    func testWhoMayStillSendAfterASignOut() async {
        for (status, isHeld) in [
            (PushStatus.registered, true), (.waiting, true), (.failed, true), (.noToken, false), (.serverOff, false),
            (.officialGateway, false),
        ] {
            XCTAssertEqual(PushRules.mayBeHeld(status), isHeld, "\(status)")
        }
    }
}
