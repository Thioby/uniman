import Foundation

public enum DaemonError: Error, Equatable {
    case notRunning
    case forbidden
    case refused(String)
    case disconnected
}

public struct Daemon: Sendable {
    private let socketPath: String

    public init(socketPath: String) {
        self.socketPath = socketPath
    }

    public func status() throws -> TunnelStatus {
        try TunnelStatus.decode(send("status"))
    }

    public func traffic() throws -> Traffic {
        try Traffic.decode(send("traffic"))
    }

    public func disconnect() throws {
        _ = try send("down")
    }

    private func send(_ command: String) throws -> Data {
        let descriptor = try connectedSocket()
        defer { close(descriptor) }
        let request = Array("{\"command\":\"\(command)\"}\n".utf8)
        guard write(descriptor, request, request.count) == request.count else { throw DaemonError.disconnected }
        var reply = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        while true {
            let count = read(descriptor, &buffer, buffer.count)
            guard count >= 0 else { throw DaemonError.disconnected }
            if count == 0 { break }
            reply.append(contentsOf: buffer[..<count])
        }
        if let refusal = try? JSONDecoder().decode(Refusal.self, from: reply) {
            throw DaemonError.refused(refusal.error)
        }
        return reply
    }

    private func connectedSocket() throws -> Int32 {
        let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else { throw DaemonError.disconnected }
        var enabled: Int32 = 1
        var patience = timeval(tv_sec: 3, tv_usec: 0)
        setsockopt(descriptor, SOL_SOCKET, SO_NOSIGPIPE, &enabled, socklen_t(MemoryLayout<Int32>.size))
        setsockopt(descriptor, SOL_SOCKET, SO_RCVTIMEO, &patience, socklen_t(MemoryLayout<timeval>.size))
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { path in
            path.copyBytes(from: socketPath.utf8.prefix(path.count - 1))
        }
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(descriptor, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard result == 0 else {
            let reason = errno
            close(descriptor)
            switch reason {
            case ENOENT, ECONNREFUSED: throw DaemonError.notRunning
            case EACCES, EPERM: throw DaemonError.forbidden
            default: throw DaemonError.disconnected
            }
        }
        return descriptor
    }
}

private struct Refusal: Decodable {
    let error: String
}
