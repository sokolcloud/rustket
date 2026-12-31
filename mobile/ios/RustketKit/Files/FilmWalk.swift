import Foundation

/// Whether a film's file (MP4, MOV) says nothing of a place, by its boxes and never by its pictures and sounds.
/// For what this app's own export has written: what is not known here does not pass.
struct FilmWalk {
    /// The head of a film of hours has a few megabytes.
    static let mostHead = 64 << 20
    static let mostBoxes = 100_000
    /// Track, media, its information, its table.
    static let mostDepth = 4

    private var boxes = 0

    static func hasNoPlace(_ url: URL) throws -> Bool {
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        let size = try file.seekToEnd()
        var walk = FilmWalk()
        var at: UInt64 = 0
        var hasHead = false
        while at < size {
            try file.seek(toOffset: at)
            var start = Cursor(try file.read(upToCount: 16) ?? Data())
            guard walk.step(), let box = Self.box(&start, left: Int(size - at)) else { return false }
            switch box.name {
            case "ftyp", "mdat", "wide": break
            case "free", "skip", "moov":
                guard box.length <= mostHead else { return false }
                try file.seek(toOffset: at + UInt64(box.head))
                let body = try file.read(upToCount: box.length) ?? Data()
                guard body.count == box.length else { return false }
                if box.name != "moov" {
                    guard body.allSatisfy({ $0 == 0 }) else { return false }
                } else {
                    hasHead = true
                    guard walk.isClean(body, depth: 0) else { return false }
                }
            default: return false
            }
            at += UInt64(box.head + box.length)
        }
        return hasHead
    }

    private mutating func step() -> Bool {
        boxes += 1
        return boxes <= Self.mostBoxes
    }

    /// A box behind the cursor: its name, and the lengths of its start and its body.
    private static func box(_ file: inout Cursor, left: Int) -> (name: String, head: Int, length: Int)? {
        guard let short = file.big(4), let name = file.take(4) else { return nil }
        var (head, whole) = (8, short)
        if short == 0 { whole = left }
        if short == 1 {
            guard let long = file.take(8) else { return nil }
            (head, whole) = (16, long.reduce(0) { $0 << 8 | Int($1) })
        }
        guard whole >= head, whole <= left else { return nil }
        return (String(data: name, encoding: .isoLatin1) ?? "", head, whole - head)
    }

    /// How a film is cut into its samples: numbers, and many.
    private static let tables: Set<String> = [
        "stts", "stss", "stsz", "stz2", "stsc", "stco", "co64", "ctts", "cslg", "sdtp",
    ]
    /// Pictures, sound, the time code. A track of anything else can hold places ("camm", "gpmd"), and one of texts too:
    /// drones and dash cameras write them as subtitles.
    private static let tracks: Set<String> = ["vide", "soun", "tmcd", "auxv"]

    /// The boxes of the head, down to those that hold no others.
    private mutating func isClean(_ body: Data, depth: Int) -> Bool {
        guard depth <= Self.mostDepth else { return false }
        var file = Cursor(body)
        while file.left > 0 {
            guard step(), let (name, inner) = Self.next(&file) else { return false }
            switch name {
            case "trak", "minf", "stbl": guard isClean(inner, depth: depth + 1) else { return false }
            case "mdia": guard isKnownTrack(inner), isClean(inner, depth: depth + 1) else { return false }
            case "udta" where depth == 0:
                guard let date = find("date", in: inner), date.count + 8 == inner.count, Self.isDate(date) else {
                    return false
                }
            case "meta" where depth == 0: guard hasOnlyOwnWords(inner) else { return false }
            // Words of a track: nobody asked for them. The lens, the owner, the program.
            case "udta", "meta": return false
            case _ where Self.tables.contains(name): break
            default:
                let own = Data(name.utf8)
                guard !PlaceWords.stand(inHead: own), !PlaceWords.stand(inHead: inner) else { return false }
            }
        }
        return true
    }

    private static func next(_ file: inout Cursor) -> (name: String, body: Data)? {
        let left = file.left
        guard let box = box(&file, left: left), let body = file.take(box.length) else { return nil }
        return (box.name, body)
    }

    /// When a film was taken, without the zone of its place, as the app's own export writes it.
    static func isDate(_ text: Data) -> Bool { PictureNotes.has(text, form: "0000-00-00T00:00:00Z") }

    /// The date, the maker and the model of a QuickTime film, and no other name.
    private mutating func hasOnlyOwnWords(_ words: Data) -> Bool {
        guard !PlaceWords.stand(inHead: words), let keys = find("keys", in: words), let list = find("ilst", in: words)
        else { return false }
        var names: [String] = []
        var file = Cursor(keys)
        guard file.skip(8) else { return false }
        while file.left > 0 {
            guard step(), let (space, name) = Self.next(&file), space == "mdta" else { return false }
            names.append(String(decoding: name, as: UTF8.self))
        }
        let date = "com.apple.quicktime.creationdate"
        guard Set(names).isSubset(of: [date, "com.apple.quicktime.make", "com.apple.quicktime.model"]) else {
            return false
        }
        file = Cursor(list)
        while file.left > 0 {
            // The name of an entry is the number of its key. In front of its text stand its type and its language.
            guard step(), let length = file.big(4), let number = file.big(4), number > 0, number <= names.count,
                let value = file.take(length - 8), let text = find("data", in: value),
                names[number - 1] != date || Self.isDate(text.dropFirst(8))
            else { return false }
        }
        return true
    }

    private mutating func isKnownTrack(_ media: Data) -> Bool {
        guard let handler = find("hdlr", in: media), handler.count >= 12 else { return false }
        let kind = String(decoding: handler.dropFirst(8).prefix(4), as: UTF8.self)
        if kind != "meta" { return Self.tracks.contains(kind) }
        guard let parts = find("minf", in: media), let table = find("stbl", in: parts),
            let entries = find("stsd", in: table)
        else { return false }
        var file = Cursor(entries)
        guard file.skip(8), file.left > 0 else { return false }
        while file.left > 0 {
            // Eight bytes of its own, then boxes.
            guard step(), let (name, entry) = Self.next(&file), name == "mebx",
                let keys = find("keys", in: entry.dropFirst(8)), hasOnlyKnownKeys(keys)
            else { return false }
        }
        return true
    }

    /// What a phone notes for each moment beside the place, such as a face or the light, has names of Apple's.
    private mutating func hasOnlyKnownKeys(_ keys: Data) -> Bool {
        var file = Cursor(keys)
        guard file.left > 0 else { return false }
        while file.left > 0 {
            guard step(), let (_, key) = Self.next(&file), let name = find("keyd", in: key),
                name.starts(with: Data("mdtacom.apple.quicktime.".utf8)), !PlaceWords.stand(inHead: name)
            else { return false }
        }
        return true
    }

    private mutating func find(_ name: String, in boxes: Data) -> Data? {
        var file = Cursor(boxes)
        while file.left > 0, step(), let box = Self.next(&file) {
            if box.name == name { return box.body }
        }
        return nil
    }
}
