# The window the disk image opens to, for dmgbuild. scripts/package.sh runs it. art.py draws the
# background, where the arrow goes from one icon to the other.
app = defines["app"]  # noqa: F821
icon = defines["icon"]  # noqa: F821
background = defines["background"]  # noqa: F821

format = "ULMO"
filesystem = "APFS"
files = [app]
symlinks = {"Applications": "/Applications"}

window_rect = ((200, 140), (660, 400))
default_view = "icon-view"
show_status_bar = show_tab_view = show_toolbar = show_pathbar = show_sidebar = False
include_icon_view_settings = True
arrange_by = None
icon_size = 112
text_size = 13
icon_locations = {"TMPlayer.app": (170, 220), "Applications": (490, 220)}
