# Contributing

Thanks for helping! Bug reports, ideas and pull requests are all welcome.

## Pull requests

- Nothing goes to `main` directly, every change is a pull request.
- One topic per pull request. Small ones are easier to review and get merged faster.
- If it depends on another open pull request, say so at the top.
- For something big, open an issue first so we can agree on the direction.
- Add a test when you fix a bug or change how something works.
- Say what you tested and where: macOS or Linux, and whether it was a real console.
- Keep commit messages short, one line in simple English.

Remove tokens, invite links and your public IP address from logs before you paste them.

## Build and test

Core and command line tool:

```sh
cargo test
cargo clippy --all-targets
```

macOS app:

```sh
cargo build
swift test --package-path app
./app/build.sh
```

Linux app, after installing the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/#linux) and `tauri-cli`:

```sh
./desktop/build.sh --bundles deb
cd desktop && cargo test
```

## License

uniman uses [MITNC-1.0](LICENSE). By opening a pull request you agree that your change is released under the same license.
