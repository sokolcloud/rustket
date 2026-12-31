import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// How `PeopleOver` presents over a page that refuses, and what it does when somebody else takes its pages away.
final class PeopleOverTests: PersonPageTestCase {
    /// The system says nothing when it does not present.
    private final class Page: UIViewController {
        var refuses = 0
        var asked = 0

        override func present(_ next: UIViewController, animated: Bool, completion: (() -> Void)? = nil) {
            asked += 1
            guard refuses == 0 else {
                refuses -= 1
                return
            }
            super.present(next, animated: animated, completion: completion)
        }
    }

    private var stop = PersonStop()
    private var presenter: PeopleOver!
    private var page: Page!
    private var backs = 0

    /// In place of the app's own page, whose presenter goes with it.
    private func begin() async throws {
        try await openRoom()
        let app = stage.app
        stage.stopRecording()
        page = Page()
        stage.window.rootViewController = page
        try await waitUntil("the page") { self.page.viewIfLoaded?.window != nil }
        (stop, backs) = (PersonStop(), 0)
        presenter = PeopleOver(app, people, stop)
        presenter.page = page
        presenter.texts = stage.shown.texts
    }

    override func tearDown() async throws {
        presenter?.goes()
        presenter = nil
        page = nil
        try await super.tearDown()
    }

    @discardableResult
    private func ask(back: Bool = true) async throws -> CardModel {
        server.shows(Self.everything())
        stage.app.openCard(ofAuthor: "u-bob", in: try XCTUnwrap(stage.model))
        if back { stop.back = { [unowned self] in backs += 1 } }
        presenter.follow()
        return try XCTUnwrap(people.card)
    }

    private func opened(back: Bool = true) async throws -> CardModel {
        let card = try await ask(back: back)
        try await waitUntil("the card") { self.isThere("card.sheet") && card.person != nil }
        return card
    }

    func testOneThatTheSystemRefusesIsAskedForAgain() async throws {
        try await begin()
        page.refuses = 1
        try await ask()
        XCTAssertEqual(page.asked, 1)
        try await waitUntil("the card") { self.isThere("card.sheet") }
        XCTAssertEqual(page.asked, 2)
    }

    /// Whoever takes the card away may lay something of their own there.
    func testTheEarStaysWhereSomethingStillLiesOver() async throws {
        try await begin()
        _ = try await opened()
        page.dismiss(animated: false)
        page.present(UIViewController(), animated: false)
        try await waitUntil("told") { self.people.over == nil }
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(backs, 0, "the ear was sent under it")
        page.dismiss(animated: false)
    }

    func testTheEarComesBackOnce() async throws {
        try await begin()
        for back in [true, false] {
            let card = try await opened(back: back)
            people.dismiss(card.number)
            try await nothing("closed")
            try await waitUntil("the ear is back") { self.backs == 1 }
        }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(backs, 1, "to where the one before it was opened")
    }

    // The question

    private func question() async throws -> CardModel {
        let card = try await opened()
        card.choose(.block)
        XCTAssertNotNil(card.question)
        presenter.follow()
        try await waitUntil("asked") { self.alert.map { !$0.isBeingPresented } ?? false }
        return card
    }

    /// A button of an alert answers only a moment after that has left.
    func testAnAlertThatHasLeftCountsAsNoOnlyAfterAWhile() async throws {
        try await begin()
        let card = try await question()
        alert?.dismiss(animated: false)
        try await waitUntil("it has left") { self.alert == nil }
        let start = ContinuousClock.now
        try await waitUntil("no") { card.question == nil }
        XCTAssertGreaterThan(start.duration(to: .now), .milliseconds(200), "its yes would find no question")
        XCTAssertTrue(server.deeds.isEmpty && isThere("card.sheet"))
    }

    func testAQuestionThatIsNotWantedLeaves() async throws {
        try await begin()
        let card = try await question()
        card.answer(try XCTUnwrap(card.question).number, yes: false)
        try await waitUntil("it leaves") { self.alert == nil }
        XCTAssertTrue(isThere("card.sheet") && people.card === card)
        // And the next one comes.
        card.choose(.remove)
        try await waitUntil("asked again") { self.alert != nil }
    }
}
