import Foundation
import XCTest

@testable import RustketKit

/// The server marks a room as read by `setVisible`, `renewViewing` and `messageShown`: only the reporter calls them,
/// and only the model of the reading asks for a mark by hand.
final class OneReporterTests: XCTestCase {
    /// The places outside of comments that call `name`, by file.
    static func callers(of name: String, in sources: [(file: String, text: String)]) throws -> [String] {
        let word = try Regex("\\b\(name)\\b").wordBoundaryKind(.simple)
        return sources.flatMap { source in
            source.text.split(separator: "\n").compactMap { line -> String? in
                let code = line.firstRange(of: "//").map { line[..<$0.lowerBound] } ?? line
                // Not its declaration; also as a value, without a bracket.
                let isCall = code.replacing("func \(name)", with: "").contains(word)
                return isCall ? source.file : nil
            }
        }
    }

    private static let ios = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    private func sources() throws -> [(file: String, text: String)] {
        let ios = Self.ios
        return try ["Rustket", "RustketKit"].flatMap { folder in
            let root = ios.appendingPathComponent(folder)
            let files: [String]
            do {
                files = try FileManager.default.subpathsOfDirectory(atPath: root.path)
            } catch {
                #if SWIFT_PACKAGE
                    throw error
                #else
                    throw XCTSkip("the sources of the app cannot be read here")
                #endif
            }
            // The facade's own wrapper passes the calls on.
            return try files.filter { $0.hasSuffix(".swift") && $0 != "Core/Facade.swift" }.sorted().map {
                (
                    file: "\(folder)/\($0)",
                    text: try String(contentsOf: root.appendingPathComponent($0), encoding: .utf8)
                )
            }
        }
    }

    func testOneCallerEach() throws {
        let sources = try sources()
        XCTAssertGreaterThan(sources.count, 50)
        let reporter = "RustketKit/Timeline/ShownReporter.swift"
        XCTAssertEqual(try Set(Self.callers(of: "messageShown", in: sources)), [reporter])
        XCTAssertEqual(try Self.callers(of: "messageShown", in: sources).count, 1)
        XCTAssertEqual(try Set(Self.callers(of: "setVisible", in: sources)), [reporter])
        XCTAssertEqual(try Set(Self.callers(of: "renewViewing", in: sources)), [reporter])
        // By hand, and never the threads.
        let marks = sources.filter { $0.text.contains("markRead(includeThreads:") }.map(\.file)
        XCTAssertEqual(marks, ["RustketKit/Core/Calls.swift", "RustketKit/Timeline/ReadingModel.swift"])
        XCTAssertFalse(sources.contains { $0.text.contains("includeThreads: true") })
        // Its own way round the wrapper.
        let opens = sources.filter { $0.text.contains(".openRoom(chat, by:") }.map(\.file)
        XCTAssertEqual(opens, ["RustketKit/Timeline/RoomModel.swift"])
    }

    /// The core begins a direct message with a person whom it is asked to open: only "Message" on a card names one to it,
    /// by a call that no link has.
    func testNoLinkOpensAPerson() throws {
        let sources = try sources()
        let opens = try Self.callers(of: "openTarget", in: sources)
        XCTAssertEqual(opens, ["RustketKit/Accounts/AccountModel.swift"])
        let person = try Regex("\\.users?\\(\\s*username")
        XCTAssertFalse(sources.contains { $0.text.contains(person) })
        XCTAssertTrue(".users(usernames: [name])".contains(person))
        // The wrapper takes a room alone.
        let facade = try String(
            contentsOf: Self.ios.appendingPathComponent("RustketKit/Core/Facade.swift"), encoding: .utf8)
        XCTAssertTrue(facade.contains("func openTarget(_ room: AskedRoom,"))
        XCTAssertEqual(facade.matches(of: person).count, 1)
        let own = try Regex("func openPerson\\([^{]*\\{[^}]*\\.user\\(username")
        XCTAssertTrue(facade.contains(own))
        XCTAssertEqual(
            try Self.callers(of: "openPerson", in: sources),
            ["RustketKit/Accounts/AccountModel.swift", "RustketKit/App/AppModel+Links.swift"])
        // Whom, only a card says, and only `write(to:)` goes there.
        XCTAssertEqual(
            sources.filter { $0.text.contains("CardRules.message(") }.map(\.file),
            ["RustketKit/App/AppModel+People.swift"])
        XCTAssertEqual(
            sources.filter { $0.text.contains("go(to: message") }.map(\.file),
            ["RustketKit/App/AppModel+People.swift"])
    }

    func testACallIsFound() throws {
        func callers(_ text: String) throws -> Int { try Self.callers(of: "messageShown", in: [("a", text)]).count }
        XCTAssertEqual(try callers("room.messageShown(id, viewing: 1)"), 1)
        XCTAssertEqual(try callers("rows.forEach(room.messageShown)"), 1)
        XCTAssertEqual(try callers("func messageShown(_ messageId: String)\n// messageShown(id)"), 0)
    }
}
