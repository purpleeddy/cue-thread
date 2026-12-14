"""Offline inventory and explicit, resumable model installation for CueThread.

The app supplies its embedded catalog on stdin. Only install can access HTTPS.
Legacy releases are read-only. A component becomes visible by directory rename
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
from collections import Counter
from pathlib import Path

CHUNK = 1024 * 1024
# Downloads and final components share a volume. No duplicate model copy is
# needed. Reserve space for directory entries, metadata and an interrupted write.
INSTALL_RESERVE = 64 * CHUNK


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


def download(path, entry, report):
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
                    out.write(block)
                    report(count)
                out.flush()
                os.fsync(out.fileno())
        check(count == size, "다운로드가 중단되었습니다. 이어받기를 선택하세요.")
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
        self.translator_uses = Counter(p["hy"] for p in self.profiles.values())
        self.profiles["speaker"] = dict(id="speaker", name="화자 구분", asr="", translation="")
        self.legacy = {}
        for key, part in self.parts.items():
            name(key)
            for base in ("components", "partial"):
                folder = root / base
                check(not folder.is_symlink() and not (folder / key).is_symlink())
            files = part["files"]
            check(files and len({name(f["path"]) for f in files}) == len(files))
            for file in files:
                check(type(file["size"]) is int and file["size"] > 0)
                check(re.fullmatch("[0-9a-f]{64}", file["sha256"]))
                check(file["url"].startswith("https://"))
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
        return dict(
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
                    else dict(qwen=str(self.location(keys[0])), hy=str(model))
                )
        volume = self.root
        while not volume.exists() and volume != volume.parent:
            volume = volume.parent
        return dict(
            profiles=profiles, speaker=speaker, paths=paths, free_bytes=shutil.disk_usage(volume).free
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

    def install(self, ident):
        keys = self.keys(ident)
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
                download(partial / entry["path"], entry, report)
                done += entry["size"] - offset
            check(
                {p.name for p in partial.iterdir()} == {f["path"] for f in files},
                "임시 모델 폴더를 확인하세요. 취소한 뒤 다시 설치하세요.",
            )
            staged.append((key, partial))

        for key, partial in staged:
            self.publish(key, partial)

    def run(self, action, ident, protected):
        if action == "scan":
            return
        keys = self.keys(ident)
        if action == "install":
            return self.install(ident)
        if action in ("verify", "remove", "cancel"):
            for key in keys:
                self.recover_repair(key)
        if action == "verify":
            for k in keys:
                self.verify(k, self.location(k))
        elif action in ("remove", "cancel"):
            remove = action == "remove"
            retained = {k for p in protected if p for k in self.keys(p)} if remove else set()
            if remove:
                check(ident not in protected, "현재 모델이나 이전 모델은 삭제할 수 없습니다.")
                # A unique translator identifies an installed pair. Preserve its shared
                # ASR in either removal direction without pinning implicit combinations.
                if ident != "speaker":
                    asr, translator = keys
                    if any(
                        other != ident
                        and profile.get("qwen") == asr
                        and (
                            self.translator_uses[translator] == 1
                            or self.translator_uses[profile["hy"]] == 1
                        )
                        and self.status(other)["installed"]
                        for other, profile in self.profiles.items()
                    ):
                        retained.add(asr)
                check(
                    any(k not in retained and (self.root / "components" / k).exists() for k in keys),
                    "기존 설치 또는 사용 중인 공유 모델은 삭제할 수 없습니다.",
                )
            for k in keys:
                if k not in retained:
                    for base in ["partial", "components"] if remove else ["partial"]:
                        folder = self.root / base / k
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
        store.run(action, ident, protected)
        emit(store.scan())


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        progress("error", error_message(exc))
        sys.exit(1)
