#!/usr/bin/env bash
set -euo pipefail
usage='usage: scripts/linux/rpm/new-signing-key.sh [--public FILE]... [--private FILE]

Makes the OpenPGP key that signs the .rpm and the dnf and zypper repository
metadata: one RSA 4096 primary key that only signs, with SHA-512 self-signatures
and no expiry, so rpm 4.16 (RHEL 9), rpm 6 (Fedora 43, Sequoia) and zypper all
verify it. It is made in a throwaway GNUPGHOME that is deleted afterwards.

It writes the ASCII-armored public key to every --public FILE, by default the
two committed copies, scripts/linux/rpm/ardia.asc (the one the signing script
and the install test check against) and apps/site/public/rpm/ardia.asc (served
at https://ardia.dev/rpm/ardia.asc, the gpgkey of ardia.repo). It writes the
ASCII-armored private key, with no passphrase, to --private FILE (mode 0600),
by default a new file in a new private temporary folder, and prints its path
and the key'"'"'s fingerprint. It never uploads anything or sets a secret: store
the private key as the LINUX_RPM_GPG_PRIVATE_KEY repository secret yourself,
then delete the file:

  gh secret set LINUX_RPM_GPG_PRIVATE_KEY -R ardia-browser/ardia < <private file>

  --public FILE   write the public key here (repeatable; replaces the defaults)
  --private FILE  write the private key here; it must not exist yet
  -h, --help      show this help

It needs gpg (apt install gnupg, dnf install gnupg2).'

die() { echo "new-signing-key.sh: $*" >&2; exit 1; }

root=$(cd "$(dirname "$0")/../../.." && pwd -P)
publics=()
private=""
while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help) echo "$usage"; exit 0 ;;
    --public) [ $# -ge 2 ] || die "--public needs a file"; publics+=("$2"); shift 2 ;;
    --private) [ $# -ge 2 ] || die "--private needs a file"; private=$2; shift 2 ;;
    *) echo "$usage" >&2; exit 64 ;;
  esac
done
[ ${#publics[@]} -gt 0 ] || publics=("$root/scripts/linux/rpm/ardia.asc" "$root/apps/site/public/rpm/ardia.asc")
command -v gpg >/dev/null || die "gpg is required (apt install gnupg, dnf install gnupg2)"
if [ -n "$private" ]; then
  [ ! -e "$private" ] && [ ! -L "$private" ] || die "$private already exists: the private key never overwrites a file"
  [ -d "$(dirname "$private")" ] || die "no folder $(dirname "$private") for the private key"
else
  private_dir=$(mktemp -d "${TMPDIR:-/tmp}/ardia-rpm-key.XXXXXX")
  chmod 0700 "$private_dir"
  private="$private_dir/ardia-rpm-signing-key.asc"
fi
for public in "${publics[@]}"; do
  [ -d "$(dirname "$public")" ] || die "no folder $(dirname "$public") for the public key"
done

home=$(mktemp -d "${TMPDIR:-/tmp}/ardia-rpm-gnupg.XXXXXX")
cleanup() {
  gpgconf --homedir "$home" --kill all >/dev/null 2>&1 || true
  rm -rf "$home"
}
trap cleanup EXIT
chmod 0700 "$home"
printf '%s\n' 'trust-model always' 'no-auto-check-trustdb' 'cert-digest-algo SHA512' 'personal-digest-preferences SHA512 SHA384 SHA256' 'default-preference-list SHA512 SHA384 SHA256 AES256 AES192 AES ZLIB BZIP2 ZIP Uncompressed' > "$home/gpg.conf"
gpg --homedir "$home" --batch --quiet --gen-key 2>/dev/null <<'EOF' || die "gpg could not make the key"
%no-protection
Key-Type: RSA
Key-Length: 4096
Key-Usage: sign
Name-Real: Ardia
Name-Comment: rpm packages and repository
Name-Email: hello@ardia.dev
Expire-Date: 0
%commit
EOF
fingerprint=$(gpg --homedir "$home" --batch --with-colons --list-secret-keys | awk -F: '$1 == "fpr" { print $10; exit }')
[[ "$fingerprint" =~ ^[0-9A-F]{40}$ ]] || die "gpg made a key without a fingerprint"
(umask 077 && gpg --homedir "$home" --batch --armor --export-secret-keys "$fingerprint" > "$private")
chmod 0600 "$private"
for public in "${publics[@]}"; do
  gpg --homedir "$home" --batch --armor --export-options export-minimal --export "$fingerprint" > "$public"
done
echo "fingerprint $fingerprint"
printf 'public key  %s\n' "${publics[@]}"
echo "private key $private"
