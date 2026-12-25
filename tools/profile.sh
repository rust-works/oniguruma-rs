#!/bin/sh
# The hottest instructions of one workload of tools/bench.py (run it once first), as source
# lines; for a perf built without libelf. usage: tools/profile.sh <pattern> <options> <file> <mode>
set -eu
cd "$(dirname "$0")/.."
CARGO_PROFILE_RELEASE_DEBUG=2 cargo build -q --release --example bench
exe=$PWD/target/release/examples/bench
perf record -q -e cycles:u -o target/perf.data "$exe" "$1" "$2" "target/bench/$3" "$4" 2
perf script -i target/perf.data --show-mmap-events -F ip,dso 2>/dev/null | python3 -c '
import collections, re, subprocess, sys
exe = sys.argv[1]
segs = []
for l in subprocess.run(["readelf", "-lW", exe], capture_output=True, text=True).stdout.split("\n"):
    f = l.split()
    if f[:1] == ["LOAD"]:
        segs.append((int(f[1], 16), int(f[2], 16), int(f[4], 16)))
base, ips = None, collections.Counter()
for l in sys.stdin:
    m = re.search(r"\[(0x[0-9a-f]+)\((0x[0-9a-f]+)\) @ (0x[0-9a-f]+|0).*r-xp (\S+)", l)
    if m and m.group(4) == exe:
        base, size, off = int(m.group(1), 16), int(m.group(2), 16), int(m.group(3), 16)
    elif "PERF_RECORD" not in l and exe in l:
        ips[int(l.split()[0], 16)] += 1
total = sum(ips.values())
top = []
for ip, n in ips.most_common(30):
    o = ip - base + off
    v = next((o - fo + va for fo, va, sz in segs if fo <= o < fo + sz), o)
    top.append((v, n))
out = subprocess.run(["addr2line", "-e", exe, "-f", "-C", "-i", "-a"] + [hex(a) for a, _ in top],
                     capture_output=True, text=True).stdout.splitlines()
blocks = []
for l in out:
    if l.startswith("0x"):
        blocks.append([])
    else:
        blocks[-1].append(l)
for (a, n), b in zip(top, blocks):
    fr = [b[i].split("::")[-1][:30] + "@" + b[i + 1].split("/")[-1] for i in range(0, len(b), 2)]
    print("%5.1f%% %x %s" % (100 * n / total, a, " < ".join(fr[:4])))
' "$exe"
