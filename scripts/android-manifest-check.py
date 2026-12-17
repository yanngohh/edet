#!/usr/bin/env python3
r"""The Android manifest a release ships is the one the tree promises.

The properties that decide what another app or `adb` can reach live in three
places that only merge at build time: `app/build.gradle.kts` (`isDebuggable`,
tracked), the library manifests (`edet-keystore`'s `allowBackup`, tracked) and
the app manifest `tauri android init` regenerates (untracked). A regenerated
template that flipped `debuggable`, turned backup on or exported a component
would build, sign and ship green. So this reads what was built:

  --apk APK         the merged manifest of a built APK, read with `apkanalyzer
                    manifest print` (the SDK's cmdline-tools, or PATH)
  --source FILE     a manifest as text, the regenerated app manifest before a
                    build merges it

and refuses, in either: `android:debuggable="true"` anywhere; backup allowed
(`allowBackup` other than `false` on a built APK's application, `true` in a
source); and any exported component but the one launcher activity, save one
that only the system or `adb shell` can reach: guarded by a permission no app
can be granted (`SYSTEM_ONLY`; androidx's profile installer exports its
receiver so, behind `android.permission.DUMP`); and what the app never uses and
`edet-background`'s manifest takes out of the notification plugin's
(`RECEIVE_BOOT_COMPLETED`, `WAKE_LOCK`, any component that listens for the
boot): a receiver that starts the process at every boot to restore scheduled
notifications this client never schedules. Exit 0
only where every check ran and held: a manifest it cannot read is a failure,
never a pass with nothing checked.

Stdlib-only.
"""

from __future__ import annotations

import argparse
import glob
import os
import shutil
import subprocess
import sys
import xml.etree.ElementTree as ET

ANDROID = "{http://schemas.android.com/apk/res/android}"
COMPONENTS = ("activity", "activity-alias", "service", "receiver", "provider")

# Permissions whose protection level is signature|privileged|development: held
# by the platform and the `adb shell` user, granted to no installed app.
SYSTEM_ONLY = {"android.permission.DUMP"}

# What `edet-background`'s manifest removes from the notification plugin's
# (`tools:node="remove"`): this client schedules no notification, so nothing
# wakes the process at boot and nothing holds a wake lock.
NEVER_USED = {"android.permission.RECEIVE_BOOT_COMPLETED", "android.permission.WAKE_LOCK"}
BOOT_ACTIONS = {
    "android.intent.action.BOOT_COMPLETED",
    "android.intent.action.LOCKED_BOOT_COMPLETED",
    "android.intent.action.QUICKBOOT_POWERON",
}


def apkanalyzer() -> str:
    found = shutil.which("apkanalyzer")
    if found:
        return found
    home = os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT") or ""
    candidates = sorted(glob.glob(os.path.join(home, "cmdline-tools", "*", "bin", "apkanalyzer")))
    if not candidates:
        raise SystemExit("android-manifest-check: no apkanalyzer on PATH or under $ANDROID_HOME/cmdline-tools")
    return candidates[-1]


def merged(apk: str) -> str:
    out = subprocess.run([apkanalyzer(), "manifest", "print", apk], capture_output=True, text=True)
    if out.returncode != 0 or not out.stdout.strip():
        sys.stderr.write(out.stderr)
        raise SystemExit(f"android-manifest-check: apkanalyzer could not print the manifest of {apk}")
    return out.stdout


def is_launcher(component: ET.Element) -> bool:
    for intent in component.findall("intent-filter"):
        actions = {a.get(f"{ANDROID}name") for a in intent.findall("action")}
        categories = {c.get(f"{ANDROID}name") for c in intent.findall("category")}
        if "android.intent.action.MAIN" in actions and "android.intent.category.LAUNCHER" in categories:
            return True
    return False


def check(text: str, built: bool) -> list[str]:
    try:
        root = ET.fromstring(text)
    except ET.ParseError as exc:
        return [f"the manifest does not parse: {exc}"]
    if root.tag != "manifest":
        return [f"the root is <{root.tag}>, not <manifest>"]
    faults: list[str] = []
    application = root.find("application")
    if application is None:
        return ["no <application> element"]

    for element in root.iter():
        if element.get(f"{ANDROID}debuggable") == "true":
            faults.append(f'<{element.tag}> is android:debuggable="true": `run-as` opens the app\'s private files')

    backup = application.get(f"{ANDROID}allowBackup")
    if built and backup != "false":
        faults.append(f'<application> android:allowBackup is {backup!r}, not "false"')
    if not built and backup == "true":
        faults.append('<application> android:allowBackup="true" in the source manifest')

    for permission in root.iter("uses-permission"):
        name = permission.get(f"{ANDROID}name")
        if name in NEVER_USED:
            faults.append(f"<uses-permission {name}> is declared: nothing in the app uses it")
    for c in application:
        if c.tag not in COMPONENTS:
            continue
        heard = {
            action.get(f"{ANDROID}name")
            for intent in c.findall("intent-filter")
            for action in intent.findall("action")
        } & BOOT_ACTIONS
        if heard:
            faults.append(
                f"<{c.tag} {c.get(f'{ANDROID}name')}> listens for the boot ({', '.join(sorted(heard))}): it starts "
                f"the process at every boot for notifications this client never schedules"
            )

    exported = [c for c in application if c.tag in COMPONENTS and c.get(f"{ANDROID}exported") == "true"]
    launchers = [c for c in exported if c.tag == "activity" and is_launcher(c)]
    if len(launchers) != 1:
        faults.append(f"{len(launchers)} exported launcher activities, not one")
    for c in exported:
        if c in launchers or c.get(f"{ANDROID}permission") in SYSTEM_ONLY:
            continue
        faults.append(f"<{c.tag} {c.get(f'{ANDROID}name')}> is exported: another app can start or bind it")
    return faults


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--apk", help="a built APK, its merged manifest read with apkanalyzer")
    source.add_argument("--source", help="a manifest file as text, before a build merges it")
    args = parser.parse_args(argv)

    if args.apk:
        text, what, built = merged(args.apk), args.apk, True
    else:
        with open(args.source, encoding="utf-8") as f:
            text, what, built = f.read(), args.source, False
    faults = check(text, built)
    if faults:
        for fault in faults:
            print(f"android-manifest-check: {what}: {fault}", file=sys.stderr)
        return 1
    print(f"android-manifest-check: {what}: not debuggable, no backup, the launcher the one component an app can reach.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
