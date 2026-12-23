import Foundation
import RustketCore

/// The avatar without a picture: a letter on a ground of its own. Colours are 0xRRGGBB.
public enum AvatarRules {
    /// The first letter or digit in upper case; nil: the symbol of the room's kind stands there.
    public static func letter(_ name: String) -> String? {
        // Without the marks that are piled on it: they would draw out of the picture. An upper case can be
        // longer than one letter ("ß").
        name.first { $0.isLetter || $0.isWholeNumber }
            .flatMap { String($0).precomposedStringWithCanonicalMapping.unicodeScalars.first }?
            .properties.uppercaseMapping.first.map(String.init)
    }

    /// The same in every run, which a hash value is not. White can be read on each of them.
    public static func ground(_ name: String) -> UInt32 {
        let sum = name.unicodeScalars.reduce(UInt64(0)) { $0 + UInt64($1.value) }
        return grounds[Int(sum % UInt64(grounds.count))]
    }

    static let grounds: [UInt32] = [0x10529E, 0x7F1B9F, 0x6C727A]

    public static func dot(_ status: PresenceStatus) -> UInt32 {
        switch status {
        case .online: return 0x2DE0A5
        case .away: return 0xFFD21F
        case .busy: return 0xF5455C
        case .offline: return 0xCBCED1
        }
    }
}
