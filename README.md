# SyncBridge command line

Two programs that manage [SyncBridge](https://syncbridge.io) from a terminal, in Rust.

| Program | |
| --- | --- |
| [`sbgate`](crates/sbgate/README.md) | One SyncBridge at a time, live: a prompt, as Gate's web page. This machine's own, or a host of Console's. A person signs in |
| [`sbconsole`](crates/sbconsole/README.md) | All your hosts, from anywhere, through SyncBridge Console: one command at a time, for people and scripts. Uses an access token |

What they do alike is in one library, [`crates/common`](crates/common), and is typed alike.

Each one's page tells how to install it. The programs are on the
[releases page](https://github.com/syncbridge-io/rust-cli/releases).

## Build

Rust 1.89 or later, and a C compiler.

```sh
cargo build --release   # target/release/sbgate and target/release/sbconsole
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

`-p sbgate` or `-p sbconsole` takes one of them alone.

The tests run the programs against stand-ins on this machine; they never touch your keychain or your
tokens. Two files, where they are at hand, hold what is sent to what is promised:
`SBCONSOLE_API_REFERENCE=<file>` the reference of Console's API, `SBGATE_CONTRACT=<file>` the contract
with the engine.

## Release

Each program is released in the version of its own `Cargo.toml`, from `main`, by the workflow **Release**: it
builds for Linux, macOS and Windows (x86_64 and arm64), publishes `<program>-v<version>`, and signs what the
programs already out are told of it: `<program>.json` in the release `updates`.

- **An urgent one**: fill in `oldest-safe`, the first version that is safe, and `reason`. All who have one
  before it are warned until they update. Left empty, what was told before stays.
- **Versions already out that are not safe**, with no new release: the workflow **Mark unsafe**.
- **The apt packages** are made in the syncbridge repository, from the files released here: run its workflow
  **Apt tools** after a release, as those who installed with apt are told of the version meanwhile.

What it takes, once:

1. The repository is public: the programs download without a sign-in.
2. A key to sign with. The second command keeps it as a secret of the environment `release`, whose required
   reviewers are asked before each release.

   ```sh
   cargo run -p sbrelease -- key release.key
   gh secret set SB_RELEASE_KEY --env release < release.key
   ```

   The public key it shows goes to `crates/common/src/release-keys.txt`. Keep `release.key` where it is not
   lost, and out of the repository. A second key made ahead, its public part in the same file, is there for
   when the first is lost: with no key they know, the programs out there cannot be updated.
   A new public key also goes to `support/apt-tools/make-debs.mjs` of the syncbridge repository, which checks
   the released files by it.

A build of your own, and one with no key in that file, does not look for updates.

## License

[MIT](LICENSE)
