#if canImport(ImageIO) && canImport(AVFoundation)
    import AVFoundation
    import XCTest

    @testable import RustketKit

    /// Films of a third of a second, made here.
    final class FilmPlaceTests: PhotoPlaceTestCase {
        private let place = "+38.7200-009.1400/"
        private let maker = "Trial"

        /// `track`: a name under which a place is noted for each moment. `sound`: from its second tenth of a second on,
        /// and whether it is switched on.
        private func film(
            _ type: AVFileType, track: String? = nil, sound: Bool? = nil, maker: String = "Trial"
        ) async throws -> URL {
            let file = folder.appendingPathComponent(UUID().uuidString + ".film")
            let writer = try AVAssetWriter(outputURL: file, fileType: type)
            let words: [AVMetadataIdentifier] = [
                .quickTimeMetadataLocationISO6709, .quickTimeUserDataLocationISO6709, .identifier3GPUserDataLocation,
            ]
            let utf8 = kCMMetadataBaseDataType_UTF8 as String
            let more: [(AVMetadataIdentifier, String)] = [
                (.quickTimeMetadataMake, maker), (.quickTimeMetadataModel, "One"),
                (.quickTimeMetadataCreationDate, "2026-12-31T12:00:00+0545"),
                (.quickTimeUserDataCreationDate, "2026-12-31T12:00:00+0545"),
                (.quickTimeMetadataSoftware, "PLANTED"), (.quickTimeMetadataCopyright, "PLANTED"),
                (.quickTimeMetadataContentIdentifier, "PLANTED"),
            ]
            writer.metadata = words.map { item($0, utf8) } + more.map { item($0.0, utf8, $0.1) }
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
            let noise = AVAssetWriterInput(
                mediaType: .audio,
                outputSettings: [
                    AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: 8000, AVNumberOfChannelsKey: 1,
                    AVLinearPCMBitDepthKey: 16, AVLinearPCMIsFloatKey: false, AVLinearPCMIsBigEndianKey: false,
                    AVLinearPCMIsNonInterleaved: false,
                ])
            if let sound {
                noise.marksOutputTrackAsEnabled = sound
                writer.add(noise)
            }
            XCTAssertTrue(writer.startWriting())
            writer.startSession(atSourceTime: .zero)
            if let places, let track {
                let range = CMTimeRange(start: .zero, duration: CMTime(value: 10, timescale: 30))
                let item = item(AVMetadataIdentifier(rawValue: track), kind)
                XCTAssertTrue(places.append(AVTimedMetadataGroup(items: [item], timeRange: range)))
                places.assetWriterInput.markAsFinished()
            }
            if sound != nil {
                XCTAssertTrue(noise.append(try self.noise()))
                noise.markAsFinished()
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

        /// A tenth of a second, a tenth after the start.
        private func noise() throws -> CMSampleBuffer {
            let count = 800
            var block: CMBlockBuffer?
            CMBlockBufferCreateWithMemoryBlock(
                allocator: nil, memoryBlock: nil, blockLength: 2 * count, blockAllocator: nil, customBlockSource: nil,
                offsetToData: 0, dataLength: 2 * count, flags: kCMBlockBufferAssureMemoryNowFlag,
                blockBufferOut: &block)
            let bytes = try XCTUnwrap(block)
            CMBlockBufferFillDataBytes(with: 7, blockBuffer: bytes, offsetIntoDestination: 0, dataLength: 2 * count)
            var sample: CMSampleBuffer?
            CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                allocator: nil, dataBuffer: bytes, formatDescription: try AudioFormat.pcm(), sampleCount: count,
                presentationTimeStamp: CMTime(value: 1, timescale: 10), packetDescriptions: nil,
                sampleBufferOut: &sample)
            return try XCTUnwrap(sample)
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
                    let old = try await AVURLAsset(url: made.url).loadTracks(withMediaType: .metadata)
                    XCTAssertEqual(old.count, 0, "nor a track of places")
                }
                XCTAssertNil(try Data(contentsOf: made.url).range(of: Data("PLANTED".utf8)), mime)
                let words = try await words(made.url)
                let date = "2026-12-31T06:15:00Z"
                XCTAssertEqual(words, type == .mov ? [date, "One", maker] : [date], "in the time of Greenwich")
                let turn = try await AVURLAsset(url: made.url).loadTracks(withMediaType: .video).first?
                    .load(.preferredTransform)
                XCTAssertEqual(turn?.b, 1, "the turn")
                let same = try await samples(from) == samples(made.url)
                XCTAssertTrue(same, "\(mime): the same pictures")
                try FileManager.default.removeItem(at: made.url)
            }
        }

        private func words(_ file: URL) async throws -> [String] {
            var all: [String] = []
            for word in try await AVURLAsset(url: file).load(.metadata) {
                all.append(try await word.load(.stringValue) ?? "-")
            }
            return all.sorted()
        }

        func testAMakerThatIsNoneIsLeftOut() async throws {
            for maker in ["GPS +38.7200-009.1400/", String(repeating: "x", count: 65)] {
                let made = try await PhotoPlace.clean(film(.mov, maker: maker), into: out)
                let words = try await words(made.url)
                XCTAssertEqual(words, ["2026-12-31T06:15:00Z", "One"])
            }
        }

        /// Its place stands under a name of another thing, so it is written the second way.
        func testABareFilmKeepsItsSoundAndItsBeginning() async throws {
            for isOn in [true, false] {
                let from = try await film(.mov, track: "mdta/com.apple.quicktime.video-orientation", sound: isOn)
                let made = try await PhotoPlace.clean(from, into: out)
                let film = AVURLAsset(url: made.url)
                let kinds = try await film.load(.tracks).map(\.mediaType)
                XCTAssertEqual(kinds, [.video, .audio], "the second way")
                let track = try await film.loadTracks(withMediaType: .audio).first
                let isEnabled = try await track?.load(.isEnabled)
                XCTAssertEqual(isEnabled, isOn, "what was switched off stays off")
                let same = try await samples(from, .audio) == samples(made.url, .audio)
                XCTAssertTrue(same, "the same sound at the same time")
            }
        }

        // Films made to do harm

        /// `film` with another body for each box of this name.
        private func changed(_ film: Data, _ name: String, _ change: (Data) -> Data) -> Data {
            var file = Cursor(film)
            var made = Data()
            while let length = file.big(4), let own = file.name(), let body = file.take(length - 8) {
                let isOuter = ["moov", "trak", "mdia", "minf", "dinf"].contains(own)
                let new = own == name ? change(body) : isOuter ? changed(body, name, change) : body
                made += PictureParts.join(PictureParts.big(new.count + 8, 4), Data(own.utf8), new)
            }
            return made
        }

        func testAFilmThatPointsAtAnotherFileIsNotSent() async throws {
            for type in [AVFileType.mov, .mp4] {
                let other = try await film(type)
                let whole = try Data(contentsOf: other)
                let head = try XCTUnwrap(whole.range(of: Data("moov".utf8))).lowerBound - 4
                for path in ["../" + other.lastPathComponent, other.absoluteString] {
                    // The samples stand where they stood, in the file at this path.
                    let address = Data(path.utf8) + [0]
                    let entry = PictureParts.join(
                        PictureParts.big(12 + address.count, 4), Data("url ".utf8), PictureParts.big(0, 4), address)
                    let points = PictureParts.join(PictureParts.big(0, 4), PictureParts.big(1, 4), entry)
                    let start = whole.prefix(Int(whole[3]))
                    let inner = folder.appendingPathComponent("chat")
                    try FileManager.default.createDirectory(at: inner, withIntermediateDirectories: true)
                    let from = inner.appendingPathComponent(UUID().uuidString)
                    try (start + changed(whole[head...], "dref") { _ in points }).write(to: from)
                    do {
                        _ = try await PhotoPlace.clean(from, into: out)
                        XCTFail("\(type.rawValue): what lies in another file goes out")
                    } catch {
                        XCTAssertEqual(error as? PlaceError, .unreadable)
                    }
                    XCTAssertEqual(try made(), [])
                }
            }
        }

        /// The system's export of one never ends.
        func testAFilmOfAnImpossibleTimeScaleIsNotSent() async throws {
            let whole = try Data(contentsOf: await film(.mov))
            for scale in [0x8000_0258, 10_000_001] {
                let from = try write(
                    changed(whole, "mdhd") { $0.prefix(12) + PictureParts.big(scale, 4) + $0.dropFirst(16) })
                let out = out
                let task = Task { try await PhotoPlace.clean(from, into: out) }
                let limit = Task {
                    try await Task.sleep(for: .seconds(20))
                    task.cancel()
                }
                do {
                    _ = try await task.value
                    XCTFail("\(scale)")
                } catch {
                    XCTAssertEqual(error as? PlaceError, .unreadable, "\(scale)")
                }
                limit.cancel()
            }
        }

        /// The pictures or the sound as they are compressed, with their times.
        private func samples(_ file: URL, _ kind: AVMediaType = .video) async throws -> [Data] {
            let film = AVURLAsset(url: file, options: [AVURLAssetOverrideMIMETypeKey: "video/quicktime"])
            let track = try await film.loadTracks(withMediaType: kind).first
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
            // What the system still wrote is deleted when it has ended.
            for _ in 0..<1000 where try !made().isEmpty { try await Task.sleep(for: .milliseconds(10)) }
            XCTAssertEqual(try made(), [])
        }

        func testABrokenFilmIsNotSent() async throws {
            let whole = try Data(contentsOf: await film(.mov))
            let error = try await error(whole.prefix(whole.count / 2))
            XCTAssertEqual(error, .unreadable)
        }
    }

    private enum AudioFormat {
        /// Whole numbers of 16 bits, 8000 in a second.
        static func pcm() throws -> CMAudioFormatDescription {
            var basic = AudioStreamBasicDescription(
                mSampleRate: 8000, mFormatID: kAudioFormatLinearPCM,
                mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked, mBytesPerPacket: 2,
                mFramesPerPacket: 1, mBytesPerFrame: 2, mChannelsPerFrame: 1, mBitsPerChannel: 16, mReserved: 0)
            var format: CMAudioFormatDescription?
            CMAudioFormatDescriptionCreate(
                allocator: nil, asbd: &basic, layoutSize: 0, layout: nil, magicCookieSize: 0, magicCookie: nil,
                extensions: nil, formatDescriptionOut: &format)
            return try XCTUnwrap(format)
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
