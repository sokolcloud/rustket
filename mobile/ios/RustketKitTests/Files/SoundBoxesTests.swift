import Foundation
import XCTest

@testable import RustketKit

/// Which files the system is not asked to read as a sound.
final class SoundBoxesTests: XCTestCase {
    private var file: URL!

    override func setUp() async throws {
        file = FileManager.default.temporaryDirectory.appendingPathComponent("boxes-\(UUID().uuidString)")
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: file) }

    /// `size`: what its header says; `isLong`: in eight bytes more.
    private static func box(_ name: String, body: Int = 0, size: UInt64? = nil, isLong: Bool = false) -> Data {
        let size = size ?? UInt64(body + (isLong ? 16 : 8))
        func bytes(_ number: UInt64, _ count: Int) -> [UInt8] {
            (0..<count).reversed().map { UInt8(truncatingIfNeeded: number >> (8 * $0)) }
        }
        return Data(bytes(isLong ? 1 : size, 4) + Array(name.utf8) + (isLong ? bytes(size, 8) : []))
            + Data(count: body)
    }

    private static func many(_ count: Int, _ box: Data) -> Data {
        var all = Data(capacity: count * box.count)
        for _ in 0..<count { all.append(box) }
        return all
    }

    private func areFew(_ parts: Data...) throws -> Bool {
        try parts.reduce(Data(), +).write(to: file)
        return SoundBoxes.areFew(file.path)
    }

    func testSoManyFragmentsAreNoSound() throws {
        let start = Self.box("ftyp", body: 12) + Self.box("moov", body: 300)
        let most = SoundBoxes.mostFragments
        let pair = Self.box("moof") + Self.box("mdat", body: 1)
        XCTAssertEqual(most, 8192)
        XCTAssertTrue(try areFew(start, Self.many(most, pair)))
        XCTAssertFalse(try areFew(start, Self.many(most + 1, pair)))
        XCTAssertFalse(try areFew(start, Self.many(most + 1, Self.box("moof", isLong: true))))
        XCTAssertTrue(try areFew(start, Self.many(most + 1, Self.box("free"))), "others cost little")
    }

    func testTheWalkEnds() throws {
        XCTAssertTrue(try areFew(Self.many(SoundBoxes.most, Self.box("free"))))
        XCTAssertFalse(try areFew(Self.many(SoundBoxes.most + 1, Self.box("free"))))
    }

    func testASizeThatIsWrongEndsIt() throws {
        let many = Self.many(SoundBoxes.mostFragments + 1, Self.box("moof"))
        for size in [0, 2, 7, UInt64(UInt32.max)] {
            XCTAssertTrue(try areFew(Self.box("free", size: size), many), "\(size)")
        }
        for size in [0, 15, UInt64.max, UInt64.max - 8] {
            XCTAssertTrue(try areFew(Self.box("free", size: size, isLong: true), many), "\(size), long")
        }
        XCTAssertFalse(try areFew(Self.box("free"), many))
    }

    func testWhatIsNoMP4IsLeftToTheSystem() throws {
        XCTAssertTrue(SoundBoxes.areFew(file.path), "it is not there")
        for bytes in [[], [0], Array("RIFF1234WAVEfmt ".utf8), Array("ID3".utf8) + [4, 0, 0, 0, 0, 0, 0]] as [[UInt8]] {
            XCTAssertTrue(try areFew(Data(bytes)), "\(bytes.count)")
        }
        XCTAssertTrue(try areFew(Data([0, 0, 0, 1]) + Data("moof".utf8)), "cut off in its header")
    }

    /// Boxes of 3 GB, of which nothing stands on the disk.
    func testOnlyTheHeadersAreRead() throws {
        let body: UInt64 = 3 << 30
        try Self.box("mdat", size: body + 8).write(to: file)
        let handle = try FileHandle(forWritingTo: file)
        defer { try? handle.close() }
        try handle.seek(toOffset: body + 8)
        try handle.write(contentsOf: Self.many(SoundBoxes.mostFragments + 1, Self.box("moof")))
        XCTAssertFalse(SoundBoxes.areFew(file.path))
    }
}
