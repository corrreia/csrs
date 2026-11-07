"""Shared helpers for the tests (sample lookup, block access)."""

import glob
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
if os.path.dirname(HERE) not in sys.path:
    sys.path.insert(0, os.path.dirname(HERE))

REPO = os.path.dirname(os.path.dirname(HERE))

# Valve-compiled files are not in the repo. Point CSRS_PANORAMA_SAMPLES at a
# folder that contains panorama/layout/**.vxml_c, panorama/styles/**.vcss_c
# (the prophunt_info files from the Workshop Tools and stock game files),
# optionally workshop_ref/3644811896_dir.vpk and vpkread.py.
SAMPLES = os.environ.get("CSRS_PANORAMA_SAMPLES", "")


def sample_path(*parts):
    return os.path.join(SAMPLES, *parts)


def need_samples(*parts):
    """Skip unless CSRS_PANORAMA_SAMPLES (and the given file in it) exist."""
    if not SAMPLES or not os.path.isdir(SAMPLES):
        raise unittest.SkipTest("needs Valve-compiled files, not in the repo: set CSRS_PANORAMA_SAMPLES "
                                "(tools/panorama/README.md, How it was verified)")
    if parts and not os.path.exists(sample_path(*parts)):
        raise unittest.SkipTest("sample %s missing" % os.path.join(*parts))


def sample_files(pattern):
    need_samples()
    files = sorted(glob.glob(os.path.join(SAMPLES, "panorama", "**", pattern), recursive=True))
    # Textures carry their pixels after the resource; test_texture reads them itself.
    files = [f for f in files if not f.endswith(".vtex_c")]
    if not files:
        raise unittest.SkipTest("no %s samples" % pattern)
    return files


def read(path):
    with open(path, "rb") as f:
        return f.read()


PROPHUNT_XML = ("panorama", "layout", "custom_game", "prophunt_info.vxml_c")
PROPHUNT_CSS = ("panorama", "styles", "custom_game", "prophunt_info.vcss_c")
