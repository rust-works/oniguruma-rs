#!/usr/bin/env python3
"""Prints the section of CHANGELOG.md for a version, and fails if there is none. For release.yml."""
import pathlib
import re
import sys

text = (pathlib.Path(__file__).parent.parent / 'CHANGELOG.md').read_text(encoding='utf-8')
found = re.search(r'^## \[%s\] - \d{4}-\d\d-\d\d\n(.*?)(?=^## \[|^\[[^\]]+\]: |\Z)' % re.escape(sys.argv[1]), text, re.M | re.S)
if not found or not found[1].strip():
    sys.exit(f'CHANGELOG.md has no section "## [{sys.argv[1]}] - YYYY-MM-DD" with text')
print(found[1].strip())
