import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class LeaveGuardTests: XCTestCase {
    private struct Left: Equatable {
        let leave: Leave
        let id: String
    }

    /// What there can be of texts, and how the question names it.
    private static let kinds: [(lost: Set<LeaveLoss>, words: LocalizedText)] = [
        ([.drafts], L10n.mobile_leave_drafts), ([.messages], L10n.mobile_leave_messages),
        (
            [.drafts, .messages],
            L10n.mobile_leave_two(first: L10n.mobile_leave_drafts, second: L10n.mobile_leave_messages)
        ),
    ]

    private let log = FakeLog()
    private var left: [Left] = []
    /// The workspaces the core was asked about, and how many of those answers are over.
    private var asked: [String] = []
    private var answered = 0
    private var answer: Result<Bool, any Error> = .success(false)
    private var gates: [String: Gate] = [:]
    private var onScreen: Set<String> = ["a", "b"]
    private var signedOut: Set<String> = []
    private var texts: [String: Set<LeaveLoss>] = [:]

    private func make(bound: Duration = .seconds(60)) -> LeaveGuard {
        let log = log
        return LeaveGuard(
            bound: bound,
            pending: { id in
                self.asked.append(id)
                defer { self.answered += 1 }
                await self.gates[id]?.pass()
                return try self.answer.get()
            },
            texts: { self.texts[$0] ?? [] },
            shown: { !($0 == .signOut && self.signedOut.contains($1)) && self.onScreen.contains($1) },
            leave: { self.left.append(Left(leave: $0, id: $1)) },
            log: { log.write($0) })
    }

    private func reach(_ step: LeaveAsk.Step, _ leave: LeaveGuard) async throws {
        try await waitUntil("\(step)") { leave.ask?.step == step }
    }

    func testWithoutAnUnsavedPasswordTheSignOutGoesOn() async throws {
        let leave = make()
        leave.ask(.signOut, serverId: "a")
        XCTAssertEqual(leave.ask, LeaveAsk(id: 1, serverId: "a", leave: .signOut, step: .asking))
        try await waitUntil("signed out") { !left.isEmpty }
        XCTAssertEqual(left, [Left(leave: .signOut, id: "a")])
        XCTAssertNil(leave.ask)
    }

    func testWithoutAnUnsavedPasswordTheRemovalAsksItsQuestion() async throws {
        let leave = make()
        leave.ask(.remove, serverId: "a")
        try await reach(.confirm, leave)
        // Not the warning's button.
        leave.goOn()
        XCTAssertEqual(leave.ask?.step, .confirm)
        XCTAssertEqual(left, [])
        // Asked once more: a password may have been made behind the question.
        leave.confirmed()
        XCTAssertEqual(leave.ask, LeaveAsk(id: 1, serverId: "a", leave: .remove, step: .asking))
        leave.confirmed()
        try await waitUntil("removed") { !left.isEmpty }
        XCTAssertNil(leave.ask)
        leave.confirmed()
        XCTAssertEqual(asked, ["a", "a"])
        XCTAssertEqual(left, [Left(leave: .remove, id: "a")])
    }

    /// The first answer was that none waits.
    private func confirmed(_ leave: LeaveGuard, then answer: Result<Bool, any Error>) async throws {
        self.answer = .success(false)
        leave.ask(.remove, serverId: "a")
        try await reach(.confirm, leave)
        self.answer = answer
        leave.confirmed()
    }

    func testAPasswordMadeBehindTheQuestionWarnsBeforeTheRemoval() async throws {
        let leave = make()
        let answers: [Result<Bool, any Error>] = [.success(true), .failure(FfiError.Internal(reason: "x"))]
        for (number, answer) in answers.enumerated() {
            try await confirmed(leave, then: answer)
            try await reach(.warning, leave)
            XCTAssertEqual(left.count, number)
            // Not a second question, nor a third time to the core.
            leave.goOn()
            XCTAssertNil(leave.ask)
            XCTAssertEqual(left.count, number + 1)
            XCTAssertEqual(asked.count, 2 * (number + 1))
        }
        XCTAssertEqual(left.last, Left(leave: .remove, id: "a"))
        XCTAssertEqual(log.lines, ["leaving: not answered: internal"])
        // The next one begins from the start.
        try await confirmed(leave, then: .success(true))
        try await reach(.warning, leave)
        leave.cancel()
        XCTAssertNil(leave.ask)
        XCTAssertEqual(left.count, 2)
        answer = .success(false)
        leave.ask(.remove, serverId: "a")
        try await reach(.confirm, leave)
        XCTAssertEqual(left.count, 2)
    }

    func testNoSecondAnswerInTimeWarnsToo() async throws {
        let leave = make(bound: .milliseconds(500))
        let gate = Gate()
        leave.ask(.remove, serverId: "a")
        try await reach(.confirm, leave)
        gates["a"] = gate
        leave.confirmed()
        try await reach(.warning, leave)
        XCTAssertEqual(log.lines, ["leaving: no answer in time"])
        gate.open()
        try await waitUntil("the late answer") { answered == 2 }
        try await quietWindow(0.1)
        XCTAssertEqual(leave.ask?.losses, [.password])
        XCTAssertEqual(left, [])
        // It counts once: the core is not asked a third time.
        leave.goOn()
        XCTAssertEqual(left, [Left(leave: .remove, id: "a")])
        XCTAssertEqual(asked.count, 2)
    }

    func testTheSecondQuestionCanBeCancelled() async throws {
        let leave = make()
        let gate = Gate()
        leave.ask(.remove, serverId: "a")
        try await reach(.confirm, leave)
        gates["a"] = gate
        leave.confirmed()
        try await waitUntil("asked again") { asked.count == 2 }
        leave.cancel()
        XCTAssertNil(leave.ask)
        gate.open()
        try await waitUntil("the answer") { answered == 2 }
        try await quietWindow(0.1)
        XCTAssertNil(leave.ask)
        XCTAssertEqual(left, [])
    }

    // What is lost: each cell of the table

    func testASignOutTellsOfWhatIsLost() async throws {
        for waits in [true, false] {
            for (lost, words) in [([], nil)] + Self.kinds.map({ ($0.lost, Optional($0.words)) }) {
                guard waits || !lost.isEmpty else { continue }
                answer = .success(waits)
                // Of another workspace nothing is told.
                texts = ["a": lost, "b": [.drafts, .messages]]
                let leave = make()
                leave.ask(.signOut, serverId: "a")
                try await reach(.warning, leave)
                let ask = try XCTUnwrap(leave.ask)
                XCTAssertEqual(ask.losses, lost.union(waits ? [.password] : []))
                XCTAssertEqual(
                    ask.title,
                    waits ? L10n.e2e_sign_out_warning_title : words.map { L10n.mobile_leave_unsent_title(what: $0) })
                XCTAssertEqual(
                    ask.sentences(server: "x"),
                    (waits ? [L10n.mobile_e2e_sign_out_unsure] : [])
                        + [words.map { L10n.mobile_leave_unsent(what: $0) }].compactMap { $0 })
                let before = left.count
                leave.goOn()
                // With the password named nobody is asked again.
                if waits { XCTAssertNil(leave.ask) }
                try await waitUntil("signed out") { left.count == before + 1 }
            }
        }
    }

    /// What else goes stands below it, and the question after the page begins anew.
    func testAPasswordThatCanBeShown() async throws {
        answer = .success(true)
        texts = ["a": [.drafts]]
        let unsent = L10n.mobile_leave_unsent(what: L10n.mobile_leave_drafts)
        for (kind, body) in [
            (Leave.signOut, L10n.e2e_sign_out_warning_body), (.remove, L10n.e2e_remove_warning_body),
        ] {
            var shows: [String] = []
            let leave = LeaveGuard(
                bound: .seconds(60), pending: { _ in true }, texts: { self.texts[$0] ?? [] }, password: { _ in .shown },
                shown: { _, _ in true }, showPassword: { shows.append($0) },
                leave: { self.left.append(Left(leave: $0, id: $1)) }, log: { _ in })
            leave.showsPassword()
            leave.ask(kind, serverId: "a")
            leave.showsPassword()
            XCTAssertEqual(shows, [], "before it is asked")
            try await reach(.warning, leave)
            XCTAssertEqual(leave.ask?.sentences(server: "x"), [body, L10n.e2e_sign_out_warning_hint, unsent])
            leave.showsPassword()
            XCTAssertNil(leave.ask)
            leave.showsPassword()
            XCTAssertEqual(shows, ["a"])
            leave.ask(kind, serverId: "a")
            try await reach(.warning, leave)
            XCTAssertEqual(leave.ask?.losses, [.password, .drafts], "named anew")
            leave.cancel()
        }
        XCTAssertEqual(left, [])
    }

    /// The keys are loaded for too long: then nobody knows.
    func testItWaitsForTheKeysNoLongerThanForTheCore() async throws {
        var password = LeavePassword.loading
        let leave = LeaveGuard(
            bound: .milliseconds(300), pending: { _ in true }, password: { _ in password }, shown: { _, _ in true },
            leave: { self.left.append(Left(leave: $0, id: $1)) }, log: { [log] in log.write($0) })
        leave.ask(.signOut, serverId: "a")
        try await reach(.warning, leave)
        XCTAssertEqual(leave.ask?.sentences(server: "x"), [L10n.mobile_e2e_sign_out_unsure])
        XCTAssertEqual(leave.ask?.showsPassword, false)
        // What stands there stays.
        password = .shown
        leave.screenChanged()
        XCTAssertEqual(leave.ask?.showsPassword, false)
        leave.cancel()
        XCTAssertEqual(log.lines, [])
        XCTAssertEqual(left, [])
    }

    func testTheWarningInEachLanguage() async throws {
        for language in TextLanguage.allCases {
            let texts = Texts(directory: KitFiles.strings, language: language) { XCTFail("\(language): \($0)") }
            var all: Set<String> = []
            for password in [LeavePassword.shown, .unsure, .loading, .signedOut] {
                for kind in [Leave.signOut, .remove] {
                    let ask = LeaveAsk(
                        id: 1, serverId: "a", leave: kind, step: .warning, losses: [.password], password: password)
                    XCTAssertEqual(ask.showsPassword, password == .shown)
                    for sentence in [ask.title] + ask.sentences(server: "x") {
                        let words = texts.resolve(sentence)
                        XCTAssertFalse(words.isEmpty || words.contains("%{"), "\(language): \(sentence.key)")
                        all.insert(words)
                    }
                }
            }
            XCTAssertEqual(all.count, 7, "\(language): the title, the hint and five bodies")
        }
    }

    func testARemovalTellsOfWhatIsLostOnce() async throws {
        let body = L10n.app_remove_body(server: "x")
        let password = L10n.mobile_e2e_remove_unsure
        var cases: [(Bool, Set<LeaveLoss>, [LocalizedText]?, [LocalizedText])] = [
            (false, [], nil, [body]), (true, [], [password], [body]),
        ]
        for (lost, words) in Self.kinds {
            let unsent = L10n.mobile_leave_unsent(what: words)
            cases += [(false, lost, nil, [body, unsent]), (true, lost, [password, unsent], [body])]
        }
        for (waits, lost, warning, question) in cases {
            answer = .success(waits)
            texts = ["a": lost]
            let leave = make()
            leave.ask(.remove, serverId: "a")
            if let warning {
                try await reach(.warning, leave)
                XCTAssertEqual(leave.ask?.sentences(server: "x"), warning)
                XCTAssertEqual(leave.ask?.title, L10n.e2e_sign_out_warning_title)
                leave.goOn()
            }
            try await reach(.confirm, leave)
            XCTAssertEqual(leave.ask?.sentences(server: "x"), question)
            XCTAssertEqual(leave.ask?.title, L10n.app_remove_title)
            let before = left.count
            leave.confirmed()
            // Told once: the second answer of the core says nothing new.
            try await waitUntil("removed") { left.count == before + 1 }
            XCTAssertNil(leave.ask)
        }
    }

    /// As with a password that is made behind the question. What was told already is not told again.
    func testATextThatFailsBehindTheQuestionWarnsBeforeTheRemoval() async throws {
        for before in [Set<LeaveLoss>(), [.drafts]] {
            left = []
            texts = ["a": before]
            let leave = make()
            leave.ask(.remove, serverId: "a")
            try await reach(.confirm, leave)
            XCTAssertEqual(leave.ask?.losses, before)
            texts = ["a": before.union([.messages])]
            leave.confirmed()
            try await reach(.warning, leave)
            let words = L10n.mobile_leave_messages
            XCTAssertEqual(leave.ask?.sentences(server: "x"), [L10n.mobile_leave_unsent(what: words)])
            XCTAssertEqual(leave.ask?.title, L10n.mobile_leave_unsent_title(what: words))
            leave.goOn()
            try await waitUntil("removed") { !left.isEmpty }
            XCTAssertEqual(left, [Left(leave: .remove, id: "a")])
        }
    }

    /// What there is when a question is answered, and the next question with what it names.
    private struct Round {
        let answer: Result<Bool, any Error>
        let lost: Set<LeaveLoss>
        let step: LeaveAsk.Step
        let named: Set<LeaveLoss>

        init(
            _ answer: Result<Bool, any Error>, _ lost: Set<LeaveLoss>, _ step: LeaveAsk.Step, _ named: Set<LeaveLoss>
        ) { (self.answer, self.lost, self.step, self.named) = (answer, lost, step, named) }
    }

    /// Under each question something else comes. It is named, alone and once, and then the workspace is left.
    func testNothingGoesThatWasNotNamed() async throws {
        let (no, yes) = (Result<Bool, any Error>.success(false), Result<Bool, any Error>.success(true))
        let error = Result<Bool, any Error>.failure(FfiError.Internal(reason: "x"))
        let both: Set<LeaveLoss> = [.drafts, .messages]
        let cases: [(leave: Leave, rounds: [Round], asked: Int)] = [
            (.signOut, [Round(no, [.drafts], .warning, [.drafts]), Round(no, both, .warning, [.messages])], 3),
            (
                .signOut,
                [
                    Round(no, [.drafts], .warning, [.drafts]), Round(yes, [.drafts], .warning, [.password]),
                    Round(yes, both, .warning, [.messages]),
                ], 2
            ),
            (
                .signOut,
                [
                    Round(no, [.drafts], .warning, [.drafts]), Round(error, both, .warning, [.password, .messages]),
                ], 2
            ),
            (
                .remove,
                [
                    Round(yes, [], .warning, [.password]), Round(yes, [], .confirm, []),
                    Round(yes, [.messages], .warning, [.messages]), Round(yes, both, .warning, [.drafts]),
                ], 1
            ),
            (
                .remove,
                [
                    Round(no, [], .confirm, []), Round(no, [.messages], .warning, [.messages]),
                    Round(error, [.messages], .warning, [.password]), Round(error, both, .warning, [.drafts]),
                ], 3
            ),
        ]
        for (number, (kind, rounds, count)) in cases.enumerated() {
            (left, asked) = ([], [])
            let leave = make()
            for (index, round) in rounds.enumerated() {
                (answer, texts) = (round.answer, ["a": round.lost])
                switch leave.ask?.step {
                case nil: leave.ask(kind, serverId: "a")
                case .confirm: leave.confirmed()
                default: leave.goOn()
                }
                try await waitUntil("case \(number), question \(index)") {
                    leave.ask.map { $0.step != .asking } ?? !left.isEmpty
                }
                XCTAssertEqual(leave.ask?.step, round.step, "case \(number), question \(index)")
                XCTAssertEqual(leave.ask?.losses, round.named, "case \(number), question \(index)")
                XCTAssertEqual(left, [], "case \(number), question \(index)")
            }
            leave.goOn()
            try await waitUntil("case \(number): left") { !left.isEmpty }
            XCTAssertNil(leave.ask)
            XCTAssertEqual(left, [Left(leave: kind, id: "a")])
            XCTAssertEqual(asked.count, count, "case \(number)")
        }
    }

    /// Looked up when the core has answered, not when the person asks.
    func testTheTextsAreLookedUpWithTheAnswer() async throws {
        let gate = Gate()
        gates["a"] = gate
        texts = ["a": [.drafts]]
        let leave = make()
        leave.ask(.signOut, serverId: "a")
        try await waitUntil("asked") { asked == ["a"] }
        texts = [:]
        gate.open()
        try await waitUntil("signed out") { !left.isEmpty }
    }

    func testTheCoreHasFiveSecondsToAnswer() async {
        let leave = LeaveGuard(pending: { _ in false }, shown: { _, _ in true }, leave: { _, _ in }, log: { _ in })
        XCTAssertEqual(leave.bound, .seconds(5))
    }

    func testAQuestionAboutASignOutGoesOnceSignedOut() async throws {
        answer = .success(true)
        let leave = make()
        leave.ask(.signOut, serverId: "a")
        try await reach(.warning, leave)
        leave.screenChanged()
        XCTAssertNotNil(leave.ask)
        signedOut = ["a"]
        leave.screenChanged()
        XCTAssertNil(leave.ask)
        leave.goOn()
        XCTAssertEqual(left, [])
        leave.ask(.signOut, serverId: "a")
        XCTAssertNil(leave.ask)
        // It can still be removed.
        leave.ask(.remove, serverId: "a")
        try await reach(.warning, leave)
        leave.screenChanged()
        XCTAssertEqual(leave.ask?.step, .warning)
    }

    func testAnUnsavedPasswordWarnsFirst() async throws {
        answer = .success(true)
        let leave = make()
        leave.ask(.signOut, serverId: "a")
        try await reach(.warning, leave)
        leave.confirmed()
        XCTAssertEqual(left, [])
        leave.goOn()
        XCTAssertNil(leave.ask)
        XCTAssertEqual(left, [Left(leave: .signOut, id: "a")])
        // The removal: the warning, then its question.
        leave.ask(.remove, serverId: "a")
        try await reach(.warning, leave)
        leave.goOn()
        XCTAssertEqual(leave.ask?.step, .confirm)
        XCTAssertEqual(left.count, 1)
        // Warned: at once, without asking again.
        leave.confirmed()
        XCTAssertNil(leave.ask)
        XCTAssertEqual(asked, ["a", "a"])
        XCTAssertEqual(left.last, Left(leave: .remove, id: "a"))
        XCTAssertEqual(log.lines, [])
    }

    func testAnErrorCountsAsAnUnsavedPassword() async throws {
        answer = .failure(FfiError.Internal(reason: "secret words"))
        let leave = make()
        leave.ask(.signOut, serverId: "a")
        try await reach(.warning, leave)
        XCTAssertEqual(left, [])
        XCTAssertEqual(log.lines, ["leaving: not answered: internal"])
    }

    func testNoAnswerInTimeCountsAsAnUnsavedPassword() async throws {
        let gate = Gate()
        gates["a"] = gate
        let leave = make(bound: .milliseconds(20))
        leave.ask(.signOut, serverId: "a")
        try await reach(.warning, leave)
        XCTAssertEqual(log.lines, ["leaving: no answer in time"])
        // The late "none waits" does not sign out behind the warning.
        gate.open()
        try await waitUntil("the late answer") { answered == 1 }
        try await quietWindow(0.1)
        XCTAssertEqual(leave.ask?.step, .warning)
        XCTAssertEqual(left, [])
    }

    func testOneAtATime() async throws {
        let gate = Gate()
        gates["a"] = gate
        let leave = make()
        leave.ask(.signOut, serverId: "a")
        try await waitUntil("asked") { asked == ["a"] }
        leave.ask(.signOut, serverId: "a")
        leave.ask(.remove, serverId: "b")
        XCTAssertEqual(leave.ask, LeaveAsk(id: 1, serverId: "a", leave: .signOut, step: .asking))
        gate.open()
        try await waitUntil("signed out") { !left.isEmpty }
        XCTAssertEqual(asked, ["a"])
        XCTAssertEqual(left, [Left(leave: .signOut, id: "a")])
    }

    func testTheAnswerAfterACancelIsDropped() async throws {
        let (first, second) = (Gate(), Gate())
        gates = ["a": first, "b": second]
        let leave = make()
        // Nothing waits in "a": its answer, if taken, would sign out at once.
        leave.ask(.signOut, serverId: "a")
        try await waitUntil("asked") { asked == ["a"] }
        leave.cancel()
        XCTAssertNil(leave.ask)
        leave.ask(.remove, serverId: "b")
        try await waitUntil("asked again") { asked == ["a", "b"] }
        first.open()
        try await waitUntil("the first answer") { answered == 1 }
        try await quietWindow(0.1)
        XCTAssertEqual(leave.ask, LeaveAsk(id: 2, serverId: "b", leave: .remove, step: .asking))
        XCTAssertEqual(left, [])
        answer = .success(true)
        second.open()
        try await reach(.warning, leave)
        leave.cancel()
        XCTAssertNil(leave.ask)
        XCTAssertEqual(left, [])
    }

    func testAWorkspaceNoLongerOnScreenIsNotLeft() async throws {
        let gate = Gate()
        gates["a"] = gate
        let leave = make()
        leave.ask(.signOut, serverId: "a")
        try await waitUntil("asked") { asked == ["a"] }
        // Without a word of the app: the answer looks itself.
        onScreen = ["b"]
        gate.open()
        try await waitUntil("dropped") { leave.ask == nil }
        XCTAssertEqual(left, [])
        // Nor is it asked about.
        leave.ask(.signOut, serverId: "a")
        XCTAssertNil(leave.ask)
        // A question on screen goes with its workspace.
        leave.ask(.remove, serverId: "b")
        try await reach(.confirm, leave)
        leave.screenChanged()
        XCTAssertNotNil(leave.ask)
        onScreen = ["a"]
        leave.screenChanged()
        XCTAssertNil(leave.ask)
        leave.confirmed()
        XCTAssertEqual(left, [])
    }

    func testNothingAfterClose() async throws {
        let gate = Gate()
        gates["a"] = gate
        let leave = make()
        leave.ask(.signOut, serverId: "a")
        try await waitUntil("asked") { asked == ["a"] }
        leave.close()
        XCTAssertNil(leave.ask)
        gate.open()
        try await waitUntil("the answer") { answered == 1 }
        leave.ask(.signOut, serverId: "b")
        try await quietWindow(0.1)
        XCTAssertNil(leave.ask)
        XCTAssertEqual(asked, ["a"])
        XCTAssertEqual(left, [])
        XCTAssertEqual(log.lines, [])
    }
}
