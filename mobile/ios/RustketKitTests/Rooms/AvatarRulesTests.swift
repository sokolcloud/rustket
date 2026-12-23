import RustketCore
import XCTest

@testable import RustketKit

final class AvatarRulesTests: XCTestCase {
    func testTheLetterIsTheFirstLetterOrDigitInUpperCase() {
        let letters: [(String, String?)] = [
            ("engineering", "E"), ("Дизайн", "Д"), ("  #release", "R"), ("🎉 party", "P"), ("(2026)", "2"),
            ("ßeta", "S"), ("über", "Ü"), ("设计", "设"), ("🎉🚀", nil), ("", nil), ("— …", nil),
            // A mark that belongs to the letter stays, a pile of them does not.
            ("Z\u{0301}\u{0302}\u{0303}\u{0304}algo", "Ź"), ("e\u{0301}te\u{0301}", "É"),
            ("한국".decomposedStringWithCanonicalMapping, "한"),
        ]
        for (name, letter) in letters { XCTAssertEqual(AvatarRules.letter(name), letter, name) }
        XCTAssertNotNil(AvatarRules.letter("ห้องออกแบบ"))
    }

    /// A value of each tone, pinned: a hash would give another one in each run.
    func testTheGroundIsTheSameInEveryRun() {
        XCTAssertEqual(AvatarRules.ground(""), 0x10529E)
        XCTAssertEqual(AvatarRules.ground("a"), 0x7F1B9F)
        XCTAssertEqual(AvatarRules.ground("b"), 0x6C727A)
        XCTAssertEqual(AvatarRules.ground("ab"), 0x10529E)
        // By scalars, not by bytes: U+0434 is 1076.
        XCTAssertEqual(AvatarRules.ground("д"), 0x6C727A)
    }

    func testWhiteCanBeReadOnEveryGround() {
        XCTAssertEqual(AvatarRules.grounds, [0x10529E, 0x7F1B9F, 0x6C727A])
        for ground in AvatarRules.grounds { XCTAssertGreaterThanOrEqual(Contrast.of(0xFFFFFF, ground), 4.8) }
    }

    func testTheDotsHaveAndroidsColours() {
        let dots: [PresenceStatus: UInt32] = [
            .online: 0x2DE0A5, .away: 0xFFD21F, .busy: 0xF5455C, .offline: 0xCBCED1,
        ]
        for (status, color) in dots { XCTAssertEqual(AvatarRules.dot(status), color) }
    }
}
