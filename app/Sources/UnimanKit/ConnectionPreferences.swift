import Foundation

public struct ConnectionPreferences: Equatable {
    public var routesEverything: Bool
    public var networks: String
    public var domains: String
    public var privateIPv4: Bool
    public var privateIPv6: Bool

    public init(
        routesEverything: Bool, networks: String, domains: String, privateIPv4: Bool = false, privateIPv6: Bool = false
    ) {
        self.routesEverything = routesEverything
        self.networks = networks
        self.domains = domains
        self.privateIPv4 = privateIPv4
        self.privateIPv6 = privateIPv6
    }

    public var isComplete: Bool { routesEverything || privateIPv4 || privateIPv6 || !items(in: networks).isEmpty }

    public var arguments: [String] {
        guard !routesEverything else { return ["up"] }
        return ["up"]
            + (privateIPv4 ? ["--private-ipv4"] : [])
            + (privateIPv6 ? ["--private-ipv6"] : [])
            + items(in: networks).flatMap { ["--route", $0] }
            + items(in: domains).flatMap { ["--dns", $0] }
    }

    private func items(in text: String) -> [String] {
        text.split { $0 == "," || $0.isWhitespace }.map(String.init)
    }
}
