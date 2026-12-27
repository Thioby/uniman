import AppKit
import SwiftUI

public struct PanelView: View {
    @ObservedObject var model: TunnelModel
    @AppStorage("routesEverything") private var routesEverything = false
    @AppStorage("networks") private var networks = "192.168.1.0/24"
    @AppStorage("domains") private var domains = ""
    @AppStorage("privateIPv4") private var privateIPv4 = false
    @AppStorage("privateIPv6") private var privateIPv6 = false
    @State private var invite = ""
    @State private var isForgetting = false

    public init(model: TunnelModel) {
        self.model = model
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            header
            content
            if model.service == .rebuilt { rebuilt }
            if let problem = model.problem ?? model.status?.lastError {
                Label(problem, systemImage: "exclamationmark.triangle.fill")
                    .font(.callout)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Divider()
            footer
        }
        .padding(16)
        .frame(width: 320)
        .background(WindowFitter())
    }

    private var header: some View {
        HStack(spacing: 10) {
            Image(systemName: model.symbol).font(.title).foregroundStyle(tint)
            VStack(alignment: .leading, spacing: 1) {
                Text("Uniman").font(.headline)
                Text(title).font(.subheadline).foregroundStyle(.secondary)
            }
            Spacer()
            if model.isBusy { ProgressView().controlSize(.small) }
        }
    }

    @ViewBuilder private var content: some View {
        switch model.service {
        case .unknown:
            EmptyView()
        case .missing:
            step(
                localized("A background service creates the tunnel. You install it once, with an administrator password."),
                localized("Install Service"))
        case .outdated:
            step(localized("The service version doesn’t match the app."), localized("Update Service"))
        case .forbidden:
            Text(localized("This account isn’t an administrator, so it can’t control the tunnel.")).font(.callout)
        case .ready, .rebuilt:
            if model.isPaired || isActive { connection } else { pairing }
        }
    }

    private var rebuilt: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(localized("The app comes with another build of the service.")).foregroundStyle(.secondary)
            Button(localized("Update Service")) { model.installService() }
                .buttonStyle(.link)
                .disabled(model.isBusy)
        }
        .font(.callout)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func step(_ explanation: String, _ action: String) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(explanation).font(.callout).fixedSize(horizontal: false, vertical: true)
            primaryButton(action) { model.installService() }
        }
    }

    private var pairing: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(localized("Paste the invite link from UniFi. It works only once.")).font(.callout)
            TextField(String("https://teleport.ui.link/…"), text: $invite).textFieldStyle(.roundedBorder)
            primaryButton(localized("Pair")) {
                model.pair(with: invite.trimmingCharacters(in: .whitespacesAndNewlines))
            }
            .disabled(invite.isEmpty)
        }
    }

    @ViewBuilder private var connection: some View {
        if isActive {
            details
            traffic
            primaryButton(localized("Disconnect")) { model.disconnect() }
        } else {
            Picker(localized("Traffic"), selection: $routesEverything) {
                Text(localized("Selected Networks")).tag(false)
                Text(localized("All Traffic")).tag(true)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            if !routesEverything {
                VStack(alignment: .leading, spacing: 4) {
                    Toggle(localized("Private IPv4 Networks"), isOn: $privateIPv4)
                    Text(String("10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16")).font(.caption2).foregroundStyle(.secondary)
                        .padding(.leading, 20)
                    Toggle(localized("Private IPv6 Networks"), isOn: $privateIPv6)
                    Text(String("fd00::/8")).font(.caption2).foregroundStyle(.secondary).padding(.leading, 20)
                }
                .toggleStyle(.checkbox)
                field(localized("Networks"), "192.168.1.0/24, fd00::/64", $networks,
                      hint: localized("Separate several networks with commas"))
                field(localized("DNS Domains (Optional)"), "home.arpa", $domains)
            }
            primaryButton(localized("Connect")) { model.connect(preferences) }.disabled(!preferences.isComplete)
            traffic
        }
    }

    private func field(_ title: String, _ prompt: String, _ text: Binding<String>, hint: String? = nil) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            TextField(prompt, text: text).textFieldStyle(.roundedBorder)
            if let hint {
                Text(hint).font(.caption2).foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder private var details: some View {
        if let status = model.status, status.state == .connected || status.state == .recovering {
            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 6) {
                row(localized("Address"), status.address ?? "–")
                if let ipv6Address = status.ipv6Address {
                    row("IPv6", ipv6Address)
                }
                row(localized("Console"), status.endpoint ?? "–")
                row("MTU", String(status.mtu))
            }
            .font(.callout)
        }
    }

    @ViewBuilder private var traffic: some View {
        if let traffic = model.traffic, traffic.month != Amount(received: 0, sent: 0) {
            let session = model.status.map { Amount(received: $0.receivedBytes, sent: $0.sentBytes) }
            TrafficView(traffic: traffic, session: isActive ? session : nil)
        }
    }

    private func row(_ name: String, _ value: String) -> some View {
        GridRow {
            Text(name).foregroundStyle(.secondary)
            Text(value)
                .monospacedDigit()
                .textSelection(.enabled)
                .lineLimit(1)
                .minimumScaleFactor(0.6)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func primaryButton(_ title: String, action: @escaping () -> Void) -> some View {
        Button(title, action: action)
            .buttonStyle(PrimaryButtonStyle())
            .disabled(model.isBusy)
    }

    private var footer: some View {
        HStack {
            if model.isPaired && !isActive && [.ready, .rebuilt].contains(model.service) {
                if isForgetting {
                    Button(localized("Remove – you’ll need a new invite")) {
                        model.forgetPairing()
                        isForgetting = false
                    }
                    .foregroundStyle(.red)
                    Button(localized("Cancel")) { isForgetting = false }
                } else {
                    Button(localized("Forget Pairing")) { isForgetting = true }
                }
            }
            Spacer()
            if !isForgetting { quitButton }
        }
        .buttonStyle(.link)
        .font(.callout)
    }

    private var quitButton: some View {
        Button(localized("Quit")) { NSApplication.shared.terminate(nil) }
    }

    private var preferences: ConnectionPreferences {
        ConnectionPreferences(
            routesEverything: routesEverything, networks: networks, domains: domains,
            privateIPv4: privateIPv4, privateIPv6: privateIPv6)
    }

    private var isActive: Bool { model.status?.state.isActive == true }

    private var tint: Color {
        switch model.status?.state {
        case .connected: .green
        case .failed: .red
        case .none, .stopped: .secondary
        default: .orange
        }
    }

    private var title: String {
        switch model.status?.state {
        case .connected: localized("Connected")
        case .negotiating: localized("Looking for the console…")
        case .handshaking: localized("Setting up the tunnel…")
        case .recovering: localized("Recovering the connection…")
        case .waiting: localized("Retrying shortly…")
        case .failed: localized("Couldn’t connect")
        case .stopped: localized("Disconnected")
        case .none: localized("The service isn’t running")
        }
    }
}

/// The system's prominent button can lose its title: after a switch between light and dark it keeps the colour it
/// drew before, and with the Graphite accent in Dark Mode the title stayed blank even after a fresh start. This one is
/// drawn by SwiftUI on the accent colour, so it follows appearance changes, and picks a title colour that stays legible.
private struct PrimaryButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        PrimaryButton(configuration: configuration)
    }
}

