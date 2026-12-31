import Foundation
import RustketCore

/// Why there is no picture.
enum PictureFailure: Error, Equatable {
    /// The network or the server: may pass.
    case passing
    /// What came cannot be shown.
    case lasting
    /// Nobody is signed in, or the account may not ask: not again by itself.
    case final
}

enum PictureRules {
    static func failure(_ error: any Error) -> PictureFailure {
        switch error as? FfiError {
        // A certificate that is not the server's may be the login page of a hotel's network.
        case .Network?, .Certificate?, .Tls?, .Timeout?, .Server?, .RateLimited?, .NotConnected?:
            return .passing
        case .NotSignedIn?, .AccountStopped?, .CleartextNotAllowed?: return .final
        default: return .lasting
        }
    }

    /// Before the next try after so many in a row; nil: none by itself.
    static func pause(_ failure: PictureFailure, attempts: Int) -> Duration? {
        switch failure {
        case .passing: return min(.seconds(15 << min(max(attempts - 1, 0), 6)), .seconds(600))
        case .lasting: return .seconds(3600)
        case .final: return nil
        }
    }

    /// Whether a decoder may see it: never an SVG, whatever type the server gives it, and nothing that says it
    /// is no image. In gzip or UTF-16 an SVG would not show as one here.
    static func mayDecode(_ asset: Asset) -> Bool { mayDecode(type: asset.contentType, asset.bytes) }

    /// `start`: of the file, or all of it.
    static func mayDecode(type: String?, _ start: Data) -> Bool {
        if let type, !type.hasPrefix("image/") || type == "image/svg+xml" { return false }
        let hidden: [[UInt8]] = [[0x1F, 0x8B], [0xFF, 0xFE], [0xFE, 0xFF]]
        if hidden.contains(where: start.starts(with:)) { return false }
        let bom: [UInt8] = [0xEF, 0xBB, 0xBF]
        let text = start.starts(with: bom) ? start.dropFirst(bom.count) : start
        let white: Set<UInt8> = [0x09, 0x0A, 0x0D, 0x20]
        // No image of pixels begins so.
        return text.first { !white.contains($0) } != UInt8(ascii: "<")
    }
}

/// The user or the room whose picture has changed. A room's discussions show it too.
struct ChangedAvatar: Unprinted {
    let username, userId: String?
    let rooms: Set<String>

    /// Whether the address is of this picture: `/avatar/<username>`, `/avatar/uid/<id>`, `/avatar/room/<rid>`.
    func has(_ address: String) -> Bool {
        let path = address.prefix { $0 != "?" && $0 != "#" }
        let parts = path.split(separator: "/").suffix(3).map { $0.removingPercentEncoding ?? String($0) }
        guard let last = parts.last else { return false }
        switch parts.dropLast() {
        case ["avatar", "room"]: return rooms.contains(last)
        case ["avatar", "uid"]: return last == userId
        case let before: return before.last == "avatar" && last == username
        }
    }
}
