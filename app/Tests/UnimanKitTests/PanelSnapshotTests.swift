import SwiftUI
import XCTest
@testable import UnimanKit

@MainActor
final class PanelSnapshotTests: XCTestCase {
    func testRendersEveryState() throws {
        let folder = ProcessInfo.processInfo.environment["UNIMAN_SNAPSHOTS"].map { URL(fileURLWithPath: $0) }
        defer { ["privateIPv4", "networks"].forEach(UserDefaults.standard.removeObject(forKey:)) }
        for (name, prepare) in states {
            let model = TunnelModel(
                socketPath: "/dev/null", executable: URL(fileURLWithPath: "/usr/bin/false"),
                sessionFile: URL(fileURLWithPath: "/dev/null/missing"), version: "0.1.0")
            prepare(model)
            let view = NSHostingView(rootView: PanelView(model: model).background(Color(nsColor: .windowBackgroundColor)))
            view.frame.size = view.fittingSize
            let window = NSWindow(contentRect: view.frame, styleMask: .borderless, backing: .buffered, defer: false)
            window.appearance = NSAppearance(named: name.hasSuffix("dark") ? .darkAqua : .aqua)
            window.contentView = view
            view.layoutSubtreeIfNeeded()
            let image = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: image)
            XCTAssertGreaterThan(view.fittingSize.height, 90, name)
            if let folder {
                try image.representation(using: .png, properties: [:])?
                    .write(to: folder.appendingPathComponent("\(name).png"))
            }
        }
    }

    private var states: [(String, (TunnelModel) -> Void)] {
        [
            ("1-missing", { $0.service = .missing }),
            ("2-pairing", { $0.service = .ready; $0.status = self.status(.stopped) }),
            ("3-ready", { $0.service = .ready; $0.isPaired = true; $0.status = self.status(.stopped) }),
            ("4-connected", { $0.service = .ready; $0.isPaired = true; $0.status = self.status(.connected); $0.traffic = self.traffic }),
            ("6-connected-dark", {
                $0.service = .ready
                $0.isPaired = true
                $0.status = self.status(.connected)
                $0.traffic = self.traffic
            }),
            ("8-connected-dual-stack", {
                $0.service = .ready
                $0.isPaired = true
                $0.status = self.dualStackStatus
                $0.traffic = self.traffic
            }),
            ("9-connected-rebuilt", {
                $0.service = .rebuilt
                $0.isPaired = true
                $0.status = self.status(.connected)
            }),
            ("7-ready-with-history", {
                $0.service = .ready
                $0.isPaired = true
                $0.status = self.status(.stopped)
                $0.traffic = self.traffic
            }),
            ("5-failed", {
                $0.service = .ready
                $0.isPaired = true
                $0.status = self.status(.failed, "access refused: TELEPORT_CLIENT_NOT_FOUND; pair again or check the console")
            }),
            ("9-ready-private", {
                UserDefaults.standard.set(true, forKey: "privateIPv4")
                UserDefaults.standard.set("", forKey: "networks")
                $0.service = .ready
                $0.isPaired = true
                $0.status = self.status(.stopped)
            }),
        ]
    }

    private var traffic: Traffic {
        let received = (0..<360).map { sample -> UInt64 in
            let wave = 1 + sin(Double(sample) / 9) * 0.3 + sin(Double(sample) * 1.7) * 0.15
            let isDownloading = (60..<130).contains(sample) || (210..<340).contains(sample)
            return UInt64((isDownloading ? 52_000_000 : 1_500_000) * wave)
        }
        return Traffic(
            today: Amount(received: 3_934_567_890, sent: 145_678_901),
            month: Amount(received: 87_934_567_890, sent: 6_145_678_901),
            secondsPerSample: 10, received: received, sent: received.map { $0 / 9 + 400_000 })
    }

    private func status(_ state: TunnelState, _ error: String? = nil) -> TunnelStatus {
        TunnelStatus(
            version: "0.1.0", state: state, endpoint: "203.0.113.55:41209", address: "192.168.2.2",
            ipv6Address: nil, mtu: 1420,
            receivedBytes: 1_234_567_890, sentBytes: 45_678_901, lastError: error)
    }

    private var dualStackStatus: TunnelStatus {
        TunnelStatus(
            version: "0.1.0", state: .connected, endpoint: "[2001:db8:8000:5::88c]:60210", address: "192.168.2.8",
            ipv6Address: "fd37:5753:430c:4aee:b66a:e44d:1c00:2", mtu: 1280,
            receivedBytes: 627_000, sentBytes: 51_000, lastError: nil)
    }

    func testFitsTheWindowToThePanel() throws {
        let model = TunnelModel(
            socketPath: "/dev/null", executable: URL(fileURLWithPath: "/usr/bin/false"),
            sessionFile: URL(fileURLWithPath: "/dev/null/missing"), version: "0.1.0")
        model.service = .ready
        model.isPaired = true
        model.status = status(.stopped)
        let expected = NSHostingView(rootView: PanelView(model: model)).fittingSize.height
        let view = NSHostingView(rootView: PanelView(model: model))
        view.sizingOptions = []
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 1000), styleMask: .borderless, backing: .buffered,
            defer: false)
        window.contentView = view
        let top = window.frame.maxY
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        XCTAssertLessThan(expected, 900)
        XCTAssertEqual(window.frame.height, expected, accuracy: 1)
        XCTAssertEqual(window.frame.maxY, top, accuracy: 1)
    }

    func testGrowsTheWindowWithThePanel() throws {
        let defaults = UserDefaults.standard
        let saved = defaults.object(forKey: "routesEverything")
        defer { defaults.set(saved, forKey: "routesEverything") }
        defaults.set(true, forKey: "routesEverything")
        let model = TunnelModel(
            socketPath: "/dev/null", executable: URL(fileURLWithPath: "/usr/bin/false"),
            sessionFile: URL(fileURLWithPath: "/dev/null/missing"), version: "0.1.0")
        model.service = .ready
        model.isPaired = true
        model.status = status(.stopped)
        let view = NSHostingView(rootView: PanelView(model: model).background(Color(nsColor: .windowBackgroundColor)))
        view.sizingOptions = []
        let small = NSHostingView(rootView: PanelView(model: model)).fittingSize.height
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: small), styleMask: .borderless, backing: .buffered,
            defer: false)
        window.contentView = view
        let top = window.frame.maxY
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))

        defaults.set(false, forKey: "routesEverything")
        RunLoop.main.run(until: Date().addingTimeInterval(0.3))
        let large = NSHostingView(rootView: PanelView(model: model)).fittingSize.height
        XCTAssertGreaterThan(large, small + 50)
        XCTAssertEqual(window.frame.height, large, accuracy: 1)
        XCTAssertEqual(window.frame.maxY, top, accuracy: 1)
        if let folder = ProcessInfo.processInfo.environment["UNIMAN_SNAPSHOTS"].map({ URL(fileURLWithPath: $0) }) {
            view.layoutSubtreeIfNeeded()
            let image = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
            view.cacheDisplay(in: view.bounds, to: image)
            try image.representation(using: .png, properties: [:])?.write(to: folder.appendingPathComponent("grown.png"))
        }
    }
}
