import Foundation
import RustketCore

/// What a tap on a file does (`mobile/rules/files.json`, `tap`).
public enum FileTap: Hashable, CaseIterable, Sendable {
    case none
    case download
    case cancel
    /// It is there: `FileOpening` says how.
    case openFile
    case openVideo
    /// The player in the row has it.
    case audio

    /// `isThere`: the loaded file is still on the disk.
    static func on(_ kind: FileSymbol, hasAddress: Bool, _ state: DownloadState, isThere: Bool) -> FileTap {
        guard hasAddress else { return .none }
        if kind == .audio { return .audio }
        switch state {
        case .running: return .cancel
        case .there where isThere: return kind == .video ? .openVideo : .openFile
        case .idle, .there, .failed: return .download
        }
    }
}

/// How a loaded file is opened: by the server's type, never by the end of its name, which anybody chooses.
public enum FileOpening: Hashable, CaseIterable, Sendable {
    case viewer
    case player
    case video
    /// The system's own page for files.
    case system
    /// Nothing here shows it: only the system's sheet.
    case share

    static func of(_ type: String?) -> FileOpening {
        guard let type = FileTypes.clean(type) else { return .share }
        if pictures.contains(type) { return .viewer }
        if systems[type] != nil { return .system }
        if type.hasPrefix("audio/") { return .player }
        if type.hasPrefix("video/") { return .video }
        return .share
    }

    /// The kinds of `PictureFile`.
    private static let pictures: Set<String> = ["image/png", "image/jpeg", "image/gif", "image/webp"]

    /// What the system's page may open, with the ending that its copy gets. Never what can hold a script or load
    /// something: no SVG, no HTML, no archive of a web page.
    static let systems: [String: String] = [
        "application/pdf": "pdf",
        "text/plain": "txt",
        "text/csv": "csv",
        "text/tab-separated-values": "tsv",
        "application/rtf": "rtf",
        "text/rtf": "rtf",
        "application/msword": "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document": "docx",
        "application/vnd.ms-excel": "xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet": "xlsx",
        "application/vnd.ms-powerpoint": "ppt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation": "pptx",
    ]
}

enum FileTypes {
    private static let longest = 127

    /// Lower case and without parameters; nil for none, a broken one, and the one that says nothing.
    static func clean(_ type: String?) -> String? {
        // A longer one is not read to its end.
        guard let type = type?.prefix(1024).split(separator: ";", omittingEmptySubsequences: false).first else {
            return nil
        }
        let clean = type.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let parts = clean.split(separator: "/", omittingEmptySubsequences: false)
        guard clean.utf8.count <= longest, parts.count == 2, parts.allSatisfy(isWord),
            clean != "application/octet-stream"
        else { return nil }
        return clean
    }

    private static func isWord(_ part: Substring) -> Bool {
        guard (1...63).contains(part.utf8.count), let first = part.utf8.first, isLetter(first) else { return false }
        return part.utf8.allSatisfy { isLetter($0) || "!#$&^_.+-".utf8.contains($0) }
    }

    /// Or a digit.
    static func isLetter(_ byte: UInt8) -> Bool {
        (UInt8(ascii: "a")...UInt8(ascii: "z")).contains(byte) || (UInt8(ascii: "0")...UInt8(ascii: "9")).contains(byte)
    }

    /// The ending that a name gets that has none.
    static func ending(_ type: String) -> String? { FileOpening.systems[type] ?? endings[type] }

    private static let endings: [String: String] = [
        "image/jpeg": "jpg", "image/png": "png", "image/gif": "gif", "image/webp": "webp", "image/heic": "heic",
        "image/heif": "heif", "image/svg+xml": "svg", "image/tiff": "tiff", "image/bmp": "bmp",
        "video/mp4": "mp4", "video/quicktime": "mov", "video/webm": "webm", "audio/mpeg": "mp3", "audio/mp4": "m4a",
        "audio/ogg": "ogg", "audio/wav": "wav", "audio/x-wav": "wav", "audio/aac": "aac", "audio/flac": "flac",
        "application/zip": "zip", "application/gzip": "gz", "application/json": "json", "application/xml": "xml",
        "text/xml": "xml", "text/html": "html", "text/markdown": "md",
        "application/vnd.oasis.opendocument.text": "odt", "application/vnd.oasis.opendocument.spreadsheet": "ods",
        "application/vnd.oasis.opendocument.presentation": "odp",
    ]
}

