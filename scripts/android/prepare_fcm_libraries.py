#!/usr/bin/env python3
"""Prepare Firebase Cloud Messaging (FCM) Android AAR/JAR libraries for NSH packaging.

NSH (`nsh package --target android`) merges Android AAR/JAR libraries natively via
`nsh.json` `android.libraries` without Gradle. This script:
  1. Downloads and caches the pinned `com.google.firebase:firebase-messaging` Maven
     artifact graph from Google Maven / Maven Central.
  2. Strips Gradle-only `tools:` manifest merge rules incompatible with NSH's bounded
     manifest merger while preserving all Android components, permissions, and placeholders.
  3. Compiles `scripts/android/fcm/src/com/oarchat/fcm/*.java` into `oarchat-fcm-bridge.aar`.
  4. Converts the local `google-services.json` (never committed to git) into
     `oarchat-google-services.aar` (`res/values/values.xml` + `AndroidManifest.xml`).
  5. Writes `libraries.json` listing all library paths relative to `apps/oarchat/`.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

REPOS = (
    "https://dl.google.com/dl/android/maven2",
    "https://repo1.maven.org/maven2",
)

# Pinned dependency closure of com.google.firebase:firebase-messaging:24.1.0
# (Android minSdk <= 26, compileSdk <= 35, compatible with NSH 0.11.0).
# Each entry pins (group, artifact, version, ext, sha256_hex).
PINNED_ARTIFACTS: list[tuple[str, str, str, str, str]] = [
    ("androidx.annotation", "annotation", "1.2.0", "jar", "9029262bddce116e6d02be499e4afdba21f24c239087b76b3b57d7e98b490a36"),
    ("androidx.arch.core", "core-common", "2.0.0", "jar", "4b80b337779b526e64b0ee0ca9e0df43b808344d145f8e9b1c42a134dac57ad8"),
    ("androidx.arch.core", "core-runtime", "2.0.0", "aar", "87e65fc767c712b437649c7cee2431ebb4bed6daef82e501d4125b3ed3f65f8e"),
    ("androidx.asynclayoutinflater", "asynclayoutinflater", "1.0.0", "aar", "f7eab60c57addd94bb06275832fe7600611beaaae1a1ec597c231956faf96c8b"),
    ("androidx.collection", "collection", "1.0.0", "jar", "9c8d117b5c2bc120a1cdfeb857e05b495b16c36013570372a708f7827e3ac9f9"),
    ("androidx.concurrent", "concurrent-futures", "1.1.0", "jar", "0ce067c514a0d1049d1bebdf709e344ed3266fe9744275682937cdcb13334e9e"),
    ("androidx.coordinatorlayout", "coordinatorlayout", "1.0.0", "aar", "e508c695489493374d942bf7b4ee02abf7571d25aac4c622e57d6cd5cd29eb73"),
    ("androidx.core", "core", "1.2.0", "aar", "524b8b88ceb6a74a7e44e6b567a135660f211799904cb218bfee5be1166820b2"),
    ("androidx.cursoradapter", "cursoradapter", "1.0.0", "aar", "a81c8fe78815fa47df5b749deb52727ad11f9397da58b16017f4eb2c11e28564"),
    ("androidx.customview", "customview", "1.0.0", "aar", "20e5b8f6526a34595a604f56718da81167c0b40a7a94a57daa355663f2594df2"),
    ("androidx.documentfile", "documentfile", "1.0.0", "aar", "865a061ef2fad16522f8433536b8d47208c46ff7c7745197dfa1eeb481869487"),
    ("androidx.drawerlayout", "drawerlayout", "1.0.0", "aar", "9402442cdc5a43cf62fb14f8cf98c63342d4d9d9b805c8033c6cf7e802749ac1"),
    ("androidx.fragment", "fragment", "1.0.0", "aar", "65dd32d71fe65a32e77989a6cfb1ad09307038927f82a740c7611162d0b518f8"),
    ("androidx.interpolator", "interpolator", "1.0.0", "aar", "33193135a64fe21fa2c35eec6688f1a76e512606c0fc83dc1b689e37add7732a"),
    ("androidx.legacy", "legacy-support-core-ui", "1.0.0", "aar", "0d1260c6e7e6a337f875df71b516931e703f716e90889817cd3a20fa5ac3d947"),
    ("androidx.legacy", "legacy-support-core-utils", "1.0.0", "aar", "a7edcf01d5b52b3034073027bc4775b78a4764bb6202bb91d61c829add8dd1c7"),
    ("androidx.lifecycle", "lifecycle-common", "2.0.0", "jar", "7bad7a188804adea6fa1f35d5ef99b705f20bd93ecadde484760ff86b535fefc"),
    ("androidx.lifecycle", "lifecycle-livedata", "2.0.0", "aar", "c82609ced8c498f0a701a30fb6771bb7480860daee84d82e0a81ee86edf7ba39"),
    ("androidx.lifecycle", "lifecycle-livedata-core", "2.0.0", "aar", "fde334ec7e22744c0f5bfe7caf1a84c9d717327044400577bdf9bd921ec4f7bc"),
    ("androidx.lifecycle", "lifecycle-runtime", "2.0.0", "aar", "e4afc9e636183f6f3e0edf1cf46121a492ffd2c673075bb07f55c7a99dd43cfb"),
    ("androidx.lifecycle", "lifecycle-viewmodel", "2.0.0", "aar", "d6460aea1b6bad80ab14cf88297e9e43bfde8d87c3e5c28f2c508233ffbcc062"),
    ("androidx.loader", "loader", "1.0.0", "aar", "11f735cb3b55c458d470bed9e25254375b518b4b1bad6926783a7026db0f5025"),
    ("androidx.localbroadcastmanager", "localbroadcastmanager", "1.0.0", "aar", "e71c328ceef5c4a7d76f2d86df1b65d65fe2acf868b1a4efd84a3f34336186d8"),
    ("androidx.print", "print", "1.0.0", "aar", "1d5c7f3135a1bba661fc373fd72e11eb0a4adbb3396787826dd8e4190d5d9edd"),
    ("androidx.slidingpanelayout", "slidingpanelayout", "1.0.0", "aar", "76bffb7cefbf780794d8817002dad1562f3e27c0a9f746d62401c8edb30aeede"),
    ("androidx.swiperefreshlayout", "swiperefreshlayout", "1.0.0", "aar", "9761b3a809c9b093fd06a3c4bbc645756dec0e95b5c9da419bc9f2a3f3026e8d"),
    ("androidx.versionedparcelable", "versionedparcelable", "1.1.0", "aar", "9a1d77140ac222b7866b5054ee7d159bc1800987ed2d46dd6afdd145abb710c1"),
    ("androidx.viewpager", "viewpager", "1.0.0", "aar", "147af4e14a1984010d8f155e5e19d781f03c1d70dfed02a8e0d18428b8fc8682"),
    ("com.google.android.datatransport", "transport-api", "3.1.0", "aar", "7dafc39f0ea835473366acc346f7e67fc8443f4c645d999c3e987bcad6b88c7b"),
    ("com.google.android.datatransport", "transport-backend-cct", "3.1.8", "aar", "e17edd1ef7fd475c90baa4e39422332f27087d34bcb46cb48ce86af9a54a612e"),
    ("com.google.android.datatransport", "transport-runtime", "3.1.8", "aar", "cb9353ef1791ae17097d878ca711e25a9c32cec9042adc49b00cadfee1a7290b"),
    ("com.google.android.gms", "play-services-base", "18.0.1", "aar", "2896d76f432be52167295bb9ce45ade25c310aeffc04d28cf8db6a15868e83de"),
    ("com.google.android.gms", "play-services-basement", "18.1.0", "aar", "03ba15f386cf260bde72fc4010fb89a820c47d51ce63bc09297eabe6cce09bdd"),
    ("com.google.android.gms", "play-services-cloud-messaging", "17.2.0", "aar", "27255e7fe9706483816b158db25cf319f6a26a0566feff41597ce8807a350e37"),
    ("com.google.android.gms", "play-services-stats", "17.0.2", "aar", "dd4314a53f49a378ec146103d36232b96c75454d29526336ccbdf132941764d3"),
    ("com.google.android.gms", "play-services-tasks", "18.0.1", "aar", "f106db48c6ccfa8e1315a7adc44aecd02ff7355eb3fa7dcdcba8c283a8eb1681"),
    ("com.google.errorprone", "error_prone_annotations", "2.9.0", "jar", "f947bdc33ae27a6b4aa44799e6c21e1944797bd0010ba43eb82d11446e163694"),
    ("com.google.firebase", "firebase-annotations", "16.2.0", "jar", "46f6d5dfdd2ccf3c40de897a14bd9779314c3319f44bfd31e7e0a20d935a5e3e"),
    ("com.google.firebase", "firebase-common", "21.0.0", "aar", "379287d7171371512493681b398e78c341b333cf974ee81a18b1d56e7c2e385d"),
    ("com.google.firebase", "firebase-common-ktx", "21.0.0", "aar", "25fc80c9bb9ecb1672908718c294afcc4ac1e47473677be060c795e04f120066"),
    ("com.google.firebase", "firebase-components", "18.0.0", "aar", "c7c48a3a80f44a499ebd6473bcfc7dd5a45ef523fabe2414a62515ff3c640972"),
    ("com.google.firebase", "firebase-datatransport", "18.2.0", "aar", "b2b28f6ba173f5e0c4fe3d36a2d7ee5239c7acbf4143b549ecf031a3485b35bb"),
    ("com.google.firebase", "firebase-encoders", "17.0.0", "jar", "282a5a703f9b7eb56508dde97ea918e95d73318b157050f457f7a86dca750150"),
    ("com.google.firebase", "firebase-encoders-json", "18.0.0", "aar", "80aece7e1ef58957ca2fc1957bc9208ec92a3a9528201331d3c63e3182570f97"),
    ("com.google.firebase", "firebase-encoders-proto", "16.0.0", "jar", "293db96a0d1d43f033167881b638d8fde844e4e5495f5101cf52295765295e0e"),
    ("com.google.firebase", "firebase-iid-interop", "17.1.0", "aar", "0b7c3721c84b62e70415307239ed4a7f998989084bf2833f90b9f5bea3095a05"),
    ("com.google.firebase", "firebase-installations", "17.2.0", "aar", "de011e6a3b7961de638f172f2cb66ba304eaa989662a9e2b0f48dff774ccc166"),
    ("com.google.firebase", "firebase-installations-interop", "17.1.0", "aar", "891f3ea799bb3f39b24bf94bb6d951424dde784b5c9b5af1def4bab798705d8d"),
    ("com.google.firebase", "firebase-measurement-connector", "19.0.0", "aar", "dba74d6bf94647ee397bf7afb2ab07f6fe8d13157e56785fa540a2a13ed82c99"),
    ("com.google.firebase", "firebase-messaging", "24.1.0", "aar", "d5ef3eea17208cf214fdec311f7d1c478ed1c19c39a3b06313f11288c72304d9"),
    ("com.google.guava", "listenablefuture", "1.0", "jar", "e4ad7607e5c0477c6f890ef26a49cb8d1bb4dffb650bab4502afee64644e3069"),
    ("javax.inject", "javax.inject", "1", "jar", "91c77044a50c481636c32d916fd89c9118a72195390452c81065080f957de7ff"),
    ("org.jetbrains", "annotations", "13.0", "jar", "ace2a10dc8e2d5fd34925ecac03e4988b2c0f851650c94b8cef49ba1bd111478"),
    ("org.jetbrains.kotlin", "kotlin-stdlib", "1.8.22", "jar", "03a5c3965cc37051128e64e46748e394b6bd4c97fa81c6de6fc72bfd44e3421b"),
    ("org.jetbrains.kotlin", "kotlin-stdlib-common", "1.8.22", "jar", "d0c2365e2437ef70f34586d50f055743f79716bcfe65e4bc7239cdd2669ef7c5"),
    ("org.jetbrains.kotlin", "kotlin-stdlib-jdk7", "1.8.22", "jar", "055f5cb24287fa106100995a7b47ab92126b81e832e875f5fa2cf0bd55693d0b"),
    ("org.jetbrains.kotlin", "kotlin-stdlib-jdk8", "1.8.22", "jar", "4198b0eaf090a4f25b6f7e5a59581f4314ba8c9f6cd1d13ee9d348e65ed8f707"),
    ("org.jetbrains.kotlinx", "kotlinx-coroutines-core-jvm", "1.6.4", "jar", "c24c8bb27bb320c4a93871501a7e5e0c61607638907b197aef675513d4c820be"),
    ("org.jetbrains.kotlinx", "kotlinx-coroutines-play-services", "1.6.4", "jar", "4ee3784c3465caab86adcc4f93956d56ea662aac82e5c2c83ca3c1f0415fe397"),
]

ANDROID_NS = "http://schemas.android.com/apk/res/android"
TOOLS_NS = "http://schemas.android.com/tools"
ET.register_namespace("android", ANDROID_NS)
ET.register_namespace("tools", TOOLS_NS)


def xml_escape(value: str) -> str:
    return (
        value.replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
        .replace('"', "&quot;")
        .replace("'", "&apos;")
    )


def find_android_sdk() -> Path:
    for env_key in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
        val = os.environ.get(env_key, "").strip()
        if val and Path(val).is_dir():
            return Path(val)
    for cand in (
        Path.home() / "Library" / "Android" / "sdk",
        Path.home() / "Android" / "Sdk",
        Path("/usr/local/lib/android/sdk"),
    ):
        if cand.is_dir():
            return cand
    raise SystemExit("ERROR: Android SDK not found (set ANDROID_HOME or ANDROID_SDK_ROOT)")


def _android_api_sort_key(jar_path: Path) -> tuple[int, str]:
    m = re.match(r"^android-(\d+)(?:-(.+))?$", jar_path.parent.name)
    if m:
        return (int(m.group(1)), m.group(2) or "")
    return (-1, jar_path.parent.name)


def find_android_jar(sdk_dir: Path) -> Path:
    platforms_dir = sdk_dir / "platforms"
    candidates = sorted(platforms_dir.glob("android-*/android.jar"), key=_android_api_sort_key)
    if not candidates:
        raise SystemExit(f"ERROR: No android.jar found under {platforms_dir}")
    # Prefer API 35 (matches NSH default targetSdk 35), else highest numeric API level.
    for c in candidates:
        if c.parent.name == "android-35":
            return c
    return candidates[-1]


def verify_sha256_bytes(data: bytes, expected_sha256: str, label: str) -> None:
    actual = hashlib.sha256(data).hexdigest()
    if actual != expected_sha256:
        raise ValueError(f"SHA-256 mismatch for {label}: expected {expected_sha256}, got {actual}")


def download_artifact(
    group: str,
    artifact: str,
    version: str,
    ext: str,
    expected_sha256: str,
    cache_dir: Path,
) -> Path:
    fname = f"{group}.{artifact}-{version}.{ext}"
    dest = cache_dir / fname
    if dest.is_file() and dest.stat().st_size > 0:
        if hashlib.sha256(dest.read_bytes()).hexdigest() == expected_sha256:
            return dest
        dest.unlink(missing_ok=True)
    rel = f"{group.replace('.', '/')}/{artifact}/{version}/{artifact}-{version}.{ext}"
    last_err: Exception | None = None
    for repo in REPOS:
        url = f"{repo}/{rel}"
        tmp = dest.with_suffix(f".{ext}.tmp")
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "oarchat-fcm-packager/1.0"})
            with urllib.request.urlopen(req, timeout=30) as resp:
                data = resp.read()
            verify_sha256_bytes(data, expected_sha256, f"{group}:{artifact}:{version}.{ext}")
            tmp.write_bytes(data)
            tmp.replace(dest)
            return dest
        except Exception as exc:  # noqa: BLE001
            tmp.unlink(missing_ok=True)
            last_err = exc
    raise SystemExit(f"ERROR: Failed to download {group}:{artifact}:{version}.{ext}: {last_err}")


def sanitize_manifest_xml(raw_xml: bytes) -> bytes:
    """Strip Gradle-only `tools:*` merge directives not supported by NSH's bounded merger."""
    root = ET.fromstring(raw_xml)
    tools_prefix = f"{{{TOOLS_NS}}}"
    android_prefix = f"{{{ANDROID_NS}}}"

    def clean(elem: ET.Element) -> None:
        for attr in list(elem.attrib.keys()):
            if attr.startswith(tools_prefix):
                del elem.attrib[attr]
            # Strip appComponentFactory on <application> (NSH manages the host application).
            if elem.tag == "application" and attr == f"{android_prefix}appComponentFactory":
                del elem.attrib[attr]
        for child in list(elem):
            clean(child)

    # First remove explicit tools:node="remove" nodes before stripping attributes.
    def drop_removed(elem: ET.Element) -> None:
        for child in list(elem):
            if child.attrib.get(f"{tools_prefix}node") == "remove":
                elem.remove(child)
            else:
                drop_removed(child)

    drop_removed(root)
    clean(root)
    return ET.tostring(root, encoding="utf-8", xml_declaration=True)


