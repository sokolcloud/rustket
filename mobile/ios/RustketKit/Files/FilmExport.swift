#if canImport(AVFoundation)
    import AVFoundation
    import Foundation

    /// Writes a film anew without its place, its pictures and sounds as they are.
    enum FilmExport {
        struct Sides {
            let width: Int
            let height: Int
        }

        static func open(_ file: URL, isQuickTime: Bool) async throws -> (film: AVURLAsset, sides: Sides) {
            // The system goes by the ending of the name otherwise.
            let type = isQuickTime ? "video/quicktime" : "video/mp4"
            let film = AVURLAsset(
                url: file,
                options: [
                    AVURLAssetOverrideMIMETypeKey: type,
                    AVURLAssetReferenceRestrictionsKey: AVAssetReferenceRestrictions.forbidAll.rawValue,
                ])
            do {
                for track in try await film.load(.tracks) {
                    let (isOwn, scale) = try await track.load(.isSelfContained, .naturalTimeScale)
                    // The samples of a track can lie in any other file that the app can read. The system follows such a
                    // path whatever it is told above, and would write that file into this film.
                    guard isOwn else { throw PlaceError.unreadable }
                    // With a scale of 2^31 the system's export never ends and hears no cancellation.
                    guard scales.contains(scale) else { throw PlaceError.unreadable }
                }
                guard let track = try await film.loadTracks(withMediaType: .video).first else {
                    throw PlaceError.unreadable
                }
                let (size, turn) = try await track.load(.naturalSize, .preferredTransform)
                let shown = CGRect(origin: .zero, size: size).applying(turn)
                let sides = Sides(width: Int(shown.width.rounded()), height: Int(shown.height.rounded()))
                guard sides.width > 0, sides.height > 0 else { throw PlaceError.unreadable }
                return (film, sides)
            } catch {
                throw PlaceError(error) == .interrupted ? PlaceError.interrupted : .unreadable
            }
        }

        /// How many parts of a second a track may count: nanoseconds are written by nobody.
        private static let scales: ClosedRange<CMTimeScale> = 1...10_000_000

        /// Its tracks of pictures and sound alone: for a film with a track that is not known.
        static func bare(_ film: AVURLAsset) async throws -> AVAsset {
            let made = AVMutableComposition()
            for track in try await film.load(.tracks) where [.video, .audio].contains(track.mediaType) {
                let (range, turn) = try await track.load(.timeRange, .preferredTransform)
                guard let own = made.addMutableTrack(withMediaType: track.mediaType, preferredTrackID: track.trackID)
                else { throw PlaceError.unclean }
                try own.insertTimeRange(range, of: track, at: range.start)
                own.preferredTransform = turn
                own.isEnabled = try await track.load(.isEnabled)
            }
            return made
        }

        /// All that is told of a film besides its pictures: when it was taken, without the zone, and with what.
        static func words(of film: AVURLAsset) async throws -> [AVMetadataItem] {
            let all = try await film.load(.commonMetadata)
            var words: [AVMetadataItem] = []
            if let date = try await film.load(.creationDate)?.load(.dateValue) {
                let text = ISO8601DateFormatter().string(from: date)
                if FilmWalk.isDate(Data(text.utf8)) { words.append(word(.quickTimeMetadataCreationDate, text)) }
            }
            let names: [(AVMetadataIdentifier, AVMetadataIdentifier)] = [
                (.commonIdentifierMake, .quickTimeMetadataMake), (.commonIdentifierModel, .quickTimeMetadataModel),
            ]
            for (common, own) in names {
                let item = AVMetadataItem.metadataItems(from: all, filteredByIdentifier: common).first
                // Longer than the name of any camera, or a place: it is left out.
                guard let text = try await item?.load(.stringValue), text.utf8.count <= 64,
                    !PlaceWords.stand(inHead: Data(text.utf8))
                else { continue }
                words.append(word(own, text))
            }
            return words
        }

        private static func word(_ name: AVMetadataIdentifier, _ text: String) -> AVMetadataItem {
            let item = AVMutableMetadataItem()
            item.identifier = name
            item.dataType = kCMMetadataBaseDataType_UTF8 as String
            item.extendedLanguageTag = "und"
            item.value = text as NSString
            return item
        }

        /// Not `Sendable` by its type, but its progress and its end may be asked for from anywhere.
        private struct Session: @unchecked Sendable {
            let it: AVAssetExportSession
        }

        /// How often the progress is told and a cancellation looked for.
        private static let pause = Duration.milliseconds(50)

        /// With no words at all the system takes those of the film: `FilmWalk` finds them, and a bare film has none.
        static func write(
            _ film: AVAsset, _ words: [AVMetadataItem], to file: URL, isQuickTime: Bool,
            progress: @escaping @Sendable (Double) -> Void
        ) async throws {
            guard let made = AVAssetExportSession(asset: film, presetName: AVAssetExportPresetPassthrough) else {
                throw PlaceError.unclean
            }
            // The system writes no film over a file.
            try FileManager.default.removeItem(at: file)
            made.metadata = words
            made.metadataItemFilter = .forSharing()
            made.outputURL = file
            made.outputFileType = isQuickTime ? .mov : .mp4
            let session = Session(it: made)
            try await NewFile.fill(file) { isStopped in
                let watch = Task {
                    while !Task.isCancelled {
                        // Again and again: a session that has not begun yet does not hear it.
                        if isStopped() { session.it.cancelExport() } else { progress(Double(session.it.progress)) }
                        try? await Task.sleep(for: pause)
                    }
                }
                defer { watch.cancel() }
                await session.it.export()
                guard session.it.status == .completed else { throw session.it.error ?? PlaceError.unclean }
            }
        }
    }
#endif
