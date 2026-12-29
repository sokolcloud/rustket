/// The name under which this build is registered with the servers. Rustket's gateway reads from it which of Apple's two
/// services the phone's address belongs to: the address itself does not say.
public enum PushEnvironment {
    /// `word`: `RustketPushEnvironment` of the Info.plist. Nil: this build cannot receive notifications.
    public static func name(bundle: String?, word: String?) -> String? {
        guard let bundle, !bundle.isEmpty else { return nil }
        switch word {
        case "development": return "\(bundle).sandbox"
        case "production": return bundle
        default: return nil
        }
    }
}
