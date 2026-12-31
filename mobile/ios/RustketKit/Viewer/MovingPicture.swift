import Foundation
import RustketCore

/// The frames of a GIF, a PNG or a WebP that moves, by a walk over its whole file: what is claimed counts for nothing.
/// Nothing is decoded or played here, and `PictureFile` has the first frame alone.
public struct MovingPicture: Equatable, Sendable {
    /// The canvas, in pixels.
    public let width, height: Int
    /// Counted, and not beyond `mostFrames` + 1.
    public let frames: Int
    /// How often it runs in all; 0: without end.
    public let runs: Int
    /// How long each frame stands, in milliseconds, as the system plays it: no file asks for less than its kind allows.
    public let pauses: [Int]

    static let mostFrames = 2000
    /// The system has the whole canvas in memory some three times, and takes 4 to 8 ms for each million and frame.
    static let mostPixels = 4_000_000
    static let mostBytes = 64 << 20
    /// More parts than any program writes cost their time each.
    static let mostParts = 1_000_000

    /// Whether it may be played. Else its first frame stands.
    public var plays: Bool {
        (2...Self.mostFrames).contains(frames) && width > 0 && height > 0 && width <= Self.mostPixels / height
    }

    /// Nil: a file of another kind, one that says it stands still, or a broken one: cut off, or with a frame that is not
    /// inside the canvas. Also one with a frame that would cost the decoder more than `PictureFile` allows a still. The
    /// sums of a PNG are not looked at.
    init?(_ file: Data) {
        guard file.count <= Self.mostBytes else { return nil }
        let start = Cursor(file)
        guard let walk = Self.gif(start) ?? Self.png(start) ?? Self.webP(start) else { return nil }
        (width, height, frames) = (walk.width, walk.height, walk.pauses.count)
        (runs, pauses) = (walk.runs, walk.pauses)
    }

    /// Whether it begins by itself.
    public static func startsAlone(reducesMotion: Bool) -> Bool { !reducesMotion }

    /// What its button says.
    public static func button(isPlaying: Bool) -> LocalizedText {
        isPlaying ? L10n.mobile_viewer_pause : L10n.mobile_viewer_play
    }

    enum Kind { case gif, png, webP }

    /// How long a frame stands that asks for so many milliseconds. Measured with ImageIO.
    static func pause(_ asked: Int, _ kind: Kind) -> Int {
        switch kind {
        case .gif, .webP: asked < 20 ? 100 : asked
        case .png: max(asked, 50)
        }
    }
}

private struct FrameWalk {
    let kind: MovingPicture.Kind
    let width, height: Int
    var runs = 1
    private(set) var pauses: [Int] = []
    private var parts = 0

    init(_ kind: MovingPicture.Kind, width: Int, height: Int) {
        (self.kind, self.width, self.height) = (kind, width, height)
    }

    var isFull: Bool { pauses.count > MovingPicture.mostFrames }

    /// False: the file has more parts than are looked at.
    mutating func part() -> Bool {
        parts += 1
        return parts <= MovingPicture.mostParts
    }

    /// `pause`: in milliseconds. False: it is not inside the canvas.
    mutating func frame(x: Int, y: Int, width: Int, height: Int, pause: Int) -> Bool {
        guard width > 0, height > 0, x + width <= self.width, y + height <= self.height else { return false }
        pauses.append(MovingPicture.pause(pause, kind))
        return true
    }
}

// Each gives nil for a file of another kind and for a broken one.

extension MovingPicture {
    private static func gif(_ start: Cursor) -> FrameWalk? {
        var file = start
        guard file.has("GIF87a") || file.has("GIF89a"), let width = file.little(2), let height = file.little(2),
            let flags = file.byte(), file.skip(2), file.skip(palette(flags))
        else { return nil }
        var walk = FrameWalk(.gif, width: width, height: height)
        var pause = 0
        while !walk.isFull {
            guard walk.part() else { return nil }
            switch file.byte() {
            case 0x21:
                switch file.byte() {
                case 0xF9:
                    var control = file
                    // Its length, and the flags before the time.
                    guard control.skip(2), let asked = control.little(2) else { return nil }
                    pause = asked * 10
                case 0xFF: if let again = repeats(file) { walk.runs = again == 0 ? 0 : again + 1 }
                case nil: return nil
                default: break
                }
                guard skipBlocks(&file, &walk) else { return nil }
            case 0x2C:
                guard let x = file.little(2), let y = file.little(2), let width = file.little(2),
                    let height = file.little(2), let own = file.byte()
                else { return nil }
                let left = file.left
                guard file.skip(palette(own)), file.skip(1), skipBlocks(&file, &walk),
                    left - file.left <= PictureFile.mostGIF,
                    walk.frame(x: x, y: y, width: width, height: height, pause: pause)
                else { return nil }
                pause = 0
            case 0x3B: return walk
            default: return nil
            }
        }
        return walk
    }

    /// How often it runs once more; 0: without end. Nil: the extension says something else.
    private static func repeats(_ start: Cursor) -> Int? {
        var file = start
        guard file.byte() == 11, file.has("NETSCAPE2.0") || file.has("ANIMEXTS1.0"), file.byte() == 3, file.byte() == 1
        else { return nil }
        return file.little(2)
    }

