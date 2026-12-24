// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "UnimanApp",
    platforms: [.macOS(.v13)],
    targets: [
        .target(name: "UnimanKit"),
        .executableTarget(name: "UnimanApp", dependencies: ["UnimanKit"]),
        .testTarget(name: "UnimanKitTests", dependencies: ["UnimanKit"]),
    ]
)
