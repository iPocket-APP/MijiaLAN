#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)/$(uname -m)" == Linux/x86_64 ]] || { echo 'Use the x86_64 NAS build environment.' >&2; exit 1; }
build="${MIJIALAN_LINUX_BUILD:?Set the Rust release build number}"
[[ "$build" =~ ^[1-9][0-9]*$ ]] || exit 1
out="${MIJIALAN_ARTIFACT_DIR:-$PWD/artifacts}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
version="$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')"
name="MijiaLAN-rs-$version-b$build"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

# Pin the official fnOS packer, and keep it in the build workspace.
fnpack="$scratch/fnpack"
curl -fsSL --retry 2 --max-time 60 https://static2.fnnas.com/fnpack/fnpack-1.2.3-linux-amd64 -o "$fnpack"
printf '%s  %s\n' 54b97fa7b70968c4d05c79840f5daeff508957d0bb2062fdb0376d00d9615c93 "$fnpack" | sha256sum -c
chmod 0755 "$fnpack"

icon=crates/desktop/resources/windows/app-icon.svg
rsvg-convert -w 256 -h 256 "$icon" -o "$scratch/icon256.png"
rsvg-convert -w 64 -h 64 "$icon" -o "$scratch/icon64.png"
privilege='{"defaults":{"run-as":"package"}}'

build_payload() {
    local target="$1" expected_machine="$2" runner="$3" payload_dir="$4"
    cargo build --locked --release -p mijialan-cli --no-default-features --target "$target"
    local binary="${CARGO_TARGET_DIR:-target}/$target/release/mijia-rust"
    if readelf -l "$binary" | grep -q INTERP || readelf -d "$binary" | grep -q NEEDED; then
        echo "NAS bridge ($target) must be statically linked without dynamic interpreter" >&2
        exit 1
    fi
    if ! readelf -h "$binary" | grep -Fq "$expected_machine"; then
        echo "Unexpected ELF machine for $target" >&2
        exit 1
    fi
    local actual_version
    if [[ -n "$runner" ]]; then
        actual_version="$("$runner" "$binary" --version)"
    else
        actual_version="$("$binary" --version)"
    fi
    test "$actual_version" = "mijia-rust $version"

    mkdir -p "$payload_dir/bin"
    install -m 0755 "$binary" "$payload_dir/bin/mijia-rust"
    install -m 0755 packaging/nas/service.sh "$payload_dir/bin/service"
    cp LICENSE THIRD_PARTY_NOTICES.md PRIVACY.md "$payload_dir/"
    cp -R licenses "$payload_dir/licenses"
    cargo metadata --locked --format-version 1 --filter-platform "$target" > "$scratch/cargo-$target.json"
    python3 scripts/collect-cargo-licenses.py "$scratch/cargo-$target.json" "$payload_dir/licenses/cargo"
}

build_synology_spk() {
    local synology_arch="$1" payload_dir="$2"
    local spk="$scratch/spk-$synology_arch"
    mkdir -p "$spk"/{scripts,conf,WIZARD_UIFILES}
    tar --owner=0 --group=0 -C "$payload_dir" -czf "$spk/package.tgz" .
    local checksum extractsize
    checksum="$(md5sum "$spk/package.tgz" | cut -d ' ' -f1)"
    extractsize="$(du -sk "$payload_dir" | cut -f1)"
    sed -e "s/@VERSION@/$version/" \
        -e "s/@BUILD@/$build/" \
        -e "s/@ARCH@/$synology_arch/" \
        -e "s/@EXTRACTSIZE@/$extractsize/" \
        -e "s/@CHECKSUM@/$checksum/" \
        packaging/nas/synology/INFO > "$spk/INFO"
    if grep -q '@' "$spk/INFO"; then
        echo "Unexpanded placeholder remained in Synology INFO ($synology_arch)" >&2
        exit 1
    fi
    printf '%s\n' "$privilege" > "$spk/conf/privilege"
    cp "$scratch/icon64.png" "$spk/PACKAGE_ICON.PNG"
    cp "$scratch/icon256.png" "$spk/PACKAGE_ICON_256.PNG"
    cp packaging/nas/synology/install_uifile "$spk/WIZARD_UIFILES/install_uifile"
    cat > "$spk/scripts/start-stop-status" <<'DSM'
#!/bin/sh
export NAS_DEST="${SYNOPKG_PKGDEST:?}" NAS_VAR="${SYNOPKG_PKGVAR:?}"
case "${1:-}" in
    prestart|prestop|log) exit 0 ;;
