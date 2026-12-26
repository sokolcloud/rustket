import RustketCore
import XCTest

@testable import RustketKit

/// The sentences themselves are Rust's: these tests hold what the screens ask it for.
final class LabelsTests: XCTestCase {
    private let why = ErrorInfo(kind: .server, reason: "HTTP 404")

    private func line(_ text: LocalizedText, detail: LocalizedText? = nil, retry: Bool = false) -> StatusLine {
        StatusLine(text: text, detail: detail, retry: retry)
    }

    private func connection(_ connection: Connection, suspended: Bool = false, after ms: Int64 = 0) -> StatusLine {
        connection.line(suspended: suspended, elapsedMs: ms)
    }

    func testTheConnection() {
        XCTAssertEqual(connection(.online, suspended: true), line(L10n.mobile_connection_suspended))
        XCTAssertEqual(connection(.offline), line(L10n.connection_offline))
        XCTAssertEqual(connection(.connecting), line(L10n.connection_connecting))
        XCTAssertEqual(connection(.online), line(L10n.mobile_connection_online))
        let failed = line(L10n.connection_failed(error: Sentences.text(why)), retry: true)
        XCTAssertEqual(connection(.failed(error: why)), failed)
    }

    func testAReconnectCountsDownAndSaysWhyFromTheSecondAttemptOn() {
        let plain = L10n.connection_reconnecting(attempt: "2")
        let detail = L10n.mobile_connection_next_attempt(count: 8)
        XCTAssertEqual(
            connection(.reconnecting(attempt: 2, retryInMs: 10_000, reason: nil), after: 2500),
            line(plain, detail: detail, retry: true))
        XCTAssertEqual(
            connection(.reconnecting(attempt: 2, retryInMs: nil, reason: why)),
            line(
                L10n.connection_reconnecting_reason(attempt: "2", error: Sentences.text(why)),
                detail: L10n.connection_connecting, retry: true))
        // A failure that passes at once shows no error.
        XCTAssertEqual(
            connection(.reconnecting(attempt: 1, retryInMs: nil, reason: why)),
            StatusLine(
                text: L10n.connection_reconnecting(attempt: "1"),
                textRoom: L10n.connection_reconnecting_reason(attempt: "2", error: Sentences.text(why)),
                detail: L10n.connection_connecting, retry: true))
        // The time is up.
        XCTAssertEqual(
            connection(.reconnecting(attempt: 3, retryInMs: 1000, reason: nil), after: 1000).detail,
            L10n.connection_connecting)
    }

    /// The room the strip keeps for a lost connection's detail is that of its longest text, whatever stands there.
    func testALostConnectionsDetailHasTheRoomOfItsLongestText() throws {
        for language in TextLanguage.allCases {
            let texts = Texts(directory: KitFiles.strings, language: language) { XCTFail($0) }
            let pauses: [UInt64?] = [nil] + (0...60).map { $0 * 1000 }
            // The longest pause of the core is 60 s.
            for ms in pauses {
                let lost = connection(.reconnecting(attempt: 3, retryInMs: ms, reason: nil))
                let (room, detail) = (try XCTUnwrap(lost.detailRoom), try XCTUnwrap(lost.detail))
                XCTAssertEqual(room, L10n.mobile_connection_next_attempt(count: 52))
                XCTAssertLessThanOrEqual(texts.resolve(detail).count, texts.resolve(room).count, language.rawValue)
            }
        }
        // Nothing else holds a room: a failure has no detail, a sync's goes when it is due.
        XCTAssertNil(connection(.failed(error: why)).detailRoom)
        let sync = SyncStatus.retrying(attempt: 2, retryInMs: 4000, error: why).line(online: true, elapsedMs: 0)
        XCTAssertNil(try XCTUnwrap(sync).detailRoom)
    }

