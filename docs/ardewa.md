# Ardewa

Ardewa is Ardia's Linux browser with the features of [Dew](https://dewbrowser.com), minus the credits. Agents run on the
Claude Code or ChatGPT/Codex plan you already pay for: T3 Code (or any coding agent) drives the browser, and the
`ardewa-ai` companion does the AI chores. The browser itself sends nothing to a model.

It is Ardia's last Linux release (0.2.50-nightly.1, Chromium 158) with this repo's interface. Upstream Ardia moved its
desktop app to GPUI on macOS and removed the Linux interface; this fork keeps the Linux line on `main`.

## What's in it

| Dew | Ardewa |
| --- | --- |
| Every page tints the window (Magic) | Settings › Appearance › Tint the window with each page's color |
| Agents work while you keep browsing | Tabs an agent drives get its colour, an Agents section in the sidebar and a glowing page with "Claude Code is working here" |
| Let agents take care of it | Your coding agent in T3 Code drives Ardewa through `ardia browse` (below) |
| Tidy: sort tabs in one click | Settings › Tabs › Tidy Tabs, then Tidy with AI: the broom asks `ardewa-ai` |
| Tidy Downloads | `ardewa-ai downloads` |
| Hindsight | Settings › Profiles › Search › Hindsight; search a page by what it said, or `hs` then Tab |
| Site Search on about 250 sites | Tab-to-search on 256 sites |
| Workspaces, Favorites, folders, Peek, mini-window, Waypoints, side page, Focus, streaming, import, ad blocking | Already Ardia's: profiles, Top Apps, groups, Peek, Little Ardia, Air Traffic Control, Split View, Auto-Hide, WebKit for protected video, import, uBlock Origin |

## Install (Linux x86-64)

Build the package from this checkout (Node 24+, pnpm 12):

```bash
pnpm install --frozen-lockfile
scripts/ardewa/package-linux.sh
tar -xJf dist/ardewa/Ardewa-*-linux-x64.tar.xz -C /tmp
sudo /tmp/ardia/install.sh
```

The script downloads Ardia's 0.2.50-nightly.1 Linux release once (checked by SHA-256), swaps in this interface and packs
`Ardewa-<commit>-linux-x64.tar.xz`. It installs like Ardia's own tarball: `/usr/lib/ardia`, `/usr/bin/ardia`, the
desktop entries and the sandbox. Ardewa never offers upstream Ardia updates, which would replace its interface: rebuild
the package to update.

To try an interface change without installing: `pnpm -C apps/desktop build`, then start Ardia with
`--ardia-ui-dir "$PWD/apps/desktop/dist/linux"`.

## T3 Code drives the browser

T3 Code runs Claude Code and Codex on your plan. Give them the browser on the same machine:

1. In Ardewa, Settings › Advanced › Command line: install the `ardia` command and let it control Ardewa.
2. Teach your agents to use it: `ardia skills install --target claude-code --target codex`.
3. Ask a T3 thread for something on the web, like "find a quiet room in Lisbon for Dec 12–15 and fill in the booking
   form". It works in background tabs of its own with `ardia browse`. The tabs it holds show under Agents in the
   sidebar, in its colour, and the page says who is working on it.

Each agent session keys on its working directory, so T3 threads in different worktrees get tabs of their own.

## ardewa-ai

`/usr/lib/ardia/ardewa-ai` once installed (`scripts/ardewa/ardewa-ai` in the repo), Python 3 with no dependencies:

```bash
ln -s /usr/lib/ardia/ardewa-ai ~/.local/bin/ardewa-ai
ardewa-ai doctor
ardewa-ai tidy --dry-run
ardewa-ai downloads --since 7d
```

- `tidy` sorts a window's loose tabs into named folders; `watch` does it whenever the sidebar broom asks (Tidy with AI).
  Only tab titles and hostnames go to the model.
- `downloads` proposes clean names for messy recent downloads, and renames them only with `--apply`.
- Backends, in this order unless `--backend` or the config says otherwise: `claude` (`claude -p`), `codex`
  (`codex exec`), or any OpenAI-compatible endpoint such as CLIProxyAPI. Config in `~/.config/ardewa/ai.json`:

  ```json
  { "backend": "openai", "baseUrl": "http://127.0.0.1:8317/v1", "model": "gpt-5-mini", "apiKeyEnv": "ARDEWA_AI_API_KEY" }
  ```

  CLIProxyAPI reuses subscription sign-ins outside the official clients, which their terms may not allow; `claude` and
  `codex` run the official CLIs.

Run `watch` at login with the bundled user service:

```bash
mkdir -p ~/.config/systemd/user
cp /usr/lib/ardia/ardewa-ai.service ~/.config/systemd/user/
systemctl --user enable --now ardewa-ai
```

Without it, Tidy with AI waits 25 s, then groups by site and says how to start it.

## Search from any app

Bind a key in your desktop to open Little Ardia, for Hyprland `bind = SUPER ALT, N, exec, ardia run newLittleArdia`
(needs control on; not tried on Wayland yet).

## Caveats

- The engine is the prebuilt one from Ardia 0.2.50-nightly.1 (Chromium 158). It gets no Chromium security updates
  until the Linux engine is rebuilt (`scripts/linux/build.sh`, about five hours), and interface changes that need new
  engine calls wait for that build.
- Everything here was checked in a headless X11 session (Xvfb) on this build, not yet on a Wayland desktop.
- Agent names come from the control socket's last caller, so several agents share one name.

## License

Ardia's own sources are Apache-2.0 and the app as distributed is GPL-3.0 (`NOTICE`); Ardewa keeps both.
