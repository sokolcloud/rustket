#if canImport(ImageIO) && canImport(AVFoundation)
    import AVFoundation
    import XCTest

    @testable import RustketKit

    /// Films of a third of a second, made here.
    final class FilmPlaceTests: PhotoPlaceTestCase {
        private let place = "+38.7200-009.1400/"
        private let maker = "Trial"

        /// `track`: a name under which a place is noted for each moment.
        private func film(_ type: AVFileType, track: String? = nil) async throws -> URL {
            let file = folder.appendingPathComponent(UUID().uuidString + ".film")
            let writer = try AVAssetWriter(outputURL: file, fileType: type)
            let words: [AVMetadataIdentifier] = [
                .quickTimeMetadataLocationISO6709, .quickTimeUserDataLocationISO6709, .identifier3GPUserDataLocation,
            ]
            let utf8 = kCMMetadataBaseDataType_UTF8 as String
            writer.metadata = words.map { item($0, utf8) } + [item(.quickTimeMetadataMake, utf8, maker)]
            let settings: [String: Any] = [
                AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 320, AVVideoHeightKey: 240,
            ]
            let video = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
            video.transform = CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: 240, ty: 0)
            let frames = AVAssetWriterInputPixelBufferAdaptor(
                assetWriterInput: video,
                sourcePixelBufferAttributes: [
                    kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
                    kCVPixelBufferWidthKey as String: 320, kCVPixelBufferHeightKey as String: 240,
                ])
            writer.add(video)
            let kind = kCMMetadataDataType_QuickTimeMetadataLocation_ISO6709 as String
            let places = try track.map { try notes($0, kind) }
            if let places { writer.add(places.assetWriterInput) }
            XCTAssertTrue(writer.startWriting())
            writer.startSession(atSourceTime: .zero)
            if let places, let track {
                let range = CMTimeRange(start: .zero, duration: CMTime(value: 10, timescale: 30))
                let item = item(AVMetadataIdentifier(rawValue: track), kind)
                XCTAssertTrue(places.append(AVTimedMetadataGroup(items: [item], timeRange: range)))
                places.assetWriterInput.markAsFinished()
            }
            for number in 0..<10 {
                while !video.isReadyForMoreMediaData { try await Task.sleep(for: .milliseconds(2)) }
                var buffer: CVPixelBuffer?
                CVPixelBufferPoolCreatePixelBuffer(nil, try XCTUnwrap(frames.pixelBufferPool), &buffer)
                frames.append(try XCTUnwrap(buffer), withPresentationTime: CMTime(value: Int64(number), timescale: 30))
            }
            video.markAsFinished()
            await writer.finishWriting()
            XCTAssertEqual(writer.status, .completed)
            return file
        }

        private func item(_ name: AVMetadataIdentifier, _ type: String, _ value: String? = nil) -> AVMetadataItem {
            let item = AVMutableMetadataItem()
            item.identifier = name
            item.dataType = type
            item.value = (value ?? place) as NSString
            return item
        }

        private func notes(_ name: String, _ type: String) throws -> AVAssetWriterInputMetadataAdaptor {
            let key = kCMMetadataFormatDescriptionMetadataSpecificationKey_Identifier
            let kind = kCMMetadataFormatDescriptionMetadataSpecificationKey_DataType
            var format: CMFormatDescription?
            CMMetadataFormatDescriptionCreateWithMetadataSpecifications(
                allocator: nil, metadataType: kCMMetadataFormatType_Boxed,
                metadataSpecifications: [[key: name, kind: type]] as CFArray, formatDescriptionOut: &format)
            let input = AVAssetWriterInput(
                mediaType: .metadata, outputSettings: nil, sourceFormatHint: try XCTUnwrap(format))
            return AVAssetWriterInputMetadataAdaptor(assetWriterInput: input)
        }

        func testAFilmLosesItsPlaceWhereverItStands() async throws {
            let innocent = "mdta/com.apple.quicktime.video-orientation"
            let films: [(AVFileType, String?, String)] = [
                (.mov, nil, "video/quicktime"), (.mp4, nil, "video/mp4"),
                (.mov, AVMetadataIdentifier.quickTimeMetadataLocationISO6709.rawValue, "video/quicktime"),
                (.mov, "mdta/com.example.where", "video/quicktime"),
                // Places under a name of another thing: the system lets them through.
                (.mov, innocent, "video/quicktime"),
            ]
            for (type, track, mime) in films {
                let from = try await film(type, track: track)
                let old = try Data(contentsOf: from)
                XCTAssertFalse(try FilmWalk.hasNoPlace(from), mime)
                XCTAssertTrue(PlaceWords.stand(inHead: old), mime)
                let made = try await PhotoPlace.clean(from, into: out)
                XCTAssertEqual([made.type, made.fileExtension], [mime, mime == "video/mp4" ? "mp4" : "mov"])
                XCTAssertEqual([made.width, made.height], [240, 320], "as it is shown")
                XCTAssertEqual(try self.made(), [made.url.lastPathComponent])
                XCTAssertEqual(try Data(contentsOf: from), old)
                XCTAssertNil(try Data(contentsOf: made.url).range(of: Data("+38.72".utf8)), mime)
                if type == .mov {
                    // Who writes the pictures and the sound alone writes no words.
                    let isMakerNamed = try Data(contentsOf: made.url).range(of: Data(maker.utf8)) != nil
                    XCTAssertEqual(isMakerNamed, track != innocent, "written once")
                }
                let turn = try await AVURLAsset(url: made.url).loadTracks(withMediaType: .video).first?
                    .load(.preferredTransform)
                XCTAssertEqual(turn?.b, 1, "the turn")
                let same = try await samples(from) == samples(made.url)
                XCTAssertTrue(same, "\(mime): the same pictures")
                try FileManager.default.removeItem(at: made.url)
            }
        }

        /// The pictures as they are compressed, with their times.
        private func samples(_ file: URL) async throws -> [Data] {
            let film = AVURLAsset(url: file, options: [AVURLAssetOverrideMIMETypeKey: "video/quicktime"])
            let track = try await film.loadTracks(withMediaType: .video).first
            let reader = try AVAssetReader(asset: film)
            let output = AVAssetReaderTrackOutput(track: try XCTUnwrap(track), outputSettings: nil)
            reader.add(output)
            XCTAssertTrue(reader.startReading())
            var all: [Data] = []
            while let sample = output.copyNextSampleBuffer() {
                guard let block = CMSampleBufferGetDataBuffer(sample) else { continue }
                let time = CMSampleBufferGetPresentationTimeStamp(sample)
                all.append(Data("\(Int(time.seconds * 600))".utf8) + (try block.dataBytes()))
            }
            XCTAssertFalse(all.isEmpty)
            return all
        }

        func testAFilmOnTheWayIsCancelled() async throws {
            let from = try await film(.mov)
            let out = out
            let holder = Holder()
            let task = Task {
                try await PhotoPlace.clean(from, into: out) { _ in holder.cancel() }
            }
            holder.set(task)
            do {
                _ = try await task.value
                XCTFail("it goes on")
            } catch {
                XCTAssertTrue(error is CancellationError)
            }
            XCTAssertEqual(try made(), [])
        }

        func testABrokenFilmIsNotSent() async throws {
            let whole = try Data(contentsOf: await film(.mov))
            let error = try await error(whole.prefix(whole.count / 2))
            XCTAssertEqual(error, .unreadable)
        }
    }

    /// The first word of the progress can come before the test has the task.
    private final class Holder: @unchecked Sendable {
        private let lock = NSLock()
        private var task: Task<CleanFile, any Error>?
        private var isCancelled = false

        func set(_ task: Task<CleanFile, any Error>) {
            lock.withLock { self.task = task }
            if lock.withLock({ isCancelled }) { task.cancel() }
        }

        func cancel() {
            lock.withLock { isCancelled = true }
            lock.withLock { task }?.cancel()
        }
    }
#endif
