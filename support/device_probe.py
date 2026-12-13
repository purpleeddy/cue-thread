"""Local CPU inference resources. Never include hostnames or process details."""

import json
import os
import platform
import subprocess
from pathlib import Path

import psutil


def processor():
    try:
        if os.name == "nt":
            import winreg

            with winreg.OpenKey(
                winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"
            ) as cpu:
                return winreg.QueryValueEx(cpu, "ProcessorNameString")[0].strip()
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                return line.partition(":")[2].strip()
    except (OSError, UnicodeError):
        pass
    return platform.machine()


def graphics():
    # Dedicated VRAM is informational only. It never increases CPU model capacity.
    if os.name == "nt":
        tool = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32/nvidia-smi.exe"
    else:
        tool = Path("/usr/bin/nvidia-smi")
    try:
        if tool.is_absolute() and tool.is_file():
            rows = subprocess.check_output(
                [str(tool), "--query-gpu=name,memory.free", "--format=csv,noheader,nounits"],
                timeout=2,
                stderr=subprocess.DEVNULL,
                text=True,
                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            )
            gpu, free = rows.splitlines()[0].rsplit(",", 1)
            return f"{gpu.strip()} (VRAM 여유 {int(free) / 1024:.1f}GB)"
    except (OSError, ValueError, IndexError, subprocess.SubprocessError):
        pass
    return ""


def measure():
    memory = psutil.virtual_memory()
    cores = psutil.cpu_count(logical=False) or 0
    try:
        cores = min(cores, len(psutil.Process().cpu_affinity()))
    except (AttributeError, NotImplementedError, OSError, psutil.Error):
        pass
    return {
        "cpu": processor(),
        "gpu": graphics(),
        "cores": cores,
        "total": memory.total,
        "available": memory.available,
        "load": psutil.cpu_percent(interval=0.2) / 100,
    }


if __name__ == "__main__":
    print(json.dumps(measure(), allow_nan=False))
