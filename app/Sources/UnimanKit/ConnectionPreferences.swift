import Foundation

public struct ConnectionPreferences: Equatable {
    public var routesEverything: Bool
    public var networks: String
    public var domains: String

    public init(routesEverything: Bool, networks: String, domains: String) {
        self.routesEverything = routesEverything
        self.networks = networks
        self.domains = domains
    }

    public var isComplete: Bool { routesEverything || !items(in: networks).isEmpty }

    public var arguments: [String] {
        guard !routesEverything else { return ["up"] }
        return ["up"]
            + items(in: networks).flatMap { ["--route", $0] }
            + items(in: domains).flatMap { ["--dns", $0] }
    }

    private func items(in text: String) -> [String] {
        text.split { $0 == "," || $0.isWhitespace }.map(String.init)
    }
}
