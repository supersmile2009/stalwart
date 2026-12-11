# Fork notes

This fork of [stalwartlabs/stalwart](https://github.com/stalwartlabs/stalwart) carries a few changes that
cut the server's memory use on small hosts. Branch `main` is an upstream release tag plus one commit per
change and this fork-only commit (`.github/workflows/fork-image.yml`, this file, and `tools/memory/`, how
the memory changes were measured). It is rewritten when it moves to a new upstream release, so it is not
a mirror of upstream's `main`; don't use GitHub's "Sync fork" button on it.

## Changes

- HTTP lookup lists (free and disposable mail domains, phishing feeds) are kept as sorted, front-coded,
  zstd-compressed blocks of 256 keys instead of a hash map with an allocation per key (~23 MB -> ~1.5 MB).
- The ASN/geo range tables live in an unlinked temporary file read with `pread`; only a block index stays
  on the heap.
- The Jieba (Chinese) dictionary is loaded on first use from an embedded zstd copy and dropped after
  10 idle minutes.
- The zstd compression dictionaries are prepared on first use.
- jemalloc's options (one arena, a smaller thread cache) are built into the binary (`crates/main/src/main.rs`),
  because jemalloc ignores `MALLOC_CONF` when the image gives the binary a file capability, as upstream's does.
- Trusted relays: for a connection from an address in `STALWART_TRUSTED_RELAYS` (comma-separated IPs,
  e.g. a backup MX that relays to this server), the sender address and HELO name are taken from the newest
  `Received:` header, which the relay wrote, and SPF, reverse DNS, the ASN lookup, DMARC and the spam filter
  judge that original sender. This server's own `Received:` header still records the relay. List only relays
  you control, and turn off SPF/reverse-DNS rejection at the connection stages for them (the `MtaStageEhlo`,
  `MtaStageMail` and `MtaStageConnect` expressions with `remote_ip`), since those still see the relay
  (`crates/smtp/src/inbound/relay.rs`).

`Cargo.lock` is left as upstream ships it; cargo adjusts it during the build.

## Images and versions

`ghcr.io/supersmile2009/stalwart` is built by the `Fork image` workflow with upstream's
`Dockerfile.build`, so it is upstream's image apart from these changes (linux/amd64, glibc). It carries
upstream's tags (`vX.Y.Z`, `vX.Y`, `vX`, `latest`) and `vX.Y.Z-fork.N` for each exact build.

Every published build also gets a git tag `vX.Y.Z-fork.N` on its source, so old builds stay available
after `main` is rewritten: `git checkout v1.2.4-fork.1`, `git log v1.2.4..v1.2.4-fork.1` for what it
adds to upstream, `git range-diff v1.2.4..v1.2.4-fork.1 v1.2.5..v1.2.5-fork.1` to compare two builds.

## How it stays up to date

The workflow runs daily and on every push to `main`:

1. If upstream has a newer release of the same major version, it rebases `main` onto it and pushes
   (with the `FORK_DEPLOY_KEY` deploy key), which starts the workflow again for the build.
2. If the current commit has no `-fork.N` tag yet, it builds the image and tests that it becomes
   healthy and answers SMTP. Only then it pushes the image with all its tags (the next `-fork.N` and
   the release tags) and the git tag; a failed test publishes nothing.

A new major version is not picked up automatically. If the rebase hits a conflict, the run fails and
nothing is pushed; rebase by hand and push:

```sh
git fetch upstream --tags
git rebase --onto vX.Y.Z <current base tag> main
git push --force-with-lease fork main
```
