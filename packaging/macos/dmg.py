"""Finder layout in points, matching assets/dmg/background.svg."""

import os

format = "UDZO"
files = ["target/release/honeyamp.app"]
symlinks = {"Applications": "/Applications"}
background = os.environ["HONEYAMP_DMG_BACKGROUND"]
# Allow room for the title and path bars around the 680 x 370 artwork.
window_rect = ((160, 180), (680, 430))
icon_size = 116
text_size = 14
icon_locations = {"honeyamp.app": (163, 165), "Applications": (517, 165)}
default_view = "icon-view"
arrange_by = None
show_icon_preview = False
show_toolbar = False
show_status_bar = False
show_sidebar = False
