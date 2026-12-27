import Foundation

public struct Amount: Decodable, Equatable, Sendable {
    public let received: UInt64
    public let sent: UInt64
}

public struct Speed: Identifiable, Equatable {
    public let secondsAgo: Int
    public let download: Double
    public let upload: Double

    public var id: Int { secondsAgo }
}

public struct Traffic: Decodable, Equatable, Sendable {
    public let today: Amount
    public let month: Amount
    let secondsPerSample: Int
    let received: [UInt64]
    let sent: [UInt64]

    public static func decode(_ data: Data) throws -> Traffic {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Traffic.self, from: data)
    }

    public var speeds: [Speed] {
        zip(received, sent).enumerated().map { index, amount in
            Speed(
                secondsAgo: (received.count - 1 - index) * secondsPerSample,
                download: bitsPerSecond(amount.0),
                upload: bitsPerSecond(amount.1))
        }
    }

    private func bitsPerSecond(_ bytes: UInt64) -> Double {
        Double(bytes) * 8 / Double(secondsPerSample)
    }
}

func readableSpeed(_ bitsPerSecond: Double, locale: Locale = .autoupdatingCurrent) -> String {
    let (value, unit) =
        switch bitsPerSecond {
        case 1e9...: (bitsPerSecond / 1e9, "Gb/s")
        case 1e6...: (bitsPerSecond / 1e6, "Mb/s")
        default: (bitsPerSecond / 1e3, "kb/s")
        }
    let digits = unit == "kb/s" || value >= 100 ? 0 : 1
    let number = value.formatted(
        .number.precision(.fractionLength(0...digits)).locale(locale))
    return "\(number) \(unit)"
}
