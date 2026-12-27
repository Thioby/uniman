import XCTest
@testable import UnimanKit

final class TunnelStatusTests: XCTestCase {
    func testDecodesConnectedStatus() throws {
        let json = """
        {"version":"0.1.0","state":"connected","endpoint":"203.0.113.5:4242","address":"192.168.2.2",
         "ipv6_address":"fd00::2","mtu":1420,"received_bytes":5000000000,"sent_bytes":7,"last_error":null}
        """
        let status = try TunnelStatus.decode(Data(json.utf8))
        XCTAssertEqual(status.state, .connected)
        XCTAssertEqual(status.endpoint, "203.0.113.5:4242")
        XCTAssertEqual(status.ipv6Address, "fd00::2")
        XCTAssertEqual(status.receivedBytes, 5_000_000_000)
        XCTAssertNil(status.lastError)
        XCTAssertNil(status.build)
    }

    func testServiceFromAnotherBuildIsRebuilt() throws {
        let status = { (build: String?) in
            try TunnelStatus.decode(Data(#"{"version":"0.1.4","state":"stopped","mtu":0,"received_bytes":0,"sent_bytes":0,"build":\#(build.map { "\"\($0)\"" } ?? "null")}"#.utf8))
        }
        XCTAssertEqual(TunnelModel.service(for: try status("ab"), version: "0.1.4", build: "ab"), .ready)
        XCTAssertEqual(TunnelModel.service(for: try status("cd"), version: "0.1.4", build: "ab"), .rebuilt)
        XCTAssertEqual(TunnelModel.service(for: try status(nil), version: "0.1.4", build: "ab"), .rebuilt)
        XCTAssertEqual(TunnelModel.service(for: try status("ab"), version: "0.1.5", build: "ab"), .outdated)
        XCTAssertEqual(TunnelModel.service(for: try status(nil), version: "0.1.4", build: nil), .ready)
        XCTAssertEqual(TunnelModel.service(for: try status("cd"), version: "0.1.5", build: "ab"), .outdated)
    }

    @MainActor
    func testRereadsTheBuildOfAReplacedApp() throws {
        let tool = FileManager.default.temporaryDirectory.appendingPathComponent("uniman-replaced-\(getpid())")
        try Data("old".utf8).write(to: tool)
        defer { try? FileManager.default.removeItem(at: tool) }
        let model = TunnelModel(socketPath: "/nonexistent", executable: tool,
                                sessionFile: tool.appendingPathExtension("session"), version: "0.1.4")
        try Data("new".utf8).write(to: tool)
        let installed = try TunnelStatus.decode(Data(
            #"{"version":"0.1.4","state":"stopped","mtu":0,"received_bytes":0,"sent_bytes":0,"build":"\#(TunnelModel.fingerprint(of: tool)!)"}"#.utf8))
        XCTAssertEqual(model.service(for: installed), .rebuilt)
        model.rereadBuild()
        XCTAssertEqual(model.service(for: installed), .ready)
    }

    func testFingerprintMatchesTheServiceFormat() throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("uniman-fingerprint-\(getpid())")
        try Data("uniman".utf8).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        XCTAssertEqual(TunnelModel.fingerprint(of: file), "8f48a67faaabb18d7ebcec54bec85c3b")
        XCTAssertNil(TunnelModel.fingerprint(of: file.appendingPathComponent("missing")))
    }

    func testOnlyRestingStatesAreInactive() {
        XCTAssertFalse(TunnelState.stopped.isActive)
        XCTAssertFalse(TunnelState.failed.isActive)
        for state in [TunnelState.negotiating, .handshaking, .connected, .recovering, .waiting] {
            XCTAssertTrue(state.isActive)
        }
    }
}

final class TrafficTests: XCTestCase {
    private let json = """
        {"today":{"received":2000,"sent":20},"month":{"received":5000000000,"sent":30},
         "seconds_per_sample":10,"received":[0,1250000,2500000],"sent":[0,0,125000]}
        """

    func testDecodesTotals() throws {
        let traffic = try Traffic.decode(Data(json.utf8))
        XCTAssertEqual(traffic.today, Amount(received: 2000, sent: 20))
        XCTAssertEqual(traffic.month.received, 5_000_000_000)
    }

    func testTurnsSamplesIntoSpeedsEndingNow() throws {
        let speeds = try Traffic.decode(Data(json.utf8)).speeds
        XCTAssertEqual(speeds.map(\.secondsAgo), [20, 10, 0])
        XCTAssertEqual(speeds.map(\.download), [0, 1_000_000, 2_000_000])
        XCTAssertEqual(speeds.map(\.upload), [0, 0, 100_000])
    }

    func testSpeedsUseReadableUnits() {
        let polish = Locale(identifier: "pl_PL")
        XCTAssertEqual(readableSpeed(0, locale: polish), "0 kb/s")
        XCTAssertEqual(readableSpeed(850_000, locale: polish), "850 kb/s")
        XCTAssertEqual(readableSpeed(12_300_000, locale: polish), "12,3 Mb/s")
        XCTAssertEqual(readableSpeed(340_000_000, locale: polish), "340 Mb/s")
        XCTAssertEqual(readableSpeed(1_200_000_000, locale: polish), "1,2 Gb/s")
    }

    func testSpeedsFollowTheLocale() {
        XCTAssertEqual(readableSpeed(12_300_000, locale: Locale(identifier: "en_US")), "12.3 Mb/s")
    }
}

final class ConnectionPreferencesTests: XCTestCase {
    func testFullTunnelIgnoresNetworks() {
        let preferences = ConnectionPreferences(routesEverything: true, networks: "10.0.0.0/8", domains: "lan")
        XCTAssertEqual(preferences.arguments, ["up"])
        XCTAssertTrue(preferences.isComplete)
    }

    func testSplitTunnelAcceptsCommasSpacesAndNewlines() {
        let preferences = ConnectionPreferences(
            routesEverything: false, networks: "192.168.1.0/24, 10.0.0.0/8\n172.16.0.0/12", domains: " home.arpa ")
        XCTAssertEqual(
            preferences.arguments,
            ["up", "--route", "192.168.1.0/24", "--route", "10.0.0.0/8", "--route", "172.16.0.0/12",
             "--dns", "home.arpa"])
    }

    func testSplitTunnelWithoutNetworksIsIncomplete() {
        XCTAssertFalse(ConnectionPreferences(routesEverything: false, networks: " , ", domains: "").isComplete)
    }

    func testPrivateNetworksAloneAreEnough() {
        let preferences = ConnectionPreferences(
            routesEverything: false, networks: "100.64.0.0/10", domains: "home.arpa", privateIPv4: true, privateIPv6: true)
        XCTAssertTrue(ConnectionPreferences(routesEverything: false, networks: "", domains: "", privateIPv6: true).isComplete)
        XCTAssertEqual(
            preferences.arguments,
            ["up", "--private-ipv4", "--private-ipv6", "--route", "100.64.0.0/10", "--dns", "home.arpa"])
    }
}

final class DaemonTests: XCTestCase {
    func testMissingSocketMeansNotRunning() {
        XCTAssertThrowsError(try Daemon(socketPath: "/tmp/uniman-missing.sock").status()) {
            XCTAssertEqual($0 as? DaemonError, .notRunning)
        }
    }

    func testTalksToRealDaemon() throws {
        let binary = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().appendingPathComponent("../../../target/debug/uniman").standardized
        try XCTSkipUnless(FileManager.default.isExecutableFile(atPath: binary.path), "run cargo build first")
        let socket = "/tmp/uniman-test-\(getpid()).sock"
        let process = Process()
        process.executableURL = binary
        process.arguments = ["daemon"]
        process.environment = ["UNIMAN_SOCKET": socket]
        try process.run()
        defer {
            process.terminate()
            process.waitUntilExit()
        }
        for _ in 0..<100 where !FileManager.default.fileExists(atPath: socket) {
            usleep(50_000)
        }
        let daemon = Daemon(socketPath: socket)
        XCTAssertEqual(try daemon.status().state, .stopped)
        let traffic = try daemon.traffic()
        XCTAssertEqual(traffic.speeds.count, 360)
        XCTAssertEqual(traffic.today, Amount(received: 0, sent: 0))
        XCTAssertNoThrow(try daemon.disconnect())
    }
}

final class AccentContrastTests: XCTestCase {
    func testOnlyBrightAccentsGetADarkTitle() {
        for name in [NSAppearance.Name.aqua, .darkAqua] {
            NSAppearance(named: name)?.performAsCurrentDrawingAppearance {
                XCTAssertTrue(AccentContrast.wantsDarkTitle(on: .systemYellow), "yellow, \(name.rawValue)")
                for (accent, color) in [
                    ("blue", NSColor.systemBlue), ("purple", .systemPurple), ("pink", .systemPink), ("red", .systemRed),
                    ("orange", .systemOrange), ("green", .systemGreen), ("graphite", .systemGray),
                ] {
                    XCTAssertFalse(AccentContrast.wantsDarkTitle(on: color), "\(accent), \(name.rawValue)")
                }
            }
        }
    }

    func testLuminanceSpansBlackToWhite() {
        XCTAssertEqual(AccentContrast.luminance(of: .black), 0, accuracy: 0.001)
        XCTAssertEqual(AccentContrast.luminance(of: .white), 1, accuracy: 0.001)
    }
}

final class LocalizationTests: XCTestCase {
    private func strings(_ language: String) throws -> [String: String] {
        let url = try XCTUnwrap(resources.url(forResource: "Localizable", withExtension: "strings", subdirectory: nil, localization: language))
        return try XCTUnwrap(NSDictionary(contentsOf: url) as? [String: String])
    }

    func testEveryLanguageTranslatesEveryString() throws {
        let english = try strings("en")
        XCTAssertFalse(english.isEmpty)
        for language in ["de", "pl"] {
            XCTAssertEqual(Set(try strings(language).keys), Set(english.keys), language)
        }
    }

    func testLoadsTranslations() throws {
        let german = try XCTUnwrap(resources.path(forResource: "de", ofType: "lproj").flatMap(Bundle.init(path:)))
        XCTAssertEqual(german.localizedString(forKey: "Connect", value: nil, table: nil), "Verbinden")
        XCTAssertEqual(String(format: german.localizedString(forKey: "%lld min ago", value: nil, table: nil), 5), "vor 5 min")
    }

    func testPrefersTheBundleInTheAppResources() throws {
        let appResources = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: appResources, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: appResources) }
        let copy = appResources.appendingPathComponent("UnimanApp_UnimanKit.bundle")
        try FileManager.default.copyItem(at: Bundle.module.bundleURL, to: copy)

        let bundle = resourceBundle(in: appResources)
        XCTAssertEqual(bundle.bundleURL.resolvingSymlinksInPath(), copy.resolvingSymlinksInPath())
        XCTAssertNotNil(bundle.url(forResource: "Localizable", withExtension: "strings", subdirectory: nil, localization: "de"))
    }

    func testFallsBackToTheModuleBundle() {
        let empty = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        XCTAssertEqual(resourceBundle(in: empty).bundleURL, Bundle.module.bundleURL)
        XCTAssertEqual(resourceBundle(in: nil).bundleURL, Bundle.module.bundleURL)
    }
}
