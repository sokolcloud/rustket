import Foundation
import RustketCore

@testable import RustketKit

/// `mobile/rules/push.json`, which holds Android's rules too, read as strictly as `RoomListTable`.
struct PushTable: Decodable {
    let wanted: [WantedCase]
    let show: [ShowCase]
    let target: [TargetCase]
    let ask: [AskCase]
    let section: [SectionCase]

    static func read() throws -> PushTable {
        // <repo>/mobile/ios/RustketKitTests/Support/PushTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: PushRuleTableTests.self)
        return try JSONDecoder().decode(
            PushTable.self, from: Data(contentsOf: folder.appendingPathComponent("push.json")))
    }

    private enum Member: String, CodingKey, CaseIterable { case wanted, show, target, ask, section }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        wanted = try members.decode([WantedCase].self, forKey: .wanted)
        show = try members.decode([ShowCase].self, forKey: .show)
        target = try members.decode([TargetCase].self, forKey: .target)
        ask = try members.decode([AskCase].self, forKey: .ask)
        section = try members.decode([SectionCase].self, forKey: .section)
    }
}

struct WantedCase: Decodable {
    enum Phase: String, Decodable, CaseIterable {
        case restoring, waitingForSecrets, signedOut, signedIn, suspended, failed

        var phase: AccountPhase {
            switch self {
            case .restoring: .restoring
            case .waitingForSecrets: .waitingForSecrets
            case .signedOut: .signedOut(reason: nil)
            case .signedIn: .signedIn
            case .suspended: .suspended
            case .failed: .failed(error: ErrorInfo(kind: .internal, reason: "x"))
            }
        }
    }

    let name: String
    let isOn, isAllowed: Bool
    let phases: [Phase]
    let wanted: Bool?

    private enum Member: String, CodingKey, CaseIterable {
        case name, allowed, phases, wanted
        case isOn = "switch"
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        isOn = try members.decode(Bool.self, forKey: .isOn)
        isAllowed = try members.decode(Bool.self, forKey: .allowed)
        phases = try members.decode([Phase].self, forKey: .phases)
        wanted = try members.decode(Bool?.self, forKey: .wanted)
    }
}

struct ShowCase: Decodable {
    enum Kind: String, Decodable, CaseIterable {
        case message, idOnly, plain

        var kind: PushNoteKind {
            switch self {
            case .message: .message
            case .idOnly: .idOnly
            case .plain: .plain
            }
        }
    }

    let name: String
    let kind: Kind
    let foreground, isOn: Bool
    /// False: the system shows it without asking the app.
    let ios: Bool
    let shows: Bool

    private enum Member: String, CodingKey, CaseIterable {
        case name, kind, foreground, ios, shows
        case isOn = "switch"
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        kind = try members.decode(Kind.self, forKey: .kind)
        foreground = try members.decode(Bool.self, forKey: .foreground)
        isOn = try members.decode(Bool.self, forKey: .isOn)
        ios = try members.decode(Bool.self, forKey: .ios)
        shows = try members.decode(Bool.self, forKey: .shows)
    }
}

struct TargetCase: Decodable {
    struct Opens: Decodable {
        let target: PushTarget

        private enum Member: String, CodingKey, CaseIterable { case account, room, thread }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            target = PushTarget(
                account: try members.decode(String.self, forKey: .account),
                room: try members.decode(String?.self, forKey: .room),
                thread: try members.decode(String?.self, forKey: .thread))
        }
    }

    let name: String
    let account, room, thread: String?
    let accounts: [String]
    let opens: Opens?

    private enum Member: String, CodingKey, CaseIterable { case name, account, room, thread, accounts, opens }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        account = try members.decode(String?.self, forKey: .account)
        room = try members.decode(String?.self, forKey: .room)
        thread = try members.decode(String?.self, forKey: .thread)
        accounts = try members.decode([String].self, forKey: .accounts)
        opens = try members.decode(Opens?.self, forKey: .opens)
    }
}

struct AskCase: Decodable {
    enum System: String, Decodable, CaseIterable {
        case never, denied, granted

        var permission: PushPermission {
            switch self {
            case .never: .never
            case .denied: .denied
            case .granted: .granted
            }
        }
    }

    let name: String
    let isOn: Bool
    let system: System
    let asked, terms, asks: Bool

    private enum Member: String, CodingKey, CaseIterable {
        case name, system, asked, terms, asks
        case isOn = "switch"
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        isOn = try members.decode(Bool.self, forKey: .isOn)
        system = try members.decode(System.self, forKey: .system)
        asked = try members.decode(Bool.self, forKey: .asked)
        terms = try members.decode(Bool.self, forKey: .terms)
        asks = try members.decode(Bool.self, forKey: .asks)
    }
}

struct SectionCase: Decodable {
    enum Status: String, Decodable, CaseIterable {
        case noToken, serverOff, officialGateway, waiting, registered, failed

        var status: PushStatus {
            switch self {
            case .noToken: .noToken
            case .serverOff: .serverOff
            case .officialGateway: .officialGateway
            case .waiting: .waiting
            case .registered: .registered
            case .failed: .failed
            }
        }
    }

    let name: String
    let status: Status
    let officialGateway: Bool?
    let isOn, isAllowed: Bool
    /// The keys of the texts, in order.
    let lines: [String]

    private enum Member: String, CodingKey, CaseIterable {
        case name, status, officialGateway, allowed, lines
        case isOn = "switch"
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        name = try members.decode(String.self, forKey: .name)
        status = try members.decode(Status.self, forKey: .status)
        officialGateway = try members.decode(Bool?.self, forKey: .officialGateway)
        isOn = try members.decode(Bool.self, forKey: .isOn)
        isAllowed = try members.decode(Bool.self, forKey: .allowed)
        lines = try members.decode([String].self, forKey: .lines)
    }
}
