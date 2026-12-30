import RustketCore

/// What a log line may say of an error: the name of its kind, or the type of one that is no
/// `FfiError`. Never a value: a kind can carry a host or an id, and the reason the server's words.
enum ErrorName {
    static func of(_ error: any Error) -> String {
        (error as? FfiError).map { of($0.info()) } ?? "\(type(of: error))"
    }

    static func of(_ info: ErrorInfo) -> String {
        // The name of a case with values is the label of its only child.
        Mirror(reflecting: info.kind).children.first?.label ?? "\(info.kind)"
    }
}
