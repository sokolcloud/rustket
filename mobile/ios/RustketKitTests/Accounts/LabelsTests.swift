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
            line(L10n.connection_reconnecting_reason(attempt: "2", error: Sentences.text(why)), retry: true))
        // A failure that passes at once shows no error.
        XCTAssertEqual(
            connection(.reconnecting(attempt: 1, retryInMs: nil, reason: why)),
            line(L10n.connection_reconnecting(attempt: "1"), retry: true))
        // The time is up.
        XCTAssertNil(connection(.reconnecting(attempt: 3, retryInMs: 1000, reason: nil), after: 1000).detail)
    }

    func testTheSync() {
        XCTAssertNil(SyncStatus.idle.line(online: false, elapsedMs: 0))
        XCTAssertEqual(SyncStatus.idle.line(online: true, elapsedMs: 0), line(L10n.mobile_sync_idle))
        XCTAssertEqual(SyncStatus.loading.line(online: true, elapsedMs: 0), line(L10n.app_loading_rooms))
        XCTAssertEqual(
            SyncStatus.retrying(attempt: 2, retryInMs: 4000, error: why).line(online: true, elapsedMs: 0),
            line(
                L10n.connection_sync_failed(error: Sentences.text(why)),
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
