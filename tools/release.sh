#!/bin/sh
# Build the Windows program and publish it as a GitHub release, which is what
# install.ps1 downloads.
#
#   tools/release.sh --build    test, build and fill dist/ (nothing is published)
#   tools/release.sh            the same, then tag v<version> and publish it
#
# The version comes from engine/Cargo.toml; raise it there first.
set -e
cd "$(dirname "$(readlink -f "$0")")/.."
repo=hveide/metaballs
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' engine/Cargo.toml | head -n 1)
echo "Metaballs $version"

(cd engine && cargo test -q -p metaballs-core -p metaballs-render -p metaballs && cargo build --release -p metaballs --target x86_64-pc-windows-gnu)
mkdir -p dist
cp engine/target/x86_64-pc-windows-gnu/release/metaballs.exe dist/metaballs.exe
(cd dist && sha256sum metaballs.exe | cut -d' ' -f1 > metaballs.exe.sha256)
ls -l dist
[ "$1" = "--build" ] && exit 0

if [ -n "$(git status --porcelain)" ]; then
  echo "Commit your changes first." >&2
  exit 1
fi
if git rev-parse "v$version" >/dev/null 2>&1; then
  echo "v$version already exists; raise the version in engine/Cargo.toml." >&2
  exit 1
fi
git tag "v$version"
git push origin HEAD "v$version"
# Use the repository owner's login when gh has several.
owner=${repo%%/*}
GH_TOKEN=$(gh auth token -u "$owner" 2>/dev/null || gh auth token) gh release create "v$version" \
  dist/metaballs.exe dist/metaballs.exe.sha256 --repo "$repo" --title "Metaballs $version" --generate-notes
echo "Published. Install or update with:"
echo "  irm https://raw.githubusercontent.com/$repo/main/install.ps1 | iex"