/// The name of a copy that leaves the app (`mobile/rules/files.json`, `names`).
enum CopyName {
    /// In bytes of UTF-8.
    static let most = 200
    private static let longestEnding = 16

    /// `ending`: that of a type. A name without one gets it too.
    static func of(_ given: String?, type: String?, ending: (String) -> String? = FileTypes.ending) -> String {
        let type = FileTypes.clean(type)
        let known = type.flatMap(ending).flatMap { isEnding($0) ? $0.lowercased() : nil }
        var name = clean(given ?? "")
        if name.unicodeScalars.allSatisfy({ $0 == "." }) { name = kind(type) }
        if let known, split(name).ending.isEmpty { name += ".\(known)" }
        return fit(name)
    }

    /// For the system's page, which goes by the ending: it is always that of the type.
    static func forSystem(_ given: String?, type: String) -> String {
        let name = of(given, type: type)
        guard let ending = FileOpening.systems[type], split(name).ending.lowercased() != ".\(ending)" else {
            return name
        }
        return fit(name + ".\(ending)")
    }

    private static func kind(_ type: String?) -> String {
        for kind in ["image", "video", "audio"] where type?.hasPrefix("\(kind)/") == true { return kind }
        return "file"
    }

    private static func clean(_ given: String) -> String {
        let scalars = given.unicodeScalars
        let start = scalars.lastIndex { $0 == "/" || $0 == "\\" }.map(scalars.index(after:)) ?? scalars.startIndex
        var last = String.UnicodeScalarView()
        for one in scalars[start...] where ![.control, .format].contains(one.properties.generalCategory) {
            last.append(one)
        }
        return String(last).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// With the dot; empty when there is none.
    private static func split(_ name: String) -> (stem: String, ending: String) {
        let scalars = name.unicodeScalars
        guard let dot = scalars.lastIndex(of: "."), dot != scalars.startIndex,
            isEnding(String(scalars[scalars.index(after: dot)...]))
        else { return (name, "") }
        return (String(scalars[..<dot]), String(scalars[dot...]))
    }

    private static func isEnding(_ text: String) -> Bool {
        (1...longestEnding).contains(text.utf8.count)
            && text.utf8.allSatisfy { FileTypes.isLetter($0 >= UInt8(ascii: "A") ? $0 | 0x20 : $0) }
    }

    /// The ending stays, and no letter is cut in two.
    private static func fit(_ name: String) -> String {
        guard name.utf8.count > most else { return name }
        let (stem, ending) = split(name)
        var kept = String.UnicodeScalarView()
        var left = most - ending.utf8.count
        for one in stem.unicodeScalars {
            left -= UTF8.width(one)
            guard left >= 0 else { break }
            kept.append(one)
        }
        let start = String(kept).trimmingCharacters(in: .whitespacesAndNewlines)
        return (start.isEmpty ? "file" : start) + ending
    }
}

/// What is said of a download that is under way.
public enum FileWords {
    /// "Downloading 1.2 MB of 3 MB", without a total only the first; nil: it is not under way.
    public static func progress(_ state: DownloadState, in context: RowContext) -> LocalizedText? {
        guard case .running(let done, let total) = state, let received = AttachmentRules.size(done, context) else {
            return nil
        }
        // A server can send more than it has said.
        guard let total, total > 0, done <= total, let all = AttachmentRules.size(total, context) else {
            return L10n.mobile_files_downloading(received: received)
        }
        return L10n.room_render_downloading(received: received, total: all)
    }

    /// 0 to 1; nil: not known.
    public static func share(_ state: DownloadState) -> Double? {
        guard case .running(let done, let total?) = state, total > 0, done <= total else { return nil }
        return Double(done) / Double(total)
    }
}
