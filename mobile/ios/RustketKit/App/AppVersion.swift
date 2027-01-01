/// The app's own version, for "My account".
public enum AppVersion {
    /// The app's name, its version and its build, "Rustket 0.7.0 (7)", from the bundle's information: names and numbers,
    /// the same in every language.
    public static func line(_ bundle: [String: Any]) -> String {
        func said(_ key: String) -> String? { (bundle[key] as? String).flatMap(SpokenRules.said) }
        let build = said("CFBundleVersion").map { "(\($0))" }
        return ["Rustket", said("CFBundleShortVersionString"), build].compactMap { $0 }.joined(separator: " ")
    }
}
