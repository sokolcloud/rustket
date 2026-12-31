#if canImport(ImageIO) && canImport(AVFoundation)
    import CoreGraphics
    import Foundation
    import ImageIO
    import XCTest

    @testable import RustketKit

    /// Files that the system can read, and what became of them.
    class PhotoPlaceTestCase: XCTestCase {
        private(set) var folder = URL(fileURLWithPath: "/")
        private(set) var out = URL(fileURLWithPath: "/")

        override func setUpWithError() throws {
            folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            out = folder.appendingPathComponent("out")
            try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        }

        override func tearDownWithError() throws { try FileManager.default.removeItem(at: folder) }

        /// Its name says nothing of what it is.
        func write(_ data: Data) throws -> URL {
            let file = folder.appendingPathComponent(UUID().uuidString + ".txt")
            try data.write(to: file)
            return file
        }

        func made() throws -> [String] { try FileManager.default.contentsOfDirectory(atPath: out.path) }

        /// Cleans the file and looks at what every way has in common.
        @discardableResult
        func clean(
            _ data: Data, _ what: String = "", line: UInt = #line
        ) async throws -> (file: CleanFile, data: Data) {
            let from = try write(data)
            let file = try await PhotoPlace.clean(from, into: out)
            let new = try Data(contentsOf: file.url)
            XCTAssertEqual(try Data(contentsOf: from), data, "\(what): the chosen file is as it was", line: line)
            XCTAssertEqual(try made(), [file.url.lastPathComponent], "\(what): one file", line: line)
            XCTAssertEqual(file.url.pathExtension, file.fileExtension, what, line: line)
            XCTAssertEqual(PictureParts.left(in: new), [], what, line: line)
            try FileManager.default.removeItem(at: file.url)
            return (file, new)
        }

        func error(_ data: Data) async throws -> PlaceError? {
            let from = try write(data)
            do {
                let file = try await PhotoPlace.clean(from, into: out)
                try FileManager.default.removeItem(at: file.url)
                return nil
            } catch {
                XCTAssertEqual(try made(), [])
                return try XCTUnwrap(error as? PlaceError)
            }
        }

        /// Not the same on both sides, in no direction.
        func image(
            _ width: Int = 64, _ height: Int = 40, space: CGColorSpace? = CGColorSpace(name: CGColorSpace.displayP3),
            alpha: CGImageAlphaInfo = .noneSkipLast
        ) throws -> CGImage {
            let context = try XCTUnwrap(
                CGContext(
                    data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                    space: try XCTUnwrap(space), bitmapInfo: alpha.rawValue))
            context.setFillColor(gray: 0.7, alpha: 1)
            context.fill(CGRect(x: 0, y: 0, width: width, height: height / 2))
            context.setFillColor(gray: 0.3, alpha: 1)
            context.fill(CGRect(x: 0, y: 0, width: width / 4, height: height))
            return try XCTUnwrap(context.makeImage())
        }

        func encoded(_ image: CGImage, _ type: String, _ options: [CFString: Any] = [:]) throws -> Data {
            let data = NSMutableData()
            let to = try XCTUnwrap(CGImageDestinationCreateWithData(data, type as CFString, 1, nil))
            CGImageDestinationAddImage(to, image, options as CFDictionary)
            XCTAssertTrue(CGImageDestinationFinalize(to))
            return data as Data
        }

        func decoded(_ data: Data) throws -> CGImage {
            let source = try XCTUnwrap(CGImageSourceCreateWithData(data as CFData, nil))
            return try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        }

        func properties(_ data: Data) throws -> [CFString: Any] {
            let source = try XCTUnwrap(CGImageSourceCreateWithData(data as CFData, nil))
            return try XCTUnwrap(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any])
        }

        /// Bit for bit, with the turn and the colours.
        func checkSamePicture(_ old: Data, _ new: Data, _ what: String = "", line: UInt = #line) throws {
            let (one, other) = (try decoded(old), try decoded(new))
            XCTAssertEqual([one.width, one.height], [other.width, other.height], what, line: line)
            XCTAssertTrue(one.dataProvider?.data == other.dataProvider?.data, "\(what): the pixels", line: line)
            XCTAssertTrue(one.colorSpace == other.colorSpace, "\(what): the colours", line: line)
            let (from, to) = (try properties(old), try properties(new))
            for key in [kCGImagePropertyOrientation, kCGImagePropertyProfileName] {
                let (one, other) = (from[key].map { "\($0)" }, to[key].map { "\($0)" })
                XCTAssertTrue((one ?? "1") == (other ?? "1"), "\(what): turn and profile", line: line)
            }
        }
    }
#endif
