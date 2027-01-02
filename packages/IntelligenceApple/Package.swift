// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "IntelligenceApple",
    platforms: [.iOS(.v17)],
    products: [.library(name: "IntelligenceApple", targets: ["IntelligenceApple"])],
    targets: [
        .target(name: "IntelligenceApple"),
        .testTarget(name: "IntelligenceAppleTests", dependencies: ["IntelligenceApple"])
    ]
)
