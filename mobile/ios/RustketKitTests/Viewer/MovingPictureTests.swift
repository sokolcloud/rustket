import Foundation
import RustketCore
import XCTest

@testable import RustketKit

final class MovingPictureTests: XCTestCase {
    private typealias B = PictureBytes

    private func plays(_ file: Data) -> Bool { MovingPicture(file)?.plays == true }

    func testMoreThanOnePictureMoves() {
        XCTAssertTrue(plays(B.gif(frames: 2)))
        XCTAssertFalse(plays(B.gif(frames: 1)))
        XCTAssertTrue(plays(B.png(frames: 3)))
        XCTAssertFalse(plays(B.png(frames: 1)))
        XCTAssertNil(MovingPicture(B.png(frames: nil)))
        XCTAssertTrue(plays(B.webP(frames: 2)))
        XCTAssertFalse(plays(B.webP(frames: 1)))
        XCTAssertNil(MovingPicture(B.webP(frames: 2, flags: 0)))
        XCTAssertNil(MovingPicture(Data([0xFF, 0xD8, 0xFF, 0xE0])))
        XCTAssertNil(MovingPicture(Data()))
    }

    func testWhatTheFilesSay() {
        let gif = MovingPicture(B.gif(frames: 3, canvas: (40, 30), frame: [10, 5, 30, 25], time: 7, again: 4))
        XCTAssertEqual(gif.map { [$0.width, $0.height, $0.frames, $0.runs] }, [40, 30, 3, 5])
        XCTAssertEqual(gif?.pauses, [70, 70, 70])
        XCTAssertEqual(MovingPicture(B.gif(frames: 2))?.runs, 0)
        XCTAssertEqual(MovingPicture(B.gif(frames: 2, again: nil))?.runs, 1)
        let png = MovingPicture(B.png(frames: 2, canvas: (40, 30), frame: [10, 5, 30, 25], time: (1, 4), runs: 6))
        XCTAssertEqual(png.map { [$0.width, $0.height, $0.frames, $0.runs] }, [40, 30, 2, 6])
        XCTAssertEqual(png?.pauses, [250, 250])
        XCTAssertEqual(MovingPicture(B.png(frames: 2, time: (30, 0)))?.pauses, [300, 300], "hundredths")
        XCTAssertEqual(MovingPicture(B.png(frames: 2, startsBehindTheFirst: true))?.frames, 2)
        let webP = MovingPicture(
            B.webP(frames: 2, canvas: (40, 30), frame: [10, 6, 30, 24], time: 70_000, runs: 3))
        XCTAssertEqual(webP.map { [$0.width, $0.height, $0.frames, $0.runs] }, [40, 30, 2, 3])
        XCTAssertEqual(webP?.pauses, [70_000, 70_000])
    }

    func testTheShortestTimes() {
        let cases: [(MovingPicture.Kind, [Int], [Int])] = [
            (.gif, [0, 10, 19, 20, 30], [100, 100, 100, 20, 30]),
            (.webP, [0, 1, 19, 20, 33], [100, 100, 100, 20, 33]),
            (.png, [0, 10, 20, 49, 50, 60], [50, 50, 50, 50, 50, 60]),
        ]
        for (kind, asked, stands) in cases {
            XCTAssertEqual(asked.map { MovingPicture.pause($0, kind) }, stands, "\(kind)")
        }
        XCTAssertEqual(MovingPicture(B.gif(frames: 1, time: 1))?.pauses, [100])
        XCTAssertEqual(MovingPicture(B.png(frames: 1, time: (1, 100)))?.pauses, [50])
        XCTAssertEqual(MovingPicture(B.webP(frames: 1, time: 5))?.pauses, [100])
    }

    func testAFileHasALimit() {
        let file = B.gif(frames: 2)
        XCTAssertNotNil(MovingPicture(file + Data(count: MovingPicture.mostBytes - file.count)))
        XCTAssertNil(MovingPicture(file + Data(count: MovingPicture.mostBytes - file.count + 1)))
    }

    /// The system reads such a file in its own way, or not at all.
    func testPartsInAWrongOrderAreBroken() {
        func file(_ numbers: [Int], _ last: Data) -> Data {
            let head = B.png + B.chunk("IHDR", B.big(4) + B.big(4) + Data([8, 6, 0, 0, 0]))
            func control(_ number: Int) -> Data {
                B.chunk(
                    "fcTL",
                    B.big(number) + B.big(1) + B.big(1) + Data(count: 8) + B.big(1, 2) + B.big(10, 2) + Data(count: 2))
            }
            return head + B.chunk("acTL", B.big(2) + B.big(0)) + control(numbers[0]) + B.chunk("IDAT", Data(count: 9))
                + control(numbers[1]) + last + B.chunk("IEND", Data())
        }
        let pixels = B.chunk("fdAT", B.big(2) + Data(count: 9))
        XCTAssertEqual(MovingPicture(file([0, 1], pixels))?.frames, 2)
        for numbers in [[1, 1], [0, 0], [0, 2]] { XCTAssertNil(MovingPicture(file(numbers, pixels)), "\(numbers)") }
        XCTAssertNil(MovingPicture(file([0, 1], B.chunk("fdAT", B.big(3) + Data(count: 9)))))
        XCTAssertNil(MovingPicture(file([0, 1], B.chunk("IDAT", Data(count: 9)))), "the second one has its own kind")
    }

