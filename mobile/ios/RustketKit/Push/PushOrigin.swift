import Foundation

/// What a notification itself says of whose it is, for one in which the core reads nothing. Untrusted.
struct PushOrigin: Sendable, Unprinted {
    /// It has an `ejson`: a server wrote it for somebody. Without one it is the administrator's test.
    let isOfRoom: Bool
    /// Nil: it names nobody.
    let user: String?

    /// `userInfo`: as JSON.
    init(_ userInfo: String) {
        let info = (try? JSONSerialization.jsonObject(with: Data(userInfo.utf8))) as? [String: Any]
        isOfRoom = info?["ejson"] != nil
        user = (info?["userId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
    }

    /// A notification for this user from the server at `url`, as the core reads one. It answers so whether it still has
    /// the user of an account that waits for a new sign-in: nothing else in the facade tells that one from an account
    /// that was signed out, not even `AccountInfo.username`.
    static func asking(for user: String, at url: String) -> String? {
        json(["host": url, "notificationType": "message-id-only", "messageId": "-"])
            .flatMap { json(["ejson": $0, "userId": user]) }
    }

    private static func json(_ values: [String: String]) -> String? {
        (try? JSONSerialization.data(withJSONObject: values)).flatMap { String(bytes: $0, encoding: .utf8) }
    }
}
