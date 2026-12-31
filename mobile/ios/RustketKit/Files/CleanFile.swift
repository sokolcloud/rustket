import Foundation

/// A photo or a film that says nothing of the place where it was taken.
public struct CleanFile: Equatable, Sendable, Unprinted {
    public let url: URL
    /// As the server gets it, such as "image/jpeg".
    public let type: String
    /// The ending that belongs to the type. The one of the chosen file may be another.
    public let fileExtension: String
    /// As it is shown, after its turn.
    public let width: Int
    public let height: Int
}

/// Why a photo or a film is not sent. There is no file then.
public enum PlaceError: Error, Equatable, CaseIterable {
    /// No picture and no film that the system can read.
    case unreadable
    /// It can be read, but nobody could say that the place is gone.
    case unclean
    case noRoom
    /// The folder is not there, or nothing can be written into it. The caller's fault, not the file's.
    case noFolder
    /// The system stopped the work on a film, as it does behind other apps. The same call can succeed later.
    case interrupted

    /// What stopped the work on a file that had been read.
    init(_ error: any Error) {
        self = (error as? PlaceError) ?? Self.told(by: error) ?? .unclean
    }

    /// The disk says it in several ways, often below another error.
    private static func told(by error: any Error) -> PlaceError? {
        var next: NSError? = error as NSError
        for _ in 0..<8 {
            guard let error = next else { return nil }
            switch (error.domain, error.code) {
            case (NSPOSIXErrorDomain, Int(ENOSPC)), (NSPOSIXErrorDomain, Int(EDQUOT)),
                (NSCocoaErrorDomain, CocoaError.Code.fileWriteOutOfSpace.rawValue),
                // `AVError.diskFull`, and `dskFulErr` of the old file system.
                ("AVFoundationErrorDomain", -11823), (NSOSStatusErrorDomain, -34):
                return .noRoom
            // `AVError.operationInterrupted` and `.mediaServicesWereReset`.
            case ("AVFoundationErrorDomain", -11847), ("AVFoundationErrorDomain", -11819): return .interrupted
            default: next = error.userInfo[NSUnderlyingErrorKey] as? NSError
            }
        }
        return nil
    }
}
