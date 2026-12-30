import Foundation

@testable import RustketKit

/// `mobile/rules/files.json`, read as strictly as the room list's: the lists that hold for pictures.
struct FilesTable: Decodable {
    let place: [PlaceCase]
    let picture: [PictureCase]

    static func read() throws -> FilesTable {
        // <repo>/mobile/ios/RustketKitTests/Support/FilesTable.swift
        var mobile = URL(fileURLWithPath: #filePath)
        for _ in 0..<4 { mobile.deleteLastPathComponent() }
        let folder = KitFiles.folder("rules", root: mobile, bundleOf: FilesTableTests.self)
        let data = try Data(contentsOf: folder.appendingPathComponent("files.json"))
        return try JSONDecoder().decode(FilesTable.self, from: data)
    }

    private enum Member: String, CodingKey, CaseIterable {
        case place, picture
        // Not read yet: of files that are opened and sent.
        case tap, types, names, button, route, yes, sheet, strip, cut
    }

    init(from decoder: Decoder) throws {
        let members = try decoder.members(Member.self)
        place = try members.decode([PlaceCase].self, forKey: .place)
        picture = try members.decode([PictureCase].self, forKey: .picture)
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
