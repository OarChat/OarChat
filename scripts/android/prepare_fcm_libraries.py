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
import json
import os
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
PINNED_ARTIFACTS: list[tuple[str, str, str, str]] = [
    ("androidx.annotation", "annotation", "1.2.0", "jar"),
    ("androidx.arch.core", "core-common", "2.0.0", "jar"),
    ("androidx.arch.core", "core-runtime", "2.0.0", "aar"),
    ("androidx.asynclayoutinflater", "asynclayoutinflater", "1.0.0", "aar"),
    ("androidx.collection", "collection", "1.0.0", "jar"),
    ("androidx.concurrent", "concurrent-futures", "1.1.0", "jar"),
    ("androidx.coordinatorlayout", "coordinatorlayout", "1.0.0", "aar"),
    ("androidx.core", "core", "1.2.0", "aar"),
    ("androidx.cursoradapter", "cursoradapter", "1.0.0", "aar"),
    ("androidx.customview", "customview", "1.0.0", "aar"),
    ("androidx.documentfile", "documentfile", "1.0.0", "aar"),
    ("androidx.drawerlayout", "drawerlayout", "1.0.0", "aar"),
    ("androidx.fragment", "fragment", "1.0.0", "aar"),
    ("androidx.interpolator", "interpolator", "1.0.0", "aar"),
    ("androidx.legacy", "legacy-support-core-ui", "1.0.0", "aar"),
    ("androidx.legacy", "legacy-support-core-utils", "1.0.0", "aar"),
    ("androidx.lifecycle", "lifecycle-common", "2.0.0", "jar"),
    ("androidx.lifecycle", "lifecycle-livedata", "2.0.0", "aar"),
    ("androidx.lifecycle", "lifecycle-livedata-core", "2.0.0", "aar"),
    ("androidx.lifecycle", "lifecycle-runtime", "2.0.0", "aar"),
    ("androidx.lifecycle", "lifecycle-viewmodel", "2.0.0", "aar"),
    ("androidx.loader", "loader", "1.0.0", "aar"),
    ("androidx.localbroadcastmanager", "localbroadcastmanager", "1.0.0", "aar"),
    ("androidx.print", "print", "1.0.0", "aar"),
    ("androidx.slidingpanelayout", "slidingpanelayout", "1.0.0", "aar"),
    ("androidx.swiperefreshlayout", "swiperefreshlayout", "1.0.0", "aar"),
    ("androidx.versionedparcelable", "versionedparcelable", "1.1.0", "aar"),
    ("androidx.viewpager", "viewpager", "1.0.0", "aar"),
    ("com.google.android.datatransport", "transport-api", "3.1.0", "aar"),
    ("com.google.android.datatransport", "transport-backend-cct", "3.1.8", "aar"),
    ("com.google.android.datatransport", "transport-runtime", "3.1.8", "aar"),
    ("com.google.android.gms", "play-services-base", "18.0.1", "aar"),
    ("com.google.android.gms", "play-services-basement", "18.1.0", "aar"),
    ("com.google.android.gms", "play-services-cloud-messaging", "17.2.0", "aar"),
    ("com.google.android.gms", "play-services-stats", "17.0.2", "aar"),
    ("com.google.android.gms", "play-services-tasks", "18.0.1", "aar"),
    ("com.google.errorprone", "error_prone_annotations", "2.9.0", "jar"),
    ("com.google.firebase", "firebase-annotations", "16.2.0", "jar"),
    ("com.google.firebase", "firebase-common", "21.0.0", "aar"),
    ("com.google.firebase", "firebase-common-ktx", "21.0.0", "aar"),
    ("com.google.firebase", "firebase-components", "18.0.0", "aar"),
    ("com.google.firebase", "firebase-datatransport", "18.2.0", "aar"),
    ("com.google.firebase", "firebase-encoders", "17.0.0", "jar"),
    ("com.google.firebase", "firebase-encoders-json", "18.0.0", "aar"),
    ("com.google.firebase", "firebase-encoders-proto", "16.0.0", "jar"),
    ("com.google.firebase", "firebase-iid-interop", "17.1.0", "aar"),
    ("com.google.firebase", "firebase-installations", "17.2.0", "aar"),
    ("com.google.firebase", "firebase-installations-interop", "17.1.0", "aar"),
    ("com.google.firebase", "firebase-measurement-connector", "19.0.0", "aar"),
    ("com.google.firebase", "firebase-messaging", "24.1.0", "aar"),
    ("com.google.guava", "listenablefuture", "1.0", "jar"),
    ("javax.inject", "javax.inject", "1", "jar"),
    ("org.jetbrains", "annotations", "13.0", "jar"),
    ("org.jetbrains.kotlin", "kotlin-stdlib", "1.8.22", "jar"),
    ("org.jetbrains.kotlin", "kotlin-stdlib-common", "1.8.22", "jar"),
    ("org.jetbrains.kotlin", "kotlin-stdlib-jdk7", "1.8.22", "jar"),
    ("org.jetbrains.kotlin", "kotlin-stdlib-jdk8", "1.8.22", "jar"),
    ("org.jetbrains.kotlinx", "kotlinx-coroutines-core-jvm", "1.6.4", "jar"),
    ("org.jetbrains.kotlinx", "kotlinx-coroutines-play-services", "1.6.4", "jar"),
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


def find_android_jar(sdk_dir: Path) -> Path:
    platforms_dir = sdk_dir / "platforms"
    candidates = sorted(platforms_dir.glob("android-*/android.jar"))
    if not candidates:
        raise SystemExit(f"ERROR: No android.jar found under {platforms_dir}")
    # Prefer API 35 (matches NSH default targetSdk 35), else highest available.
    for c in candidates:
        if c.parent.name == "android-35":
            return c
    return candidates[-1]


def download_artifact(group: str, artifact: str, version: str, ext: str, cache_dir: Path) -> Path:
    fname = f"{group}.{artifact}-{version}.{ext}"
    dest = cache_dir / fname
    if dest.is_file() and dest.stat().st_size > 0:
        return dest
    rel = f"{group.replace('.', '/')}/{artifact}/{version}/{artifact}-{version}.{ext}"
    last_err: Exception | None = None
    for repo in REPOS:
        url = f"{repo}/{rel}"
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "oarchat-fcm-packager/1.0"})
            with urllib.request.urlopen(req, timeout=30) as resp:
                data = resp.read()
            tmp = dest.with_suffix(f".{ext}.tmp")
            tmp.write_bytes(data)
            tmp.replace(dest)
            return dest
        except Exception as exc:  # noqa: BLE001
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
        # Drop any children that declare tools:node="remove" (none needed once stripped above,
        # handle before deleting attributes).
        for child in list(elem):
            if child.attrib.get(f"{tools_prefix}node") == "remove":
                elem.remove(child)
                continue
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
    for g, a, v, ext in PINNED_ARTIFACTS:
        p = download_artifact(g, a, v, ext, maven_cache)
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
