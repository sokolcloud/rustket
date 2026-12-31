import Foundation

/// Looks for a place in bytes that no walk of ours takes apart. It may find one that is none, never the other way
/// round for what cameras and phones write: the names of the words, not their values.
enum PlaceWords {
    /// Of Exif as XMP tells it, and the words for a city or a country. None is shorter than five bytes: pixels of a few
    /// megabytes have each word of four by chance once in a thousand files.
    private static let names = [
        "exif:GPS", "GPSLa", "GPSLo", ":City", ":State", ":Country", ":Location", ":Sublocation", ":ProvinceState",
        ":WorldRegion",
    ].map { Data($0.utf8) }
    /// Of a film, its old and its new way, and the start of an Exif: too short to look for between pixels.
    private static let shortNames =
        ["GPS", "gps", "location", "loci", "gpmd", "camm", "XMP_", "MM\0*", "II*\0"].map { Data($0.utf8) }
        + [Data([0xA9]) + Data("xyz".utf8)]

    static func stand(in data: Data) -> Bool {
        names.contains { data.range(of: $0) != nil } || hasExifWithPlace(data)
    }

    /// In the head of a film, where no pixels are.
    static func stand(inHead data: Data) -> Bool {
        shortNames.contains { data.range(of: $0) != nil } || stand(in: data)
    }

    /// More entries than all notes of a file have: made to cost its time.
    private static let mostEntries = 100_000

    /// The first directory stands right behind the start, as every camera writes it: four bytes alone would be found
    /// in pixels by chance.
    private static func hasExifWithPlace(_ data: Data) -> Bool {
        var entries = 0
        for (mark, isBig) in [(Data("MM\0*\0\0\0\u{8}".utf8), true), (Data("II*\0\u{8}\0\0\0".utf8), false)] {
            var from = data.startIndex
            while let found = data.range(of: mark, in: from..<data.endIndex) {
                if mayHavePlace(data[found.lowerBound...], isBig, &entries) { return true }
                from = found.upperBound
            }
        }
        return false
    }

    /// Goes through the directories of an Exif. One that is not understood may have a place.
    private static func mayHavePlace(_ exif: Data, _ isBig: Bool, _ entries: inout Int) -> Bool {
        func number(_ at: Int, _ count: Int) -> Int? {
            var file = Cursor(exif)
            guard file.skip(at) else { return nil }
            return isBig ? file.big(count) : file.little(count)
        }
        var next = number(4, 4)
        for _ in 0..<8 {
            guard let start = next, let count = number(start, 2) else { return true }
            entries += count
            guard entries <= mostEntries else { return true }
            for entry in 0..<count {
                guard let tag = number(start + 2 + 12 * entry, 2), tag != 0x8825 else { return true }
            }
            next = number(start + 2 + 12 * count, 4)
            if next == 0 { return false }
        }
        return true
    }
}
