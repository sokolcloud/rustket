import RustketCore
import RustketKit
import SwiftUI

/// Everything the app tells VoiceOver by itself; no other file posts a notification. What is said
/// is not logged: it may name a server.
@MainActor
enum Say {
    /// Another screen has taken the place of the last one, without a navigation push that VoiceOver
    /// would notice: it goes to the first element, the screen's title.
    static func newScreen() {
        AccessibilityNotification.ScreenChanged().post()
    }

    /// Announces a sentence once, with the voice of the language the app shows.
    static func sentence(_ text: LocalizedText, in texts: Texts) {
        guard let sentence = SpokenRules.said(texts.resolve(text)) else { return }
        let spoken = NSAttributedString(
            string: sentence,
            attributes: [
                .accessibilitySpeechLanguage: SpokenRules.voice(texts.language),
                // Not lost behind the name of the button that was tapped.
                .accessibilitySpeechAnnouncementPriority: UIAccessibilityPriority.high.rawValue,
            ])
        AccessibilityNotification.Announcement(spoken).post()
    }
}
