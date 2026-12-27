import AppKit
import SwiftUI

public struct PanelView: View {
    @ObservedObject var model: TunnelModel
    @AppStorage("routesEverything") private var routesEverything = false
    @AppStorage("networks") private var networks = "192.168.1.0/24"
    @AppStorage("domains") private var domains = ""
    @State private var invite = ""
    @State private var isForgetting = false

    public init(model: TunnelModel) {
        self.model = model
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            header
            content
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
            step("Usługa w tle tworzy tunel. Instaluje się ją raz, hasłem administratora.", "Zainstaluj usługę")
        case .outdated:
            step("Usługa jest w innej wersji niż aplikacja.", "Zaktualizuj usługę")
        case .forbidden:
            Text("To konto nie jest administratorem, więc nie może sterować tunelem.").font(.callout)
        case .ready:
            if model.isPaired || isActive { connection } else { pairing }
        }
    }

    private func step(_ explanation: String, _ action: String) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(explanation).font(.callout).fixedSize(horizontal: false, vertical: true)
            primaryButton(action) { model.installService() }
        }
    }

    private var pairing: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Wklej link z zaproszeniem z UniFi. Działa tylko raz.").font(.callout)
            TextField("https://teleport.ui.link/…", text: $invite).textFieldStyle(.roundedBorder)
            primaryButton("Sparuj") {
                model.pair(with: invite.trimmingCharacters(in: .whitespacesAndNewlines))
            }
            .disabled(invite.isEmpty)
        }
    }

    @ViewBuilder private var connection: some View {
        if isActive {
            details
            traffic
            primaryButton("Rozłącz") { model.disconnect() }
        } else {
            Picker("Ruch", selection: $routesEverything) {
                Text("Wybrane sieci").tag(false)
                Text("Cały ruch").tag(true)
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            if !routesEverything {
                field("Sieci", "192.168.1.0/24", $networks)
                field("Domeny DNS (opcjonalnie)", "home.arpa", $domains)
            }
            primaryButton("Połącz") { model.connect(preferences) }.disabled(!preferences.isComplete)
            traffic
        }
    }

    private func field(_ title: String, _ prompt: String, _ text: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            TextField(prompt, text: text).textFieldStyle(.roundedBorder)
        }
    }

    @ViewBuilder private var details: some View {
        if let status = model.status, status.state == .connected || status.state == .recovering {
            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 6) {
                row("Adres", status.address ?? "–")
                row("Konsola", status.endpoint ?? "–")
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
            Text(value).monospacedDigit().textSelection(.enabled).lineLimit(1).truncationMode(.middle)
        }
    }

    private func primaryButton(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) { Text(title).frame(maxWidth: .infinity) }
            .buttonStyle(PrimaryButtonStyle())
            .disabled(model.isBusy)
    }

    private var footer: some View {
        HStack {
            if model.isPaired && !isActive && model.service == .ready {
                if isForgetting {
                    Button("Usuń, będzie potrzebne nowe zaproszenie") {
                        model.forgetPairing()
                        isForgetting = false
                    }
                    .foregroundStyle(.red)
                    Button("Anuluj") { isForgetting = false }
                } else {
                    Button("Zapomnij parowanie") { isForgetting = true }
                }
            }
            Spacer()
            if !isForgetting { quitButton }
        }
        .buttonStyle(.link)
        .font(.callout)
    }

    private var quitButton: some View {
        Button("Zakończ") { NSApplication.shared.terminate(nil) }
    }

    private var preferences: ConnectionPreferences {
        ConnectionPreferences(routesEverything: routesEverything, networks: networks, domains: domains)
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
        case .connected: "Połączono"
        case .negotiating: "Szukam konsoli…"
        case .handshaking: "Zestawiam tunel…"
        case .recovering: "Odzyskuję połączenie…"
        case .waiting: "Ponowię za chwilę…"
        case .failed: "Nie udało się połączyć"
        case .stopped: "Rozłączono"
        case .none: "Usługa nie działa"
        }
    }
}

/// The system's prominent button keeps the title colour it drew before the appearance changed, so after a switch
/// between light and dark its title vanishes until it is pressed. This one is drawn by SwiftUI and follows the change.
private struct PrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body)
            .foregroundStyle(isEnabled ? AnyShapeStyle(Color.white) : AnyShapeStyle(.tertiary))
            .padding(.vertical, 7)
            .padding(.horizontal, 12)
            .background {
                Capsule().fill(isEnabled ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.quaternary))
            }
            .overlay {
                if configuration.isPressed { Capsule().fill(.black.opacity(0.15)) }
            }
            .contentShape(Capsule())
    }
}