def sanitize_aar(src_aar: Path, out_dir: Path) -> Path:
    dest = out_dir / src_aar.name
    with zipfile.ZipFile(src_aar, "r") as zin:
        manifest_bytes = zin.read("AndroidManifest.xml") if "AndroidManifest.xml" in zin.namelist() else None
        if manifest_bytes is None:
            shutil.copy2(src_aar, dest)
            return dest
        sanitized_manifest = sanitize_manifest_xml(manifest_bytes)
        if sanitized_manifest == manifest_bytes:
            shutil.copy2(src_aar, dest)
            return dest
        tmp = dest.with_suffix(".aar.tmp")
        with zipfile.ZipFile(tmp, "w", compression=zipfile.ZIP_DEFLATED) as zout:
            for info in zin.infolist():
                if info.filename == "AndroidManifest.xml":
                    zout.writestr(info, sanitized_manifest)
                else:
                    zout.writestr(info, zin.read(info.filename))
        tmp.replace(dest)
    return dest


def extract_aar_classes_jar(aar_path: Path, dest_jar: Path) -> Path:
    with zipfile.ZipFile(aar_path, "r") as zf:
        dest_jar.write_bytes(zf.read("classes.jar"))
    return dest_jar


def build_bridge_aar(
    repo_root: Path,
    android_jar: Path,
    downloaded: dict[tuple[str, str], Path],
    out_aar: Path,
) -> Path:
    java_src_dir = repo_root / "scripts" / "android" / "fcm" / "src"
    java_files = sorted(java_src_dir.rglob("*.java"))
    if not java_files:
        raise SystemExit(f"ERROR: No Java sources found under {java_src_dir}")

    javac = shutil.which("javac")
    jar_bin = shutil.which("jar")
    if not javac or not jar_bin:
        raise SystemExit("ERROR: JDK `javac` and `jar` are required to build oarchat-fcm-bridge.aar")

    with tempfile.TemporaryDirectory(prefix="oarchat-fcm-bridge-") as tmp_s:
        tmp = Path(tmp_s)
        cp_dir = tmp / "cp"
        classes_dir = tmp / "classes"
        cp_dir.mkdir()
        classes_dir.mkdir()

        cp_entries = [str(android_jar)]
        for key in (
            ("com.google.firebase", "firebase-messaging"),
            ("com.google.firebase", "firebase-common"),
            ("com.google.android.gms", "play-services-base"),
            ("com.google.android.gms", "play-services-basement"),
            ("com.google.android.gms", "play-services-tasks"),
            ("androidx.annotation", "annotation"),
        ):
            p = downloaded[key]
            if p.suffix == ".aar":
                extracted = extract_aar_classes_jar(p, cp_dir / f"{key[1]}.jar")
                cp_entries.append(str(extracted))
            else:
                cp_entries.append(str(p))

        cmd = [
            javac,
            "--release",
            "8",
            "-encoding",
            "UTF-8",
            "-cp",
            os.pathsep.join(cp_entries),
            "-d",
            str(classes_dir),
            *[str(f) for f in java_files],
        ]
        subprocess.run(cmd, check=True)

        classes_jar = tmp / "classes.jar"
        subprocess.run([jar_bin, "cf", str(classes_jar), "-C", str(classes_dir), "."], check=True)

        bridge_manifest = """<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="com.oarchat.fcm">
    <uses-sdk android:minSdkVersion="26" />
    <application>
        <service
            android:name="com.oarchat.fcm.OarChatFirebaseMessagingService"
            android:exported="false">
            <intent-filter>
                <action android:name="com.google.firebase.MESSAGING_EVENT" />
            </intent-filter>
        </service>
        <meta-data
            android:name="com.google.firebase.messaging.default_notification_channel_id"
            android:value="oarchat_messages" />
    </application>
</manifest>
"""
        tmp_aar = out_aar.with_suffix(".aar.tmp")
        with zipfile.ZipFile(tmp_aar, "w", compression=zipfile.ZIP_DEFLATED) as zout:
            zout.writestr("AndroidManifest.xml", bridge_manifest.encode("utf-8"))
            zout.write(classes_jar, "classes.jar")
            zout.writestr("R.txt", b"")
        tmp_aar.replace(out_aar)
    return out_aar


