import RustketCore
import XCTest

@testable import RustketKit

final class SpokenRulesTests: XCTestCase {
    private let sentence = LocalizedText(key: "app.error", args: [])
    private let within: [Screen] = [
        .restoring(id: "a"), .waitingForSecrets(id: "a"), .login(id: "a"), .home(id: "a"),
        .failed(id: "a", error: ErrorInfo(kind: .internal, reason: "x")),
    ]

    private func edit(_ error: LocalizedText? = nil, adding: Bool = false) -> AddServerPhase {
        .edit(error: error, adding: adding)
    }

    private func found(adding: Bool = false, existing: String? = nil) -> AddServerPhase {
        let info = ServerCandidateInfo(
            url: "https://chat.example.com", version: nil, siteName: "Chat", login: Records.options,
            existingServerId: existing)
        return .found(info: info, adding: adding)
    }

    // The screens

    func testEveryScreenHasItsPlace() {
        XCTAssertEqual(SpokenRules.place(.starting), .starting)
        XCTAssertEqual(SpokenRules.place(.startFailed(sentence)), .startFailed)
        XCTAssertEqual(SpokenRules.place(.terms), .terms)
        XCTAssertEqual(SpokenRules.place(.addServer(cancellable: false)), .addServer)
        XCTAssertEqual(SpokenRules.place(.addServer(cancellable: true)), .addServer)
        XCTAssertEqual(within.map(SpokenRules.place), within.map { _ in .workspace })
    }

    func testTheTitlesOfTheScreensWithoutAWorkspace() {
        for name in [nil, "Chat"] {
            let expected: [(Screen, LocalizedText)] = [
                (.starting, L10n.mobile_app_starting), (.startFailed(sentence), sentence),
                (.terms, L10n.legal_terms_title), (.addServer(cancellable: false), L10n.add_server_title),
                (.addServer(cancellable: true), L10n.add_server_title),
            ]
            for (screen, title) in expected {
                XCTAssertEqual(SpokenRules.title(screen, workspace: name), .localized(text: title))
            }
        }
    }

    func testAWorkspacesScreenIsCalledByItsName() {
        for screen in within {
            XCTAssertEqual(SpokenRules.title(screen, workspace: "Chat %{x}"), .verbatim(text: "Chat %{x}"))
            XCTAssertNil(SpokenRules.title(screen, workspace: nil))
            XCTAssertNil(SpokenRules.title(screen, workspace: " \n"))
        }
    }

    // The words

    func testASentenceIsSaidWithItsSubject() {
        XCTAssertEqual(
            SpokenRules.about("Chat", "This workspace is already added."), "Chat: This workspace is already added.")
    }

    func testABlankSentenceIsNotSaid() {
        XCTAssertEqual(SpokenRules.said(" \n Not saved. \t"), "Not saved.")
        XCTAssertNil(SpokenRules.said(""))
        XCTAssertNil(SpokenRules.said(" \n\t"))
    }

    func testEveryLanguageHasItsVoice() {
        XCTAssertEqual(TextLanguage.allCases.map(SpokenRules.voice), ["en", "ru", "es", "th", "zh-CN"])
    }

    // "Add a workspace"

    func testAnAnsweredProbeLeadsToTheAnswer() {
        XCTAssertEqual(SpokenRules.next(from: .probing, to: found()), .go(.found))
        XCTAssertEqual(SpokenRules.next(from: .probing, to: found(existing: "a")), .go(.duplicate))
    }

    func testARefusedProbeIsSaidAndACancelledOneLeadsToTheField() {
        XCTAssertEqual(SpokenRules.next(from: .probing, to: edit(sentence)), .say(sentence))
        XCTAssertEqual(SpokenRules.next(from: .probing, to: edit()), .go(.field))
    }

    func testBackFromTheFoundServerLeadsToTheField() {
        XCTAssertEqual(SpokenRules.next(from: found(), to: edit()), .go(.field))
        XCTAssertEqual(SpokenRules.next(from: found(existing: "a"), to: edit()), .go(.field))
    }

    func testARefusedAddLeadsToItsErrorAndAnAddedServerNowhere() {
        XCTAssertEqual(SpokenRules.next(from: found(adding: true), to: edit(sentence, adding: true)), .go(.error))
        XCTAssertEqual(SpokenRules.next(from: found(adding: true), to: edit(adding: true)), .go(.field))
        XCTAssertNil(SpokenRules.next(from: found(adding: true), to: edit()))
    }

    /// A view sees only the last of two changes that come between two of its updates.
    func testAnAnswerCountsWithoutTheCallBeforeIt() {
        XCTAssertEqual(SpokenRules.next(from: edit(), to: edit(sentence)), .say(sentence))
        XCTAssertEqual(SpokenRules.next(from: edit(sentence), to: edit(sentence)), .say(sentence))
        XCTAssertEqual(SpokenRules.next(from: edit(), to: found()), .go(.found))
        XCTAssertEqual(SpokenRules.next(from: edit(), to: found(existing: "a")), .go(.duplicate))
        XCTAssertEqual(SpokenRules.next(from: found(), to: edit(sentence, adding: true)), .go(.error))
    }

    func testTypingAndTheStartOfACallSayNothing() {
        XCTAssertNil(SpokenRules.next(from: edit(), to: edit()))
        XCTAssertNil(SpokenRules.next(from: edit(sentence), to: edit()))
        XCTAssertNil(SpokenRules.next(from: edit(sentence, adding: true), to: edit()))
        XCTAssertNil(SpokenRules.next(from: edit(), to: .probing))
        XCTAssertNil(SpokenRules.next(from: edit(sentence), to: .probing))
        XCTAssertNil(SpokenRules.next(from: found(), to: found(adding: true)))
    }

    // The terms

    func testAFailedSaveIsSaidOncePerTry() {
        let (pending, saving) = (TermsState(pending: true), TermsState(pending: true, saving: true))
        let failed = TermsState(pending: true, failed: true)
        XCTAssertEqual(SpokenRules.failedSave(from: saving, to: failed), L10n.mobile_terms_save_failed)
        XCTAssertNil(SpokenRules.failedSave(from: failed, to: failed))
        // The view saw nothing of the save between the two.
        XCTAssertEqual(SpokenRules.failedSave(from: failed, to: failed, retried: true), L10n.mobile_terms_save_failed)
        XCTAssertNil(SpokenRules.failedSave(from: failed, to: saving, retried: true))
        XCTAssertNil(SpokenRules.failedSave(from: failed, to: saving))
        XCTAssertNil(SpokenRules.failedSave(from: pending, to: saving))
        XCTAssertNil(SpokenRules.failedSave(from: saving, to: TermsState(pending: false)))
    }
}
