"""Offline inventory and explicit, resumable model installation for CueThread.

The app supplies its embedded catalog on stdin. Only explicit downloads can access HTTPS.
Only explicit individual removal can delete verified legacy weights. A component becomes visible by directory rename
after every file passes length and content checks.
"""

import errno
import hashlib
import http.client
import json
import os
import re
import shutil
import ssl
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

CHUNK = 1024 * 1024
# Downloads and final components share a volume. No duplicate model copy is
# needed. Reserve space for directory entries, metadata and an interrupted write.
INSTALL_RESERVE = 64 * CHUNK
# In the pre-receipt catalog each 7B translator identified exactly one profile.
PRE_RECEIPT_7B = {"advanced", "maximum"}


def emit(value):
    print(json.dumps(value, ensure_ascii=False), flush=True)


def progress(stage, message, received=0, total=0, speed=0):
    emit(
        dict(
            stage=stage,
            message=message,
            received=received,
            total=total,
            speed=speed,
            eta=(total - received) // speed if speed else 0,
        )
    )


def check(
    condition, message="모델 버전을 확인할 수 없습니다. 앱을 업데이트하거나 다른 모델을 선택하세요."
):
    if not condition:
        raise ValueError(message)


def name(value):
    check(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", value))
    return value


def atomic_json(path, data):
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as out:
        json.dump(data, out)
        out.flush()
        os.fsync(out.fileno())
    os.replace(out.name, path)


class SecureRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        check(newurl.startswith("https://"), "안전하지 않은 다운로드 주소입니다.")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def request(url, offset=0):
    check(url.startswith("https://"))
    headers = {"User-Agent": "CueThread-Installer/2", "Accept-Encoding": "identity"}
    if offset:
        headers["Range"] = f"bytes={offset}-"
    try:
        import certifi
    except ImportError:
        context = ssl.create_default_context()
    else:
        context = ssl.create_default_context(cafile=certifi.where())
    opener = urllib.request.build_opener(
        urllib.request.ProxyHandler({}), SecureRedirect(), urllib.request.HTTPSHandler(context=context)
    )
    return opener.open(urllib.request.Request(url, headers=headers), timeout=45)


def safe_size(path):
    check(not path.is_symlink(), "모델 경로에 심볼릭 링크가 있습니다.")
    if not path.exists():
        return 0
    check(path.is_file() and path.stat().st_nlink == 1, "모델 파일 경로를 확인하세요.")
    return path.stat().st_size


def verify_file(path, entry):
    check(safe_size(path) == entry["size"], "모델 파일 크기가 다릅니다. 다시 설치하세요.")
    digest = hashlib.sha256()
    with path.open("rb") as f:
        while block := f.read(CHUNK):
            digest.update(block)
    check(digest.hexdigest() == entry["sha256"], "모델 무결성 검사에 실패했습니다. 다시 설치하세요.")


def download(path, entry, report, stage=False):
    size = entry["size"]
    count = safe_size(path)
    if count > size:
        path.unlink()
        count = 0
    if count < size:
        with request(entry["url"], count) as response:
            if response.status == 206:
                check(
                    response.headers.get("Content-Range") == f"bytes {count}-{size - 1}/{size}",
                    "이어받기 위치가 다릅니다. 다운로드를 취소하고 다시 시도하세요.",
                )
            else:
                check(response.status == 200, "모델 서버 응답을 확인하세요.")
                count = 0  # The server ignored Range. Never append the full file.
                report(0)
            with path.open("ab" if count else "wb") as out:
                while block := response.read(CHUNK):
                    count += len(block)
                    check(
                        count <= size,
                        "모델 크기가 예상보다 큽니다. 다운로드를 취소하고 다시 시도하세요.",
                    )
                    if stage and count // CHUNK % 16 == 0:
                        check(
                            shutil.disk_usage(path.parent).free > 512 * CHUNK,
                            "저장 공간을 확보한 뒤 이어받으세요.",
                        )
                    out.write(block)
                    report(count)
                out.flush()
                os.fsync(out.fileno())
        check(count == size, "다운로드가 중단되었습니다. 이어받기를 선택하세요.")
    if stage:
        return
    try:
        progress("verifying", "다운로드한 파일 확인 중")
        verify_file(path, entry)
    except ValueError:
        path.unlink()
        raise


class Store:
    def __init__(self, root, catalog):
        self.root = root
        self.parts = catalog["components"]
        self.profiles = {p["id"]: p for p in catalog["profiles"]}
        check(len(self.profiles) == len(catalog["profiles"]) and "speaker" not in self.profiles)
        self.profiles["speaker"] = dict(id="speaker", name="화자 구분", asr="", translation="")
        self.legacy = {}
        self.legacy_weights = {}
        for key, part in self.parts.items():
            name(key)
            for base in ("components", "partial"):
                folder = root / base
                for path in (folder, folder / key):
                    check(not path.is_symlink() and not getattr(path, "is_junction", lambda: False)())
            files = part["files"]
            check(files and len({name(f["path"]) for f in files}) == len(files))
            for file in files:
                check(type(file["size"]) is int and file["size"] > 0)
                check(re.fullmatch("[0-9a-f]{64}", file["sha256"]))
                check(file["url"].startswith("https://"))
        if (root / ".cuethread-store").exists():
            return
        self.find_legacy(root, {"qwen17": "qwen", "hy18q8": "hy"})
        speaker = Path(os.environ.get("CUETHREAD_SPEAKER_HOME") or root.parent / "SpeakerModels")
        self.find_legacy(speaker, {"speaker": "model"})

    def find_legacy(self, root, keys):
        try:
            manifest = json.loads((root / "active.json").read_bytes())
            release = root / "releases" / name(manifest["directory"])
            if release.is_symlink():
                return
        except (OSError, KeyError, TypeError, ValueError):
            return
        for key, role in keys.items():
            if key not in self.parts:
                continue
            files = self.parts[key]["files"]
            folder = release if role == "model" else release / role
            if (
                not folder.is_symlink()
                and files
                and manifest.get(role + "_sha256") == max(files, key=lambda f: f["size"])["sha256"]
            ):
                self.legacy[key] = folder
                # Legacy directories also contain executable runtimes and user files.
                if (
                    manifest.get("schema") == 1
                    and re.fullmatch(r"v1-[0-9a-f]{32}", release.name)
                    and not (root / "active.json").is_symlink()
                    and not any(path.is_symlink() for path in (root, release.parent))
                    and (role != "model" or manifest.get("model") == files[0]["path"])
                ):
                    self.legacy_weights[key] = folder

    def keys(self, ident):
        check(ident in self.profiles, "등록되지 않은 모델입니다.")
        if ident == "speaker":
            return ["speaker"]
        p = self.profiles[ident]
        return [p["qwen"], p["hy"]]

    def location(self, key):
        files = self.parts[key]["files"]
        for folder in (self.root / "components" / key, self.legacy.get(key)):
            if folder and files and all(safe_size(folder / f["path"]) == f["size"] for f in files):
                if self.invalid_marker(key, folder).exists():
                    continue
                return folder
        return None

    def status(self, ident):
        keys = self.keys(ident)
        paths = [self.location(k) for k in keys]
        installed = all(paths)
        total = remaining = partial_bytes = 0
        for key, folder in zip(keys, paths):
            for f in self.parts[key]["files"]:
                total += f["size"]
                if not folder:
                    partial = safe_size(self.root / "partial" / key / f["path"])
                    valid = partial if partial <= f["size"] else 0
                    partial_bytes += valid
                    remaining += f["size"] - valid
        status = dict(
            **self.profiles[ident],
            installed=installed,
            available=True,
            reason="",
            download_bytes=remaining,
            installed_bytes=total,
            partial_bytes=partial_bytes,
            required_bytes=0 if installed else remaining + INSTALL_RESERVE,
            legacy=installed and all(p == self.legacy.get(k) for p, k in zip(paths, keys)),
        )
        if ident != "speaker":
            status.update(asr_installed=bool(paths[0]), mt_installed=bool(paths[1]))
        return status

    def receipt(self, ident):
        return self.root / f".{name(ident)}.installed"

    def selection(self):
        path = self.root / "selection.json"
        try:
            check(not path.is_symlink() and path.stat().st_size < 32000)
            state = json.loads(path.read_bytes())
            check(isinstance(state, dict))
            return state
        except FileNotFoundError:
            return {}

    def selected(self, state, paths):
        # Match inventory::active_id, including an explicit deselection.
        if state.get("active") is False:
            return ""
        for key in ("active", "previous"):
            item = state.get(key)
            if isinstance(item, dict) and item.get("id") in paths and item["id"] != "speaker":
                return item["id"]
        if "accurate" in paths and self.status("accurate")["legacy"]:
            return "accurate"
        return ""

    def owned_profiles(self, paths):
        owned = {p for p in paths if p != "speaker" and self.receipt(p).exists()}
        translators = {self.keys(p)[1] for p in owned}
        for p in PRE_RECEIPT_7B.intersection(paths):
            if self.keys(p)[1] not in translators:
                owned.add(p)
        return owned

    def removal_plan(self, ident, paths, protected, owned):
        if ident not in paths or ident in protected:
            return [], []
        retained = {k for p in protected if p in self.profiles for k in self.keys(p)}
        keys = self.keys(ident)
        for other in paths:
            if other == ident or "speaker" in (ident, other):
                continue
            asr, translator = self.keys(other)
            if other in owned:
                retained.update((asr, translator))
            if asr == keys[0] and ident in PRE_RECEIPT_7B:
                retained.add(asr)
        remove = [
            k
            for k in keys
            if k not in retained
            and (folder := self.location(k)) is not None
            and folder in (self.root / "components" / k, self.legacy_weights.get(k))
        ]
        affected = [p for p in paths if p != ident and set(self.keys(p)).intersection(remove)]
        return remove, affected

    def removal_context(self, paths):
        state = self.selection()
        active = self.selected(state, paths)
        previous = state.get("previous")
        previous = previous.get("id") if isinstance(previous, dict) else None
        return state, active, previous if previous in self.profiles and previous != "speaker" else None

    def remove(self, ident, current, protected):
        # Recompute under the writer lock, never trust a stale UI preview.
        paths = self.scan()["paths"]
        state, active, previous = self.removal_context(paths)
        check(current == (ident == active), "현재 모델이 변경되었습니다. 다시 확인하세요.")
        protected = set(protected) | ({active, previous} - {ident})
        keys, _ = self.removal_plan(ident, paths, protected, self.owned_profiles(paths))
        check(keys, "기존 설치 또는 사용 중인 공유 모델은 삭제할 수 없습니다.")
        folders = self.verify_removal(keys, individual=True)
        # Commit deselection first so even an interruption cannot silently
        # switch to a fallback profile. Leave unrelated files in place.
        if current or previous == ident:
            if current:
                state["active"] = False
            if previous == ident:
                del state["previous"]
            atomic_json(self.root / "selection.json", state)
        self.unlink_components(folders)
        self.receipt(ident).unlink(missing_ok=True)

    def removal_issue(self, key):
        folder = self.root / "components" / key
        backup = folder.with_name(f".{key}.previous")
        if backup.exists() or backup.is_symlink():
            return "모델 복구를 마친 뒤 다시 시도하세요."
        if {p.name for p in folder.iterdir()} != {f["path"] for f in self.parts[key]["files"]}:
            return "모델 폴더에 다른 파일이 있어 삭제할 수 없습니다."
        return ""

    def verify_removal(self, keys, individual=False):
        progress("verifying", "삭제할 모델 파일 확인 중")
        folders = {}
        for key in keys:
            folder = self.location(key)
            check(folder, "모델 파일을 다시 확인하세요.")
            if folder == self.root / "components" / key:
                issue = self.removal_issue(key)
                check(not issue, issue)
            else:
                check(individual and self.legacy_weights.get(key) == folder)
            for entry in self.parts[key]["files"]:
                verify_file(folder / entry["path"], entry)
            folders[key] = folder
        return folders

    def clear_plan(self, paths, selected):
        # A recognizer can remain on disk without any complete profile.
        # Count distinct, published catalog components, never speaker or staging.
        keys = sorted({k for p in self.profiles if p != "speaker" for k in self.keys(p)})
        managed = []
        stamp = []
        reason = ""
        for key in keys:
            folder = self.root / "components" / key
            if self.location(key) != folder:
                continue
            files = self.parts[key]["files"]
            reason = self.removal_issue(key)
            if reason:
                break
            managed.append(key)
            for entry in files:
                info = (folder / entry["path"]).stat()
                stamp.append((key, entry["sha256"], info.st_ino, info.st_mtime_ns))
        if selected is None:
            reason = "모델 선택 정보를 확인할 수 없습니다."
        if reason:
            managed.clear()
        affected = [p for p in paths if set(self.keys(p)).intersection(managed)]
        token = ""
        if managed:
            preview = json.dumps([stamp, affected, selected])
            token = hashlib.sha256(preview.encode()).hexdigest()
        return dict(
            clear_keys=managed,
            clear_bytes=sum(f["size"] for k in managed for f in self.parts[k]["files"]),
            clear_profiles=affected,
            clear_token=token,
            clear_reason=reason,
        )

    def clear(self, token):
        # Validate the preview under the same lock as publication. A size match
        # alone cannot authorize deleting an unrelated file of the same length.
        scan = self.scan()
        stale = "모델 목록이 변경되었습니다. 삭제할 파일을 다시 확인하세요."
        check(token and token == scan["clear_token"], stale)
        folders = self.verify_removal(scan["clear_keys"])
        check(token == self.scan()["clear_token"], stale)
        state, active, previous = self.removal_context(scan["paths"])
        affected = scan["clear_profiles"]
        if active in affected or previous in affected:
            if active in affected:
                state["active"] = False
            if previous in affected:
                del state["previous"]
            atomic_json(self.root / "selection.json", state)
        self.unlink_components(folders)
        for ident in affected:
            self.receipt(ident).unlink(missing_ok=True)

    def unlink_components(self, folders):
        for key, folder in folders.items():
            legacy = self.legacy_weights.get(key) == folder
            check(self.location(key) == folder)
            check(not any(p.is_symlink() for p in (self.root, folder.parent, folder)))
            if legacy:
                release = folder if key == "speaker" else folder.parent
                check(not release.parent.is_symlink() and not release.parent.parent.is_symlink())
            for entry in self.parts[key]["files"]:
                (folder / entry["path"]).unlink()
            if not legacy:
                folder.rmdir()

    def scan(self):
        profiles, paths = [], {}
        for ident in self.profiles:
            status = self.status(ident)
            if ident != "speaker":
                profiles.append(status)
            else:
                speaker = status
            if status["installed"]:
                keys = self.keys(ident)
                model = self.location(keys[-1]) / self.parts[keys[-1]]["files"][0]["path"]
                paths[ident] = (
                    dict(model=str(model))
                    if ident == "speaker"
                    else dict(
                        qwen=str(self.location(keys[0])),
                        hy=str(model),
                        windowed=any(f["path"] == "model.bin" for f in self.parts[keys[0]]["files"]),
                    )
                )
        try:
            _, active, previous = self.removal_context(paths)
            selected = (active, previous)
        except (ValueError, OSError, TypeError):
            # Keep inventory available but fail closed on damaged metadata.
            selected = None
        owned = self.owned_profiles(paths)
        for status in [*profiles, speaker]:
            ident = status["id"]
            keys, affected = (
                self.removal_plan(ident, paths, set(selected) - {ident}, owned)
                if selected is not None
                else ([], [])
            )
            reason = ""
            if status["installed"] and not keys:
                if selected is None:
                    reason = "모델 선택 정보를 확인할 수 없습니다."
                elif status["legacy"] and not any(k in self.legacy_weights for k in self.keys(ident)):
                    reason = "기존 버전에서 설치한 모델은 삭제할 수 없습니다."
                else:
                    reason = "다른 모델이 모든 파일을 함께 사용하고 있습니다."
            status.update(
                removable=bool(keys),
                removal_parts=keys,
                removal_bytes=sum(f["size"] for k in keys for f in self.parts[k]["files"]),
                removal_affects=affected,
                removal_reason=reason,
            )
        volume = self.root
        while not volume.exists() and volume != volume.parent:
            volume = volume.parent
        return dict(
            profiles=profiles,
            speaker=speaker,
            paths=paths,
            free_bytes=shutil.disk_usage(volume).free,
            **self.clear_plan(paths, selected),
        )

    def invalid_marker(self, key, folder):
        suffix = ".legacy.invalid" if folder == self.legacy.get(key) else ".invalid"
        return self.root / (key + suffix)

    def verify(self, key, folder):
        progress("verifying", "모델 무결성 확인 중")
        check(folder, "모델 파일을 찾을 수 없습니다. 모델을 다시 설치하세요.")
        try:
            for f in self.parts[key]["files"]:
                verify_file(folder / f["path"], f)
        except ValueError:
            atomic_json(self.invalid_marker(key, folder), True)
            raise

    def repair_paths(self, key):
        target = self.root / "components" / key
        backup = target.with_name(f".{key}.previous")
        check(not backup.is_symlink() and (not backup.exists() or backup.is_dir()))
        return target, backup

    def recover_repair(self, key):
        # Only writers holding the model lock recover interrupted renames.
        # Scans remain read-only and never expose a backup as an installed model.
        target, backup = self.repair_paths(key)
        if not backup.exists():
            return
        if target.exists():
            if not self.invalid_marker(key, target).exists():
                # Publication committed before cleanup was interrupted.
                shutil.rmtree(backup)
                return
            # The old invalid marker still applies. Save the replacement for
            # re-verification on resume before putting the old folder back.
            partial = self.root / "partial" / key
            check(not partial.exists())
            partial.parent.mkdir(exist_ok=True)
            target.rename(partial)
        backup.rename(target)

    def publish(self, key, partial):
        target, backup = self.repair_paths(key)
        target.parent.mkdir(exist_ok=True)
        marker = self.invalid_marker(key, target)
        if not target.exists():
            # A removed component may have left a stale marker.
            marker.unlink(missing_ok=True)
            partial.rename(target)
            return
        check(target.is_dir() and not backup.exists())
        target.rename(backup)
        try:
            partial.rename(target)
            marker.unlink(missing_ok=True)
        except OSError:
            self.recover_repair(key)
            raise
        shutil.rmtree(backup)

    def install(self, ident, stage=False):
        keys = self.keys(ident)
        if not stage:
            for key in keys:
                self.recover_repair(key)
        status = self.status(ident)
        check(
            shutil.disk_usage(self.root).free >= status["required_bytes"],
            "저장 공간이 부족합니다. 여유 공간을 확보한 뒤 설치를 다시 시도하세요.",
        )
        previous = status["partial_bytes"]
        total = status["download_bytes"] + previous
        done = previous
        started = time.monotonic()
        staged = []
        for key in keys:
            files = self.parts[key]["files"]
            folder = self.location(key)
            if folder:
                if not stage:
                    self.verify(key, folder)
                continue
            partial = self.root / "partial" / key
            partial.mkdir(parents=True, exist_ok=True)
            for entry in files:
                offset = safe_size(partial / entry["path"])
                if offset > entry["size"]:
                    offset = 0

                def report(count):
                    nonlocal offset, done, previous
                    if count < offset:  # A server without Range support restarted this file.
                        done -= offset
                        previous -= offset
                        offset = 0
                    received = done + count - offset
                    elapsed = time.monotonic() - started
                    speed = int(max(0, received - previous) / elapsed) if elapsed >= 0.25 else 0
                    progress("downloading", "모델 다운로드 중", received, total, speed)

                report(offset)
                if stage:
                    download(partial / entry["path"], entry, report, stage=True)
                else:
                    download(partial / entry["path"], entry, report)
                done += entry["size"] - offset
            check(
                {p.name for p in partial.iterdir()} == {f["path"] for f in files},
                "임시 모델 폴더를 확인하세요. 취소한 뒤 다시 설치하세요.",
            )
            staged.append((key, partial))

        if stage:
            return
        # Preserve evidence of an old installation before issuing a receipt
        # for another recognizer that shares its translator. Scans stay read-only.
        if ident != "speaker":
            for old in PRE_RECEIPT_7B.intersection(self.profiles):
                if old != ident and self.keys(old)[1] == keys[1] and not self.receipt(old).exists():
                    if old in self.owned_profiles(self.scan()["paths"]):
                        atomic_json(self.receipt(old), True)
        for key, partial in staged:
            self.publish(key, partial)
        if ident != "speaker":
            atomic_json(self.receipt(ident), True)

    def import_files(self, source):
        # A previous location can contain a runtime, settings and unrelated files.
        # Only copy catalog data, and never replace an existing directory.
        jobs = []
        for key, part in self.parts.items():
            dest = self.location(key)
            if dest:
                for f in part["files"]:
                    verify_file(dest / f["path"], f)
            elif origin := source.location(key):
                jobs.append((key, origin, part["files"]))
        # Reclaim only files from this exact interrupted component revision.
        for key, _, files in jobs:
            staged = self.root / (".copy-" + key + "-" + files[0]["sha256"])
            check(not staged.is_symlink() and not getattr(staged, "is_junction", lambda: False)())
            if staged.is_dir():
                for f in files:
                    path = staged / f["path"]
                    safe_size(path)
                    path.unlink(missing_ok=True)
                staged.rmdir()
        required = sum(f["size"] for _, _, files in jobs for f in files)
        check(
            shutil.disk_usage(self.root).free >= required + INSTALL_RESERVE,
            "대상 저장 장치의 여유 공간이 부족합니다.",
        )
        components = self.root / "components"
        components.mkdir(exist_ok=True)
        for key, origin, files in jobs:
            target = components / key
            check(not target.exists(), "대상 위치에 불완전한 모델이 있습니다. 다른 폴더를 선택하세요.")
            staged = self.root / (".copy-" + key + "-" + files[0]["sha256"])
            staged.mkdir()
            try:
                for entry in files:
                    path = origin / entry["path"]
                    check(safe_size(path) == entry["size"])
                    copied = staged / entry["path"]
                    with path.open("rb") as inp, copied.open("xb") as out:
                        shutil.copyfileobj(inp, out, CHUNK)
                        out.flush()
                        os.fsync(out.fileno())
                    verify_file(copied, entry)
                staged.rename(target)
            except Exception:
                for entry in files:
                    (staged / entry["path"]).unlink(missing_ok=True)
                staged.rmdir()
                raise
        for ident in source.owned_profiles(source.scan()["paths"]):
            atomic_json(self.receipt(ident), True)

    def run(self, action, ident, protected):
        if action == "scan":
            return
        if action == "clear":
            return self.clear(ident)
        keys = self.keys(ident)
        if action == "stage":
            return self.install(ident, stage=True)
        if action == "download":
            # A repair may make an old unavailable selection valid again.
            # Pin the effective selection before publishing those files.
            state, active, _ = self.removal_context(self.scan()["paths"])
            effective = {"id": active} if active else False
            if (state.get("active") or state.get("previous")) and state.get("active") != effective:
                state["active"] = effective
                atomic_json(self.root / "selection.json", state)
            return self.install(ident)
        if action == "install":
            return self.install(ident)
        if action in ("remove", "remove_current"):
            return self.remove(ident, action == "remove_current", protected)
        if action in ("verify", "cancel"):
            for key in keys:
                self.recover_repair(key)
        if action == "verify":
            for k in keys:
                self.verify(k, self.location(k))
        elif action == "cancel":
            for key in keys:
                folder = self.root / "partial" / key
                if folder.exists():
                    shutil.rmtree(folder)
        else:
            raise ValueError("지원하지 않는 모델 작업입니다.")


def error_message(exc):
    # Keep local paths, signed URLs and server responses out of the UI.
    if type(exc) is ValueError:
        return str(exc)
    if isinstance(exc, urllib.error.HTTPError):
        if exc.code == 404:
            return "서버에서 이 모델 버전을 찾지 못했습니다. 다른 모델을 선택하세요."
        if exc.code == 416:
            return "이어받기 위치를 확인할 수 없습니다. 다운로드를 취소한 뒤 다시 설치하세요."
        return f"모델 서버가 요청을 처리하지 못했습니다(HTTP {exc.code}). 잠시 후 다시 시도하세요."
    if isinstance(getattr(exc, "reason", exc), ssl.SSLError):
        return "모델 서버의 인증서를 확인하지 못했습니다. 기기의 날짜와 네트워크 설정을 확인하세요."
    if isinstance(
        exc, (urllib.error.URLError, ConnectionError, TimeoutError, http.client.HTTPException)
    ):
        return "모델 서버에 연결할 수 없습니다. 인터넷 연결을 확인하고 다시 시도하세요."
    if isinstance(exc, BlockingIOError):
        return "다른 모델 작업이 진행 중입니다. 작업이 끝나면 다시 시도하세요."
    if isinstance(exc, OSError):
        if exc.errno in (errno.ENOSPC, getattr(errno, "EDQUOT", -1)):
            return "저장 공간이 부족합니다. 여유 공간을 확보하고 다운로드를 이어받으세요."
        if exc.errno in (errno.EACCES, errno.EPERM, errno.EROFS):
            return "모델 폴더에 접근할 수 없습니다. 폴더의 읽기 및 쓰기 권한을 확인하세요."
        return "모델 파일을 읽거나 저장하지 못했습니다. 저장 장치와 폴더 권한을 확인하세요."
    return "모델 정보를 확인할 수 없습니다. 다시 시도하거나 다른 모델을 선택하세요."


def main():
    os.umask(0o077)
    root_arg, action, ident, *protected = sys.argv[1:]
    root = Path(root_arg)
    check(root.is_absolute() and not root.is_symlink(), "모델 보관 위치를 확인하세요.")
    catalog = json.loads(sys.stdin.readline())
    if action == "scan":
        emit(Store(root, catalog).scan())
        return
    root.mkdir(parents=True, exist_ok=True)
    with (root / ".models.lock").open("a") as lock:
        if os.name == "nt":
            import msvcrt

            lock.seek(0)
            try:
                msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
            except OSError as exc:
                raise BlockingIOError from exc
        else:
            import fcntl

            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        store = Store(root, catalog)
        if action == "import":
            store.import_files(Store(Path(ident), catalog))
        else:
            store.run(action, ident, protected)
        emit(store.scan())


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        progress("error", error_message(exc))
        sys.exit(1)
