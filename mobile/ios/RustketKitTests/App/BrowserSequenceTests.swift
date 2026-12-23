import RustketCore
import XCTest

@testable import RustketKit

/// Whatever comes in whatever order around the sign-ins in the browser of two workspaces: in the end
/// nothing is locked, nothing waits, and there was never a second window.
@MainActor
final class BrowserSequenceTests: XCTestCase {
    /// SplitMix64: the same numbers for a seed everywhere.
    private struct Dice: RandomNumberGenerator {
        var state: UInt64

        mutating func next() -> UInt64 {
            state &+= 0x9E37_79B9_7F4A_7C15
            var z = state
            z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
            z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
            return z ^ (z >> 31)
        }
    }

    private enum Event: CaseIterable {
        case tap, openAgain, linkBack, closed, failed, gone, answer, begun, outsideLink
        case pending, over, question, signedIn, progress, confirm, cancel, cancelled, person, leave, stay
        case removed, inactive, active
    }

    /// The window of the sequence: it counts how many are open at once.
    private final class Window: BrowserWindow {
        private var ended: (@MainActor (WindowEnd) -> Void)?
        private var gone: (@MainActor () -> Void)?
        private(set) var tooMany = false
        var refuses = false

        func open(
            _ address: String, scheme: String, ended: @escaping @MainActor (WindowEnd) -> Void,
            gone: @escaping @MainActor () -> Void
        ) -> Bool {
            if refuses { return false }
            if self.gone != nil { tooMany = true }
            (self.ended, self.gone) = (ended, gone)
            return true
        }

        func close() { ended = nil }

        func end(_ end: WindowEnd) {
            let ended = ended
            self.ended = nil
            ended?(end)
        }

        func leave() {
            let gone = gone
            (ended, self.gone) = (nil, nil)
            gone?()
        }
    }

    /// Calls that wait until the sequence lets them go on, the oldest first.
    private final class Held: @unchecked Sendable {
        private let lock = NSLock()
        private var gates: [Gate] = []
        private var open = false

        func pass() async {
            let gate = Gate()
            let waits = lock.withLock {
                if !open { gates.append(gate) }
                return !open
            }
            if waits { await gate.pass() }
        }

        func next() { lock.withLock { gates.isEmpty ? nil : gates.removeFirst() }?.open() }

        func all() {
            let gates = lock.withLock {
                open = true
                defer { self.gates = [] }
                return self.gates
            }
            for gate in gates { gate.open() }
        }
    }

    private let link = "rocketchat://auth?token=inventedToken0123"

    /// Lets the tasks of the app and the calls of the fakes go on.
    private func breathe(_ turns: Int) async {
        for _ in 0..<turns { await Task.yield() }
    }

