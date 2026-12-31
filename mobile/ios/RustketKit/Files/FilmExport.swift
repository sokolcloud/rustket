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
            let film = AVURLAsset(url: file, options: [AVURLAssetOverrideMIMETypeKey: type])
            do {
                guard let track = try await film.loadTracks(withMediaType: .video).first else {
                    throw PlaceError.unreadable
                }
                let (size, turn) = try await track.load(.naturalSize, .preferredTransform)
                let shown = CGRect(origin: .zero, size: size).applying(turn)
                let sides = Sides(width: Int(shown.width.rounded()), height: Int(shown.height.rounded()))
                guard sides.width > 0, sides.height > 0 else { throw PlaceError.unreadable }
                return (film, sides)
            } catch {
                throw PlaceError.unreadable
            }
        }

        /// Its tracks of pictures and sound alone: for a film with a track that is not known.
        static func bare(_ film: AVURLAsset) async throws -> AVAsset {
            let made = AVMutableComposition()
            for track in try await film.load(.tracks) where [.video, .audio].contains(track.mediaType) {
                let (range, turn) = try await track.load(.timeRange, .preferredTransform)
                guard let own = made.addMutableTrack(withMediaType: track.mediaType, preferredTrackID: track.trackID)
                else { throw PlaceError.unclean }
                try own.insertTimeRange(range, of: track, at: range.start)
                own.preferredTransform = turn
            }
            return made
        }

        /// Not `Sendable` by its type, but its progress and its end may be asked for from anywhere.
        private struct Session: @unchecked Sendable {
            let it: AVAssetExportSession
        }

        /// How often the progress is told and a cancellation looked for.
        private static let pause = Duration.milliseconds(50)

        static func write(
            _ film: AVAsset, to file: URL, isQuickTime: Bool, progress: @escaping @Sendable (Double) -> Void
        ) async throws {
            guard let made = AVAssetExportSession(asset: film, presetName: AVAssetExportPresetPassthrough) else {
                throw PlaceError.unclean
            }
            made.metadataItemFilter = .forSharing()
            made.outputURL = file
            made.outputFileType = isQuickTime ? .mov : .mp4
            let session = Session(it: made)
            let stop = StopSign()
            // Again and again: a session that has not begun yet does not hear it.
            let watch = Task.detached {
                while !Task.isCancelled {
                    if stop.isUp { session.it.cancelExport() } else { progress(Double(session.it.progress)) }
                    try? await Task.sleep(for: pause)
                }
            }
            defer { watch.cancel() }
            await withTaskCancellationHandler {
                await session.it.export()
            } onCancel: {
                stop.raise()
            }
            guard made.status == .completed else { throw made.error ?? PlaceError.unclean }
        }
    }
#endif
