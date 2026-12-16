#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
: "${V2DPI_VERSION:?Set V2DPI_VERSION}"
: "${V2DPI_RELEASE_REPOSITORY:?Set V2DPI_RELEASE_REPOSITORY}"
export MACOSX_DEPLOYMENT_TARGET=14.0 RUSTUP_TOOLCHAIN=stable
export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"
BUILD_TARGET=aarch64-apple-darwin
BUILD_ARCH=arm64
cargo fmt --all -- --check
npm ci
npm ci --prefix desktop
node scripts/prepare-release.mjs --target "$BUILD_TARGET"
(cd dns && V2DPI_TEST_XRAY="$PWD/../binaries/network-$BUILD_TARGET/xray" go test -timeout 4m ./...)
packages=(-p zapret-core -p zapret-helper -p v2dpi-update -p v2dpi-profile -p v2dpi-finder)
cargo test --locked "${packages[@]}"
node scripts/test-swift.mjs
cargo clippy "${packages[@]}" --all-targets --locked -- -D warnings
npm run build -- --target "$BUILD_TARGET" --ui-only
.build/tests/lifecycle-tests --packaged-update "dist/$BUILD_TARGET/V2DPI.app" .build/dist/V2DPI-macos-aarch64-*.zip .build/dist/V2DPI-macos-aarch64.zip
node --test cloudflare/subscription/worker.test.mjs
python3 tests/finder-loopback.py "dist/$BUILD_TARGET/V2DPI.app"
codesign --verify --deep --strict "dist/$BUILD_TARGET/V2DPI.app"
test "$(plutil -extract CFBundleShortVersionString raw "dist/$BUILD_TARGET/V2DPI.app/Contents/Info.plist")" = "$V2DPI_VERSION"
revision=$(plutil -extract V2DPIHelperRevision raw "dist/$BUILD_TARGET/V2DPI.app/Contents/Info.plist")
[[ $revision =~ ^[0-9a-f]{64}$ ]]
test "$("dist/$BUILD_TARGET/V2DPI.app/Contents/MacOS/zapret-helper" --version)" = "$revision"
for binary in Contents/MacOS/v2dpi-desktop Contents/MacOS/v2dpi-update Contents/MacOS/zapret-helper Contents/Resources/network/xray Contents/Resources/network/sing-box Contents/Resources/network/cudy-dns; do
  arches="$(/usr/bin/lipo -archs "dist/$BUILD_TARGET/V2DPI.app/$binary")"
  [[ " $arches " == *" $BUILD_ARCH "* ]]
done
cd .build/dist
shasum -a 256 -c SHA256SUMS.txt
