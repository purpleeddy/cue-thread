#!/usr/bin/env python3
"""Opt-in per-user Native Messaging registration for Google Chrome stable."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import sys

NAME = "com.cuethread.chrome"
DESCRIPTION = "CueThread Chrome developer host"
KEY = rf"Software\Google\Chrome\NativeMessagingHosts\{NAME}"
EXTENSION = Path(__file__).resolve().parents[1] / "extension" / "manifest.json"


def origin():
    manifest = json.loads(EXTENSION.read_text(encoding="utf-8"))
    key = base64.b64decode(manifest["key"], validate=True)
    if not key:
        raise ValueError("Missing extension key")
    digest = hashlib.sha256(key).hexdigest()[:32]
    extension_id = digest.translate(str.maketrans("0123456789abcdef", "abcdefghijklmnop"))
    return f"chrome-extension://{extension_id}/"


def location(platform, home, env):
    if platform == "darwin":
        root = home / "Library/Application Support/Google/Chrome"
    elif platform == "linux":
        root = Path(env.get("XDG_CONFIG_HOME") or home / ".config") / "google-chrome"
    elif platform == "win32":
        root = Path(env["LOCALAPPDATA"]) / "CueThread"
    else:
        raise ValueError(f"Unsupported platform {platform}")
    if not root.is_absolute():
        raise ValueError("Expected an absolute configuration directory")
    return root / "NativeMessagingHosts" / f"{NAME}.json"


def manifest(executable):
    return {
        "name": NAME,
        "description": DESCRIPTION,
        "path": str(executable),
        "type": "stdio",
        "allowed_origins": [origin()],
    }


def registered(registry, path):
    if registry is None:
        return False
    try:
        key = registry.OpenKey(registry.HKEY_CURRENT_USER, KEY)
    except FileNotFoundError:
        return False
    with key:
        try:
            value, kind = registry.QueryValueEx(key, "")
        except FileNotFoundError as exc:
            raise ValueError("Existing registry key has no default value") from exc
        if kind != registry.REG_SZ or value != str(path) or registry.QueryInfoKey(key)[:2] != (0, 1):
            raise ValueError("Refusing to alter a different Windows registration")
    return True


def check(path):
    if path.is_symlink():
        raise ValueError(f"Refusing symbolic link {path}")
    if not path.exists():
        return None
    existing = json.loads(path.read_text(encoding="utf-8"))
    if (not isinstance(existing, dict) or not isinstance(existing.get("path"), str)
            or existing != manifest(existing["path"])):
        raise ValueError(f"Refusing to change an unfamiliar manifest at {path}")
    return existing


def install(path, binary, registry=None):
    executable = binary.expanduser().resolve(strict=True)
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise ValueError(f"Expected an executable file at {executable}")
    if registry is not None and executable.suffix.lower() != ".exe":
        raise ValueError("Select the Windows .exe file")
    existing = check(path)
    data = manifest(executable)
    if existing and existing != data:
        raise ValueError("Remove the previous registration before switching binaries")
    linked = registered(registry, path)
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    created = False
    try:
        if not existing:
            with path.open("x", encoding="utf-8") as output:
                created = True
                json.dump(data, output, indent=2)
                output.write("\n")
        if registry is not None and not linked:
            with registry.CreateKey(registry.HKEY_CURRENT_USER, KEY) as key:
                try:
                    registry.SetValueEx(key, "", 0, registry.REG_SZ, str(path))
                except OSError:
                    if registry.QueryInfoKey(key)[:2] == (0, 0):
                        registry.DeleteKey(registry.HKEY_CURRENT_USER, KEY)
                    raise
    except OSError:
        if created:
            path.unlink()
        raise


def remove(path, registry=None):
    existing = check(path)
    if registered(registry, path):
        registry.DeleteKey(registry.HKEY_CURRENT_USER, KEY)
    if existing:
        path.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("origin", help="Print the origin for CUE_CHROME_ORIGIN")
    commands.add_parser("install", help="Register a developer build").add_argument("binary", type=Path)
    commands.add_parser("remove", help="Remove this registration")
    args = parser.parse_args()
    try:
        if args.action == "origin":
            print(origin())
            return
        registry = None
        if sys.platform == "win32":
            import winreg as registry
        path = location(sys.platform, Path.home(), os.environ)
        if args.action == "install":
            install(path, args.binary, registry)
            print(f"Registered {path}")
        else:
            remove(path, registry)
            print(f"Registration absent at {path}")
    except (ValueError, OSError, KeyError, TypeError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
