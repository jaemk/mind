#!/usr/bin/env sh
# mind installer: download the release binary for this platform and drop it on PATH.
#
#   curl --proto '=https' --tlsv1.2 -fsSL https://raw.githubusercontent.com/jaemk/mind/main/resources/install.sh | sh
#
# Honors:
#   MIND_VERSION       version to install (e.g. 0.2.0); default: latest release
#   MIND_INSTALL_DIR   install directory; default: ~/.local/bin
#   MIND_REQUIRE_ATTESTATION
#                      1 requires a valid gh build-provenance check; default: soft
set -eu

# The shell reads up to the closing brace before it runs anything, so a script
# cut short on its way through the pipe installs nothing (STO-101).
{

REPO="jaemk/mind"
INSTALL_DIR="${MIND_INSTALL_DIR:-$HOME/.local/bin}"

err() {
	echo "mind-install: $*" >&2
	exit 1
}

# Connect timeout in seconds; literal 15 (does not read MIND_HTTP_TIMEOUT_SECS
# because install.sh runs before mind is on PATH).  STO-52.
CONNECT_TIMEOUT=15
MAX_TIME=600

# wget has no total-transfer timeout. A watchdog enforces the same wall-clock
# limit as curl, including transfers that keep making slow progress. It checks
# every second that the download is still there, because the TERM that stops it
# can get lost: one that arrives before a subshell has reset the traps it was
# forked with does nothing.
wget_deadline() {
	wget "$@" &
	download_pid=$!
	(
		left=$MAX_TIME
		while [ "$left" -gt 0 ]; do
			sleep 1
			kill -0 "$download_pid" || exit 0
			left=$((left - 1))
		done
		kill -KILL "$download_pid"
	) </dev/null >/dev/null 2>&1 &
	watchdog_pid=$!
	trap 'kill "$download_pid" "$watchdog_pid" 2>/dev/null || :; wait "$download_pid" "$watchdog_pid" 2>/dev/null || :; exit 1' HUP INT TERM
	if wait "$download_pid"; then
		status=0
	else
		status=$?
	fi
	kill "$watchdog_pid" 2>/dev/null || :
	wait "$watchdog_pid" 2>/dev/null || :
	trap 'exit 1' HUP INT TERM
	return "$status"
}

fetch() {
	# fetch <url> -> stdout
	if [ "$downloader" = curl ]; then
		curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL \
			--connect-timeout "$CONNECT_TIMEOUT" --max-time "$MAX_TIME" "$1"
	else
		wget_deadline --https-only --tries=1 --timeout="$CONNECT_TIMEOUT" -qO- "$1"
	fi
}

fetch_to() {
	# fetch_to <url> <dest-file>
	if [ "$downloader" = curl ]; then
		curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL \
			--connect-timeout "$CONNECT_TIMEOUT" --max-time "$MAX_TIME" "$1" -o "$2"
	else
		wget_deadline --https-only --tries=1 --timeout="$CONNECT_TIMEOUT" -qO "$2" "$1"
	fi
}

# Map uname to a release target triple. Linux prefers the musl leg: it is
# statically linked, so it runs on any glibc version (Ubuntu 22.04, Debian 12,
# RHEL 9, Amazon Linux 2, ...) instead of requiring whatever glibc the build
# runner shipped.
os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
Linux) os_part="unknown-linux-musl" ;;
Darwin) os_part="apple-darwin" ;;
*) err "unsupported OS: $os (must build from source)" ;;
esac
case "$arch" in
x86_64 | amd64) arch_part="x86_64" ;;
aarch64 | arm64) arch_part="aarch64" ;;
*) err "unsupported architecture: $arch" ;;
esac
target="${arch_part}-${os_part}"

# curl, else GNU wget. BusyBox's wget has neither --version nor the options
# `wget_deadline` is called with (STO-74).
if command -v curl >/dev/null 2>&1; then
	downloader=curl
elif wget --version >/dev/null 2>&1; then
	downloader=wget
else
	err "need curl or GNU wget on PATH"
fi

# Resolve the version: explicit MIND_VERSION, else the latest release tag.
version="${MIND_VERSION:-}"
if [ -z "$version" ]; then
	metadata="$(fetch "https://api.github.com/repos/${REPO}/releases/latest")" || err "could not download latest release metadata"
	tag="$(printf '%s\n' "$metadata" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' \
		| head -n 1)"
	[ -n "$tag" ] || err "could not determine the latest release; set MIND_VERSION"
	version="${tag#v}"
else
	# One leading `v` is stripped, as `evolve --to` does.
	version="${version#v}"
fi

# The version becomes part of a download URL and of the local archive path, so
# it is a release-tag shape and nothing else (STO-89): a `/`, `..`, `?`, or `#`
# would send the request to another path or write outside the temp dir.
# `evolve --to` refuses the same values and also checks the semver shape.
case "$version" in
"" | *[!0-9A-Za-z.+-]* | .* | *..* | -*)
	err "invalid version: ${version} (expected e.g. 1.2.3 or 1.2.3-rc1)"
	;;
esac

asset="mind-${version}-${target}.tar.gz"
url="https://github.com/${REPO}/releases/download/v${version}/${asset}"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
# Not every sh runs the EXIT trap when a signal ends it.
trap 'exit 1' HUP INT TERM

