#!/bin/sh
set -eu

repository=formetaohy/Grana

fail() {
  printf 'grana: error: %s\n' "$1" >&2
  exit 1
}

printf '\ngrana installer\n\n'
os=$(uname -s)
case "$os" in
  Linux)
    case "$(uname -m)" in
      x86_64|amd64) platform=linux-x64 ;;
      *) fail "x86_64 is required" ;;
    esac
    ;;
  Darwin)
    [ "$(uname -m)" = arm64 ] || fail "arm64 is required"
    platform=macos-arm64
    ;;
  *)
    fail "Linux or macOS is required"
    ;;
esac

printf '  [1/5] Resolving latest release\n'
release=$(curl -fsSL -o /dev/null -w '%{url_effective}' "https://github.com/${repository}/releases/latest") || fail "cannot resolve latest release"
case "$release" in
  */tag/*) ;;
  *) fail "cannot resolve latest release" ;;
esac
tag=${release##*/}
version=${tag#v}
[ -n "$version" ] || fail "cannot resolve latest release"
printf '        v%s (%s)\n\n' "$version" "$platform"

base="https://github.com/${repository}/releases/download/${tag}"
archive="grana-${version}-${platform}.tar.gz"
tmp=$(mktemp -d)
update_dir=""
trap 'rm -rf "$tmp" ${update_dir:+"$update_dir"}' EXIT HUP INT TERM

printf '  [2/5] Downloading %s\n' "$archive"
total=$(curl -fsSLI "${base}/${archive}" | tr -d '\r' | awk 'tolower($1) == "content-length:" { print $2 }' | tail -n 1)
case "$total" in
  ''|*[!0-9]*) total="" ;;
esac
status_file="${tmp}/download.status"
(
  if curl -fsSL "${base}/${archive}" -o "${tmp}/${archive}"; then
    printf '0\n' > "${status_file}"
  else
    printf '%s\n' "$?" > "${status_file}"
  fi
) &
download_pid=$!
while [ ! -f "${status_file}" ]; do
  if [ -f "${tmp}/${archive}" ]; then
    bytes=$(wc -c < "${tmp}/${archive}" | tr -d ' ')
  else
    bytes=0
  fi
  if [ -n "$total" ] && [ "$total" -gt 0 ] 2>/dev/null; then
    percent=$((bytes * 100 / total))
    [ "$percent" -gt 100 ] && percent=100
    cur_mb=$((bytes / 1048576))
    cur_dec=$((bytes % 1048576 * 10 / 1048576))
    total_mb=$((total / 1048576))
    total_dec=$((total % 1048576 * 10 / 1048576))
    printf '\r        %d.%d / %d.%d MB (%3d%%)' "$cur_mb" "$cur_dec" "$total_mb" "$total_dec" "$percent"
  else
    printf '\r        %d MB' "$((bytes / 1048576))"
  fi
  sleep 0.2
done
wait "${download_pid}" || true
if [ "$(cat "${status_file}")" != 0 ]; then
  printf '\n'
  fail "cannot download ${archive}"
fi
bytes=$(wc -c < "${tmp}/${archive}" | tr -d ' ')
if [ -n "$total" ] && [ "$total" -gt 0 ]; then
  percent=$((bytes * 100 / total))
  [ "$percent" -gt 100 ] && percent=100
  printf '\r        %d.%d / %d.%d MB (%3d%%)\n' "$((bytes / 1048576))" "$((bytes % 1048576 * 10 / 1048576))" "$((total / 1048576))" "$((total % 1048576 * 10 / 1048576))" "$percent"
else
  printf '\r        %d MB\n' "$((bytes / 1048576))"
fi
curl -fsSL "${base}/SHA256SUMS" -o "${tmp}/SHA256SUMS" || fail "cannot download SHA256SUMS"

printf '  [3/5] Verifying checksum\n'
expected=$(awk -v name="${archive}" '{ file = $2; sub(/^\*/, "", file); if (file == name) { print $1 } }' "${tmp}/SHA256SUMS")
[ -n "$expected" ] || fail "checksum missing for ${archive}"
if command -v sha256sum >/dev/null 2>&1; then
  actual=$(sha256sum "${tmp}/${archive}" | awk '{ print $1 }')
else
  actual=$(shasum -a 256 "${tmp}/${archive}" | awk '{ print $1 }')
fi
[ "$expected" = "$actual" ] || fail "checksum mismatch for ${archive}"

data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
install_dir="${data_dir}/grana"
bin_dir="${HOME}/.local/bin"
printf '  [4/5] Installing to %s\n' "$install_dir"
mkdir -p "$install_dir" "$bin_dir"
update_dir="${install_dir}/.update.$$"
mkdir -p "$update_dir"
tar -xzf "${tmp}/${archive}" -C "$update_dir"
[ -f "${update_dir}/grana" ] || fail "archive is missing grana"
rm -f "${install_dir}/grana.old"
mv -f "${update_dir}/grana" "${install_dir}/grana"
chmod 755 "${install_dir}/grana"
rmdir "$update_dir"
update_dir=""
wrapper="${bin_dir}/grana"
rm -f "$wrapper"
printf '#!/bin/sh\nexec "%s" "$@"\n' "${install_dir}/grana" > "$wrapper"
chmod 755 "$wrapper"
printf '  [5/5] Configuring PATH\n'
case ":${PATH}:" in
  *":${bin_dir}:"*) ;;
  *)
    if [ "$os" = Darwin ]; then
      profile="${HOME}/.zprofile"
      if ! grep -Fqs '.local/bin' "$profile" 2>/dev/null; then
        printf '\nexport PATH="$HOME/.local/bin:$PATH"\n' >> "$profile"
      fi
      printf 'Open a new terminal or run: source %s\n' "$profile"
    else
      printf 'Add %s to PATH\n' "$bin_dir"
    fi
    ;;
esac
printf '\nInstalled grana %s at %s\n' "$version" "${install_dir}/grana"
