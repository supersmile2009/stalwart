# Memory tools (fork-only)

How the fork's memory changes were measured. Docker on Linux with cgroup v2; nothing here runs in CI.

- `mem.sh CONTAINER`: a container's memory as anon + kernel + swap, without file cache (the program's code
  and the database files, which the kernel can drop at any time). `thp` is how much of it is in huge pages.
- `bench.sh NAME IMAGE CPUS PLAN`: a production-like instance with the settings in PLAN (a stalwart-cli plan):
  trained classifier, an IMAP IDLE client, 80 delivered messages, memory after each step. Run two images side by
  side on different CPUs to compare them. Uses `learn.py`, `one.py`, `idle.py` and `count.py`.

## Local build

The image used here: `rust:slim-trixie` plus `build-essential libclang-19-dev cmake binutils` (apt), built with
`docker build --network host`. Crate sources cached in a Docker volume; link-time optimisation off and 16 codegen
units to cut the hour-long release build roughly in half (memory use is the same as the published image's):

```sh
docker run --rm --network host -u "$(id -u):$(id -g)" -e HOME=/tmp -e CARGO_HOME=/cargo -v stalwart-cargo:/cargo \
  -e CARGO_PROFILE_RELEASE_LTO=false -e CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 -v "$PWD":/src -w /src <image> \
  cargo build --release -p stalwart --no-default-features --features "sqlite rocks enterprise keep exchange"
```

Copy `target/release/stalwart` into `FROM ghcr.io/supersmile2009/stalwart:v1` to test it like the real image.

## Heap profile by call site

1. `git apply tools/memory/heap-profiling.patch` (jemalloc profiling, and a dump on SIGUSR2), then build with
   `CARGO_PROFILE_RELEASE_STRIP=false` so the binary keeps its symbols. Don't commit the patch's changes.
2. Run the binary without file capabilities: jemalloc ignores `MALLOC_CONF` for a binary with them, as upstream's
   image gives it (`setcap cap_net_bind_service`). Copy it into an image without `setcap`.
3. Start it with `MALLOC_CONF=prof:true,lg_prof_sample:12,prof_prefix:/dumps/h` and a writable `/dumps` volume,
   `docker kill -s USR2 <container>` for each dump (allocator stats go to its stderr), then
   `heap.py <binary> /dumps/h.<...>.heap` lists the live heap by call site.

Profiling inflates jemalloc's own metadata by a few MB; compare call sites, not totals, with an unprofiled build.
