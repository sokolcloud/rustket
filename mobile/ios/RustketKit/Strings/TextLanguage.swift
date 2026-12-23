import RustketCore

/// The languages the app has texts for; the raw value names the language's file.
public enum TextLanguage: String, CaseIterable, Sendable {
    case en, ru, es, th, zh

    /// The app's own setting, else the first of `preferred` (as `Locale.preferredLanguages` gives
    /// them) that the app has, else English.
    public static func choose(setting: AppLanguage, preferred: [String]) -> TextLanguage {
        switch setting {
        case .system: return preferred.lazy.compactMap(TextLanguage.init(tag:)).first ?? .en
        case .english: return .en
        case .russian: return .ru
        case .spanish: return .es
        case .thai: return .th
        case .chinese: return .zh
        }
    }

    /// Nil for a language the app does not have. Its Chinese is Simplified: a tag with the script
    /// Hant, or without a script and from a region that writes Traditional, is not it.
    init?(tag: String) {
        let parts = tag.lowercased().split(whereSeparator: { $0 == "-" || $0 == "_" }).map(String.init)
        guard let language = parts.first.flatMap(TextLanguage.init(rawValue:)) else { return nil }
        if language == .zh, !parts.contains("hans") {
            guard !parts.contains(where: { ["hant", "tw", "hk", "mo"].contains($0) }) else { return nil }
        }
        self = language
    }
}
