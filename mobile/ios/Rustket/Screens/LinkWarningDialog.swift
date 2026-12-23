import RustketKit
import SwiftUI

/// Tells of a link that names another address of a known workspace.
struct LinkWarningDialog: ViewModifier {
    let app: AppModel

    @Environment(\.texts) private var texts
    @State private var shown: LinkWarning?

    /// It waits for the questions of leaving and for the sign-in window.
    private var next: LinkWarning? {
        app.leave.ask == nil && !app.browser.isUp ? app.warning : nil
    }

    func body(content: Content) -> some View {
        content
            .alert(
                Text(verbatim: shown.map { texts.resolve($0.title) } ?? String()),
                // Only the button closes it.
                isPresented: Binding(get: { shown != nil }, set: { _ in }), presenting: shown
            ) { _ in
                Button(role: .cancel) {
                    shown = nil
                    app.dismissWarning()
                } label: {
                    Text(verbatim: texts.resolve(L10n.app_close))
                }
                .accessibilityIdentifier("linkWarning.close")
            } message: { warning in
                Text(verbatim: texts.resolve(warning.body))
            }
            .task(id: next) {
                shown = nil
                guard let next else { return }
                // SwiftUI loses an alert that is to come while another one is still leaving.
                do { try await Task.sleep(for: .milliseconds(600)) } catch { return }
                shown = next
            }
    }
}
