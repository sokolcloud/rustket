import Foundation

/// The boxes at the top of an MP4, by their headers alone: how long the system would read it as a sound.
public enum SoundBoxes {
    /// The system's time grows with the square of the number of `moof`: 0.2 s for so many, 22 s for five times as many.
    static let mostFragments = 8192
    /// Of any kind.
    static let most = 8 * mostFragments

    /// False: the system is not to be asked for it. True also for a file that is no MP4.
    public static func areFew(_ path: String) -> Bool {
        guard let file = FileHandle(forReadingAtPath: path) else { return true }
        defer { try? file.close() }
        guard let end = try? file.seekToEnd() else { return true }
        var (at, boxes, fragments) = (UInt64(0), 0, 0)
        while end - at >= 8 {
            guard (try? file.seek(toOffset: at)) != nil, let read = try? file.read(upToCount: 16), read.count >= 8
            else { return true }
            let head = [UInt8](read)
            var (size, least) = (number(head[0..<4]), UInt64(8))
            if size == 1, head.count == 16 { (size, least) = (number(head[8...]), 16) }
            // Also the one that goes on to the end, whose size is 0.
            guard size >= least, size <= end - at else { return true }
            boxes += 1
            if head[4..<8].elementsEqual("moof".utf8) { fragments += 1 }
            guard boxes <= most, fragments <= mostFragments else { return false }
            at += size
        }
        return true
    }

    private static func number(_ bytes: ArraySlice<UInt8>) -> UInt64 { bytes.reduce(0) { $0 << 8 | UInt64($1) } }
}
