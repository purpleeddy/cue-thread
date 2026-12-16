"""Write Finder settings on the mounted volume so the background alias survives conversion."""

import sys
from pathlib import Path

from ds_store import DSStore
from mac_alias import Alias

volume = Path(sys.argv[1]).resolve()
background = Alias.for_file(str(volume / ".background.tiff"))
background.volume.posix_path = b"/Volumes/CueThread"
with DSStore.open(str(volume / ".DS_Store"), "w+") as store:
    root = store["."]
    root["vSrn"] = ("long", 1)
    root["vstl"] = ("type", b"icnv")
    root["bwsp"] = {
        "WindowBounds": "{{260, 180}, {520, 330}}",
        "ShowStatusBar": False, "ShowToolbar": False, "ShowSidebar": False,
        "ContainerShowSidebar": False, "ShowPathbar": False, "ShowTabView": False,
        "PreviewPaneVisibility": False, "SidebarWidth": 0,
    }
    root["icvp"] = {
        "viewOptionsVersion": 1, "backgroundType": 2,
        "backgroundImageAlias": background.to_bytes(),
        "backgroundColorRed": 1.0, "backgroundColorGreen": 1.0, "backgroundColorBlue": 1.0,
        "gridOffsetX": 0.0, "gridOffsetY": 0.0, "gridSpacing": 100.0,
        "arrangeBy": "none", "showIconPreview": True, "showItemInfo": False,
        "labelOnBottom": True, "textSize": 13.0, "iconSize": 100.0,
        "scrollPositionX": 0.0, "scrollPositionY": 0.0,
    }
    store["CueThread.app"]["Iloc"] = (114, 117)
    store["Applications"]["Iloc"] = (406, 117)
