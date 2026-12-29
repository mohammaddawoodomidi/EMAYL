# EMAYL

**A clean, fast desktop email client for Windows and Linux.** Free and open source, written in Rust.

<p align="center">
  <img src="docs/screenshots/screenshot-1-light.png" alt="EMAYL showing an inbox, a conversation and the reply buttons" width="900">
</p>

<table align="center">
  <tr>
    <td><img src="docs/screenshots/screenshot-2-mint.png" alt="Mint look" width="440"></td>
    <td><img src="docs/screenshots/screenshot-3-lavender.png" alt="Lavender look" width="440"></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/screenshot-4-dark-sky.png" alt="Dark look with a sky-blue background" width="440"></td>
    <td><img src="docs/screenshots/screenshot-5-dark-green.png" alt="Dark look with a green accent" width="440"></td>
  </tr>
</table>

> **Early version (0.4).** Tested with simulated mail servers and automated screen tests, but not yet
> widely with real accounts or on a real Windows computer. Problems are welcome as [issues](../../issues).

## Highlights

- **Many accounts**, one window: read them together or one by one, each with its own colour.
- **Easy setup:** type your address and EMAYL finds the settings for the common providers; your own server works too.
- **Conversations** with search, stars, archive, junk, filters and bulk actions.
- **Writing:** reply, forward, attachments, drafts, templates, address suggestions and Undo send.
- **Statistics** about your mail, worked out on your computer.
- **Your look:** light or dark, accent colours, soft backgrounds, sizes, and an optional white page for reading and writing.
- **Private:** no ads, no tracking, no account with us. See [`PRIVACY.md`](PRIVACY.md).

## Download

Get the latest version from [**Releases**](../../releases).

| System | File |
|---|---|
| Windows 10 / 11 (64-bit) | `emayl-for-windows-x86_64.exe` (installer) |
| Ubuntu, Debian, Mint | `emayl_<version>_amd64.deb` |
| Other 64-bit Linux | `emayl-linux-x86_64.tar.gz` |

The Windows installer is not code-signed yet, so Windows may warn you: choose *More info*, then *Run anyway*.
Linux needs Ubuntu 24.04 or newer (or Debian 13).

## Getting started

Choose **Add account** and enter your address and password. Yahoo and iCloud need an *app password* from
the provider. Gmail and Outlook.com use a **Sign in** button where a release includes it (the release
page says so); Outlook.com cannot be added without it.

If EMAYL will not start, look for `problems.log` in its data folder, or use **Settings → Copy report for support**.

## Not there yet

Plain-text writing only, no signatures, scheduled sending, calendar or contacts, and no automatic updates.
[`TESTING.md`](TESTING.md) says what has and has not been tested.

## Build it yourself

Needs Rust 1.97 or newer ([rustup](https://rustup.rs)).

```
cargo run -p mailgui --release     # start the program
cargo test --workspace             # run the tests
```

Maintainers: [`MAINTAINING.md`](MAINTAINING.md). Security problems: [`SECURITY.md`](SECURITY.md).

## License

Copyright © 2026 MDO and Claude. Free software under the [GNU GPL version 3](LICENSE): you may use,
study, change and share it, but every copy must stay under the same licence, include its source and keep
the copyright notices ([`NOTICE`](NOTICE)). Libraries used keep their own licences
([`THIRD-PARTY-LICENSES.txt`](THIRD-PARTY-LICENSES.txt)).