private struct PrimaryButton: View {
    let configuration: ButtonStyleConfiguration
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.controlActiveState) private var activeState
    /// Changes when the user picks another accent colour, so the title colour is chosen again.
    @State private var accentChanges = 0

    var body: some View {
        configuration.label
            .font(.body.weight(.medium))
            .foregroundStyle(title)
            .frame(maxWidth: .infinity, minHeight: 32)
            .background(isEnabled ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.quaternary), in: Capsule())
            .opacity(configuration.isPressed ? 0.7 : 1)
            .contentShape(Capsule())
            .onReceive(NotificationCenter.default.publisher(for: NSColor.systemColorsDidChangeNotification)) { _ in
                accentChanges += 1
            }
    }

    private var title: AnyShapeStyle {
        guard isEnabled else { return AnyShapeStyle(.secondary) }
        // An inactive window draws the accent grey, which white stays legible on.
        guard activeState != .inactive, AccentContrast.wantsDarkTitle(on: accent) else { return AnyShapeStyle(Color.white) }
        return AnyShapeStyle(Color.black)
    }

    private var accent: NSColor {
        _ = accentChanges
        var color = NSColor.controlAccentColor
        NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)?.performAsCurrentDrawingAppearance {
            color = NSColor.controlAccentColor.usingColorSpace(.sRGB) ?? .controlAccentColor
        }
        return color
    }
}

/// White reads well on most accent colours, but not on bright ones like yellow.
enum AccentContrast {
    static func wantsDarkTitle(on color: NSColor) -> Bool {
        luminance(of: color) > 0.5
    }

    /// The relative luminance from WCAG: 0 for black, 1 for white.
    static func luminance(of color: NSColor) -> Double {
        guard let srgb = color.usingColorSpace(.sRGB) else { return 0 }
        func linear(_ value: CGFloat) -> Double {
            let value = Double(value)
            return value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(srgb.redComponent) + 0.7152 * linear(srgb.greenComponent)
            + 0.0722 * linear(srgb.blueComponent)
    }
}

/// A menu bar window keeps the size it first measured, which leaves empty bands when the panel shrinks
/// and clips it when it grows. This sits behind the panel, so its size is the panel's, and fits the window to it.
private struct WindowFitter: NSViewRepresentable {
    func makeNSView(context: Context) -> FittingView { FittingView() }
    func updateNSView(_ view: FittingView, context: Context) {}
}

private final class FittingView: NSView {
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        fitWindow()
    }

    override func layout() {
        super.layout()
        fitWindow()
    }

    private func fitWindow() {
        DispatchQueue.main.async { [weak self] in
            guard let self, let window, bounds.height > 0 else { return }
            let current = window.contentRect(forFrameRect: window.frame).size
            guard abs(current.height - bounds.height) > 0.5 || abs(current.width - bounds.width) > 0.5 else { return }
            var frame = window.frameRect(forContentRect: NSRect(origin: window.frame.origin, size: bounds.size))
            frame.origin.y = window.frame.maxY - frame.height
            window.setFrame(frame, display: true, animate: false)
        }
    }
}
