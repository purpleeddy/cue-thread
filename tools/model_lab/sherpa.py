"""Keep incompatible ONNX Runtime libraries out of the same lab process."""

import ctypes
import sys
from threading import Lock

from .manifest import require

_lock = Lock()
_nightly_loaded = False
_SEPARATE = "Run the Cohere SDK and standard ONNX probes in separate Python processes"


def stable():
    with _lock:
        require(not _nightly_loaded, _SEPARATE)
        import sherpa_onnx

        require(sherpa_onnx.__version__ == "2.0.4", "Unexpected sherpa-onnx version")
        return sherpa_onnx


def nightly(bridge):
    global _nightly_loaded
    with _lock:
        # The SDK and Python wheel report the same version but need different
        # ORT APIs. The loader can reuse the first dylib even after a probe ends.
        require("sherpa_onnx" not in sys.modules and "onnxruntime" not in sys.modules, _SEPARATE)
        lib = ctypes.CDLL(str(bridge))
        _nightly_loaded = True
        return lib
