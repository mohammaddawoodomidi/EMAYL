# EMAYL

**A clean, fast desktop email client for Windows and Linux.** Several accounts, one tidy window,
light and dark looks. Free and open source, written in Rust.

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

> **Early version (0.2).** EMAYL has been tested with simulated mail servers and an automated screen
> test, but not yet widely with real accounts or on a real Windows computer. If something is off,
> please [open an issue](../../issues): it helps a lot.

## What you get

- **Any number of accounts**, each with its own colour. Read them together in one *Home* inbox or one
  by one, with each account's folders folded away until you open them (press an account's name to open its inbox, press it again to fold it and see all inboxes). The side bar can be made wider or narrower, and each account shows how many emails it holds.
- **Simple setup.** Type your address and EMAYL finds the server settings for Gmail, Outlook.com,
  Yahoo, iCloud, Fastmail, Zoho, GMX and many others. Your own server works too.
- **Conversations** with the newest message on top, quoted text folded away, search, stars, archive (archived mail is found in the Archive folder, or All Mail on Gmail, and EMAYL tells you where it went),
  delete, junk (EMAYL tells you when mail lands in Spam), blocked senders and simple filter rules. Select several at once for bulk actions.
- **Writing:** reply, reply all, forward, attachments, drafts, templates and **Undo send**. Start typing a name or address and EMAYL suggests people you have written to or heard from. If a
  message cannot be delivered, EMAYL says why in plain words and lets you try again from the Outbox. The Outbox shows only what is waiting or did not go out; sent mail lives in your Sent folder. You can ask for a **read receipt** on a message; the other person's mail program asks them first, so it is a polite request. If you want a stronger hint, you can switch on **Tell me when it is opened** for single messages: the message then carries a tiny picture and a visible sentence about it, and you are told when a mail program loads the picture. It needs a small web page of your own (steps in the `relay` folder) and is only a hint, since mail programs that block pictures report nothing.
- **Statistics:** a page with figures for all your accounts together and one by one (messages, unread, starred, with attachments, sent, spam, busiest days, top senders), worked out on your computer.
- **Closing the window:** in Settings you choose whether the close button ends EMAYL or keeps it running in the background (it ends by default); on Windows it then waits as an icon next to the clock.
- **Attachments** are saved wherever you choose: you pick the place each time.
- **New-mail alerts:** unread marks next to each conversation and an unread count on the taskbar icon.
- **Your look:** light, dark or "match my computer", accent colours, soft background tints, four
  sizes, compact or roomy rows, and a message beside the list or on its own page.
- **Private by design.** No ads, no tracking, and no account with us: EMAYL talks to your own mail
  provider and, once each time it starts, to this project's public release page to learn whether a
  newer version exists (it only tells you; you can switch it off in Settings). An optional passcode
  locks your mail when you step away. Details: [`PRIVACY.md`](PRIVACY.md).

## Download

Get the latest version from the [**Releases**](../../releases) page.

| System | File |
|---|---|
| Windows 10 / 11 (64-bit) | `emayl-for-windows-x86_64.exe` (installer), or `emayl-windows-x86_64.zip` (unzip and run) |
| Ubuntu, Debian, Mint | `emayl_<version>_amd64.deb` (double-click it) |
| Other Linux (64-bit) | `emayl-linux-x86_64.tar.gz` (unpack, run `./emayl`) |

- **Windows:** the installer is not code-signed yet, so Windows may say "Windows protected your PC".
  If you downloaded it from this page, choose *More info*, then *Run anyway*. On Windows 11 with
  *Smart App Control* switched on, unsigned programs can be blocked with no "Run anyway" button: turn that
  setting off (Windows Security, App & browser control) or wait for a signed release.
- **Linux:** needs Ubuntu 24.04 or newer (or Debian 13) with a GNOME or KDE desktop. If the program
  closes at once on a very minimal install, run:
  `sudo apt install libxkbcommon-x11-0 libxkbcommon0 libx11-6 libxcursor1 libxi6 libxrandr2 libwayland-client0 libegl1`

## Getting started

1. Start EMAYL and choose **Add account**.
2. Enter your address and password. Some providers (for example Yahoo and iCloud) require an
   *app password*, which you create in the provider's account settings; EMAYL tells you when it knows.
3. Gmail and Outlook.com use a **Sign in** button that opens your browser. It is only present in
   builds that include the provider registration, so it may be missing from some builds.

| Provider | What works today |
|---|---|
| Yahoo, iCloud, Fastmail, Zoho, GMX, your own server | address and (app) password |
| Gmail | the **Sign in** button where a build has it; otherwise an app password (Google decides whether it keeps accepting them, and has already switched off ordinary passwords) |
| Outlook.com, Hotmail, Live | only the **Sign in** button: Microsoft stopped accepting passwords for these in September 2024, so a build without the button cannot add them |

Which of these a given release has is written on its release page.

**What is kept where.** Your mail is a copy of what is on the server and can be downloaded again at any time.
Your saved replies, filter rules and unsent drafts exist only on this computer, in EMAYL's data folder (below):
include it in your backups if you want to keep them.

If EMAYL will not start, look for `problems.log` in its data folder (on Windows normally
`C:\Users\<you>\AppData\Roaming\emayl\EMAYL\data`). **Settings → Copy report for support** creates a
short report you can paste into an issue.

## Not there yet

Plain-text writing only (no rich text), no signatures, no scheduled sending or snooze, no calendar or
contacts, and no automatic updates (EMAYL can tell you that a newer version exists, but you install it yourself). See [`TESTING.md`](TESTING.md) for what has and has not been tested.

## Build it yourself

You need Rust 1.97 or newer ([rustup](https://rustup.rs)).

```
cargo run -p mailgui --release     # start the program
cargo test --workspace             # run the tests
```

The code is split into `crates/mailcore` (the mail engine), `crates/mailgui` (the window),
`crates/mailcli` (a small test tool) and `crates/taskbar` (the Windows taskbar count).
Maintainers: [`MAINTAINING.md`](MAINTAINING.md). Reporting a security problem: [`SECURITY.md`](SECURITY.md).

## License

[MIT](LICENSE).
