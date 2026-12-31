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
    /// The player in the row has it: it is loaded first, plays or stands still.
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

/// How a loaded file is opened: by the server's type and by its first bytes, never by the end of its name, which anybody
/// chooses.
public enum FileOpening: Hashable, CaseIterable, Sendable {
    case viewer
    case player
    case video
    /// The system's own page for files.
    case system
    /// Nothing here shows it: only the system's sheet.
    case share
    /// It should be the system's or a film, but nothing can show it. It can still be shared.
    case unreadable

    /// Of a loaded file. An error: it is not there any more.
    static func of(_ file: LocalFile, on disk: any FileDisk) async throws -> FileOpening {
        let opening = of(file.type)
        guard opening != .viewer, opening != .share else { return opening }
        guard let start = await disk.start(of: file.path, FileStart.most) else {
            throw FfiError.Storage(failure: .other)
        }
        let fitting = of(file.type, start: start, bytes: file.bytes)
        if fitting == .system, ending(file.type) == "pdf", await !disk.isReadablePDF(file.path) {
            return .unreadable
        }
        if fitting == .video, await !disk.isFilm(file) { return .unreadable }
        return fitting
    }

    /// `start`: at least the first `FileStart.most` bytes, or all of it.
    static func of(_ type: String?, start: Data, bytes: UInt64) -> FileOpening {
        let opening = of(type)
        switch opening {
        case .viewer, .share, .unreadable: return opening
        case .player, .video: return FileStart.isList(start) ? .share : opening
        case .system:
            guard let ending = ending(type) else { return .share }
            if FileStart.texts.contains(ending), start.isEmpty { return .unreadable }
            return FileStart.fits(start, bytes: bytes, ending: ending) ? .system : .share
        }
    }

    /// That the copy for the system's page gets, of a type as the server writes it.
    static func ending(_ type: String?) -> String? { FileTypes.clean(type).flatMap { systems[$0] } }

    /// What the type alone allows.
    static func of(_ type: String?) -> FileOpening {
        guard let type = FileTypes.clean(type), !isList(type) else { return .share }
        if pictures.contains(type) { return .viewer }
        if systems[type] != nil { return .system }
        if type.hasPrefix("audio/") { return .player }
        if type.hasPrefix("video/") { return .video }
        return .share
    }

    /// A list of what is to be played names addresses, and the system's player asks them.
    private static func isList(_ type: String) -> Bool {
        lists.contains { type.contains($0) }
    }

    private static let lists = [
        "mpegurl", "m3u", "scpls", "x-pls", "xspf", "x-ms-asx", "x-ms-asf", "x-ms-wax", "x-ms-wvx", "x-ms-wmx", "+xml",
    ]

    /// The kinds of `PictureFile`.
    private static let pictures: Set<String> = ["image/png", "image/jpeg", "image/gif", "image/webp"]

    /// What the system's page may open, with the ending that its copy gets. Never what can hold a script or load
    /// something: no SVG, no HTML, no XML, no archive, whether of files or of a web page.
    static let systems: [String: String] = [
        "application/pdf": "pdf",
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
        "text/plain": "txt",
        // Shown as they are written.
        "text/markdown": "txt",
        "text/x-markdown": "txt",
        "text/x-log": "txt",
        "application/json": "txt",
        "text/json": "txt",
        "application/x-ndjson": "txt",
        "application/yaml": "txt",
        "application/x-yaml": "txt",
        "text/yaml": "txt",
        "text/x-yaml": "txt",
        "text/x-diff": "txt",
        "text/x-patch": "txt",
    ]
}

/// The first bytes of a file.
enum FileStart {
    /// So many are looked at.
    static let most = 4096
    /// The system's page takes a multiple of a text's size in memory.
    static let mostText: UInt64 = 5 << 20
    static let texts: Set<String> = ["txt", "csv", "tsv"]

