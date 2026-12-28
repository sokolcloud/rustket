import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class MessagesTests: XCTestCase {
    /// Of two that say the same one stays: each was posted by somebody else.
    func testOneThatIsNotSoAnyMore() async {
        let messages = Messages()
        let (saved, other) = (L10n.mobile_composer_unsaved, L10n.app_token_not_saved)
        for text in [saved, other, saved] { messages.post(text) }
        messages.takeBack(saved)
        XCTAssertEqual(messages.current?.text, other)
        messages.takeBack(saved)
        messages.takeBack(saved)
        messages.close(messages.current!.id)
        XCTAssertNil(messages.current)
    }

    private func text(_ number: Int) -> LocalizedText { LocalizedText(key: "text.\(number)", args: []) }

    func testTheOldestIsShownUntilItIsClosed() async throws {
        let messages = Messages()
        XCTAssertNil(messages.current)
        messages.post(text(1))
        messages.post(text(2))
        // The same sentence again is a message of its own.
        messages.post(text(2))
        let first = try XCTUnwrap(messages.current)
        XCTAssertEqual(first.text, text(1))
        messages.close(first.id)
        let second = try XCTUnwrap(messages.current)
        XCTAssertEqual(second.text, text(2))
        // Its time ran out after the person had closed it: the next one stays.
        messages.close(first.id)
        XCTAssertEqual(messages.current, second)
        messages.close(second.id)
        XCTAssertEqual(messages.current?.text, text(2))
        XCTAssertNotEqual(messages.current?.id, second.id)
    }

    func testTheNewestHundredAreKept() async throws {
        let messages = Messages()
        for number in 0..<130 {
            messages.post(text(number))
        }
        var shown: [LocalizedText] = []
        while let message = messages.current {
            shown.append(message.text)
            messages.close(message.id)
        }
        XCTAssertEqual(shown, (30..<130).map(text))
    }

    func testWithVoiceOverOnlyTheLastMessageStays() async throws {
        let messages = Messages()
        func stays(_ voiceOver: Bool, _ inFront: Bool = true) -> Duration? {
            messages.stays(voiceOver: voiceOver, inFront: inFront)
        }
        XCTAssertNil(stays(false))
        messages.post(text(1))
        XCTAssertEqual(stays(false), .seconds(10))
        XCTAssertNil(stays(true))
        // One that nobody closes does not silence the next.
        for number in 2...3 {
            messages.post(text(number))
            XCTAssertEqual(stays(false), .seconds(10))
            XCTAssertEqual(stays(true), .seconds(10))
            // The time counts only while somebody can read it.
            XCTAssertNil(stays(false, false))
            XCTAssertNil(stays(true, false))
        }
        messages.close(try XCTUnwrap(messages.current).id)
        XCTAssertEqual(stays(true), .seconds(10))
        messages.close(try XCTUnwrap(messages.current).id)
        XCTAssertEqual(messages.current?.text, text(3))
        XCTAssertNil(stays(true))
    }

    func testTheNoticesThatAreMessages() async {
        let error = ErrorInfo(kind: .network, reason: nil)
        let expected: [(AccountNotice, LocalizedText?)] = [
            (.loginFailed(error: error), L10n.mobile_notice_login_failed(error: Sentences.text(error), server: "Chat")),
            (.loginFailed(error: ErrorInfo(kind: .cancelled, reason: nil)), nil),
            (.tokenNotSaved(error: error), L10n.app_token_not_saved),
            (.secretsNotDeleted(error: error), L10n.app_secrets_not_deleted),
            // The state shows these.
            (.signedOut(reason: .forceLogout), nil),
            (.browserLoginEnded, nil),
            (.uploadsCut, nil),
            (.loginProgress(outcome: .signedIn), nil),
            (Records.notice(1), nil),
        ]
        for (notice, text) in expected {
            XCTAssertEqual(NoticeText.of(notice, server: "Chat", inBrowser: false), text)
        }
    }

    func testABrowserSignInThatTimedOutWasNotFinished() async {
        let timeout = ErrorInfo(kind: .timeout, reason: nil)
        let network = ErrorInfo(kind: .network, reason: nil)
        func key(_ error: ErrorInfo, _ inBrowser: Bool) -> String? {
            NoticeText.loginFailed(error, server: "Chat", inBrowser: inBrowser)?.key
        }
        XCTAssertEqual(
            NoticeText.loginFailed(timeout, server: "Chat", inBrowser: true),
            L10n.mobile_notice_browser_login_timeout(server: "Chat"))
        XCTAssertEqual(key(timeout, false), "mobile.notice.login_failed")
        XCTAssertEqual(key(network, true), "mobile.notice.login_failed")
        XCTAssertNil(key(ErrorInfo(kind: .cancelled, reason: nil), true))
    }

    func testAPrintedQueueShowsNoText() async {
        let messages = Messages()
        messages.post(L10n.mobile_notice_browser_login_timeout(server: "secret-name"))
        var printed = "\(messages)" + String(reflecting: messages)
        dump(messages, to: &printed)
        XCTAssertFalse(printed.contains("secret-name"))
    }
}
