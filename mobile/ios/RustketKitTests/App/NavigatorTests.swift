import RustketCore
import XCTest

@testable import RustketKit

/// Every start state and account phase to its screen; the way back.
final class NavigatorTests: XCTestCase {
    private let two = ["a", "b"]
    private let error = ErrorInfo(kind: .internal, reason: "x")
    private let sentence = LocalizedText(key: "app.error", args: [])

    private func decide(
        _ phase: AccountPhase?, _ nav: Navigator = Navigator(selected: "a"), accounts: [String] = ["a", "b"],
        start: StartState = .started, terms: Bool = false, removing: Set<String> = []
    ) -> Screen {
        ScreenRules.decide(start: start, nav: nav, accounts: accounts, phase: phase, terms: terms, removing: removing)
    }

    func testEveryPhaseHasItsScreen() {
        XCTAssertEqual(decide(.restoring), .restoring(id: "a"))
        XCTAssertEqual(decide(nil), .restoring(id: "a"))
        XCTAssertEqual(decide(.waitingForSecrets), .waitingForSecrets(id: "a"))
        XCTAssertEqual(decide(.signedOut(reason: nil)), .login(id: "a"))
        XCTAssertEqual(decide(.signedOut(reason: .sessionExpired)), .login(id: "a"))
        XCTAssertEqual(decide(.signedIn), .home(id: "a"))
        XCTAssertEqual(decide(.suspended), .home(id: "a"))
        XCTAssertEqual(decide(.failed(error: error)), .failed(id: "a", error: error))
    }

    func testTheStartComesFirst() {
        for terms in [false, true] {
            for nav in [Navigator(selected: "a"), Navigator(selected: "a", addServer: true)] {
                XCTAssertEqual(decide(.signedIn, nav, start: .starting, terms: terms), .starting)
                XCTAssertEqual(
                    decide(.signedIn, nav, start: .failed(sentence), terms: terms), .startFailed(sentence))
            }
        }
    }

    func testNoServerMeansAddServerWithoutAWayBack() {
        for nav in [Navigator(), Navigator(addServer: true)] {
            let screen = decide(nil, nav, accounts: [])
            XCTAssertEqual(screen, .addServer(cancellable: false))
            XCTAssertNil(ScreenRules.back(nav, from: screen))
        }
    }

    func testAddServerOverAnAccountCanBeLeft() {
        let nav = Navigator(selected: "b", addServer: true)
        let screen = decide(.signedIn, nav)
        XCTAssertEqual(screen, .addServer(cancellable: true))
        XCTAssertEqual(ScreenRules.back(nav, from: screen), Navigator(selected: "b"))
    }

    func testTheSelectionFallsBackToTheFirstServer() {
        XCTAssertEqual(ScreenRules.selected(Navigator(), accounts: two), "a")
        XCTAssertEqual(ScreenRules.selected(Navigator(selected: "b"), accounts: two), "b")
        XCTAssertEqual(ScreenRules.selected(Navigator(selected: "gone"), accounts: two), "a")
        XCTAssertNil(ScreenRules.selected(Navigator(selected: "gone"), accounts: []))
        XCTAssertEqual(decide(.signedIn, Navigator(selected: "b")), .home(id: "b"))
    }

    func testBackLeavesTheAppFromEveryOtherScreen() {
        let nav = Navigator(selected: "a")
        let screens: [Screen] = [
            .starting, .startFailed(sentence), .terms, .removing(id: "a"), .restoring(id: "a"),
            .waitingForSecrets(id: "a"),
            .login(id: "a"), .home(id: "a"), .failed(id: "a", error: error),
        ]
        for screen in screens {
            XCTAssertNil(ScreenRules.back(nav, from: screen), "\(screen)")
        }
    }

    func testARemovalHasItsScreenWhateverThePhase() {
        let phases: [AccountPhase?] = [
            nil, .restoring, .waitingForSecrets, .signedOut(reason: nil), .signedIn, .suspended, .failed(error: error),
        ]
        for phase in phases {
            XCTAssertEqual(decide(phase, removing: ["a"]), .removing(id: "a"))
        }
        // Another workspace, or something over it.
        XCTAssertEqual(decide(.signedIn, removing: ["b"]), .home(id: "a"))
        XCTAssertEqual(
            decide(.signedIn, Navigator(selected: "a", addServer: true), removing: ["a"]),
            .addServer(cancellable: true))
        XCTAssertEqual(decide(.signedIn, terms: true, removing: ["a"]), .terms)
        XCTAssertEqual(decide(.signedIn, start: .starting, removing: ["a"]), .starting)
        XCTAssertEqual(decide(nil, accounts: [], removing: ["a"]), .addServer(cancellable: false))
    }

    func testPendingTermsComeBeforeEverythingElse() {
        XCTAssertEqual(decide(nil, Navigator(), accounts: [], terms: true), .terms)
        XCTAssertEqual(decide(nil, Navigator(addServer: true), accounts: [], terms: true), .terms)
        let phases: [AccountPhase?] = [
            nil, .restoring, .waitingForSecrets, .signedOut(reason: nil), .signedOut(reason: .sessionExpired),
            .signedIn, .suspended, .failed(error: error),
        ]
        for phase in phases {
            XCTAssertEqual(decide(phase, terms: true), .terms)
            XCTAssertEqual(decide(phase, Navigator(selected: "a", addServer: true), terms: true), .terms)
        }
    }
}
