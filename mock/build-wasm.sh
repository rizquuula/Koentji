#!/bin/sh
# Runs inside the project's Rust image. Only the generated output and compiler caches are writable.
set -eu
rustup target add wasm32-unknown-unknown
version=$(awk '/^name = "wasm-bindgen"$/ {getline; print $3; exit}' Cargo.lock | tr -d '"')
arch=$(uname -m)
# SHA-256 from the matching wasm-bindgen release assets.
case "$version-$arch" in
  0.2.130-aarch64) sha=99ffc93ce80081b91632e2b539b782821a8f3439ab0fddc645287462b2f55d3d ;;
  0.2.130-x86_64) sha=9687f3bb551b9f66f37ed32a40d7913a00f7962db653054e56857bc306c3227f ;;
  *) echo "Update mock/build-wasm.sh for wasm-bindgen $version on $arch" >&2; exit 1 ;;
esac
tool="/app/target/wasm-bindgen-$version-$arch"
if [ ! -x "$tool" ]; then
  name="wasm-bindgen-$version-$arch-unknown-linux-musl"
  curl --retry 3 -fsSL "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$version/$name.tar.gz" -o /tmp/tool.tar.gz
  echo "$sha  /tmp/tool.tar.gz" | sha256sum -c -
  tar -xzf /tmp/tool.tar.gz -C /tmp "$name/wasm-bindgen"
  mv "/tmp/$name/wasm-bindgen" "$tool"
fi
cargo build --locked --profile wasm-release --lib --target wasm32-unknown-unknown --features mock
"$tool" --target web --out-dir /out --no-typescript target/wasm32-unknown-unknown/wasm-release/koentji.wasm
