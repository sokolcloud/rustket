/// What a person typed or was shown and nobody else may read: an encryption password. It cannot be compared, encoded,
/// printed or dumped. The page that has it holds it, and the call that needs it gets it.
public struct Secret: Sendable, Unprinted {
    let words: String

    public init(_ words: String = "") { self.words = words }

    public var isEmpty: Bool { words.isEmpty }

    /// For the one view that shows it, and for the call.
    public func reveal() -> String { words }
}
