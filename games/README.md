# Game modules

Each game on ITANA's **Games** page is one small script in this folder. To add a game you add a file. You don't need Rust, and you don't rebuild anything.

This folder starts without games. **Copy the ones you play from `examples` into this folder**, then open the box and click the game pad button. A game you add later appears after you press refresh on that page.

| Example | What it shows how to do |
|---|---|
| `mygame.ps1` | The simplest module, with made-up numbers |
| `countdown.ps1` | A countdown with a Start button, set to 50 minutes |
| `energytimer.ps1` | An energy timer, for a game that can't be read. You type your numbers and it counts them up |
| `genshin.ps1`, `starrail.ps1` | Two games that share one login and one website |
| `endfield.ps1` | A website that wants every request signed |

| Helper | What it is for |
|---|---|
| `_tools.ps1` | Web requests, signatures, saved logins and printing the answer |
| `_timer.ps1` | What timer modules share |
| `_hoyolab.ps1` | What the HoYoverse games share |
| `_login.ps1` | The window that asks for a login |

Files that start with `_` are not shown as games. To hide a game, delete its file from this folder. The box shows up to 6 games with up to 3 rows each.

`logins\` holds your saved logins, encrypted. Never share it. Git ignores it, and also the games you put in this folder.

## Before you use one

- **It is unofficial.** These games have no public interface for this. The modules read what the game's own website shows you, and that may be against the rules of the game or the site. Nobody can promise that your account won't be affected. Use them at your own risk.
- **They only read.** Keep it that way: no daily check-in, no claiming of rewards, nothing that plays for you. ITANA runs a module every 15 minutes, and less often when it fails.
- **A module is a program.** It can do anything you can do on your PC, so read it, or have your AI explain it, before you use one from someone else.

## Make one for your game

Give your AI this file, `_tools.ps1` and the example closest to your game, and ask something like:

> Read games/README.md. Make a module for *my game* that shows its energy and daily quests. Its website is *address*. Only read, never claim or change anything. Then run it and show me what it prints.

Or by hand:

1. Copy `examples\mygame.ps1` into this folder and give it your game's name.
2. Change the name, the color and the rows.
3. Run it in this folder. It must print one line of JSON:

   ```
   powershell -ExecutionPolicy Bypass -File mygame.ps1
   ```

4. Open the Games page in ITANA and press refresh.

To share it with others, add it to `examples` and open a pull request.

## Make a timer

**A countdown** waits for one thing and tells you when it is over. Copy `examples\countdown.ps1` into this folder under a new name, then change the name, the color, the label and the minutes. **Start** and **Edit** are on the Games page.

**An energy timer** is for games with no website that shows your energy. Copy `examples\energytimer.ps1` into this folder under a new name, then change the name, the color, each `Max`, the `Minutes` it takes to get one more, and the time the game's day starts in UTC. Click **Edit** on the Games page to type your numbers, and again after you spend some.

Neither contacts the game, so they need no login and can't affect your account.

## What a module prints

```json
{"name":"My Game","color":"#5cd6a0","rows":[
  {"label":"Energy","now":120,"max":160,"energy":true,"full_at":1798480000},
  {"label":"Daily quests","now":3,"max":5}
]}
```

| Field | Meaning |
|---|---|
| `name`, `color` | The title and the color of its bars |
| `label` | Up to 20 characters. The font has only plain English letters |
| `now`, `max` | The two numbers of the bar |
| `energy` | `true` for something that refills. It turns red and notifies you at 90%. Without it the row is a task, which shows *Done* when it is full |
| `full_at` | When the energy will be full, in Unix seconds. ITANA counts up to it between readings |
| `countdown` | `true` for a countdown of `max` seconds, which ends at `full_at` and isn't running without it. It adds a *Start* button, which runs the module with `-Press`, and an *Edit* button to type minutes in the box, which runs it with `-Set` and the minutes. The module then prints its new state |

If something is wrong, print a `problem` instead of `rows`, up to 38 characters. Add `"login":true` to show *Click to sign in*.

Add `"edit":true`, with or without a problem, to show an *Edit* button. It runs the module in a window with `-Edit`, so the module can ask for something.

The helpers do the printing: `Send-Game`, `Send-Problem` and `Send-SignIn`.

## Logins

List each login at the top of the module, with the site and the name of the cookie:

```powershell
# login: MYGAME_TOKEN | mygame.com | session_token
```

`Get-Login 'MYGAME_TOKEN'` then gives its value, or shows *Click to sign in* if it isn't saved yet. Two modules with the same login name share it, as Genshin and Star Rail do. Never write a login into the module itself.

Windows encrypts saved logins for your user on this PC, so a copied `logins` folder is useless on another PC. Programs that run as you can still read them. To remove them, delete the `logins` folder. That doesn't sign you out on the website.

## Test

`tests\games.ps1` runs the examples on made-up answers, without the internet or your login.
