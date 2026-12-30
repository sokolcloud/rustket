import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class EditUnderACardTests: EditTestCase {
    /// Two things would lie over the room, and only one is shown.
    func testAQuestionAboutAnEditWaitsUnderACard() async throws {
        try await enter()
        try await begin()
        change("")
        saveEdit()
        XCTAssertNotNil(edit.question)
        XCTAssertNotNil(model.over)
        a.people.shows(PeopleRecords.card())
        app.openCard(named: "bob", in: model)
        let people = account.people
        try await waitUntil("a card") { people.card?.person != nil }
        XCTAssertNil(model.over)
        XCTAssertTrue(app.isRoomCovered)
        people.dismiss(people.card?.number ?? 0)
        XCTAssertNotNil(edit.question)
        XCTAssertNotNil(model.over, "it comes again")
    }
}