    /// Whether the start is that of a file with this ending.
    static func fits(_ start: Data, bytes: UInt64, ending: String) -> Bool {
        switch ending {
        // Behind anything else iOS 26 shows a web page under this name, and loads what that asks for.
        case "rtf": return start.starts(with: #"{\rtf"#.utf8)
        case "pdf": return start.prefix(1024).range(of: Data("%PDF-".utf8)) != nil
        case "docx", "xlsx", "pptx": return start.starts(with: [0x50, 0x4B, 0x03, 0x04])
        case "doc", "xls", "ppt": return start.starts(with: [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
        case _ where texts.contains(ending):
            guard bytes <= mostText, !start.isEmpty else { return false }
            let isWide = start.starts(with: [0xFF, 0xFE]) || start.starts(with: [0xFE, 0xFF])
            return isWide || !start.prefix(most).contains(0)
        default: return false
        }
    }

    /// A list of what is to be played, or a page, whatever its type says.
    static func isList(_ start: Data) -> Bool {
        let bom: [UInt8] = [0xEF, 0xBB, 0xBF]
        let text = start.starts(with: bom) ? start.dropFirst(bom.count) : start
        let words = text.drop { $0 == 0x20 || (0x09...0x0D).contains($0) }
        // No sound and no film begins with so much white space.
        if words.isEmpty { return !text.isEmpty }
        let first = String(decoding: words.prefix(10), as: UTF8.self).lowercased()
        return ["#extm3u", "[playlist]", "<"].contains { first.hasPrefix($0) }
    }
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
    static func ending(_ type: String) -> String? { endings[type] ?? FileOpening.systems[type] }

    private static let endings: [String: String] = [
        "image/jpeg": "jpg", "image/png": "png", "image/gif": "gif", "image/webp": "webp", "image/heic": "heic",
        "image/heif": "heif", "image/svg+xml": "svg", "image/tiff": "tiff", "image/bmp": "bmp",
        "video/mp4": "mp4", "video/quicktime": "mov", "video/webm": "webm", "audio/mpeg": "mp3", "audio/mp4": "m4a",
        "audio/ogg": "ogg", "audio/wav": "wav", "audio/x-wav": "wav", "audio/aac": "aac", "audio/flac": "flac",
        "application/zip": "zip", "application/gzip": "gz", "application/json": "json", "application/xml": "xml",
        "text/xml": "xml", "text/html": "html", "text/markdown": "md", "application/yaml": "yaml",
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
        guard let ending = FileOpening.ending(type), split(name).ending.lowercased() != ".\(ending)" else {
            return name
        }
        return fit(name + ".\(ending)")
    }

    /// Of a file that was made anew in another form.
    static func with(ending: String, _ name: String) -> String {
        let ending = ending.lowercased()
        guard isEnding(ending) else { return name }
        return fit(split(name).stem + ".\(ending)")
    }

    /// For a disk that refuses `name`: that of its kind, with the same ending.
    static func plain(_ name: String, type: String?) -> String {
        kind(FileTypes.clean(type)) + split(name).ending
    }

    private static func kind(_ type: String?) -> String {
        for kind in ["image", "video", "audio"] where type?.hasPrefix("\(kind)/") == true { return kind }
        return "file"
    }

    /// Control and direction signs, and what breaks a line.
    private static let unwanted: Set<Unicode.GeneralCategory> = [
        .control, .format, .lineSeparator, .paragraphSeparator,
    ]

    /// What is left of a name that was sent; empty: nothing.
    static func clean(_ given: String) -> String {
        let scalars = given.unicodeScalars
        let start = scalars.lastIndex { $0 == "/" || $0 == "\\" }.map(scalars.index(after:)) ?? scalars.startIndex
        var last = String.UnicodeScalarView()
        for one in scalars[start...] where !unwanted.contains(one.properties.generalCategory) {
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
        // Dots alone would be a folder.
        return (start.unicodeScalars.allSatisfy { $0 == "." } ? "file" : start) + ending
    }
}

/// What is said of a download that is under way, and of a tap.
public enum FileWords {
    /// As high as one line.
    public static let blank = " "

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

    /// The longest one that `progress` can come to while this is under way: who keeps room for it stands still.
    public static func longest(_ state: DownloadState, in context: RowContext) -> LocalizedText? {
        guard case .running(let done, let total) = state else { return nil }
        guard let total, total > 0, done <= total, let all = AttachmentRules.size(total, context) else {
            return AttachmentRules.size(1023 << 10, context).map { L10n.mobile_files_downloading(received: $0) }
        }
        return AttachmentRules.size(min(1023 << 10, total), context)
            .map { L10n.room_render_downloading(received: $0, total: all) }
    }

    /// 0 to 1; nil: not known.
    public static func share(_ state: DownloadState) -> Double? {
        guard case .running(let done, let total?) = state, total > 0, done <= total else { return nil }
        return Double(done) / Double(total)
    }

    /// It is there, and what shows it is still on its way.
    public static let preparing = L10n.mobile_send_files_preparing

    /// What a tap on the line of a file does now, for the ear.
    public static func tap(
        _ kind: FileSymbol, _ state: DownloadState, _ sound: SoundModel.Phase?, isPreparing: Bool = false
    ) -> LocalizedText {
        if isPreparing { return L10n.mobile_audio_stop_loading }
        switch sound {
        case .loading?: return L10n.mobile_audio_stop_loading
        case .playing?: return L10n.mobile_audio_pause
        case .paused?, .failed?: return L10n.room_render_play
        case nil: break
        }
        if case .running = state { return L10n.mobile_files_cancel_download }
        return kind == .audio || kind == .video ? L10n.room_render_play : L10n.room_render_open_file
    }

    /// How a sound stands, for the ear.
    public static func state(_ sound: SoundModel.Phase) -> LocalizedText? {
        switch sound {
        case .loading: nil
        case .playing: L10n.mobile_audio_playing
        case .paused: L10n.mobile_audio_paused
        case .failed: SoundModel.words
        }
    }
}
