import Foundation
import XCTest

#if canImport(FoundationNetworking)
    import FoundationNetworking
#endif

/// A user of a server by REST, with a token of its own: another device.
@MainActor
final class RestUser {
    struct Subscription: Decodable {
        let alert: Bool
        let unread: Int
    }

    struct Refused: Error { let status: Int }

    private struct Login: Decodable {
        struct Data: Decodable { let userId, authToken: String }
        let data: Data
    }

    private struct Made: Decodable {
        struct Group: Decodable { let _id: String }
        let group: Group
    }

    private struct Sent: Decodable {
        struct Message: Decodable { let _id: String }
        let message: Message
    }

    private struct Held: Decodable { let subscription: Subscription }

    private struct Nothing: Decodable {}

    private let server: String
    private var token: (user: String, value: String)?

    init(_ server: String, _ user: String, _ password: String) async throws {
        self.server = server
        let login: Login = try await ask("login", ["user": user, "password": password])
        token = (login.data.userId, login.data.authToken)
    }

    /// This token alone.
    func logout() async throws { let _: Nothing = try await ask("logout", [:]) }

    func makeRoom(_ name: String, with member: String) async throws -> String {
        let made: Made = try await ask("groups.create", ["name": name, "members": [member]])
        return made.group._id
    }

    func delete(_ rid: String) async throws { let _: Nothing = try await ask("groups.delete", ["roomId": rid]) }

    /// `parts`: of the text, as the server's parser makes them; the mock has none.
    func send(_ text: String, in rid: String, parts: [[String: Any]]? = nil) async throws -> String {
        var message: [String: Any] = ["rid": rid, "msg": text]
        if let parts { message["md"] = parts }
        let sent: Sent = try await ask("chat.sendMessage", ["message": message])
        return sent.message._id
    }

    func read(_ rid: String) async throws { let _: Nothing = try await ask("subscriptions.read", ["rid": rid]) }

    /// From this message on.
    func markUnread(from message: String) async throws {
        let _: Nothing = try await ask("subscriptions.unread", ["firstUnreadMessage": ["_id": message]])
    }

    func subscription(_ rid: String) async throws -> Subscription {
        let held: Held = try await ask("subscriptions.getOne?roomId=\(rid)", nil)
        return held.subscription
    }

    func waits(_ what: String, _ rid: String, _ holds: (Subscription) -> Bool) async throws {
        let end = Date().addingTimeInterval(30)
        while true {
            if holds(try await subscription(rid)) { return }
            guard Date() < end else { throw TimedOut(what: what) }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
    }

    /// Without values it is a GET. A failure carries the status alone.
    private func ask<T: Decodable>(_ call: String, _ values: [String: Any]?) async throws -> T {
        var request = URLRequest(url: try XCTUnwrap(URL(string: "\(server)/api/v1/\(call)")))
        if let values {
            request.httpMethod = "POST"
            request.httpBody = try JSONSerialization.data(withJSONObject: values)
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        if let token {
            request.setValue(token.user, forHTTPHeaderField: "X-User-Id")
            request.setValue(token.value, forHTTPHeaderField: "X-Auth-Token")
        }
        let body: Data = try await withCheckedThrowingContinuation { continuation in
            URLSession.shared.dataTask(with: request) { data, response, error in
                let status = (response as? HTTPURLResponse)?.statusCode ?? 0
                if let data, error == nil, status == 200 {
                    continuation.resume(returning: data)
                } else {
                    continuation.resume(throwing: Refused(status: status))
                }
            }.resume()
        }
        return try JSONDecoder().decode(T.self, from: body)
    }
}
