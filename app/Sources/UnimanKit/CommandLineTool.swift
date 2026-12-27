import Foundation

public struct CommandFailure: LocalizedError {
    let message: String
    public var errorDescription: String? { message }
}

struct CommandLineTool: Sendable {
    let executable: URL

    func run(_ arguments: [String]) async throws {
        try await Self.launch(executable, arguments)
    }

    func runAsAdministrator(_ command: String) async throws {
        let script = [
            "on run arguments",
            "do shell script quoted form of (item 1 of arguments) & \" \" & quoted form of (item 2 of arguments)"
                + " with administrator privileges",
            "end run",
        ]
        let arguments = script.flatMap { ["-e", $0] } + [executable.path, command]
        try await Self.launch(URL(fileURLWithPath: "/usr/bin/osascript"), arguments)
    }

    private static func launch(_ executable: URL, _ arguments: [String]) async throws {
        try await Task.detached {
            let process = Process()
            let errors = Pipe()
            process.executableURL = executable
            process.arguments = arguments
            process.standardOutput = FileHandle.nullDevice
            process.standardError = errors
            try process.run()
            let output = errors.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else {
                let lines = String(decoding: output, as: UTF8.self).split(separator: "\n")
                throw CommandFailure(message: lines.last.map(String.init) ?? localized("The command failed"))
            }
        }.value
    }
}
