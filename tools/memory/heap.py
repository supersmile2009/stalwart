#!/usr/bin/env python3
"""heap.py BINARY DUMP [DEPTH]: live heap of a jemalloc heap profile, by call site.

BINARY must be the unstripped binary that wrote DUMP (built with heap-profiling.patch and
CARGO_PROFILE_RELEASE_STRIP=false). Sampled sizes are scaled back up as jemalloc's jeprof does."""
import bisect, collections, math, re, subprocess, sys

binp, dump = sys.argv[1:3]
depth = int(sys.argv[3]) if len(sys.argv) > 3 else 3
syms = []
for line in subprocess.run(['nm', '-C', '--defined-only', binp], capture_output=True, text=True).stdout.splitlines():
    p = line.split(' ', 2)
    if len(p) == 3 and p[1] in 'tTwW':
        syms.append((int(p[0], 16), p[2]))
syms.sort()
addrs = [a for a, _ in syms]

text = open(dump).read()
maps = [re.match(r'([0-9a-f]+)-([0-9a-f]+) \S+ ([0-9a-f]+) \S+ \d+\s+(\S+)', l)
        for l in text[text.index('MAPPED_LIBRARIES'):].splitlines()]
own = [m for m in maps if m and m[4].endswith('/stalwart')]
base = min(int(m[1], 16) - int(m[3], 16) for m in own)
top = max(int(m[2], 16) for m in own)

def name(addr):
    if not base <= addr < top:
        return '?'
    i = bisect.bisect_right(addrs, addr - base - 1) - 1
    return re.sub(r'::h[0-9a-f]{16}$', '', syms[i][1])

# Allocator, std and generic container frames say nothing about who allocated.
SKIP = re.compile(r'^(\?|_?rjem|je_|prof_|malloc|calloc|realloc|aligned_alloc|posix_memalign|operator new|'
                  r'imalloc|ialloc|__r|alloc::|<alloc::|core::|<core::|std::|<std::|hashbrown|<hashbrown|'
                  r'_ZN|void\* |do_rallocx|tikv|<tikv)')
period = int(re.search(r'heap_v2/(\d+)', text)[1])
by_site = collections.Counter()
total = 0
for block in re.split(r'\n@ ', text[:text.index('MAPPED_LIBRARIES')])[1:]:
    head, rest = block.split('\n', 1)
    count, size = map(int, re.search(r't\*: (\d+): (\d+)', rest).groups())
    if not count:
        continue
    scaled = size / (1 - math.exp(-(size / count) / period))
    frames = [f for f in (name(int(x, 16)) for x in head.split()) if not SKIP.match(f)]
    by_site[' < '.join(f[:95] for f in frames[:depth])] += scaled
    total += scaled
print(f'live heap {total / 1048576:.1f} MB')
for site, size in by_site.most_common(30):
    print(f'{size / 1048576:6.2f} MB  {site}')
