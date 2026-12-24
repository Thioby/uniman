import XCTest
@testable import UnimanKit

final class TunnelStatusTests: XCTestCase {
    func testDecodesConnectedStatus() throws {
        let json = """
        {"version":"0.1.0","state":"connected","endpoint":"203.0.113.5:4242","address":"192.168.2.2",
         "mtu":1420,"received_bytes":5000000000,"sent_bytes":7,"last_error":null}
        """
        let status = try TunnelStatus.decode(Data(json.utf8))
        XCTAssertEqual(status.state, .connected)
        XCTAssertEqual(status.endpoint, "203.0.113.5:4242")
        XCTAssertEqual(status.receivedBytes, 5_000_000_000)
        XCTAssertNil(status.lastError)
    }

    func testOnlyRestingStatesAreInactive() {
        XCTAssertFalse(TunnelState.stopped.isActive)
        XCTAssertFalse(TunnelState.failed.isActive)
        for state in [TunnelState.negotiating, .handshaking, .connected, .recovering, .waiting] {
            XCTAssertTrue(state.isActive)
        }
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
        XCTAssertNoThrow(try daemon.disconnect())
    }
}
