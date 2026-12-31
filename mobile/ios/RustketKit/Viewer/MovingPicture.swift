import Foundation
import RustketCore

/// Whether a picture's file moves, by its bytes. Nothing is played here: `PictureFile` has the first frame alone.
public enum MovingPicture {
    /// So much of a file is looked at: a second frame that begins later is not seen.
    static let most = 2 << 20

    /// `start`: of the file; `size`: of all of it.
    static func moves(_ start: Data, size: UInt64) -> Bool {
        let file = Cursor(start.prefix(most))
        return png(file) ?? gif(file) ?? webP(file, size) ?? false
    }

    /// Whether it begins by itself.
    public static func startsAlone(reducesMotion: Bool) -> Bool { !reducesMotion }

    /// What its button says.
    public static func button(isPlaying: Bool) -> LocalizedText {
        isPlaying ? L10n.mobile_viewer_pause : L10n.mobile_viewer_play
    }

    // Each gives nil for a file of another kind.

    /// Its frames are announced before the pixels of the first one.
    private static func png(_ start: Cursor) -> Bool? {
        var file = start
        guard file.byte() == 0x89, file.has("PNG\r\n\u{1A}\n") else { return nil }
        while let length = file.big(4), let name = file.name(), name != "IDAT" {
            if name == "acTL" { return file.big(4).map { $0 > 1 } ?? false }
            guard file.skip(length), file.skip(4) else { return false }
        }
        return false
    }

    private static func gif(_ start: Cursor) -> Bool? {
        var file = start
        guard file.has("GIF87a") || file.has("GIF89a") else { return nil }
        guard file.skip(4), let flags = file.byte(), file.skip(2), file.skip(palette(flags)) else { return false }
        var frames = 0
        while let mark = file.byte() {
            switch mark {
            case 0x21: guard file.skip(1), skipBlocks(&file) else { return false }
            case 0x2C:
                frames += 1
                if frames > 1 { return true }
                guard file.skip(8), let own = file.byte(), file.skip(palette(own)), file.skip(1),
                    skipBlocks(&file)
                else { return false }
            default: return false
            }
        }
        return false
    }

    private static func palette(_ flags: Int) -> Int { flags & 0x80 == 0 ? 0 : 3 << (flags & 7 + 1) }

    private static func skipBlocks(_ file: inout Cursor) -> Bool {
        while let length = file.byte(), file.skip(length) {
            if length == 0 { return true }
        }
        return false
    }

    /// The first frame says its length; what follows it in the file is another one.
    private static func webP(_ start: Cursor, _ size: UInt64) -> Bool? {
        var file = start
        guard file.has("RIFF"), let length = file.little(4), file.has("WEBP") else { return nil }
        let end = min(length + 8, Int(clamping: size))
        guard file.name() == "VP8X", let head = file.little(4), let flags = file.byte(), flags & 0x02 != 0,
            file.skip(head - 1 + head & 1)
        else { return false }
        while let name = file.name(), let part = file.little(4) {
            if name == "ANMF" { return start.left - file.left + part + part & 1 + 8 < end }
            guard file.skip(part), file.skip(part & 1) else { return false }
        }
        return false
    }
}
