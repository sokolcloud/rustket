import Foundation

/// Looks for a place in bytes that no walk of ours takes apart. It may find one that is none, never the other way
/// round for what cameras and phones write: the names of the words, not their values.
enum PlaceWords {
    /// Of Exif as XMP tells it, of a film's old and new way, and the words for a city or a country.
    private static let names =
        [
            ":GPS", "GPSL", ":City", ":State", ":Country", ":Location", ":Sublocation", ":ProvinceState",
            ":WorldRegion", "quicktime.location", "loci",
        ].map { Data($0.utf8) } + [Data([0xA9]) + Data("xyz".utf8)]
    /// Too short to look for between pixels.
    private static let shortNames = ["GPS", "gps", "location", "gpmd", "camm", "XMP_"].map { Data($0.utf8) }

    static func stand(in data: Data) -> Bool {
        names.contains { data.range(of: $0) != nil } || hasExifWithPlace(data)
    }

    /// In the head of a film, where no pixels are.
    static func stand(inHead data: Data) -> Bool {
        shortNames.contains { data.range(of: $0) != nil } || stand(in: data)
    }

    private static func hasExifWithPlace(_ data: Data) -> Bool {
        for (mark, isBig) in [(Data("MM\0*".utf8), true), (Data("II*\0".utf8), false)] {
            var from = data.startIndex
            while let found = data.range(of: mark, in: from..<data.endIndex) {
                if mayHavePlace(data[found.lowerBound...], isBig) { return true }
                from = found.upperBound
            }
        }
        return false
    }

    /// Goes through the directories of an Exif. One that is not understood may have a place.
    private static func mayHavePlace(_ exif: Data, _ isBig: Bool) -> Bool {
        func number(_ at: Int, _ count: Int) -> Int? {
            var file = Cursor(exif)
            guard file.skip(at) else { return nil }
            return isBig ? file.big(count) : file.little(count)
        }
        var next = number(4, 4)
        for _ in 0..<8 {
            guard let start = next, let count = number(start, 2) else { return true }
            for entry in 0..<count {
                guard let tag = number(start + 2 + 12 * entry, 2), tag != 0x8825 else { return true }
            }
            next = number(start + 2 + 12 * count, 4)
            if next == 0 { return false }
        }
        return true
    }
}