def build_google_services_aar(google_services_json: Path, package_name: str, out_aar: Path) -> Path:
    data = json.loads(google_services_json.read_text(encoding="utf-8"))
    project_info = data.get("project_info") or {}
    clients = data.get("client") or []

    matched = None
    for c in clients:
        pkg = (c.get("client_info") or {}).get("android_client_info", {}).get("package_name", "")
        if pkg == package_name:
            matched = c
            break
    if matched is None:
        available = [
            (c.get("client_info") or {}).get("android_client_info", {}).get("package_name", "")
            for c in clients
        ]
        raise SystemExit(
            f"ERROR: google-services.json has no Android client for `{package_name}` (found: {available})"
        )

    client_info = matched.get("client_info") or {}
    mobilesdk_app_id = str(client_info.get("mobilesdk_app_id") or "").strip()
    project_id = str(project_info.get("project_id") or "").strip()
    project_number = str(project_info.get("project_number") or "").strip()
    storage_bucket = str(project_info.get("storage_bucket") or "").strip()
    firebase_url = str(project_info.get("firebase_url") or "").strip()

    api_keys = matched.get("api_key") or []
    api_key = str(api_keys[0].get("current_key") or "").strip() if api_keys else ""

    web_client_id = ""
    for oauth in matched.get("oauth_client") or []:
        if oauth.get("client_type") == 3 and oauth.get("client_id"):
            web_client_id = str(oauth["client_id"]).strip()
            break

    if not (mobilesdk_app_id and project_id and project_number and api_key):
        raise SystemExit(
            "ERROR: google-services.json is missing required fields "
            "(mobilesdk_app_id, project_id, project_number, api_key)"
        )

    strings: list[tuple[str, str]] = [
        ("google_app_id", mobilesdk_app_id),
        ("gcm_defaultSenderId", project_number),
        ("google_api_key", api_key),
        ("google_crash_reporting_api_key", api_key),
        ("project_id", project_id),
    ]
    if storage_bucket:
        strings.append(("google_storage_bucket", storage_bucket))
    if firebase_url:
        strings.append(("firebase_database_url", firebase_url))
    if web_client_id:
        strings.append(("default_web_client_id", web_client_id))

    lines = ['<?xml version="1.0" encoding="utf-8"?>', "<resources>"]
    for k, v in strings:
        lines.append(f'    <string name="{xml_escape(k)}" translatable="false">{xml_escape(v)}</string>')
    lines.append("</resources>\n")
    values_xml = "\n".join(lines).encode("utf-8")

    manifest_xml = """<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="com.oarchat.fcm.googleservices">
    <uses-sdk android:minSdkVersion="26" />
</manifest>
""".encode("utf-8")

    r_txt = "\n".join(f"int string {k} 0x0" for k, _ in strings) + "\n"

    tmp_aar = out_aar.with_suffix(".aar.tmp")
    with zipfile.ZipFile(tmp_aar, "w", compression=zipfile.ZIP_DEFLATED) as zout:
        zout.writestr("AndroidManifest.xml", manifest_xml)
        zout.writestr("res/values/values.xml", values_xml)
        zout.writestr("R.txt", r_txt.encode("utf-8"))
    tmp_aar.replace(out_aar)
    return out_aar


