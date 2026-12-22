#!/bin/sh
# Make a NaN desktop release: notes from CHANGELOG.md, a signed tag,
# release binaries, a source tarball and SHA256SUMS. Pushes nothing.
#
#   tools/release.sh                 everything for the version in Cargo.toml
#   tools/release.sh --version 0.3.0
#   tools/release.sh --no-tag        notes, build and checksums only (CI)
#   tools/release.sh --no-build      notes and tag only
#   tools/release.sh --notes-only    print the version's notes and stop
#
# Before: move the "Yayınlanmadı" entries in CHANGELOG.md under
# "## [X.Y.Z] - date", bump the three Cargo.toml versions, commit.
# After: check target/release-X.Y.Z/, then push the tag yourself; the
# release workflow builds the same files and attaches them to a GitHub
# release.
#
# The tag is signed (`git tag -s`) when git has a signing key (user.signingkey,
# or a default GPG secret key); without one the command is printed instead.
# SHA256SUMS gets a detached signature the same way.
#
# Environment: OUT (target/release-X.Y.Z), BIN_DIR (target/release: where
# the binaries are taken from with --no-build or a prebuilt tree).
set -e
cd "$(dirname "$0")/.."

version=
tag=1
build=1
notes_only=
while [ $# -gt 0 ]; do
    case "$1" in
        --version) version=$2; shift ;;
        --no-tag) tag= ;;
        --no-build) build= ;;
        --notes-only) notes_only=1 ;;
        -h|--help) sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "release: unknown argument '$1'" >&2; exit 2 ;;
    esac
    shift
done

crate_version() {
    sed -n 's/^version = "\(.*\)"/\1/p' "$1/Cargo.toml" | head -n1
}
[ -n "$version" ] || version=$(crate_version nande)
for c in nande nandm nanterm; do
    v=$(crate_version "$c")
    if [ "$v" != "$version" ]; then
        echo "release: $c/Cargo.toml says $v, releasing $version: bump them together" >&2
        exit 1
    fi
done
name="v$version"

# the "## [X.Y.Z]" section up to the next "## [" (link lines at the end excluded)
notes() {
    awk -v v="$version" '
        $0 ~ "^## \\[" v "\\]" { on = 1; next }
        on && /^## \[/ { exit }
        on && /^\[[^]]+\]: / { next }
        on { print }
    ' CHANGELOG.md | sed -e '/./,$!d' | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}'
}
text=$(notes)
if [ -z "$text" ]; then
    echo "release: CHANGELOG.md has no '## [$version]' section (move the Yayınlanmadı entries under it)" >&2
    exit 1
fi
if [ -n "$notes_only" ]; then
    printf '%s\n' "$text"
    exit 0
fi

OUT=${OUT:-target/release-$version}
rm -rf "$OUT"
mkdir -p "$OUT"
printf '%s\n' "$text" >"$OUT/RELEASE-NOTES.md"
echo "notes: $OUT/RELEASE-NOTES.md"

has_signing_key() {
    [ -n "$(git config --get user.signingkey)" ] && return 0
    command -v gpg >/dev/null 2>&1 && gpg --list-secret-keys --with-colons 2>/dev/null | grep -q '^sec'
}

if [ -n "$tag" ]; then
    if git rev-parse -q --verify "refs/tags/$name" >/dev/null; then
        echo "tag: $name exists, left alone"
    elif ! git diff --quiet HEAD --; then
        echo "release: uncommitted changes; commit them before tagging" >&2
        exit 1
    elif has_signing_key; then
        git tag -s "$name" -m "NaN desktop $version" -m "$text"
        echo "tag: signed $name"
        git tag -v "$name" >/dev/null 2>&1 && echo "tag: signature verifies"
    else
        echo "tag: no signing key configured (git config user.signingkey, or a GPG key)."
        echo "     Once there is one, run:"
        echo "       git tag -s $name -F $OUT/RELEASE-NOTES.md"
    fi
fi

BIN_DIR=${BIN_DIR:-target/release}
if [ -n "$build" ]; then
    cargo build --release --locked
fi

arch=$(uname -m)
if [ -x "$BIN_DIR/nande" ] && [ -x "$BIN_DIR/nandm" ] && [ -x "$BIN_DIR/nanterm" ]; then
    # binaries plus everything install.sh puts in place, as a tree under
    # /usr/local: sudo tar -C / --strip-components=1 -xzf <file>
    stage=$(mktemp -d)
    DESTDIR="$stage/nan-desktop-$version-$arch" NO_BUILD=1 BIN_DIR="$BIN_DIR" ./install.sh >/dev/null
    cp LICENSE "$stage/nan-desktop-$version-$arch/usr/local/share/doc/nan-desktop/"
    tar -C "$stage" --owner=0 --group=0 --numeric-owner -czf "$OUT/nan-desktop-$version-$arch-linux.tar.gz" "nan-desktop-$version-$arch"
    rm -rf "$stage"
    for b in nande nandm nanterm; do
        cp "$BIN_DIR/$b" "$OUT/$b-$version-$arch-linux"
    done
    echo "binaries: $OUT"
else
    echo "binaries: none in $BIN_DIR (run without --no-build)"
fi

# the source as of the tag when there is one, else HEAD
ref=HEAD
git rev-parse -q --verify "refs/tags/$name" >/dev/null && ref=$name
git archive --format=tar.gz --prefix="nan-desktop-$version/" -o "$OUT/nan-desktop-$version.tar.gz" "$ref"

(cd "$OUT" && sha256sum -- *.tar.gz *-linux 2>/dev/null >SHA256SUMS || sha256sum -- *.tar.gz >SHA256SUMS)
echo "checksums: $OUT/SHA256SUMS"
if has_signing_key; then
    gpg --batch --yes --armor --detach-sign "$OUT/SHA256SUMS" && echo "checksums: signed (SHA256SUMS.asc)"
else
    echo "checksums: not signed (no key); later: gpg --armor --detach-sign $OUT/SHA256SUMS"
fi

echo
echo "Nothing was pushed. To publish:"
echo "  git push origin $name      (the release workflow attaches the files)"