    private static func palette(_ flags: Int) -> Int { flags & 0x80 == 0 ? 0 : 3 << (flags & 7 + 1) }

    private static func skipBlocks(_ file: inout Cursor, _ walk: inout FrameWalk) -> Bool {
        while walk.part(), let length = file.byte(), file.skip(length) {
            if length == 0 { return true }
        }
        return false
    }

    /// One that claims another number of frames than it has is broken. The first picture is no frame when nothing says
    /// so before it.
    private static func png(_ start: Cursor) -> FrameWalk? {
        var file = start
        guard file.byte() == 0x89, file.has("PNG\r\n\u{1A}\n"), file.big(4) == 13, file.name() == "IHDR",
            let width = file.big(4), let height = file.big(4), file.skip(9)
        else { return nil }
        var walk = FrameWalk(.png, width: width, height: height)
        var claimed: Int?
        var number = 0
        // The last frame has no pixels yet.
        var isEmpty = false
        var hasPixels = false
        var packed = 0
        while !walk.isFull {
            guard walk.part(), let length = file.big(4), let name = file.name(), let body = file.take(length),
                file.skip(4)
            else { return nil }
            var part = Cursor(body)
            if name == "fcTL" || name == "fdAT" {
                guard claimed != nil, part.big(4) == number else { return nil }
                number += 1
            }
            switch name {
            case "acTL":
                guard claimed == nil, !hasPixels, let frames = part.big(4), let runs = part.big(4) else { return nil }
                (claimed, walk.runs) = (frames, runs)
            case "fcTL":
                guard !isEmpty, let width = part.big(4), let height = part.big(4), let x = part.big(4),
                    let y = part.big(4), let time = part.big(2), let parts = part.big(2),
                    walk.frame(
                        x: x, y: y, width: width, height: height, pause: time * 1000 / (parts == 0 ? 100 : parts))
                else { return nil }
                isEmpty = true
            case "IDAT":
                // Nothing says that it moves.
                guard claimed != nil, !hasPixels || !isEmpty else { return nil }
                (hasPixels, isEmpty) = (true, false)
            case "fdAT":
                guard hasPixels, !walk.pauses.isEmpty else { return nil }
                isEmpty = false
            case "zTXt", "iTXt", "iCCP":
                packed += length
                guard packed <= PictureFile.mostPacked else { return nil }
            case "IEND": return hasPixels && !isEmpty && claimed == walk.pauses.count ? walk : nil
            default: break
            }
        }
        return walk
    }

    private static func webP(_ start: Cursor) -> FrameWalk? {
        var file = start
        guard file.has("RIFF"), let length = file.little(4), let body = file.take(length) else { return nil }
        file = Cursor(body)
        guard file.has("WEBP"), file.name() == "VP8X", file.little(4) == 10, let flags = file.byte(), flags & 0x02 != 0,
            file.skip(3), let width = file.little(3), let height = file.little(3)
        else { return nil }
        var walk = FrameWalk(.webP, width: width + 1, height: height + 1)
        var isBegun = false
        while !walk.isFull, file.left > 0 {
            guard walk.part(), let name = file.name(), let length = file.little(4), let body = file.take(length) else {
                return nil
            }
            // Some programs leave out the last byte that fills up.
            if length % 2 == 1, file.left > 0 { _ = file.skip(1) }
            var part = Cursor(body)
            switch name {
            case "ANIM":
                guard part.skip(4), let runs = part.little(2) else { return nil }
                (walk.runs, isBegun) = (runs, true)
            case "ANMF":
                guard isBegun, let x = part.little(3), let y = part.little(3), let width = part.little(3),
                    let height = part.little(3), let pause = part.little(3), part.skip(1),
                    pixels(part, &walk) == [width + 1, height + 1],
                    walk.frame(x: 2 * x, y: 2 * y, width: width + 1, height: height + 1, pause: pause)
                else { return nil }
            default: break
            }
        }
        return walk
    }

    /// The sides of the picture in a frame, as its decoder reads them. Nil also for one that takes too much memory.
    private static func pixels(_ frame: Cursor, _ walk: inout FrameWalk) -> [Int]? {
        var file = frame
        var isPacked = false
        while walk.part(), let name = file.name(), let length = file.little(4), let body = file.take(length) {
            var part = Cursor(body)
            switch name {
            case "VP8 ":
                guard part.skip(3), part.big(3) == 0x9D012A, let width = part.little(2), let height = part.little(2)
                else { return nil }
                let sides = [width & 0x3FFF, height & 0x3FFF]
                return !isPacked || PictureFile.fits(sides[0], sides[1], PictureFile.exactWebP) ? sides : nil
            case "VP8L":
                guard part.byte() == 0x2F, let both = part.little(4) else { return nil }
                let sides = [both & 0x3FFF + 1, both >> 14 & 0x3FFF + 1]
                return PictureFile.fits(sides[0], sides[1], PictureFile.exactWebP) ? sides : nil
            case "ALPH": isPacked = isPacked || body.first.map(PictureFile.isPacked) == true
            default: break
            }
            if length % 2 == 1 { _ = file.skip(1) }
        }
        return nil
    }
}
