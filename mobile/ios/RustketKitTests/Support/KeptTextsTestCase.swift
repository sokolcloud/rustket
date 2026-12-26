import RustketCore
import XCTest

@testable import RustketKit

/// A whole app over fakes and a real folder for the texts. No failure prints a text.
@MainActor
class KeptTextsTestCase: WritingAppTestCase {
    private(set) var dirs: TempDirs!
    /// Of the process that runs.
    var disk: HeldFiles { files! }

    override func setUp() async throws {
        dirs = try TempDirs()
        files = HeldFiles(dirs.texts)
        try await start()
        try await ready()
    }

    override func tearDown() async throws {
        try await super.tearDown()
        dirs.remove()
    }

    /// The file has been read.
    func ready() async throws { try await waitUntil("read") { !account.hasTexts() || !account.marked.isEmpty } }

    var account: AccountModel { app.accounts[0] }

    /// Ends the process as iOS does it, without a word, and starts another one over the same folder.
    func restart(before: () throws -> Void = {}) async throws {
        try await end()
        try before()
        try await start()
    }

    func end() async throws {
        disk.die()
        try await closeInTime(app)
        app = nil
        files = HeldFiles(dirs.texts)
    }

    /// The time from a key to the disk.
    func pause() async throws {
        clock.advance(by: TextStore.pause)
        try await written()
    }

    /// The disk has what is typed.
    func written(_ account: AccountModel? = nil) async throws {
        let account = account ?? self.account
        try await FakeLife.returns("written") { await account.saveTexts().value }
    }

    func type(_ text: String, _ composer: ComposerModel) { composer.typed(text, base: composer.version) }

    func tap(_ text: String, _ composer: ComposerModel) {
        type(text, composer)
        composer.send(text, base: composer.version)
    }

    func has(_ text: String, _ there: Bool = true, line: UInt = #line) {
        XCTAssertEqual(disk.holds(text), there, "the disk", line: line)
    }

    func isMarked(_ rid: String = "general") -> Bool { account.rooms.shown.row(rid)?.hasDraft == true }

    func encrypted(_ revision: UInt64, _ rid: String = "general", _ on: Bool = true) throws {
        let list = list(revision, "general", "random")
        let rooms = list.sections[0].rooms.map { row in
            row.rid == rid ? Records.row(rid, marks: on ? [.encrypted] : []) : row
        }
        a.set(
            RoomListSnapshot(
                revision: revision, filter: "", loaded: true,
                sections: [
                    RoomSection(id: "channels", kind: nil, title: .verbatim(text: "x"), rooms: rooms, folded: nil)
                ]
            ))
        try a.publish()
    }
}

extension AccountModel {
    func hasTexts() -> Bool { !lostTexts().isEmpty }

    /// The rooms with the mark of a draft.
    var marked: Set<String> {
        Set(rooms.shown.items.compactMap { if case .room(let row, _) = $0, row.hasDraft { row.rid } else { nil } })
    }
}