    /// What is wrong at the end of the sequence; nil: nothing.
    private func run(_ seed: UInt64) async throws -> String? {
        var dice = Dice(state: seed)
        let accounts = [FakeAccount("a"), FakeAccount("b")]
        let core = FakeCore(accounts)
        let window = Window()
        let (links, begins) = (Held(), Held())
        let app = AppModel(core: core, window: window, log: { _ in })
        app.launch()
        app.scene(.active)
        for _ in 0..<1000 where app.lifecycle.state != .started { await Task.yield() }
        try await waitUntil("started") { app.lifecycle.state == .started }

        let completions: [BrowserCompletion] = [.deepLink, .polling, .deepLinkOrPolling]
        for account in accounts {
            let completion = completions.randomElement(using: &dice)!
            let fails = Int.random(in: 0..<6, using: &dice) == 0
            let early = Bool.random(using: &dice)
            account.holdsCancel = Bool.random(using: &dice)
            account.onBegin { _ in
                // One that fails was never pending.
                if early, !fails { account.show(Records.login(browser: completion)) }
                await begins.pass()
                if fails { throw FfiError.Timeout }
                account.show(Records.login(browser: completion))
                return Records.request(Records.page, completion)
            }
        }
        let outcomes: [Result<LinkOutcome, FfiError>] = [
            .success(.ignored), .success(.openRoom(serverId: "b", rid: "R", path: nil, messageId: nil)),
            .success(.offerAddServer(url: "https://x.example.com")), .success(.loginCancelled(serverId: "a")),
            .success(.login(serverId: "b", outcome: .signedIn)), .failure(.Timeout),
            .failure(.Unauthorized(rejection: .invalidCredentials)),
        ]
        let outcome = outcomes.randomElement(using: &dice)!
        core.onLink { _ in
            await links.pass()
            return try outcome.get()
        }

        for _ in 0..<Int.random(in: 4...14, using: &dice) {
            let account = accounts.randomElement(using: &dice)!
            let model = app.accounts.first { $0.id == account.id }
            switch Event.allCases.randomElement(using: &dice)! {
            case .tap:
                // As the button: not under the window, and only on its own screen.
                guard !app.browser.isUp, let shown = app.selectedAccount else { break }
                Task { await shown.login.begin(Records.service("one", offersContinue: true)) }
            case .openAgain: if !app.browser.isUp { app.selectedAccount?.login.openAgain() }
            case .linkBack: window.end(.returned(link))
            case .closed: window.end(.closed)
            case .failed: window.end(.failed)
            case .gone: window.leave()
            case .answer: links.next()
            case .begun: begins.next()
            case .outsideLink: app.handleLink(link)
            // The core shows and asks this only while a sign-in is pending there.
            case .pending where account.state().login?.browser != nil:
                account.show(Records.login(busy: true, browser: .polling))
            case .over: account.show(Records.login())
            case .question where account.state().login?.browser != nil:
                let asks = Records.confirmation(UInt64.random(in: 1...3, using: &dice), server: account.id)
                account.show(Records.login(browser: .deepLink, confirmation: asks))
            case .signedIn: account.move(to: .signedIn)
            case .progress: try account.notify(.loginProgress(outcome: .signedIn))
            case .confirm:
                guard let id = model?.state.login?.confirmation?.id else { break }
                let accept = Bool.random(using: &dice)
                Task { await model?.login.confirm(id, accept: accept) }
            case .cancel: model?.login.cancel()
            case .cancelled: account.deliverCancel()
            case .person: if !app.browser.isUp { app.select(account.id) }
            case .leave: app.leave.ask(.remove, serverId: account.id)
            case .stay: app.leave.cancel()
            case .removed:
                app.leave.ask(.remove, serverId: account.id)
                await breathe(4)
                app.leave.confirmed()
            case .pending, .question: break
            case .inactive: app.scene(.inactive)
            case .active: app.scene(.active)
            }
            // The state comes at once or with a later one.
            if Bool.random(using: &dice) { try account.publish() }
            await breathe(Int.random(in: 0...4, using: &dice))
        }

        // It runs out: every answer comes, every window goes, and nothing is asked any more.
        links.all()
        begins.all()
        app.scene(.active)
        let quiet = {
            !app.isInBrowser && app.waiting == nil && app.removing.isEmpty
                && app.accounts.allSatisfy {
                    $0.login.inFlight == 0 && !$0.login.isLocked && !$0.login.hidesBrowser && !$0.login.isAsked
                }
        }
        for _ in 0..<60 {
            window.end(.closed)
            window.leave()
            app.leave.cancel()
            // Refused, not cancelled: a cancel would set right what an order left behind.
            for account in app.accounts {
                guard let id = account.state.login?.confirmation?.id else { continue }
                await account.login.confirm(id, accept: false)
            }
            for account in accounts {
                account.deliverCancel()
                try account.publish()
            }
            await breathe(6)
            if quiet() { break }
            // Rarely: another thread is slow.
            try await Task.sleep(for: .milliseconds(1))
        }
        var wrong: [String] = []
        if window.tooMany { wrong.append("two windows") }
        if app.browser.isBusy { wrong.append("the window's driver is busy") }
        if app.isInBrowser { wrong.append("still in the browser") }
        if app.waiting != nil { wrong.append("a workspace waits") }
        for account in app.accounts {
            let login = account.login
            if login.choice != nil { wrong.append("\(account.id): a button is busy") }
            if login.returning { wrong.append("\(account.id): a link is looked at") }
            if login.hidesBrowser { wrong.append("\(account.id): the panel is hidden") }
            if login.isLocked { wrong.append("\(account.id): locked") }
        }
        let closed = FakeLife.Outcome { await app.close() }
        for _ in 0..<1000 where closed.value == nil { await Task.yield() }
        try await waitUntil("closed") { closed.value != nil }
        return wrong.isEmpty ? nil : wrong.joined(separator: ", ")
    }

    func testEveryOrderEndsWithNothingLocked() async throws {
        var failures = 0
        for seed in UInt64(1)...2000 {
            guard let wrong = try await run(seed) else { continue }
            XCTFail("seed \(seed): \(wrong)")
            failures += 1
            if failures == 5 { break }
        }
    }
}
