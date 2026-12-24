import SwiftUI
import UnimanKit

@main
struct UnimanApp: App {
    @StateObject private var model: TunnelModel

    init() {
        let environment = ProcessInfo.processInfo.environment
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
        let model = TunnelModel(
            socketPath: environment["UNIMAN_SOCKET"] ?? "/var/run/uniman.sock",
            executable: Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/uniman"),
            sessionFile: FileManager.default.homeDirectoryForCurrentUser
                .appendingPathComponent(".config/uniman/session.json"),
            version: version ?? "")
        _model = StateObject(wrappedValue: model)
        Task { await model.watch() }
    }

    var body: some Scene {
        MenuBarExtra("Uniman", systemImage: model.symbol) { PanelView(model: model) }
            .menuBarExtraStyle(.window)
    }
}
