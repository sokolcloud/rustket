import RustketCore
import XCTest

@testable import RustketKit

final class TextOwnersTests: XCTestCase {
    func testNothingIsShownBeforeItIsKnownWhoIsThere() {
        var owners = TextOwners(isRead: false)
        XCTAssertFalse(owners.isKnown || owners.isOpen)
        XCTAssertNil(owners.writes)
        XCTAssertNil(owners.read(user: "u1"), "read for nobody")
        XCTAssertEqual(owners.signedIn("u1"), .reads)
        XCTAssertTrue(owners.isKnown)
        XCTAssertFalse(owners.isOpen)
        XCTAssertNil(owners.writes, "nothing is written over a file that was not read")
        XCTAssertEqual(owners.signedIn("u1"), .nothing)
        XCTAssertEqual(owners.read(user: "u1"), true)
        XCTAssertTrue(owners.isOpen)
        XCTAssertEqual(owners.writes, "u1")
        XCTAssertNil(owners.read(user: "u1"), "read twice")
    }

    func testAnotherUserGetsNothing() {
        for (texts, isTheirs) in [("u2", false), (nil, false), ("u1", true)] as [(String?, Bool)] {
            var owners = TextOwners(isRead: false)
            _ = owners.signedIn("u1")
            XCTAssertEqual(owners.read(user: texts), isTheirs)
            XCTAssertEqual(owners.writes, "u1")
        }
        for isRead in [true, false] {
            var owners = TextOwners(isRead: isRead)
            _ = owners.signedIn("u1")
            owners.sessionEnded()
            XCTAssertFalse(owners.isKnown)
            XCTAssertEqual(owners.writes, isRead ? "u1" : nil, "what came late is still the first one's")
            XCTAssertEqual(owners.signedIn("u2"), .deletes)
            XCTAssertEqual(owners.writes, "u2")
        }
    }

    func testTheSameUserIsBack() {
        var owners = TextOwners(isRead: true)
        XCTAssertEqual(owners.signedIn("u1"), .opens)
        owners.sessionEnded()
        XCTAssertEqual(owners.signedIn("u1"), .opens)
        var unread = TextOwners(isRead: false)
        _ = unread.signedIn("u1")
        unread.sessionEnded()
        XCTAssertEqual(unread.signedIn("u1"), .reads)
    }

    func testAfterASignOutNothingIsWrittenUntilSomebodySignsIn() {
        var owners = TextOwners(isRead: false)
        _ = owners.signedIn("u1")
        owners.signedOut()
        XCTAssertEqual(owners.signedIn("u1"), .nothing, "a state of the session that ends")
        owners.sessionEnded()
        XCTAssertNil(owners.writes)
        XCTAssertFalse(owners.isKnown)
        owners.entered()
        XCTAssertNil(owners.writes)
        XCTAssertEqual(owners.signedIn("u1"), .opens, "there is nothing to read")
        XCTAssertEqual(owners.writes, "u1")
        owners.isHeld = true
        XCTAssertNil(owners.writes)
        XCTAssertTrue(owners.isOpen)
    }

    func testWhicheverSaysFirstThatARoomIsEncryptedCounts() {
        let plain = Records.header()
        let unknown = Records.header(send: .encryptionRequired(block: .roomUnknown))
        let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))
        let secret = Records.header(encrypted: true)
        var room = RoomSecrecy()
        XCTAssertEqual(room.level, .plain)
        for (header, level) in [
            (unknown, RoomSecrecy.Level.unsure), (plain, .plain), (asks, .unsure), (secret, .secret),
        ] {
            _ = room.saw(header, isFresh: true)
            XCTAssertEqual(room.level, level)
        }
        // Off again, but the person was not asked yet; their rights hide the question.
        for header in [asks, unknown, Records.header(send: .readOnly)] {
            _ = room.saw(header, isFresh: true)
            XCTAssertEqual(room.level, .secret)
        }
        _ = room.saw(plain, isFresh: true)
        XCTAssertEqual(room.level, .plain)
        // The list knows it before the page.
        room.saw(rowIsEncrypted: true)
        _ = room.saw(plain, isFresh: true)
        XCTAssertEqual(room.level, .secret)
        room.saw(rowIsEncrypted: false)
        XCTAssertEqual(room.level, .plain)
        room.saw(rowIsEncrypted: true)
        room.saw(rowIsEncrypted: false)
        XCTAssertEqual(room.level, .secret, "the list does not tell of the question")
    }

    /// It may be older than what is known: only a fresh one says less.
    func testAHeaderThatIsNotFreshSaysNothingLess() {
        let plain = Records.header()
        let asks = Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false))
        let secret = Records.header(encrypted: true)
        var room = RoomSecrecy()
        XCTAssertFalse(room.saw(plain, isFresh: false))
        for (header, level) in [(asks, RoomSecrecy.Level.unsure), (secret, .secret)] {
            XCTAssertFalse(room.saw(header, isFresh: false), "more counts at once")
            XCTAssertEqual(room.level, level)
            XCTAssertTrue(room.saw(plain, isFresh: false))
            XCTAssertEqual(room.level, level)
        }
        XCTAssertFalse(room.saw(plain, isFresh: true))
        XCTAssertEqual(room.level, .plain)
    }
}
