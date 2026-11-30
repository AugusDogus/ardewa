#!/usr/bin/env bash
set -euo pipefail

usage="usage: publish.sh <version> [--dry-run] [--break-lock]"
version="${1:?$usage}"
shift
dry=0
break_lock=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry=1 ;;
    --break-lock) break_lock=1 ;;
    *) echo "error: unknown option $arg ($usage)" >&2; exit 1 ;;
  esac
done
here="$(cd "$(dirname "$0")" && pwd)"
root="$(git -C "$here" rev-parse --show-toplevel)"
. "$root/scripts/lib/releases.sh"
dist="${RELEASE_DIST:-$root/dist/$version}"
die() { echo "error: $*" >&2; exit 1; }
run() {
  echo "+ $*"
  [ "$dry" = 1 ] || "$@"
}

channel="$(channel_of "$version")"
dmg="$dist/Ardia-$version.dmg"
zip="$dist/Ardia-$version.zip"
feed="$dist/appcast.xml"

assets=()
for file in "$dmg" "$zip" "$feed"; do
  [ -f "$file" ] || die "no $file (scripts/release.sh $version first)"
  assets+=("$file")
done
app_symbols="$dist/$(app_symbols_name "$version")"
app_uuids="$dist/$(app_uuids_name "$version")"
for file in "$app_symbols" "$app_uuids"; do
  [ -f "$file" ] && [ -s "$file" ] || die "no $file: a release ships the app's symbols, or its crashes can't be named (scripts/release.sh packs them; in CI the sign job's release artifact carries them)"
  assets+=("$file")
done
echo "PASS  the app's symbols join the release"
built="$dist/appcast.built.xml"
[ -f "$built" ] || cp "$feed" "$built"
delta_lines="$(appcast deltas "$built" "$version")" || die "couldn't read $version's deltas from $built"
deltas=0
while read -r from url length signature; do
  [ -n "$from" ] || continue
  name="${url##*/}"
  delta="$dist/$name"
  [ "$url" = "$REPO_URL/releases/download/v$version/$name" ] || die "$version's delta from build $from points at $url, not at v$version's release"
  [ -f "$delta" ] || die "no $delta: the appcast lists it (in CI the sign job's release artifact carries the .delta files)"
  [ "$length" = "$(stat -f %z "$delta")" ] || die "the appcast's length for $name is $length, the file is $(stat -f %z "$delta")"
  assets+=("$delta")
  deltas=$((deltas + 1))
