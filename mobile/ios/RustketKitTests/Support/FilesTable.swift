import Foundation

@testable import RustketKit

/// `mobile/rules/files.json`, read as strictly as the room list's.
struct FilesTable: Decodable {
    let place: [PlaceCase]
    let picture: [PictureCase]
    let tap: [TapCase]
    let types: [TypeCase]
    let names: [NameCase]
    let button: [ButtonCase]
    let route: [RouteCase]
    let yes: [YesCase]
    let sheet: [SheetCase]
    let strip: [StripCase]
    let cut: [CutCase]

    static func read() throws -> FilesTable {
        // <repo>/mobile/ios/RustketKitTests/Support/FilesTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: FilesTableTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("files.json"))
        return try JSONDecoder().decode(FilesTable.self, from: data)
    }

    private enum Member: String, CodingKey, CaseIterable {
        case place, picture, tap, types, names
        case button, route, yes, sheet, strip, cut
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        place = try members.decode([PlaceCase].self, forKey: .place)
        picture = try members.decode([PictureCase].self, forKey: .picture)
        tap = try members.decode([TapCase].self, forKey: .tap)
        types = try members.decode([TypeCase].self, forKey: .types)
        names = try members.decode([NameCase].self, forKey: .names)
        button = try members.decode([ButtonCase].self, forKey: .button)
        route = try members.decode([RouteCase].self, forKey: .route)
        yes = try members.decode([YesCase].self, forKey: .yes)
        sheet = try members.decode([SheetCase].self, forKey: .sheet)
        strip = try members.decode([StripCase].self, forKey: .strip)
        cut = try members.decode([CutCase].self, forKey: .cut)
    }

    struct TapCase: Decodable {
        enum State: String, Decodable, CaseIterable { case idle, running, done, failed }

        let name: String
        let kind: FileSymbol
        let address, there: Bool
        let state: State
        let does: FileTap

        private enum Member: String, CodingKey, CaseIterable { case name, kind, address, state, there, does }
        private enum Kind: String, Decodable { case audio, video, other }
        private enum Does: String, Decodable { case none, download, cancel, openFile, openVideo, audio }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            kind =
                switch try members.decode(Kind.self, forKey: .kind) {
                case .audio: .audio
                case .video: .video
                case .other: .other
                }
            address = try members.decode(Bool.self, forKey: .address)
            state = try members.decode(State.self, forKey: .state)
            there = try members.decode(Bool.self, forKey: .there)
            does =
                switch try members.decode(Does.self, forKey: .does) {
                case .none: .none
                case .download: .download
                case .cancel: .cancel
                case .openFile: .openFile
                case .openVideo: .openVideo
                case .audio: .audio
                }
        }
    }

    struct TypeCase: Decodable {
        let name: String
        let given, sent: String?
        let kind: FileSymbol
        let small: Bool

        private enum Member: String, CodingKey, CaseIterable { case name, given, sent, kind, small }
        private enum Kind: String, Decodable { case image, video, audio, other }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            given = try members.decode(String?.self, forKey: .given)
            sent = try members.decode(String?.self, forKey: .sent)
            kind =
                switch try members.decode(Kind.self, forKey: .kind) {
                case .image: .picture
                case .video: .video
                case .audio: .audio
                case .other: .other
                }
            small = try members.decode(Bool.self, forKey: .small)
        }
    }

    struct NameCase: Decodable {
        let name, sent: String
        /// `ending`: what the system gives for the type.
        let given, type, ending: String?

        private enum Member: String, CodingKey, CaseIterable {
            case name, given, type, sent
            case ending = "extension"
        }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            given = try members.decode(String?.self, forKey: .given)
            type = try members.decode(String?.self, forKey: .type)
            ending = try members.decode(String?.self, forKey: .ending)
            sent = try members.decode(String.self, forKey: .sent)
        }
    }

    struct PlaceCase: Decodable {
        let name: String
        let width, height: Int?
        let wide, high: Double

        private enum Member: String, CodingKey, CaseIterable { case name, width, height, wide, high }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            width = try members.decode(Int?.self, forKey: .width)
            height = try members.decode(Int?.self, forKey: .height)
            wide = try members.decode(Double.self, forKey: .wide)
            high = try members.decode(Double.self, forKey: .high)
        }
    }

    struct PictureCase: Decodable {
        let name: String
        let shown: PictureShown
        let original: Bool
        let does: PictureTap

        private enum Member: String, CodingKey, CaseIterable { case name, shown, original, does }
        private enum Shown: String, Decodable { case loading, bitmap, failed, file }
        private enum Does: String, Decodable { case viewer, retry, none, file }

        init(from decoder: Decoder) throws {
            let members = try decoder.members(Member.self)
            name = try members.decode(String.self, forKey: .name)
            shown =
                switch try members.decode(Shown.self, forKey: .shown) {
                case .loading: .loading
                case .bitmap: .bitmap
                case .failed: .failed
                case .file: .file
                }
            original = try members.decode(Bool.self, forKey: .original)
            does =
                switch try members.decode(Does.self, forKey: .does) {
                case .viewer: .viewer
                case .retry: .retry
                case .none: .none
                case .file: .file
                }
        }
    }
}
