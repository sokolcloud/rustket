import XCTest

/// The Mac's side of the notifications: a loop of `walks.sh` does what a file in a folder of the run asks for, and
/// answers with another. No failure holds anything of a notification.
@MainActor
final class Pushes {
    /// The answer to the app's registration, in place of Apple's.
    enum Answer { case token, failure }

    /// Invented.
    static let token = "5e1f0c9a7b3d2468" + "13579bdf02468ace" + "fedcba9876543210" + "0a1b2c3d4e5f6071"

    let answer: Answer
    private let folder: URL
    /// Where the app writes what became of each notification.
    private let log: URL

    init(_ answer: Answer) throws {
        guard let path = ProcessInfo.processInfo.environment["RUSTKET_PUSHES"], !path.isEmpty else {
            throw Walk.Missing(what: "RUSTKET_PUSHES is not set")
        }
        self.answer = answer
        folder = URL(fileURLWithPath: path, isDirectory: true)
        log = FileManager.default.temporaryDirectory.appendingPathComponent("pushes-\(UUID().uuidString)")
    }

    var environment: [String: String] {
        var environment = ["RUSTKET_UI_PUSH_LOG": log.path]
        switch answer {
        case .token: environment["RUSTKET_UI_PUSH_TOKEN"] = Self.token
        case .failure: environment["RUSTKET_UI_PUSH_FAIL"] = "1"
        }
        return environment
    }

    /// The app's record: "arrived shown", "arrived silent", "tapped", "removed <n>", "badge <n>".
    var lines: [String] {
        ((try? String(contentsOf: log, encoding: .utf8)) ?? "").split(separator: "\n").map(String.init)
    }

    func count(_ line: String) -> Int { lines.count { $0 == line } }

    /// The number that the app has put on its icon last.
    var badge: Int? {
        lines.last { $0.hasPrefix("badge ") }.flatMap { Int($0.dropFirst(6)) }
    }

    private enum Asked: String {
        case push = "apns"
        case again
        case environment = "env"
    }

    /// Hands the phone a notification; `badge`: the number it brings for the icon.
    func send(_ push: Data, badge: Int? = nil) async throws {
        var push = push
        if let badge {
            guard var whole = try JSONSerialization.jsonObject(with: push) as? [String: Any],
                var system = whole["aps"] as? [String: Any]
            else { throw Walk.Stuck(what: "the mock's notification has no part for the system") }
            system["badge"] = badge
            whole["aps"] = system
            push = try JSONSerialization.data(withJSONObject: whole)
        }
        try await ask(.push, push)
    }

    /// The app as it was never there: without a permission, a notification or a number.
    func installAgain() async throws { try await ask(.again, Data()) }

    /// What an app gets that the system starts: by a tap on a notification.
    func keep(_ environment: [String: String]) async throws {
        let lines = environment.map { "\($0.key)=\($0.value)\n" }.sorted().joined()
        try await ask(.environment, Data(lines.utf8))
    }

    private func ask(_ asked: Asked, _ data: Data) async throws {
        let name = folder.appendingPathComponent(UUID().uuidString)
        let part = name.appendingPathExtension("part-\(asked.rawValue)")
        try data.write(to: part)
        try FileManager.default.moveItem(at: part, to: name.appendingPathExtension(asked.rawValue))
        let end = Date().addingTimeInterval(120)
        while Date() < end {
            if let code = try? String(contentsOf: name.appendingPathExtension("done"), encoding: .utf8) {
                guard code == "0\n" else { throw Walk.Stuck(what: "the Mac's \"\(asked.rawValue)\" failed: \(code)") }
                return
            }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        throw Walk.Stuck(what: "the Mac does not answer to \"\(asked.rawValue)\"")
    }
}