    /// Its notes stand behind the only frame.
    func testNotesBehindAFrameAreNoFrame() {
        let one = MovingPicture(B.webP(frames: 1, tail: B.part("EXIF", Data(count: 41))))
        XCTAssertEqual(one?.frames, 1)
        XCTAssertEqual(one?.plays, false)
    }

    func testTheCanvasHasALimit() {
        XCTAssertEqual(MovingPicture.mostPixels, 2000 * 2000)
        let files: [((Int, Int)) -> Data] = [
            { B.gif(frames: 2, canvas: $0) }, { B.png(frames: 2, canvas: $0) }, { B.webP(frames: 2, canvas: $0) },
        ]
        for (index, file) in files.enumerated() {
            XCTAssertTrue(plays(file((2000, 2000))), "\(index)")
            XCTAssertFalse(plays(file((2001, 2000))), "\(index)")
            XCTAssertFalse(plays(file((65535, 65535))), "\(index)")
        }
        XCTAssertFalse(plays(B.png(frames: 2, canvas: (-1, -1))))
        XCTAssertFalse(plays(B.gif(frames: 2, canvas: (0, 0))))
    }

    // What a still is refused for, a frame is too. The first frame is a still then, and stands.

    func testAFrameWithoutLossHasNoMoreThan512PixelsASide() {
        func file(_ sides: (Int, Int), alpha: UInt8? = nil, isExact: Bool = false) -> Data {
            let frame = [0, 0, sides.0, sides.1]
            return B.webP(frames: 2, canvas: (1200, 1200), frame: frame, isExact: isExact, alpha: alpha)
        }
        XCTAssertTrue(plays(file((512, 512), isExact: true)))
        XCTAssertTrue(plays(file((1024, 256), isExact: true)))
        XCTAssertNil(MovingPicture(file((514, 514), isExact: true)))
        XCTAssertNil(MovingPicture(file((1024, 1024), isExact: true)))
        // An alpha that is packed is such a picture; one that is not costs its bytes.
        XCTAssertTrue(plays(file((512, 512), alpha: 1)))
        XCTAssertNil(MovingPicture(file((514, 514), alpha: 1)))
        XCTAssertNil(MovingPicture(file((1024, 1024), alpha: 0x11)))
        XCTAssertTrue(plays(file((1024, 1024), alpha: 0x10)))
        XCTAssertTrue(plays(file((1024, 1024))))
        XCTAssertNotNil(PictureFile(file((1024, 1024), alpha: 1)))
    }

    func testAFrameOfAGIFHasNoMoreThanTwoMegabytes() {
        /// The blocks of the frame, 255 bytes each, stand behind an end that they do not change.
        func file(_ blocks: Int) -> Data {
            let one = B.gif(frames: 1)
            let long = B.gif(frames: 1, again: nil).dropFirst(25).dropLast(2)
            return one.dropLast() + long + B.times(Data([255]) + Data(count: 255), blocks) + Data([0, 0x3B])
        }
        let most = PictureFile.mostGIF / 256
        XCTAssertTrue(plays(file(most - 1)))
        XCTAssertNil(MovingPicture(file(most + 1)))
        XCTAssertEqual(PictureFile(file(most + 1))?.kind, .gif)
    }

    func testThePackedTextsOfAPNGHaveALimit() throws {
        let whole = B.png(frames: 2)
        let at = try XCTUnwrap(whole.range(of: Data("acTL".utf8))).lowerBound - 4
        func file(_ name: String, _ parts: Int, _ length: Int) -> Data {
            whole[..<at] + B.times(B.chunk(name, Data(count: length)), parts) + whole[at...]
        }
        let most = PictureFile.mostPacked
        for name in ["zTXt", "iTXt", "iCCP"] {
            XCTAssertTrue(plays(file(name, 4, most / 4)), name)
            XCTAssertNil(MovingPicture(file(name, 4, most / 4 + 1)), name)
        }
        XCTAssertTrue(plays(file("tEXt", 1, 4 * most)), "nothing is unpacked")
        XCTAssertEqual(PictureFile(file("zTXt", 1, 2 * most))?.kind, .png)
    }

