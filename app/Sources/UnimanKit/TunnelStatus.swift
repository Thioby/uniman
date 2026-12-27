import Foundation

public enum TunnelState: String, Decodable {
    case stopped, negotiating, handshaking, connected, recovering, waiting, failed

    public var isActive: Bool { self != .stopped && self != .failed }
}

public struct TunnelStatus: Decodable, Equatable {
    public let version: String
    public let state: TunnelState
    public let endpoint: String?
    public let address: String?
    public let ipv6Address: String?
    public let mtu: Int
    public let receivedBytes: UInt64
    public let sentBytes: UInt64
    public let lastError: String?
    /// Fingerprint of the service binary; older services don't report one.
    public var build: String? = nil

    public static func decode(_ data: Data) throws -> TunnelStatus {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(TunnelStatus.self, from: data)
    }
}
