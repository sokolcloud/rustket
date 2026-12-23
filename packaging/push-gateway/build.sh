#!/usr/bin/env bash
# Builds the push gateway's Linux packages from an unpacked release archive
# (rustket-push-gateway-<version>-linux-<arch>/ with the static binary, LICENSE and
# THIRD-PARTY-NOTICES.txt; .github/workflows/push-gateway.yml makes it). Nothing is
# compiled here: the packages carry the very binary of the archive.
#
#   packaging/push-gateway/build.sh deb <unpacked archive> <out dir>
#   packaging/push-gateway/build.sh rpm <unpacked archive> <out dir>
#
# Prints the package's path. The version is the crate's (its Cargo.toml), the
# architecture the binary's own. deb needs dpkg-deb, rpm needs rpmbuild (Debian and
# Ubuntu: apt-get install rpm); both need readelf.
#
# Environment: DEB_MAINTAINER ("Name <email>"), DEB_REVISION and RPM_RELEASE (default 1),
# SOURCE_DATE_EPOCH (default: the last commit's time).
set -euo pipefail
umask 022

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
NAME=rustket-push-gateway

die() {
    echo "error: $*" >&2
    exit 1
}

[ $# -eq 3 ] || die "usage: $0 deb|rpm <unpacked archive> <out dir>"
KIND="$1"
SRC="$(cd "$2" && pwd)" || die "no directory $2"
mkdir -p "$3"
OUT="$(cd "$3" && pwd)"

for f in "$NAME" LICENSE THIRD-PARTY-NOTICES.txt; do
    [ -f "$SRC/$f" ] || die "$SRC/$f is missing"
done
command -v readelf >/dev/null || die "readelf not found (binutils)"

VERSION="$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$ROOT/crates/$NAME/Cargo.toml")"
[[ "$VERSION" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] ||
    die "cannot read the version from crates/$NAME/Cargo.toml (found '$VERSION')"

# The architecture is the binary's, so a package can never carry the other one's.
machine="$(LC_ALL=C readelf -hW "$SRC/$NAME" | sed -n 's/^ *Machine: *//p')"
case "$machine" in
    *X86-64*) DEB_ARCH=amd64 RPM_ARCH=x86_64 ;;
    *AArch64*) DEB_ARCH=arm64 RPM_ARCH=aarch64 ;;
    *) die "unknown machine of $SRC/$NAME: $machine" ;;
esac
# A package without dependencies on a C library must hold a static binary.
if LC_ALL=C readelf -lW "$SRC/$NAME" | grep -qF 'program interpreter'; then
    die "$SRC/$NAME is not a static binary"
fi

EPOCH="${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" log -1 --format=%ct 2>/dev/null || date +%s)}"

# stage <dir>: the files both packages share.
stage() {
    install -Dm755 "$SRC/$NAME" "$1/usr/bin/$NAME"
    install -Dm644 "$HERE/$NAME.service" "$1/usr/lib/systemd/system/$NAME.service"
    install -Dm644 "$HERE/config.example.toml" "$1/usr/share/doc/$NAME/config.example.toml"
    install -Dm644 "$SRC/THIRD-PARTY-NOTICES.txt" "$1/usr/share/doc/$NAME/THIRD-PARTY-NOTICES.txt"
    # The administrator's configuration and secrets; the install scripts give it to the
    # service's group.
    install -d -m750 "$1/etc/$NAME"
}

