import Foundation
import RustketCore

@testable import RustketKit

/// `mobile/rules/message-actions.json`, read as strictly as the room list's.
struct MessageActionsTable: Decodable {
    let quick: [QuickCase]
    let picker: [PickerCase]
    let given: [GivenCase]
    let tap: [TapCase]
    let menu: [MenuCase]
    let entries: [EntriesCase]

    static func read() throws -> MessageActionsTable {
        // <repo>/mobile/ios/RustketKitTests/Support/MessageActionsTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: MessageActionsTableTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("message-actions.json"))
        return try JSONDecoder().decode(MessageActionsTable.self, from: data)
    }

    private enum Member: String, CodingKey, CaseIterable { case quick, picker, given, tap, menu, entries }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        quick = try members.decode([QuickCase].self, forKey: .quick)
        picker = try members.decode([PickerCase].self, forKey: .picker)
        given = try members.decode([GivenCase].self, forKey: .given)
        tap = try members.decode([TapCase].self, forKey: .tap)
        menu = try members.decode([MenuCase].self, forKey: .menu)
        entries = try members.decode([EntriesCase].self, forKey: .entries)
    }
}

/// An action of the core by the table's word.
enum ActionWord: String, Decodable, CaseIterable {
    case react, replyInThread, quote, reactions, copyLink, forward, edit, pin, unpin, star, unstar, markUnread
    case startDiscussion, follow, unfollow, report, reportUser, delete

    var action: MessageAction {
        switch self {
        case .react: .react
        case .replyInThread: .replyInThread
        case .quote: .quote
        case .reactions: .reactions
        case .copyLink: .copyLink
        case .forward: .forward
        case .edit: .edit
        case .pin: .pin
        case .unpin: .unpin
        case .star: .star
        case .unstar: .unstar
        case .markUnread: .markUnread
        case .startDiscussion: .startDiscussion
        case .follow: .follow
        case .unfollow: .unfollow
        case .report: .report
        case .reportUser: .reportUser
        case .delete: .delete
        }
    }
}

struct QuickCase: Decodable {
    let name, emoji: String

    private enum Member: String, CodingKey, CaseIterable { case name, emoji }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        emoji = try members.decode(String.self, forKey: .emoji)
    }
}

struct PickerCase: Decodable {
    let name, title: String
    let emoji: [String]

    private enum Member: String, CodingKey, CaseIterable { case name, title, emoji }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        title = try members.decode(String.self, forKey: .title)
        emoji = try members.decode([String].self, forKey: .emoji)
    }
}

private struct GivenReaction: Decodable {
    let stub: ReactionStub

    private enum Member: String, CodingKey, CaseIterable { case key, emoji, custom, mine }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        stub = RowRecords.reaction(
            try members.decode(String.self, forKey: .emoji), mine: try members.decode(Bool.self, forKey: .mine),
            key: try members.decode(String.self, forKey: .key),
            imageUrl: try members.decode(Bool.self, forKey: .custom) ? "x" : nil)
    }
}

struct GivenCase: Decodable {
    let name: String
    let row: [String]
    let reactions: [ReactionStub]
    /// One for each of `row`.
    let given: [String?]

    private enum Member: String, CodingKey, CaseIterable { case name, row, reactions, given }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        row = try members.decode([String].self, forKey: .row)
        reactions = try members.decode([GivenReaction].self, forKey: .reactions).map(\.stub)
        given = try members.decode([String?].self, forKey: .given)
        guard given.count == row.count else { throw Unknown(what: "number of keys") }
    }
}

struct TapCase: Decodable {
    let name, emoji, asks: String
    let reactions: [ReactionStub]
    let on: Bool

    private enum Member: String, CodingKey, CaseIterable { case name, emoji, reactions, asks, on }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        emoji = try members.decode(String.self, forKey: .emoji)
        reactions = try members.decode([GivenReaction].self, forKey: .reactions).map(\.stub)
        asks = try members.decode(String.self, forKey: .asks)
        on = try members.decode(Bool.self, forKey: .on)
    }
}

struct MenuCase: Decodable {
    let name, key: String
    /// Nil: one of the app's own.
    let action: ActionWord?
    let group: Int

    private enum Member: String, CodingKey, CaseIterable { case name, action, key, group }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        action = try members.decode(ActionWord?.self, forKey: .action)
        key = try members.decode(String.self, forKey: .key)
        group = try members.decode(Int.self, forKey: .group)
    }
}

struct EntriesCase: Decodable {
    let name: String
    let actions: [ActionWord]
    let text, quick: Bool
    /// By the names of `menu`.
    let entries: [String]

    private enum Member: String, CodingKey, CaseIterable { case name, actions, text, quick, entries }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        actions = try members.decode([ActionWord].self, forKey: .actions)
        text = try members.decode(Bool.self, forKey: .text)
        quick = try members.decode(Bool.self, forKey: .quick)
        entries = try members.decode([String].self, forKey: .entries)
    }
}
