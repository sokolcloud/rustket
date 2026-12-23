import RustketCore

/// What a generated text of `L10n` takes for a placeholder.
public protocol TextArgument { var textValue: TextValue { get } }

extension String: TextArgument {
    public var textValue: TextValue { .text(value: self) }
}

extension LocalizedText: TextArgument {
    public var textValue: TextValue { .localized(value: self) }
}