    func testAFrameOutsideTheCanvasIsBroken() {
        for frame in [[0, 0, 5, 4], [0, 0, 4, 5], [2, 0, 3, 1], [0, 4, 1, 1], [0, 0, 65535, 65535]] {
            XCTAssertNil(MovingPicture(B.gif(frames: 2, canvas: (4, 4), frame: frame)), "\(frame)")
            XCTAssertNil(MovingPicture(B.png(frames: 2, canvas: (4, 4), frame: frame)), "\(frame)")
            // It has fewer bits for them.
            let sides = frame.map { min($0, 16383) }
            XCTAssertNil(MovingPicture(B.webP(frames: 2, canvas: (4, 4), frame: sides)), "\(frame)")
        }
        XCTAssertNil(MovingPicture(B.gif(frames: 2, frame: [0, 0, 0, 1])))
        // The frame is small, and the picture in it is not.
        XCTAssertNil(MovingPicture(B.webP(frames: 2, own: (16383, 16383))))
    }

    func testWhatIsClaimedCountsForNothing() {
        XCTAssertNil(MovingPicture(B.png(frames: 2, claimed: 1_000_000)))
        XCTAssertNil(MovingPicture(B.png(frames: 3, claimed: 2)))
    }

    func testTheCountEndsBehindTheMost() {
        let most = MovingPicture.mostFrames
        let files: [(Int) -> Data] = [{ B.gif(frames: $0) }, { B.png(frames: $0) }, { B.webP(frames: $0) }]
        for (index, file) in files.enumerated() {
            XCTAssertTrue(plays(file(most)), "\(index)")
            let more = MovingPicture(file(most + 500))
            XCTAssertEqual(more?.frames, most + 1, "\(index)")
            XCTAssertEqual(more?.plays, false, "\(index)")
        }
        let million = B.gif(frames: 1_000_000)
        let began = ContinuousClock.now
        XCTAssertFalse(plays(million))
        XCTAssertLessThan(began.duration(to: .now), .seconds(1))
    }

    /// Each costs its time, however few bytes it has.
    func testTooManyPartsAreBroken() {
        let head = B.gif(frames: 1).dropLast()
        let blocks = head + Data([0x21, 0xFE]) + B.times(Data([1, 7]), 8 << 20) + Data([0, 0x3B])
        let notes = head + B.times(Data([0x21, 0xF9, 4, 0, 0, 0, 0, 0]), 2 << 20) + Data([0x3B])
        for file in [blocks, notes] {
            let began = ContinuousClock.now
            XCTAssertNil(MovingPicture(file))
            XCTAssertLessThan(began.duration(to: .now), .seconds(20))
        }
        XCTAssertNotNil(MovingPicture(head + Data([0x21, 0xFE]) + B.times(Data([1, 7]), 1000) + Data([0, 0x3B])))
        XCTAssertNil(MovingPicture(Data(count: MovingPicture.mostBytes + 1)))
    }

    func testOneThatIsCutOffIsBroken() {
        for (index, file) in [B.gif(frames: 2), B.png(frames: 2), B.webP(frames: 2)].enumerated() {
            XCTAssertTrue(plays(file))
            for length in 0..<file.count {
                XCTAssertNil(MovingPicture(Data(file.prefix(length))), "\(index), \(length) bytes")
            }
            // What stands behind the end is nobody's.
            XCTAssertTrue(plays(file + Data(count: 9)), "\(index)")
            var seed: UInt32 = 7
            for _ in 0..<2000 {
                var broken = file
                for _ in 0..<3 {
                    seed = seed &* 1_664_525 &+ 1_013_904_223
                    broken[Int(seed >> 8) % broken.count] = UInt8(truncatingIfNeeded: seed >> 3)
                }
                _ = MovingPicture(broken)
            }
        }
        // A chunk that says it is longer than any file.
        XCTAssertNil(MovingPicture(B.png + B.big(-1) + Data("tEXt".utf8)))
    }

    func testPartsOfAPNGInAWrongOrderAreBroken() {
        let whole = B.png(frames: 2)
        func without(_ name: String) throws -> Data {
            let at = try XCTUnwrap(whole.range(of: Data(name.utf8))).lowerBound - 4
            let length = whole[at..<at + 4].reduce(0) { $0 << 8 | Int($1) }
            return whole[..<at] + whole[(at + length + 12)...]
        }
        for name in ["acTL", "fcTL", "fdAT", "IDAT", "IEND"] {
            XCTAssertNil(try MovingPicture(without(name)), name)
        }
    }

    func testNotByItselfWithReducedMotion() {
        XCTAssertTrue(MovingPicture.startsAlone(reducesMotion: false))
        XCTAssertFalse(MovingPicture.startsAlone(reducesMotion: true))
        XCTAssertEqual(MovingPicture.button(isPlaying: true), L10n.mobile_viewer_pause)
        XCTAssertEqual(MovingPicture.button(isPlaying: false), L10n.mobile_viewer_play)
    }
}
