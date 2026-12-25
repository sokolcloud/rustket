import Foundation
import RustketCore

@testable import RustketKit

/// The lists of `mobile/rules/reading.json` but for `opens`, read as strictly as the room list's.
struct TimelineTable: Decodable {
    let lines: [LinesCase]
    let top: [TopCase]
    let visible: [VisibleCase]
    let bar: [BarCase]
    let jump: [JumpCase]
    let below: [BelowCase]

    static func read() throws -> TimelineTable {
        // <repo>/mobile/ios/RustketKitTests/Support/TimelineTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: TimelineLinesTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("reading.json"))
        return try JSONDecoder().decode(TimelineTable.self, from: data)
    }

    private enum Member: String, CodingKey, CaseIterable { case visible, bar, jump, below, top, lines, opens }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        lines = try members.decode([LinesCase].self, forKey: .lines)
        top = try members.decode([TopCase].self, forKey: .top)
        visible = try members.decode([VisibleCase].self, forKey: .visible)
        bar = try members.decode([BarCase].self, forKey: .bar)
        jump = try members.decode([JumpCase].self, forKey: .jump)
        below = try members.decode([BelowCase].self, forKey: .below)
    }
}

struct LinesCase: Decodable {
    let name: String
    let zone: TimeZone
    let divider: String?
    let rows: [Row]
    let lines: [String]

    struct Row: Decodable {
        let id: String
        let atMs: Int64

        private enum Member: String, CodingKey, CaseIterable { case id, at }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            id = try members.decode(String.self, forKey: .id)
            guard let at = ISO8601DateFormatter().date(from: try members.decode(String.self, forKey: .at)) else {
                throw Unknown(what: "time")
            }
            atMs = Int64(at.timeIntervalSince1970 * 1000)
        }
    }

    private enum Member: String, CodingKey, CaseIterable { case name, zone, divider, rows, lines }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        guard let zone = TimeZone(identifier: try members.decode(String.self, forKey: .zone)) else {
            throw Unknown(what: "zone")
        }
        self.zone = zone
        divider = try members.decode(String?.self, forKey: .divider)
        rows = try members.decode([Row].self, forKey: .rows)
        lines = try members.decode([String].self, forKey: .lines)
    }
}

struct TopCase: Decodable {
    let name: String
    let loadingBefore, failed, hasMoreBefore: Bool
    let shows: Shows

    enum Shows: String, Decodable { case loading, failed, more, start }

    private enum Member: String, CodingKey, CaseIterable { case name, loadingBefore, failed, hasMoreBefore, shows }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        loadingBefore = try members.decode(Bool.self, forKey: .loadingBefore)
        failed = try members.decode(Bool.self, forKey: .failed)
        hasMoreBefore = try members.decode(Bool.self, forKey: .hasMoreBefore)
        shows = try members.decode(Shows.self, forKey: .shows)
    }
}