# Compatibility rule (STO-71): this script is served from `main` (see README.md
# / docs/src/install.md / docs/landing/index.html, all fetching it from
# raw.githubusercontent.com/.../main/resources/install.sh) but it resolves the
# version to install from the latest GitHub RELEASE, not from main. Those two
# can disagree about which asset legs exist: main may already build a target
# whose musl leg the latest published release does not carry yet. So this
# script must resolve against the latest release's actual asset set, never
# assume it matches whatever main currently builds.
echo "mind-install: downloading ${asset}"
if ! fetch_to "$url" "$tmp/$asset"; then
	# The musl leg may not exist on the latest release yet (see the
	# compatibility rule above). On Linux only, fall back to the gnu leg, which
	# every published release carries, and retry once before giving up.
	if [ "$os" = "Linux" ] && [ "$target" = "${arch_part}-unknown-linux-musl" ]; then
		echo "mind-install: musl asset unavailable for ${version}, retrying with gnu"
		target="${arch_part}-unknown-linux-gnu"
		asset="mind-${version}-${target}.tar.gz"
		url="https://github.com/${REPO}/releases/download/v${version}/${asset}"
		fetch_to "$url" "$tmp/$asset" || err "download failed: $url"
	else
		err "download failed: $url"
	fi
fi

# Verify the tarball against the published checksums.
sums_url="https://github.com/${REPO}/releases/download/v${version}/SHA256SUMS"
echo "mind-install: downloading SHA256SUMS"
fetch_to "$sums_url" "$tmp/SHA256SUMS" || err "could not download SHA256SUMS"
# Exact match on the filename field (awk field splitting, not a grep regex),
# so a `.` in the asset name (e.g. the version) is never a metacharacter and a
# same-prefix asset name can never match.
expected="$(awk -v f="$asset" '$2 == f { print $1 }' "$tmp/SHA256SUMS")"
[ -n "$expected" ] || err "SHA256SUMS has no entry for ${asset}"
if command -v sha256sum >/dev/null 2>&1; then
	actual="$(sha256sum "$tmp/$asset" | awk '{print $1}')"
elif command -v shasum >/dev/null 2>&1; then
	actual="$(shasum -a 256 "$tmp/$asset" | awk '{print $1}')"
else
	err "need sha256sum or shasum to verify the download; install one and retry"
fi
[ "$expected" = "$actual" ] || err "checksum mismatch for ${asset}: expected ${expected}, got ${actual}"
echo "mind-install: checksum OK"

# Verify GitHub build provenance when `gh` is available. This confirms the
# artifact was built by this repo's release workflow (not just that it is
# byte-identical to a possibly-substituted SHA256SUMS entry). By default it is
# soft: it never fails the install when `gh` is absent or the check errors.
# MIND_REQUIRE_ATTESTATION=1 makes it mandatory (STO-92): no `gh`, or a failed
# check, stops the install before anything is extracted. So does any other value
# but 0, so that `true` is not read as "off".
case "${MIND_REQUIRE_ATTESTATION:-0}" in
0) require_attestation=0 ;;
*) require_attestation=1 ;;
esac
if command -v gh >/dev/null 2>&1; then
	if gh attestation verify "$tmp/$asset" --repo "$REPO" \
		--signer-workflow "${REPO}/.github/workflows/release.yml" >/dev/null 2>&1; then
		echo "mind-install: build provenance verified"
	elif [ "$require_attestation" = "1" ]; then
		err "build provenance could not be verified for ${asset} (MIND_REQUIRE_ATTESTATION is set)"
	else
		echo "mind-install: build provenance could not be verified (continuing)" >&2
	fi
elif [ "$require_attestation" = "1" ]; then
	err "MIND_REQUIRE_ATTESTATION needs gh on PATH to verify build provenance"
fi

tar -xzf "$tmp/$asset" -C "$tmp" || err "could not extract $asset"
[ -f "$tmp/mind" ] || err "archive did not contain a 'mind' binary"

mkdir -p "$INSTALL_DIR" || err "could not create install directory: ${INSTALL_DIR}"
[ ! -d "$INSTALL_DIR/mind" ] || err "executable path is a directory: ${INSTALL_DIR}/mind"
staged="$(mktemp "$INSTALL_DIR/.mind.XXXXXXXX")" || err "could not stage binary in ${INSTALL_DIR}"
trap 'rm -f "$staged"; rm -rf "$tmp"' EXIT
if ! cp "$tmp/mind" "$staged" || ! chmod 0755 "$staged"; then
	err "could not stage binary in ${INSTALL_DIR}; check permissions"
fi
# -f alone can move into a directory; recheck before the atomic rename.
[ ! -d "$INSTALL_DIR/mind" ] || err "executable path is a directory: ${INSTALL_DIR}/mind"
mv -f "$staged" "$INSTALL_DIR/mind" || err "could not replace ${INSTALL_DIR}/mind"

echo "mind-install: installed mind ${version} to ${INSTALL_DIR}/mind"
case ":${PATH}:" in
*":${INSTALL_DIR}:"*) ;;
*) echo "mind-install: add ${INSTALL_DIR} to your PATH, e.g. export PATH=\"${INSTALL_DIR}:\$PATH\"" ;;
esac
}
