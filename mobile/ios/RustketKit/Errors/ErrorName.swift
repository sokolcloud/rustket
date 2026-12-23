import RustketCore

/// What a log line may say of an error: the name of its kind, or the type of one that is no
/// `FfiError`. Never a value: a kind can carry a host or an id, and the reason the server's words.
enum ErrorName {
    static func of(_ error: any Error) -> String {
        guard let kind = (error as? FfiError)?.info().kind else { return "\(type(of: error))" }
        // The name of a case with values is the label of its only child.
        return Mirror(reflecting: kind).children.first?.label ?? "\(kind)"
    }
}
