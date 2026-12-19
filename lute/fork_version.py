"""
Version of this fork (lhrpr/lute-v3), separate from Lute's own.

lute.__version__ stays upstream's: it records which core Lute the fork is
built on, and changes only when upstream releases are merged in.  The fork's
own releases are numbered here and in the desktop app
(desktop/scripts/set-version.sh keeps them in step), so they never collide
with or look like upstream releases.
"""

import lute

__fork_version__ = "1.0.0"


def display_version():
    "Both versions, for showing to people: '3.10.3 (fork 1.0.0)'."
    return f"{lute.__version__} (fork {__fork_version__})"
