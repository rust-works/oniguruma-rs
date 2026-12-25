#!/bin/sh
# The stack frame sizes of the functions of a binary, largest first (x86_64 ELF).
# usage: tools/frames.sh <binary> [count]
objdump -d --no-show-raw-insn -C "$1" | awk '
/^[0-9a-f]+ <.*>:$/ { name = $0; sub(/^[0-9a-f]+ </, "", name); sub(/>:$/, "", name); probe = 0; next }
/sub +\$0x[0-9a-f]+,%rsp/ { s = $0; sub(/.*sub +\$/, "", s); sub(/,.*/, "", s); v = strtonum(s); if (v > size[name]) size[name] = v }
/lea +-0x[0-9a-f]+\(%rsp\),%r11/ { s = $0; sub(/.*lea +-/, "", s); sub(/\(.*/, "", s); v = strtonum(s); if (v > size[name]) size[name] = v }
END { for (n in size) if (n ~ /oniguruma_rs/) print size[n], n }' | sort -rn | head -"${2:-40}"
