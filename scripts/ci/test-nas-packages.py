"""Check the actual SPK/FPK payloads and run their lifecycle as a non-root user."""
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request


def unpack(path, dest):
    dest.mkdir()
    subprocess.run(["tar", "-xf", path, "-C", dest, "--no-same-owner", "--no-same-permissions"], check=True)


def parse_synology_info(text):
    fields = {}
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        match = re.fullmatch(r'([a-z0-9_]+)="([^"]*)"', line)
        if not match:
            raise AssertionError(f"Malformed Synology INFO line: {raw_line!r}")
        key, value = match.groups()
        if key in fields:
            raise AssertionError(f"Duplicate Synology INFO key: {key}")
        if "@" in value:
            raise AssertionError(f"Unexpanded template placeholder in INFO {key}={value!r}")
        fields[key] = value
    return fields


def verify_synology_metadata(package_dir, expected_arch):
    info = parse_synology_info((package_dir / "INFO").read_text(encoding="utf-8"))
    assert info.get("package") == "MijiaLAN"
    assert info.get("displayname") == "MijiaLAN"
    assert info.get("arch") == expected_arch, f"Expected arch={expected_arch!r}, got {info.get('arch')!r}"
    assert info.get("os_min_ver") == "7.0-40000", f"Expected DSM 7.0+ os_min_ver, got {info.get('os_min_ver')!r}"
    assert info.get("ctl_stop") == "yes"
    assert info.get("adminport") == "17890"
    extractsize = info.get("extractsize", "")
    assert extractsize.isdigit() and int(extractsize) > 0, f"Invalid extractsize: {extractsize!r}"
    actual_md5 = hashlib.md5((package_dir / "package.tgz").read_bytes()).hexdigest()
    assert info.get("checksum") == actual_md5, "INFO checksum does not match package.tgz MD5"
    return info


def verify_static_elf(binary, expected_machine, emulator=None):
    headers = subprocess.check_output(["readelf", "-h", binary], text=True)
    segments = subprocess.check_output(["readelf", "-l", binary], text=True)
    dynamic = subprocess.check_output(["readelf", "-d", binary], text=True)
    assert expected_machine in headers, f"Expected {expected_machine!r} in ELF header:\n{headers}"
    assert "INTERP" not in segments, "NAS binary must not carry a dynamic ELF interpreter"
    assert "NEEDED" not in dynamic, "NAS binary must not depend on shared libraries"
    cmd_prefix = [emulator, str(binary)] if emulator else [str(binary)]
    subprocess.run([*cmd_prefix, "serve", "--help"], check=True, stdout=subprocess.DEVNULL)


