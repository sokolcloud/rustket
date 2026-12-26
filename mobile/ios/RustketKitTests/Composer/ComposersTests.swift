import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class ComposersTests: XCTestCase {
    /// Android's `theTextTypedIsKeptPerRoomAndDroppedAtSignOut`.
    func testTheTextTypedIsKeptPerRoomAndDroppedAtSignOut() async throws {
        let composers = Composers(log: { _ in })
        let (one, other) = (composers.of("r1"), composers.of("r2"))
        let out = FakeOut()
        one.open(out)
        one.typed("draft one", base: 0)
        XCTAssertTrue(other.text == "")
        // The room is left and opened again, with another field.
        one.leave(out)
        XCTAssertTrue(composers.of("r1") === one)
        XCTAssertTrue(FakeField(composers.of("r1")).shown == "draft one")
        composers.signedOut()
        XCTAssertTrue(one.text == "")
        XCTAssertFalse(composers.of("r1") === one)
        XCTAssertTrue(composers.of("r1").text == "")
    }

    /// What the field still tells, or another one, brings nothing back.
    func testADroppedComposerTakesNothingMore() async throws {
        // The word ends with the page, or by the keyboard.
        for ends in ["a field that ends", "a word that is chosen", "a new field"] {
            let composers = Composers(log: { _ in })
            let model = composers.of("r1")
            let out = FakeOut()
            model.open(out)
            let link = FieldLink(model) { _, _ in }
            link.typed("one ", base: model.version, withWord: "one word")
            composers.signedOut()
            XCTAssertTrue(model.text.isEmpty)
            switch ends {
            case "a field that ends":
                link.typed("", base: model.version, withWord: "word")
                link.ends()
            case "a word that is chosen": link.typed("word", base: model.version)
            default:
                let field = FakeField(model)
                field.compose("wo")
                field.choose("word")
            }
            XCTAssertTrue(model.text.isEmpty, "\(ends): the word is back")
            // Its room opens only now, as at a sign-out right after the tap on it.
            model.open(out)
            model.send("word", base: model.version)
            XCTAssertTrue(model.text.isEmpty, "\(ends): what was not sent is back")
            XCTAssertFalse(model.canSend)
            XCTAssertEqual(model.state, .ready)
            try await quietWindow(0.05)
            XCTAssertEqual(out.room.texts.count, 0, ends)
            XCTAssertFalse(composers.of("r1") === model)
        }
    }
}
