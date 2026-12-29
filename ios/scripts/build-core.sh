#!/usr/bin/env bash
# Larsen iOS : compile le cœur Rust (core/, crate larsen-core) et prépare le projet Xcode.
# À lancer sur macOS (Xcode + Rust + cibles iOS installées), depuis n'importe où :
#
#   ios/scripts/build-core.sh [release|debug] [cible Rust…]
#
# Cibles par défaut : aarch64-apple-ios (iPhone) et aarch64-apple-ios-sim (simulateur).
# Produit (non versionné) :
#   ios/Frameworks/LarsenCore.xcframework   bibliothèque statique + en-tête C + module.modulemap
#   ios/Generated/larsen_core.swift         liaisons Swift UniFFI
#   ios/Larsen/Assets.xcassets/{AppIcon.appiconset,Logos}   icônes et logos (tools/logo)
# Ensuite : `cd ios && xcodegen generate`.
set -euo pipefail

cd "$(dirname "$0")/../.."
ROOT="$(pwd)"
PROFILE="${1:-release}"
shift || true
TARGETS=("$@")
if [ ${#TARGETS[@]} -eq 0 ]; then
  TARGETS=(aarch64-apple-ios aarch64-apple-ios-sim)
fi
case "$PROFILE" in
  release) FLAG="--release" ;;
  debug) FLAG="" ;;
  *) echo "Profil inconnu : $PROFILE (release ou debug)" >&2; exit 1 ;;
esac

export IPHONEOS_DEPLOYMENT_TARGET=18.0
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

# 1) Bibliothèques statiques iOS (cargo rustc : pas de staticlib déclarée dans core/Cargo.toml).
for t in "${TARGETS[@]}"; do
  echo "▶ larsen-core ($PROFILE, $t)"
  # shellcheck disable=SC2086 # FLAG vide en debug (bash 3.2 de macOS : pas de tableau vide avec set -u)
  cargo rustc -p larsen-core --lib $FLAG --target "$t" --crate-type staticlib
done

# 2) Liaisons Swift, générées à partir des métadonnées UniFFI d'une bibliothèque dynamique de
#    l'hôte (profil debug : le profil release du dépôt retire les symboles).
echo "▶ Liaisons Swift (uniffi-bindgen)"
cargo rustc -p larsen-core --lib --crate-type cdylib
GEN="$ROOT/ios/build/bindings"
rm -rf "$GEN"
mkdir -p "$GEN"
cargo run -q -p larsen-core --features bindgen --bin uniffi-bindgen -- \
  "$TARGET_DIR/debug/liblarsen_core.dylib" "$GEN" \
  --swift-sources --headers --modulemap \
  --module-name larsen_coreFFI --modulemap-filename module.modulemap
mkdir -p "$ROOT/ios/Generated"
cp "$GEN/larsen_core.swift" "$ROOT/ios/Generated/"

# 3) XCFramework (en-tête C + module.modulemap à côté de chaque bibliothèque).
echo "▶ LarsenCore.xcframework"
HDR="$ROOT/ios/build/headers"
rm -rf "$HDR"
mkdir -p "$HDR"
cp "$GEN/larsen_coreFFI.h" "$GEN/module.modulemap" "$HDR/"
XC="$ROOT/ios/Frameworks/LarsenCore.xcframework"
rm -rf "$XC"
mkdir -p "$ROOT/ios/Frameworks"
ARGS=()
for t in "${TARGETS[@]}"; do
  ARGS+=(-library "$TARGET_DIR/$t/$PROFILE/liblarsen_core.a" -headers "$HDR")
done
xcodebuild -create-xcframework "${ARGS[@]}" -output "$XC"

# 4) Icônes et logos, dessinés par tools/logo/logo.js : seulement s'ils manquent ou si le dessin a changé.
STAMP="$ROOT/ios/Larsen/Assets.xcassets/Logos/Contents.json"
if [[ ! -f "$STAMP" || "$ROOT/tools/logo/logo.js" -nt "$STAMP" || "$ROOT/tools/logo/ios.swift" -nt "$STAMP" ]]; then
  (cd "$ROOT" && swiftc -O tools/logo/ios.swift -o "$TARGET_DIR/larsen-logo" && "$TARGET_DIR/larsen-logo")
fi

echo "✔ Cœur prêt. Étape suivante : cd ios && xcodegen generate"