    /// The room the strip keeps for a lost connection's sentence is that of the one with its reason, which joins it
    /// at the second attempt.
    func testALostConnectionsSentenceHasTheRoomOfItsReason() throws {
        let reasons = [
            ErrorInfo(kind: .network, reason: nil), ErrorInfo(kind: .timeout, reason: nil),
            ErrorInfo(kind: .rateLimited(retryAfterMs: nil), reason: nil), ErrorInfo(kind: .server, reason: nil),
            ErrorInfo(kind: .server, reason: "HTTP 502"), ErrorInfo(kind: .internal, reason: "x"),
        ]
        for language in TextLanguage.allCases {
            let texts = Texts(directory: KitFiles.strings, language: language) { XCTFail($0) }
            for reason in reasons {
                for ms in [nil, 1000] as [UInt64?] {
                    let first = connection(.reconnecting(attempt: 1, retryInMs: ms, reason: reason))
                    let second = connection(.reconnecting(attempt: 2, retryInMs: ms, reason: reason))
                    let room = texts.resolve(try XCTUnwrap(first.textRoom))
                    XCTAssertEqual(room, texts.resolve(second.text))
                    XCTAssertLessThanOrEqual(texts.resolve(first.text).count, room.count, language.rawValue)
                    // From then on the sentence says it.
                    XCTAssertNil(second.textRoom)
                }
            }
        }
        // Nothing will join it.
        XCTAssertNil(connection(.reconnecting(attempt: 1, retryInMs: nil, reason: nil)).textRoom)
    }

    func testTheSync() {
        XCTAssertNil(SyncStatus.idle.line(online: false, elapsedMs: 0))
        XCTAssertEqual(SyncStatus.idle.line(online: true, elapsedMs: 0), line(L10n.mobile_sync_idle))
        XCTAssertEqual(SyncStatus.loading.line(online: true, elapsedMs: 0), line(L10n.app_loading_rooms))
        XCTAssertEqual(
            SyncStatus.retrying(attempt: 2, retryInMs: 4000, error: why).line(online: true, elapsedMs: 0),
            line(
                L10n.mobile_sync_failed(error: Sentences.text(why)),
                detail: L10n.mobile_connection_next_attempt(count: 4)))
    }

    func testTheTimeForTheLinesIsInWholeMilliseconds() {
        XCTAssertEqual(Duration.seconds(2).wholeMilliseconds, 2000)
        XCTAssertEqual(Duration.microseconds(1999).wholeMilliseconds, 1)
        XCTAssertEqual((Duration.zero - .milliseconds(1500)).wholeMilliseconds, -1500)
    }

    func testEveryReasonOfASignOutHasItsSentence() {
        XCTAssertEqual(SignedOutReason.sessionExpired.text(), L10n.app_session_expired)
        XCTAssertEqual(SignedOutReason.forceLogout.text(), L10n.app_force_logout)
        XCTAssertEqual(SignedOutReason.rejected.text(), L10n.mobile_login_rejected)
    }

    func testWorkspacesWithTheSameNameShowTheirAddress() {
        let names = ["Rocket.Chat", "Rocket.Chat", "Team"]
        let (a, t) = ("https://a.example.com", "https://t.example.com")
        XCTAssertEqual(Labels.workspace(name: "Rocket.Chat", url: a, all: names), a)
        XCTAssertEqual(Labels.workspace(name: "Team", url: t, all: names), "Team")
        XCTAssertEqual(Labels.workspace(name: " ", url: a, all: names + [" "]), a)
        XCTAssertEqual(Labels.workspace(name: "Rocket.Chat", url: a, all: ["Rocket.Chat"]), "Rocket.Chat")
    }

    func testTheSavedUserIsShownUntilTheSessionKnowsIt() {
        func me(_ name: String?, _ username: String?) -> Me {
            Me(
                userId: "U1", username: username, name: name, status: .online, avatarUrl: nil, statusText: nil,
                statusExpiresAtMs: nil, statusTextCut: false)
        }
        let info = Records.info(username: "alice")
        XCTAssertEqual(Labels.who(nil, info), "alice")
        XCTAssertNil(Labels.who(nil, Records.info()))
        XCTAssertEqual(Labels.who(me("Alice", "alice2"), info), "Alice")
        XCTAssertEqual(Labels.who(me(" ", "alice2"), info), "alice2")
        XCTAssertEqual(Labels.who(me(nil, nil), info), "alice")
        XCTAssertEqual(Labels.who(me(nil, nil), Records.info()), "U1")
    }
}
