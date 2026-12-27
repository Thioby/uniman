// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "UnimanApp",
    defaultLocalization: "en",
    platforms: [.macOS(.v13)],
    targets: [
        .target(name: "UnimanKit", resources: [.process("Resources")]),
        .executableTarget(name: "UnimanApp", dependencies: ["UnimanKit"]),
        .testTarget(name: "UnimanKitTests", dependencies: ["UnimanKit"]),
    ]
)