esac
exec "$NAS_DEST/bin/service" "$@"
DSM
    cat > "$spk/scripts/postinst" <<'DSM'
#!/bin/sh
export NAS_DEST="${SYNOPKG_PKGDEST:?}" NAS_VAR="${SYNOPKG_PKGVAR:?}"
exec "$NAS_DEST/bin/service" install
DSM
    for script in preinst preuninst postuninst preupgrade postupgrade; do
        printf '#!/bin/sh\nexit 0\n' > "$spk/scripts/$script"
    done
    chmod 0755 "$spk/scripts/"*
    tar --owner=0 --group=0 -C "$spk" -cf "$out/$name-synology-$synology_arch.spk" \
        INFO package.tgz scripts conf WIZARD_UIFILES PACKAGE_ICON.PNG PACKAGE_ICON_256.PNG
}

payload_x86_64="$scratch/payload-x86_64"
payload_armv8="$scratch/payload-armv8"
build_payload x86_64-unknown-linux-musl "Advanced Micro Devices X86-64" "" "$payload_x86_64"
build_payload aarch64-unknown-linux-musl "AArch64" "qemu-aarch64" "$payload_armv8"

build_synology_spk x86_64 "$payload_x86_64"
build_synology_spk armv8 "$payload_armv8"

(cd "$scratch" && "$fnpack" create mijialan)
fpk="$scratch/mijialan"
mkdir -p "$fpk/app/ui/images" "$fpk/wizard"
find "$fpk" -type f -name .DS_Store -delete
cp -R "$payload_x86_64/." "$fpk/app/"
sed "s/@VERSION@/$version/" packaging/nas/fnos/manifest > "$fpk/manifest"
printf '%s\n' "$privilege" > "$fpk/config/privilege"
printf '{}\n' > "$fpk/config/resource"
cp "$scratch/icon64.png" "$fpk/ICON.PNG"
cp "$scratch/icon256.png" "$fpk/ICON_256.PNG"
cp "$scratch/icon64.png" "$fpk/app/ui/images/icon_64.png"
cp "$scratch/icon256.png" "$fpk/app/ui/images/icon_256.png"
cp packaging/nas/fnos/ui.json "$fpk/app/ui/config"
cp packaging/nas/fnos/install "$fpk/wizard/install"
cp packaging/nas/fnos/install "$fpk/wizard/config"
for entry in main install_callback config_callback; do
    case "$entry" in
        main) argument='"$@"' ;;
        install_callback) argument=install ;;
        config_callback) argument=configure ;;
    esac
    cat > "$fpk/cmd/$entry" <<FNOS
#!/bin/sh
export NAS_DEST="\${TRIM_APPDEST:?}" NAS_VAR="\${TRIM_PKGVAR:?}"
exec "\$NAS_DEST/bin/service" $argument
FNOS
done
chmod 0755 "$fpk/cmd/"*
(cd "$fpk" && "$fnpack" build)
cp "$fpk/mijialan.fpk" "$out/$name-fnos-x86_64-test.fpk"
(cd "$out" && sha256sum \
    "$name-synology-x86_64.spk" \
    "$name-synology-armv8.spk" \
    "$name-fnos-x86_64-test.fpk" > NAS-SHA256SUMS.txt)
