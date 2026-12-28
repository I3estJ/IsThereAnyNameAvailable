# IsThereAnyNameAvailable (ITANA)

A small floating Windows widget, written in Rust, that shows two things at a glance:

- how busy your PC is: **CPU, RAM and GPU**
- how much of your **Claude and ChatGPT (Codex)** quota is left

Why the name? Every good one was taken, so the question became the answer. Call it **ITANA** for short.

> **This project is vibe coded.** The code and this README were written by AI (Claude), directed by a person who uses the widget. It has automated tests and has been tried on one Windows 11 laptop. Treat it as code that no person has fully reviewed, and look it over yourself before you rely on it.

It uses about 4 MB of private memory (measured on Windows 11, not counting the two programs it briefly starts to read the quotas).

| Orb | Panel | Settings |
|---|---|---|
| ![The orb with CPU, RAM and GPU use](docs/orb.png) | ![The panel with charts and quotas](docs/panel.png) | ![The settings page](docs/settings.png) |

*The pictures show sample data.*

## What you need

- 64-bit Windows. It was made and tested on Windows 11.
- For the Claude quota: [Claude Code](https://code.claude.com/docs/en/overview) 2.1.273 or newer, signed in with a subscription.
- For the ChatGPT quota: the [Codex CLI](https://github.com/openai/codex) or the desktop app that includes it, signed in.

Both quotas are optional. Without them the widget still shows your PC's use and says what is missing.

## Build it

1. Install [Rust](https://rustup.rs). If its installer offers the Visual Studio C++ build tools, accept them.
2. Download this repository with the green **Code** button, or clone it with git.
3. Run this in its folder:

   ```
   cargo build --release
   ```

The finished program is `target\release\itana.exe`. It is a single file with nothing to install. Put it in a folder of its own that you can write to, because it saves its settings next to itself, then double-click it. You can delete the `target` folder afterwards, which takes about 500 MB.

## Use it

- **Orb:** each number has its own part of the ring, and the liquid is your RAM. Hover to see the quotas, drag to move it, click to open the panel.
- **Panel:** charts of the last 60 readings, free RAM, video memory, and what is left of each quota. Hover over a quota to see when it resets.
- **Settings:** click the sliders icon in the panel, or right-click the orb or the tray icon.
  - **Show as:** *Floating* keeps the orb on the desktop. *Hidden* removes it, and sliding the mouse down a screen edge brings out the panel.
  - **Slide from:** the screen edge for *Hidden*.
  - **Start with Windows:** off until you turn it on.
  - **Update** times, and the percentage at which a quota alert appears.
  - **Close after leaving:** how long the panel stays once the mouse has left it, when it came out of a screen edge. A click anywhere else closes it at once.

- **Games:** see below. The game pad button is there only if you have game modules.

Use of 90% or more turns red, and so does a quota at the alert level. The orb hides while a full-screen app is in front. On battery the liquid stands still to save power.

## Your games

ITANA can also show the energy and daily quests of your games. Each game is a small script in the [`games`](games/README.md) folder.

1. Copy the `games` folder next to `itana.exe`.
2. Copy the games you play from `games\examples` into `games`.
3. Open the box and click the game pad button.

The examples are Genshin Impact, Honkai: Star Rail and Arknights: Endfield, which ask you to sign in, and two that work for any game: a countdown with a Start button, and an energy timer that counts up the numbers you type.

![The games page with sample games](docs/games.png)

To add your own game, copy an example and change it, or let an AI do it, without touching the Rust code. The [guide](games/README.md) explains how.

**Read this first:** the modules that sign in are unofficial. They use your login for the game's website, which may be against its rules, so there is a risk to your account.

## Where the numbers come from

**CPU, RAM and GPU** come straight from Windows, for any brand of graphics chip. GPU use is that of the busiest engine. Task Manager can show a somewhat different CPU figure, because it also counts the turbo speed.

**The quotas** come from the programs you already have. Every 5 minutes, and at most once a minute when you open the panel, the widget runs these in the background:

| Service | What it runs |
|---|---|
| Claude | `claude -p "/usage"`, then reads the usage report in the output |
| ChatGPT | `codex app-server`, then sends it an `account/rateLimits/read` request |

Asking sends no prompt to a model, so it uses no quota. If either program changes its output, that part may stop working until `src/quota.rs` is updated.

## Privacy

- The widget makes no network connections of its own. Claude Code and Codex contact their own services, as they always do.
- It never reads, stores or sends your Claude or ChatGPT login, and it collects nothing.
- Game modules are the exception, and only if you sign in to one. They save that login on your PC, encrypted by Windows for your user, and send it only to the game's own website.
- Its settings stay in `itana.ini`, next to the program. *Start with Windows* adds one entry to your user's startup list.

## If something doesn't work

| Message | What to do |
|---|---|
| Sign in to Claude Code | Run `claude`, then type `/login` |
| Sign in to Codex | Run `codex login` |
| Claude Code not found, or Codex not found | Install it, or set its full path as shown below |
| Update Claude Code, then refresh | Run `claude update` |

`itana.ini` has a few settings that are not on the settings page:

| Setting | Meaning |
|---|---|
| `claude_config_dir` | The Claude Code profile folder to read, if you have more than one |
| `claude_path`, `codex_path` | Full path of the program, if the widget can't find it |

To check the readings without the widget, run `itana.exe --check > out.txt` in Command Prompt.

## Remove it

Turn off *Start with Windows*, choose *Quit ITANA*, then delete the program, `itana.ini` and the `games` folder, which also holds any saved game logins.

## Work on the code

```
cargo test
cargo run --example preview
```

The second command draws the interface with sample data into the `preview` folder. `src/win.rs` holds the windows, `src/render.rs` the drawing, `src/stats.rs` the PC readings, and `src/providers.rs` and `src/quota.rs` the quotas, and `src/games.rs` runs the game modules. `tests\games.ps1` tests the modules.

## License

[MIT](LICENSE)

This is an unofficial project. It is not made or endorsed by Anthropic, OpenAI or any game company.