def test_package(package, root, fnos, expected_arch="x86_64"):
    package_dir = root / "package"
    app_dir = root / "target"
    data_dir = root / "var"
    data_dir.mkdir(parents=True)
    unpack(package, package_dir)
    if not fnos:
        verify_synology_metadata(package_dir, expected_arch)
    unpack(package_dir / ("app.tgz" if fnos else "package.tgz"), app_dir)
    priv_path = package_dir / ("config/privilege" if fnos else "conf/privilege")
    assert json.loads(priv_path.read_text())["defaults"]["run-as"] == "package"
    binary = app_dir / "bin/mijia-rust"
    is_cross_arm64 = expected_arch == "armv8"
    verify_static_elf(
        binary,
        "AArch64" if is_cross_arm64 else "Advanced Micro Devices X86-64",
        emulator="qemu-aarch64" if is_cross_arm64 else None,
    )

    address = socket.gethostbyname(socket.gethostname())
    code = "package-fixture-only-52"
    env = dict(os.environ, wizard_lan_ip=address, wizard_setup_code=code, wizard_hap_port="51826")
    if fnos:
        env.update(TRIM_APPDEST=str(app_dir), TRIM_PKGVAR=str(data_dir))
        install = package_dir / "cmd/install_callback"
        main = package_dir / "cmd/main"
    else:
        env.update(SYNOPKG_PKGDEST=str(app_dir), SYNOPKG_PKGVAR=str(data_dir))
        install = package_dir / "scripts/postinst"
        main = package_dir / "scripts/start-stop-status"
    subprocess.run([install], env=env, check=True)
    assert (data_dir / "setup-code").stat().st_mode & 0o777 == 0o600
    assert (data_dir / "network.conf").read_text() == f"{address} 51826\n"

    if is_cross_arm64:
        # Container hosts without binfmt_misc cannot background foreign-arch daemons directly;
        # verify reinstall idempotency on top of the QEMU CLI check and INFO/ELF validation above.
        subprocess.run([install], env=dict(env, wizard_hap_port="51829"), check=True)
        assert (data_dir / "network.conf").read_text() == f"{address} 51826\n"
        print(f"Verified cross-compiled ARMv8 SPK metadata, static ELF, QEMU CLI & install: {package.name}")
        return

    subprocess.run([main, "start"], env=env, check=True)
    try:
        subprocess.run([main, "status"], env=env, check=True)
        subprocess.run([main, "start"], env=env, check=True)
        base = f"http://{address}:17890"
        browser = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with browser.open(base, timeout=3) as response:
            assert response.status == 200 and b"MijiaLAN" in response.read()
        unlock = urllib.request.Request(
            f"{base}/api/unlock", json.dumps({"code": code}).encode(),
            {"Content-Type": "application/json", "Origin": base}, method="POST",
        )
        with browser.open(unlock, timeout=3) as response:
            assert response.status == 204
        try:
            browser.open(unlock, timeout=3)
        except urllib.error.HTTPError as error:
            assert error.code == 401
        else:
            raise AssertionError("A one-time setup code was accepted twice")
        assert not (data_dir / "setup-code").exists()
        assert code not in (data_dir / "bridge.log").read_text()
        key = data_dir / "keys/master.key"
        original = hashlib.sha256(key.read_bytes()).digest()
    finally:
        subprocess.run([main, "stop"], env=env, check=True)
    assert subprocess.run([main, "status"], env=env).returncode == 3
    # Reinstall with a new payload and the same private storage.
    subprocess.run([install], env=dict(env, wizard_hap_port="51829"), check=True)
    assert (data_dir / "network.conf").read_text() == f"{address} 51826\n"
    subprocess.run([main, "start"], env=env, check=True)
    try:
        assert hashlib.sha256(key.read_bytes()).digest() == original
    finally:
        subprocess.run([main, "stop"], env=env, check=True)
    print(f"Verified packaged service lifecycle: {package.name}")


def verify_manifest_hashes(output):
    manifest = output / "NAS-SHA256SUMS.txt"
    recorded = {}
    for line in manifest.read_text().splitlines():
        digest, filename = line.split(maxsplit=1)
        recorded[filename] = digest
    spk_x86, = output.glob("*-synology-x86_64.spk")
    spk_arm, = output.glob("*-synology-armv8.spk")
    fpk_x86, = output.glob("*-fnos-x86_64-test.fpk")
    expected_files = {spk_x86.name: spk_x86, spk_arm.name: spk_arm, fpk_x86.name: fpk_x86}
    assert set(recorded) == set(expected_files), f"Unexpected NAS manifest entries: {set(recorded)}"
    for name, path in expected_files.items():
        actual = hashlib.sha256(path.read_bytes()).hexdigest()
        assert recorded[name] == actual, f"SHA-256 mismatch for {name}"
    return [(spk_x86, False, "x86_64"), (spk_arm, False, "armv8"), (fpk_x86, True, "x86_64")]


if __name__ == "__main__":
    assert os.getuid() != 0, "Use the package-user test environment"
    output = Path(sys.argv[1])
    for package, fnos, arch in verify_manifest_hashes(output):
        with tempfile.TemporaryDirectory(prefix="mijialan-nas-test-") as temp:
            test_package(package, Path(temp), fnos, arch)