build_deb() {
    command -v dpkg-deb >/dev/null || die "dpkg-deb not found"
    local revision="${DEB_REVISION:-1}"
    local maintainer="${DEB_MAINTAINER:-Sergey Sokolov <sokol@xi-ix.org>}"
    local work="$OUT/deb-$DEB_ARCH"
    local tree="$work/${NAME}_${VERSION}-${revision}_${DEB_ARCH}"
    local deb="$OUT/${NAME}_${VERSION}-${revision}_${DEB_ARCH}.deb"
    local doc="$tree/usr/share/doc/$NAME" script

    rm -rf "$work"
    mkdir -p "$tree/DEBIAN"
    stage "$tree"
    gzip -9n "$doc/THIRD-PARTY-NOTICES.txt"
    install -Dm644 "$HERE/deb/copyright" "$doc/copyright"
    cat >"$doc/changelog.Debian" <<EOF
$NAME ($VERSION-$revision) unstable; urgency=medium

  * Package built from the release archive of the Rustket push gateway
    (packaging/push-gateway/build.sh).

 -- $maintainer  $(date -R -u -d "@$EPOCH")
EOF
    gzip -9n "$doc/changelog.Debian"
    install -Dm644 "$HERE/deb/lintian-overrides" "$tree/usr/share/lintian/overrides/$NAME"
    for script in postinst prerm postrm; do
        install -m755 "$HERE/deb/$script" "$tree/DEBIAN/$script"
    done

    cat >"$tree/DEBIAN/control" <<EOF
Package: $NAME
Version: $VERSION-$revision
Architecture: $DEB_ARCH
Maintainer: $maintainer
Installed-Size: $(du -sk --exclude=DEBIAN "$tree" | cut -f1)
Depends: adduser, ca-certificates
Section: net
Priority: optional
Homepage: https://github.com/sokolcloud/rustket
Description: push gateway for Rocket.Chat servers (Rustket)
 A small relay that a Rocket.Chat server uses as its push gateway. Pushes for
 Rustket go out through Firebase (Android) and Apple (iPhone); everything else
 (the official apps) is forwarded unchanged to Rocket.Chat's own gateway, so
 both kinds of apps get their notifications from one server.
 .
 The service rustket-push-gateway starts once the administrator has written
 /etc/rustket-push-gateway/config.toml; an example is in
 /usr/share/doc/rustket-push-gateway.
EOF
    (cd "$tree" && find usr -type f -print0 | LC_ALL=C sort -z | xargs -0 md5sum) >"$tree/DEBIAN/md5sums"
    chmod 644 "$tree/DEBIAN/md5sums"
    find "$tree" -exec touch -h -d "@$EPOCH" {} +

    rm -f "$deb"
    SOURCE_DATE_EPOCH="$EPOCH" dpkg-deb --build --root-owner-group -Zxz "$tree" "$deb" >/dev/null
    rm -rf "$work"
    echo "$deb"
}

build_rpm() {
    command -v rpmbuild >/dev/null || die "rpmbuild not found (Debian/Ubuntu: apt-get install rpm)"
    local release="${RPM_RELEASE:-1}"
    local top="$OUT/rpm-$RPM_ARCH"
    local tree="$top/stage"
    local rpm="$OUT/$NAME-$VERSION-$release.$RPM_ARCH.rpm"

    rm -rf "$top"
    mkdir -p "$tree"
    stage "$tree"
    install -Dm644 "$SRC/LICENSE" "$tree/usr/share/licenses/$NAME/LICENSE"

    rm -f "$rpm"
    SOURCE_DATE_EPOCH="$EPOCH" rpmbuild -bb --quiet --target "$RPM_ARCH" \
        --define "_topdir $top" \
        --define "_rpmdir $OUT" \
        --define "_build_name_fmt %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm" \
        --define "use_source_date_epoch_as_buildtime 1" \
        --define "clamp_mtime_to_source_date_epoch 1" \
        --define "_buildhost rustket" \
        --define "gw_version $VERSION" \
        --define "gw_release $release" \
        --define "gw_stage $tree" \
        "$HERE/$NAME.spec" >&2
    [ -f "$rpm" ] || die "rpmbuild did not produce $rpm"
    rm -rf "$top"
    echo "$rpm"
}

case "$KIND" in
    deb) build_deb ;;
    rpm) build_rpm ;;
    *) die "usage: $0 deb|rpm <unpacked archive> <out dir>" ;;
esac
