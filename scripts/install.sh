#!/bin/sh
# Install a released AgentDock binary on Linux or macOS.
#
#   AGENTDOCK_REPO=owner/name sh install.sh
#
# AGENTDOCK_REPO     the GitHub repository to download from (required)
# AGENTDOCK_VERSION  a release tag such as v0.1.0 (default: the latest)
# AGENTDOCK_BIN_DIR  where to install (default: ~/.local/bin)
set -eu

fail() {
  echo "install.sh: $*" >&2
  exit 1
}

repo=${AGENTDOCK_REPO:-}
version=${AGENTDOCK_VERSION:-latest}
bin_dir=${AGENTDOCK_BIN_DIR:-$HOME/.local/bin}

case "$repo" in
  *[!A-Za-z0-9._/-]* | */*/* | /* | */) fail "AGENTDOCK_REPO must look like owner/name" ;;
  */*) ;;
  *) fail "set AGENTDOCK_REPO to the GitHub repository to install from, as owner/name" ;;
esac
case "$version" in
  latest) from="https://github.com/$repo/releases/latest/download" ;;
  *[!A-Za-z0-9._+-]*) fail "AGENTDOCK_VERSION must be a release tag such as v0.1.0" ;;
  *) from="https://github.com/$repo/releases/download/$version" ;;
esac

case "$(uname -s)" in
  Linux) system=unknown-linux-gnu ;;
  Darwin) system=apple-darwin ;;
  *) fail "there is no build for $(uname -s); on Windows use install.ps1" ;;
esac
case "$(uname -m)" in
  x86_64 | amd64) cpu=x86_64 ;;
  aarch64 | arm64) cpu=aarch64 ;;
  *) fail "there is no build for $(uname -m)" ;;
esac
name="agentdock-$cpu-$system"

command -v curl >/dev/null || fail "curl is needed"
if command -v sha256sum >/dev/null; then
  sha256() { sha256sum "$1"; }
elif command -v shasum >/dev/null; then
  sha256() { shasum -a 256 "$1"; }
else
  fail "sha256sum or shasum is needed to verify the download"
fi

temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT
trap 'exit 1' HUP INT TERM

fetch() {
  curl --proto '=https' --tlsv1.2 -fsSL --retry 2 -o "$temp/$1" "$from/$1" || fail "cannot download $from/$1"
}
echo "Downloading $name ($version) from $repo"
fetch SHA256SUMS
fetch "$name.tar.gz"

expected=$(awk -v file="$name.tar.gz" '{ sub(/^[*]/, "", $2) } $2 == file { print $1 }' "$temp/SHA256SUMS")
[ -n "$expected" ] || fail "the release has no checksum for $name.tar.gz"
actual=$(sha256 "$temp/$name.tar.gz" | cut -d ' ' -f 1)
[ "$expected" = "$actual" ] || fail "the checksum of $name.tar.gz does not match; nothing was installed"

tar -xzf "$temp/$name.tar.gz" -C "$temp" "$name/agentdock"
found=$("$temp/$name/agentdock" --version) || fail "the binary does not run on this system; build from source instead"

mkdir -p "$bin_dir"
# Moved into place, so a running or half-copied binary is never overwritten.
cp "$temp/$name/agentdock" "$bin_dir/.agentdock.new"
chmod 755 "$bin_dir/.agentdock.new"
mv -f "$bin_dir/.agentdock.new" "$bin_dir/agentdock"
echo "Installed $found to $bin_dir/agentdock"

case ":$PATH:" in
  *":$bin_dir:"*) ;;
  *) echo "Add $bin_dir to your PATH to run it as \`agentdock\`." ;;
esac
