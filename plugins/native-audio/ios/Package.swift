// swift-tools-version:5.3
// Lecteur audio natif de Larsen (plugin Tauri 2, iOS).

import PackageDescription

let package = Package(
  name: "tauri-plugin-native-audio",
  platforms: [
    .macOS(.v10_13),
    .iOS(.v13),
  ],
  products: [
    .library(
      name: "tauri-plugin-native-audio",
      type: .static,
      targets: ["tauri-plugin-native-audio"])
  ],
  dependencies: [
    // Copié par tauri-plugin (build.rs) au moment de la compilation iOS.
    .package(name: "Tauri", path: "../.tauri/tauri-api")
  ],
  targets: [
    .target(
      name: "tauri-plugin-native-audio",
      dependencies: [
        .byName(name: "Tauri")
      ],
      path: "Sources")
  ]
)
