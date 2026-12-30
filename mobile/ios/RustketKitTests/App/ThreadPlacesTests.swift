import RustketCore
import XCTest

@testable import RustketKit

/// Where a room, the list of its threads and its threads stand among the places.
final class ThreadPlacesTests: XCTestCase {
    /// "g" and "r" are rooms, "g/p" is a thread of "g", "g#" the list of its threads.
    private func place(_ word: Substring) -> HomePlace {
        if word == "me" { return .account }
        if word.hasSuffix("#") { return .threads(rid: String(word.dropLast())) }
        let parts = word.split(separator: "/")
        return .chat(Chat(rid: String(parts[0]), thread: parts.count > 1 ? String(parts[1]) : nil))
    }

    private func places(_ words: String) -> [HomePlace] { words.split(separator: " ").map(place) }

    func testEveryWayAmongRoomsListsAndThreads() {
        typealias Way = (_ target: String, _ from: [HomePlace]) -> [HomePlace]
        let button: Way = { PathRules.listing($0, from: $1) }
        let row: Way = { target, from in
            guard case .chat(let chat) = self.place(Substring(target)) else { return [] }
            return PathRules.choosing(chat, from: from)
        }
        let other: Way = { target, from in
            guard case .chat(let chat) = self.place(Substring(target)) else { return [] }
            return PathRules.reaching(chat, from: from)
        }
        let table: [(String, Way, String, from: String, to: String)] = [
            ("the button", button, "g", "g", "g g#"),
            ("the button once more", button, "g", "g g#", "g g#"),
            ("the button with a thread over the list", button, "g", "g g# g/p", "g g#"),
            ("the button in place of a thread", button, "g", "g g/p", "g g#"),
            ("the button of the room above", button, "r", "g g# g/p r", "g g# g/p r r#"),
            ("the button without the room", button, "g", "r", "r g g#"),
            ("a row", row, "g/p", "g g#", "g g# g/p"),
            ("a row with another thread over the list", row, "g/q", "g g# g/p", "g g# g/q"),
            ("a row of the upper list", row, "r/p", "g g# g/p r r#", "g g# g/p r r# r/p"),
            ("a line of the room", other, "g/p", "g", "g g/p"),
            ("another way to a thread from the list", other, "g/p", "g g#", "g g/p"),
            ("another way to another thread", other, "g/q", "g g# g/p", "g g/q"),
            ("a way to the thread over the list", other, "g/p", "g g# g/p", "g g# g/p"),
            ("the same from a room above it", other, "g/p", "g g# g/p r", "g g# g/p"),
            ("a way to the room", other, "g", "g g# g/p", "g"),
            ("a way to the room from its list", other, "g", "g g#", "g"),
            ("a room from a thread", other, "r", "g g# g/p", "g g# g/p r"),
            ("a thread of another room", other, "r/p", "g g# g/p", "g g# g/p r r/p"),
        ]
        for (name, way, target, from, to) in table {
            XCTAssertTrue(way(target, places(from)) == places(to), name)
        }
    }

    func testAListIsPrintedWithoutItsRoom() {
        var printed = "\(HomePlace.threads(rid: "secret-room"))"
        dump(HomePath(server: "a", places: [.threads(rid: "secret-room")]), to: &printed)
        XCTAssertFalse(printed.contains("secret-room"))
    }
}