done <<<"$delta_lines"
echo "PASS  $deltas Sparkle delta(s) join the release"
"$root/scripts/release/check-packages.sh" "$dist" "$version" || die "the update zip or the DMG isn't laid out as installs expect (scripts/release/check-packages.sh)"
linux="$dist/linux"
rpm_repodata=()
rpm_package_url=""
rpm_package_digest=""
rpm_repodata_in() {
  local folder=$1 listing kind value digest
  shift
  listing=$(python3 -I "$root/scripts/linux/rpm/repodata.py" check --dir "$folder" "$@") || return 1
  rpm_repodata=()
  rpm_package_url=""
  rpm_package_digest=""
  while read -r kind value digest; do
    case "$kind" in
      file) rpm_repodata+=("$folder/$value") ;;
      package) rpm_package_url=$value; rpm_package_digest=$digest ;;
    esac
  done <<<"$listing"
  [ ${#rpm_repodata[@]} -gt 2 ] && [ -n "$rpm_package_url" ] && [ -n "$rpm_package_digest" ]
}
rpm_signature_checked() {
  local folder=$1 home status=0
  type -P gpg >/dev/null || return 2
  home=$(mktemp -d "${TMPDIR:-/tmp}/ardia-rpm-verify.XXXXXX")
  chmod 0700 "$home"
  if gpg --homedir "$home" --batch --quiet --import "$root/scripts/linux/rpm/ardia.asc" 2>/dev/null; then
    gpg --homedir "$home" --batch --quiet --trust-model always --verify "$folder/ardia-rpm-repodata-repomd.xml.asc" "$folder/ardia-rpm-repodata-repomd.xml" 2>/dev/null || status=1
  else
    status=1
  fi
  gpgconf --homedir "$home" --kill all >/dev/null 2>&1 || true
  rm -rf "$home"
  return "$status"
}
if [ -d "$linux" ]; then
  linux_package="$linux/Ardia-$version-linux-x64.tar.xz"
  linux_cli="$linux/ardia-cli-$version-linux-x64.tar.gz"
  linux_appimage="$linux/Ardia-$version-linux-x64.AppImage"
  linux_arch="$linux/ardia-bin-$version.src.tar.gz"
  provenance="$linux/provenance.txt"
  [ -f "$provenance" ] || die "$linux has no provenance.txt"
  grep -q '^engine key [0-9a-f]\{40\} (exact[,)]' "$provenance" && ! grep -q 'uncommitted changes' "$provenance" \
    || die "$linux is a Linux test build (an inexact engine or uncommitted changes, $provenance), not a release"
  linux_files=("$linux_package" "$linux_appimage" "$linux_arch" "$linux_cli")
  rpm_shipped=0
  for format in deb rpm flatpak; do
    if grep -q "^$format dropped" "$provenance"; then
      echo "note: $(grep -m1 "^$format dropped" "$provenance"): the release ships without the .$format"
    else
      linux_files+=("$linux/Ardia-$version-linux-x64.$format")
      [ "$format" != rpm ] || rpm_shipped=1
    fi
  done
  if [ "$rpm_shipped" = 1 ]; then
    linux_rpm="$linux/Ardia-$version-linux-x64.rpm"
    signed_digest="$(sed -n 's/^rpm signed [0-9A-F]\{40\} \([0-9a-f]\{64\}\)$/\1/p' "$provenance" | tail -1)"
    [ -n "$signed_digest" ] \
      || die "$linux_rpm isn't signed ($provenance has no \"rpm signed <fingerprint> <sha256>\" line): sign it with scripts/linux/rpm/sign-release.sh --dir $linux --key <LINUX_RPM_GPG_PRIVATE_KEY file>, or drop it with an \"rpm dropped: <reason>\" line"
    [ -f "$linux_rpm" ] || die "$linux has no $(basename "$linux_rpm") (scripts/linux/release.sh $version first, or remove $linux to publish without Linux)"
    [ "$(shasum -a 256 "$linux_rpm" | cut -d' ' -f1)" = "$signed_digest" ] \
      || die "$linux_rpm isn't the .rpm that was signed (its sha256 isn't $signed_digest, the one provenance.txt recorded at signing): sign it again with scripts/linux/rpm/sign-release.sh"
    echo "PASS  the .rpm is the one signed ($(sed -n 's/^rpm signed \([0-9A-F]\{40\}\) .*/\1/p' "$provenance" | tail -1))"
    if [ "$channel" = stable ]; then
      rpm_repodata_in "$linux" --version "$version" --sha256 "$signed_digest" \
        || die "$linux has no whole dnf and zypper repository for the signed .rpm (above; scripts/linux/rpm/sign-release.sh writes it)"
      signed_pair="$(sed -n 's/^rpm repo \([0-9a-f]\{64\}\) \([0-9a-f]\{64\}\)$/\1 \2/p' "$provenance" | tail -1)"
      [ -n "$signed_pair" ] || die "$provenance has no \"rpm repo <sha256> <sha256>\" line, the repomd.xml and .asc sign-release.sh verified: sign it again with scripts/linux/rpm/sign-release.sh"
      [ "$signed_pair" = "$(shasum -a 256 "$linux/ardia-rpm-repodata-repomd.xml" | cut -d' ' -f1) $(shasum -a 256 "$linux/ardia-rpm-repodata-repomd.xml.asc" | cut -d' ' -f1)" ] \
        || die "$linux's ardia-rpm-repodata-repomd.xml and .asc aren't the pair sign-release.sh verified ($provenance): sign it again with scripts/linux/rpm/sign-release.sh"
      signature=0
      rpm_signature_checked "$linux" || signature=$?
      [ "$signature" != 1 ] || die "$linux's repomd.xml.asc doesn't verify with scripts/linux/rpm/ardia.asc"
      assets+=("${rpm_repodata[@]}")
      echo "PASS  the dnf and zypper repository of the signed .rpm joins the release: ${rpm_repodata[*]##*/}"
    fi
  fi
  linux_sums=()
  for file in "${linux_files[@]}"; do
    for asset in "$file" "$file.sha256"; do
      [ -f "$asset" ] || die "$linux has no $(basename "$asset") (scripts/linux/release.sh $version first, or remove $linux to publish without Linux)"
      assets+=("$asset")
    done
    linux_sums+=("${file##*/}.sha256")
  done
  (cd "$linux" && shasum -a 256 -c --quiet "${linux_sums[@]}") \
    || die "the Linux assets in $linux don't match their .sha256 files"
  echo "PASS  the Linux assets join the release: ${linux_files[*]##*/}"
  linux_update="$linux/Ardia-$version-linux-update.txt"
  if [ -f "$linux_update" ] && [ -f "$linux_update.sig" ]; then
    assets+=("$linux_update" "$linux_update.sig")
    echo "PASS  the signed Linux self-update manifest joins the release"
  else
    echo "note: no signed $(basename "$linux_update") in $linux: installed Linux apps won't update themselves to $version"
  fi
else
  echo "note: no $linux: the release ships without the Linux tarball"
fi
windows="$dist/windows"
if [ -d "$windows" ]; then
  windows_assets=()
  for cpu in x64 arm64; do
    windows_setup="Ardia-$version-windows-$cpu-setup.exe"
    for file in "$windows/$windows_setup" "$windows/$windows_setup.sha256"; do
      [ -f "$file" ] || die "$windows has no $(basename "$file") (the Release workflow's windows job makes them, or remove $windows to publish without Windows)"
    done
    windows_assets+=("$windows_setup")
  done
  windows_source="Ardia-$version-windows-source.tar.xz"
  for file in "$windows/$windows_source" "$windows/$windows_source.sha256"; do
    [ -f "$file" ] || die "$windows has no $(basename "$file"): the installers ship only beside their engine's source"
  done
  windows_assets+=("$windows_source")
  stamped_version="$(python3 -I -c 'import json, sys; print(json.load(open(sys.argv[1]))["version"])' "$windows/Ardia.build.json" 2>/dev/null)" \
    || die "$windows has no readable Ardia.build.json"
  [ "$stamped_version" = "$version" ] || die "the Windows installers in $windows are Ardia $stamped_version, not $version"
  (cd "$windows" && for file in "${windows_assets[@]}"; do shasum -a 256 -c --quiet "$file.sha256" || exit 1; done) \
    || die "the Windows files in $windows don't match their .sha256 files"
  for file in "${windows_assets[@]}"; do assets+=("$windows/$file" "$windows/$file.sha256"); done
  echo "PASS  the Windows installers and their engine's source join the release"
else
  echo "note: no $windows: the release ships without the Windows installers"
fi
item_channel="$(appcast channel "$built" "$version")"
[ "$item_channel" = "$channel" ] || die "$version's item in $feed is on the $item_channel channel, not $channel"
[ -f "$dist/release-notes.md" ] || die "no $dist/release-notes.md"
if ! git -C "$root" ls-remote --exit-code --tags origin "refs/tags/v$version" >/dev/null 2>&1; then
  [ "$dry" = 1 ] && echo "note: v$version isn't on origin yet (git tag v$version && git push origin main v$version)" \
    || die "push the tag first: git tag v$version && git push origin main v$version"
fi
. "$here/publish-lock.sh"

work="$(mktemp -d "${TMPDIR:-/tmp}/ac-publish.XXXXXX")"
trap 'release_lock; rm -rf "$work"' EXIT
trap 'exit 130' INT TERM HUP
take_lock "$version" "$dry" "$break_lock"
stable_tag="$(latest_stable_tag)"
release_digests() {
  gh api "repos/$REPO/releases/tags/$1" --jq '.assets[] | "\(.name) \(.digest // "")"' > "$2" 2>/dev/null
}
previous_repodata=()
previous_check=""
previous_repository() {
  local carried="$work/rpm-repodata" digests="$work/rpm-repodata-digests" file name listed attempt tag asset package_digests signature=0
  previous_repodata=()
  release_digests "$stable_tag" "$digests" || { echo "warning: couldn't list $stable_tag's assets and their digests, so $version keeps none of its dnf and zypper repository"; return 1; }
  grep -q '^ardia-rpm-repodata-' "$digests" || { echo "note: $stable_tag has no dnf and zypper repository"; return 1; }
  mkdir -p "$carried"
  for attempt in 1 2 3; do
    gh release download "$stable_tag" -R "$REPO" -p 'ardia-rpm-repodata-*' -D "$carried" --clobber && break
    [ "$attempt" = 3 ] && { echo "warning: $stable_tag's ardia-rpm-repodata-* files wouldn't download, so $version keeps none of them"; return 1; }
    sleep 5
  done
  for file in "$carried"/ardia-rpm-repodata-*; do
    name="${file##*/}"
    listed="$(awk -v name="$name" '$1 == name { print $2 }' "$digests")"
    [ "$listed" = "sha256:$(shasum -a 256 "$file" | cut -d' ' -f1)" ] \
      || { echo "warning: $name doesn't match the digest $stable_tag lists for it (${listed:-none}), so $version keeps none of $stable_tag's repository"; return 1; }
  done
  rpm_repodata_in "$carried" || { echo "warning: $stable_tag's ardia-rpm-repodata-* files aren't a whole repository (above), so $version keeps none of them"; return 1; }
  rpm_signature_checked "$carried" || signature=$?
  case "$signature" in
    0) previous_check="its repomd.xml.asc verified with scripts/linux/rpm/ardia.asc" ;;
    1) echo "warning: $stable_tag's repomd.xml.asc doesn't verify with scripts/linux/rpm/ardia.asc, so $version keeps none of its repository"; return 1 ;;
    *) previous_check="no gpg here, so its repomd.xml and .asc are checked only against $stable_tag's asset digests" ;;
  esac
  tag="${rpm_package_url%/*}"
  tag="${tag##*/}"
  asset="${rpm_package_url##*/}"
  package_digests="$work/rpm-package-digests"
  release_digests "$tag" "$package_digests" || { echo "warning: couldn't list $tag's assets, so $stable_tag's repository can't be checked against the .rpm it offers"; return 1; }
  [ "$(awk -v name="$asset" '$1 == name { print $2 }' "$package_digests")" = "sha256:$rpm_package_digest" ] \
    || { echo "warning: $tag's $asset isn't the sha256 $rpm_package_digest $stable_tag's repository offers (or isn't there), so $version keeps none of that repository"; return 1; }
  previous_repodata=("${rpm_repodata[@]}")
}
if [ "$channel" = stable ]; then
  new_repodata=()
  [ ${#rpm_repodata[@]} -eq 0 ] || new_repodata=("${rpm_repodata[@]}")
  previous_kept=0
  previous_repository && previous_kept=1
  if [ ${#new_repodata[@]} -eq 0 ] && [ "$previous_kept" = 1 ]; then
    assets+=("${previous_repodata[@]}")
    echo "PASS  $stable_tag's dnf and zypper repository moves to $version unchanged ($previous_check; its .rpm is still on its release at the sha256 it offers): ${previous_repodata[*]##*/}"
  elif [ ${#new_repodata[@]} -eq 0 ]; then
    echo "note: $version ships no .rpm and carries no repository: https://ardia.dev/rpm/stable/ is empty until a stable ships a signed .rpm (dnf skips it, zypper warns)"
  elif [ "$previous_kept" = 1 ]; then
    kept=()
    for file in "${previous_repodata[@]}"; do
      base="${file##*/}"
      case "$base" in ardia-rpm-repodata-repomd.xml|ardia-rpm-repodata-repomd.xml.asc) continue ;; esac
      [[ " ${new_repodata[*]##*/} " == *" $base "* ]] && continue
      kept+=("$file")
    done
    [ ${#kept[@]} -eq 0 ] || assets+=("${kept[@]}")
    echo "PASS  $stable_tag's ${#kept[@]} metadata file(s) stay beside $version's, for clients that fetched its repomd.xml before latest moved"
  else
    echo "note: $version's repository goes out without $stable_tag's metadata files beside it (above): a client mid-refresh retries"
  fi
fi

merged="$feed"
[ "$dry" = 1 ] && merged="$work/appcast.xml"
if download_live_feed "$stable_tag" "$work/live" && node "$root/scripts/release/feed-check.mjs" "$work/live/appcast.xml" "$version"; then
  appcast merge "$work/live/appcast.xml" "$built" "$version" "$merged"
elif [ "${PUBLISH_NEW_FEED:-0}" = 1 ] || [ "$dry" = 1 ]; then
  echo "note: $stable_tag has no usable appcast.xml: $version starts the feed"
  cp "$built" "$merged"
else
  die "$stable_tag has no usable appcast.xml (missing, empty or not a whole Sparkle appcast), so publishing would start a feed without every earlier release: put the last good one back (docs/releasing.md › Feed recovery), or set PUBLISH_NEW_FEED=1 if $version really starts the feed"
fi
appcast check-above "$merged" "$version"
if [ "$channel" = stable ]; then
  latest_version="${stable_tag#v}"
  [ "$version" != "$latest_version" ] && [ "$(printf '%s\n%s\n' "$latest_version" "$version" | sort -V | tail -1)" = "$version" ] \
    || die "$version isn't above the latest stable release ($latest_version): publishing it as latest would move every download and feed backward"
  echo "PASS  $version is above the latest stable release ($latest_version)"
fi

if [ "$channel" = nightly ]; then
  release_flags=(--prerelease --latest=false)
else
  release_flags=(--latest)
fi
run gh release create "v$version" -R "$REPO" "${release_flags[@]}" --verify-tag --title "Ardia $version" \
  --notes-file "$dist/release-notes.md" "${assets[@]}"
if [ "$channel" = nightly ]; then
  nightly_notes="The newest nightly, always as Ardia-Nightly.dmg (https://ardia.dev/nightly). Now $version: its notes and source are at $REPO_URL/releases/tag/v$version. Every nightly's notes: $RELEASE_NOTES_URL"
  if ! gh release view nightly -R "$REPO" >/dev/null 2>&1; then
    run gh release create nightly -R "$REPO" --prerelease --latest=false --title "Ardia Nightly" --notes "$nightly_notes"
  fi
  cp -c "$dmg" "$work/Ardia-Nightly.dmg"
  run gh release upload nightly -R "$REPO" --clobber "$work/Ardia-Nightly.dmg"
  run gh release edit nightly -R "$REPO" --notes "$nightly_notes"
  run gh release upload "$stable_tag" -R "$REPO" --clobber "$merged"
fi

tap() { [ "${PUBLISH_TAP:-1}" = 0 ] && { echo "note: the Homebrew tap is left alone (PUBLISH_TAP=0): run update-tap.sh $version"; return 0; }; "$here/update-tap.sh" "$@"; }
[ "$dry" = 1 ] && { tap "$version" --dry-run || true; echo "dry run: nothing published"; exit 0; }
status=0
for url in "$LATEST_DOWNLOAD_URL/appcast.xml" "https://ardia.dev/appcast.xml"; do
  for _ in $(seq 1 18); do
    xml="$(curl -fsSL --max-time 20 "$url" 2>/dev/null || true)"
    grep -q "<sparkle:shortVersionString>$version<" <<<"$xml" && break
    sleep 10
  done
  grep -q "<sparkle:shortVersionString>$version<" <<<"$xml" && echo "PASS  $url lists $version" \
    || { echo "FAIL  $url lists $version"; status=1; }
done
if [ "$channel" = nightly ]; then
  url="$NIGHTLY_DMG_URL"
  size="$(curl -fsSLI --max-time 30 "$url" | awk 'tolower($1) == "content-length:" { n = $2 } END { print n + 0 }')"
  [ "$size" = "$(stat -f %z "$dmg")" ] && echo "PASS  $url is $version's DMG" \
    || { echo "FAIL  $url is $version's DMG (size $size, expected $(stat -f %z "$dmg"))"; status=1; }
  to="$(curl -s -o /dev/null --max-time 15 -w '%{redirect_url}' https://ardia.dev/nightly || true)"
  legacy_nightly_dmg_url="https://github.com/mantrakp04/ardia/releases/download/nightly/Ardia-Nightly.dmg"
  [ "$to" = "$legacy_nightly_dmg_url" ] && to="$(curl -s -o /dev/null --max-time 15 -w '%{redirect_url}' "$legacy_nightly_dmg_url" || true)"
  [ "$to" = "$NIGHTLY_DMG_URL" ] && echo "PASS  https://ardia.dev/nightly leads there" \
    || { echo "FAIL  https://ardia.dev/nightly leads there (goes to ${to:-nothing}: deploy the site, infra/site/nginx.conf)"; status=1; }
fi
tap "$version" || { echo "FAIL  the Homebrew tap's cask is $version"; status=1; }
exit $status