def main() -> int:
    parser = argparse.ArgumentParser(description="Prepare Firebase Messaging AARs for NSH Android packaging")
    parser.add_argument("--google-services", required=True, help="Path to google-services.json")
    parser.add_argument("--package-name", default="com.omachat.omachat_app", help="Android applicationId")
    parser.add_argument(
        "--out-dir",
        default="apps/oarchat/.nsh/fcm-libs",
        help="Output directory for prepared AARs/JARs and libraries.json (default: apps/oarchat/.nsh/fcm-libs)",
    )
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parents[2]
    gs_path = Path(args.google_services).expanduser().resolve()
    if not gs_path.is_file():
        raise SystemExit(f"ERROR: google-services.json not found at {gs_path}")

    out_dir = Path(args.out_dir)
    if not out_dir.is_absolute():
        out_dir = (repo_root / out_dir).resolve()
    maven_cache = out_dir / "maven"
    sanitized_dir = out_dir / "sanitized"
    maven_cache.mkdir(parents=True, exist_ok=True)
    sanitized_dir.mkdir(parents=True, exist_ok=True)

    sdk_dir = find_android_sdk()
    android_jar = find_android_jar(sdk_dir)

    downloaded: dict[tuple[str, str], Path] = {}
    library_paths: list[Path] = []
    for g, a, v, ext, expected_sha256 in PINNED_ARTIFACTS:
        p = download_artifact(g, a, v, ext, expected_sha256, maven_cache)
        downloaded[(g, a)] = p
        if ext == "aar":
            library_paths.append(sanitize_aar(p, sanitized_dir))
        else:
            library_paths.append(p)

    bridge_aar = build_bridge_aar(repo_root, android_jar, downloaded, out_dir / "oarchat-fcm-bridge.aar")
    gs_aar = build_google_services_aar(gs_path, args.package_name, out_dir / "oarchat-google-services.aar")
    library_paths.extend([bridge_aar, gs_aar])

    app_dir = (repo_root / "apps" / "oarchat").resolve()
    rel_paths = [os.path.relpath(p, app_dir).replace("\\", "/") for p in library_paths]
    manifest_file = out_dir / "libraries.json"
    manifest_file.write_text(json.dumps({"libraries": rel_paths}, indent=2) + "\n", encoding="utf-8")
    print(f"Prepared {len(rel_paths)} FCM Android libraries -> {manifest_file}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
