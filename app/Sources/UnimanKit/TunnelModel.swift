import CryptoKit
import Foundation

@MainActor
public final class TunnelModel: ObservableObject {
    enum Service: Equatable {
        case unknown, missing, forbidden, outdated, rebuilt, ready
    }

    @Published var service = Service.unknown
    @Published var status: TunnelStatus?
    @Published var traffic: Traffic?
    @Published var isPaired: Bool
    @Published var isBusy = false
    @Published var problem: String?

    private let daemon: Daemon
    private let tool: CommandLineTool
    private let sessionFile: URL
    private let version: String
    private let executable: URL
    private var build: String?

    public init(socketPath: String, executable: URL, sessionFile: URL, version: String) {
        daemon = Daemon(socketPath: socketPath)
        tool = CommandLineTool(executable: executable)
        self.sessionFile = sessionFile
        self.version = version
        self.executable = executable
        build = Self.fingerprint(of: executable)
        isPaired = FileManager.default.fileExists(atPath: sessionFile.path)
    }

    public var symbol: String {
        switch status?.state {
        case .connected: "lock.shield.fill"
        case .failed: "exclamationmark.shield"
        case .none, .stopped: "shield"
        default: "shield.lefthalf.filled"
        }
    }

    public func watch() async {
        while !Task.isCancelled {
            await refresh()
            try? await Task.sleep(for: .seconds(status?.state.isActive == true ? 1 : 3))
        }
    }

    func refresh() async {
        let daemon = daemon
        do {
            let latest = try await Task.detached { try daemon.status() }.value
            if latest != status { status = latest }
            update(service: service(for: latest))
            let latestTraffic = await Task.detached { try? daemon.traffic() }.value
            if latestTraffic != traffic { traffic = latestTraffic }
        } catch {
            if status != nil { status = nil }
            if traffic != nil { traffic = nil }
            update(service: error as? DaemonError == .forbidden ? .forbidden : .missing)
        }
    }

    /// A service of the same version from another build still works, so it is `rebuilt`, not `outdated`:
    /// the panel offers the update next to the tunnel.
    nonisolated static func service(for status: TunnelStatus, version: String, build: String?) -> Service {
        if status.version != version { return .outdated }
        return build == nil || status.build == build ? .ready : .rebuilt
    }

    /// Reads the bundled uniman's fingerprint again: the app may have been replaced while it ran.
    func rereadBuild() {
        build = Self.fingerprint(of: executable)
    }

    func service(for status: TunnelStatus) -> Service {
        Self.service(for: status, version: version, build: build)
    }

    /// Matches `uniman::fingerprint`: the first 16 bytes of the binary's SHA-256, in hex.
    nonisolated static func fingerprint(of file: URL) -> String? {
        guard let data = try? Data(contentsOf: file) else { return nil }
        return SHA256.hash(data: data).prefix(16).map { String(format: "%02x", $0) }.joined()
    }

    private func update(service latest: Service) {
        if latest != service { service = latest }
    }

    func pair(with invite: String) {
        perform { [tool] in try await tool.run(["pair", invite]) }
    }

    func forgetPairing() {
        try? FileManager.default.removeItem(at: sessionFile)
        isPaired = false
    }

    func connect(_ preferences: ConnectionPreferences) {
        perform { [tool] in try await tool.run(preferences.arguments) }
    }

    func disconnect() {
        perform { [daemon] in try await Task.detached { try daemon.disconnect() }.value }
    }

    func installService() {
        perform(afterwards: rereadBuild) { [tool] in
            try await tool.runAsAdministrator("install")
            try await Task.sleep(for: .seconds(1))
        }
    }

    private func perform(afterwards: (() -> Void)? = nil, _ action: @escaping () async throws -> Void) {
        isBusy = true
        problem = nil
        Task {
            do {
                try await action()
            } catch {
                problem = error.localizedDescription
            }
            afterwards?()
            isPaired = FileManager.default.fileExists(atPath: sessionFile.path)
            await refresh()
            isBusy = false
        }
    }
}
