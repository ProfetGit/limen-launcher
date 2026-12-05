# Limen (working name) — status

Minecraft meta launcher. Design canvas: https://claude.ai/artifact/MAcW6GWUoEHCpL8oyL69uT
(page "Limen": home, search, fix, rewind, themes, buttons).

## Decisions
- Layout: "Limen" (last world as hero, one big Play). Theme: Torchlight (warm black #141412,
  bone #F2F0E8, one yellow #FFD21F). Buttons: "Block" (bevel + base, 2-step press).
- Yellow only on the main Play and the logo. Status by shape (full / half / hollow square), no
  green, red, orange, blue or purple anywhere in the chrome. Square corners, no gradients, no glow.
- Stack: Rust workspace, Tauri 2 window, UI rendered in Rust with maud ("HTML over IPC"),
  Tailwind v4 for styles, ~100 lines of vanilla JS as glue. No JS framework, no bundler.

## Layout
- `crates/lm-scan`   read-only scan of other launchers (Modrinth App sqlite `instances` table only,
  CurseForge, ATLauncher, Prism, vanilla), own NBT reader for level.dat, JSON cache.
- `crates/lm-search` Modrinth search client (reqwest, UA `limen-launcher/0.1.0`, query text only).
- `crates/lm-rewind` save points: reflink clones (btrfs/XFS) with copy fallback, safe restore
  (safety snapshot first, sibling dir + rename, refuses while session.lock is fcntl-locked).
- `crates/lm-launch` game start: Mojang + Fabric/Quilt metadata, reuse-before-download (reflink from
  other launchers' libraries/assets by sha1), Java pick from `release` files, argument templating,
  spawn in own process group. Vanilla/Fabric/Quilt, MC 1.19+. Forge/NeoForge → `Unsupported`.
- `crates/lm-auth`   Microsoft device-code sign-in → Xbox → XSTS → Minecraft token; refresh token in
  the Secret Service via `/usr/bin/secret-tool` (stdin). Needs an Azure app (client) ID.
- `crates/lm-fix`    one-click fix for Fabric mod clashes: structured parser for "Incompatible mods
  found!", a loose semver comparator (`version.rs`), a planner against a `VersionSource` trait
  (`plan.rs`), apply/undo on a mods folder (`apply.rs`), and a throwaway-copy test drive that boots
  the game off-screen and watches the log (`testdrive.rs`). No network code of its own — the app
  wraps `lm-search`'s Modrinth calls to implement `VersionSource`.
- `app/`             Tauri binary `limen`: `main.rs` (state, commands, `limimg://` image
  protocol), `views.rs` (all screens as maud templates), `play.rs` (Play flow + events),
  `account.rs` (config, sign-in commands, session for play), `fix.rs` (Fix it flow + events).
- `ui/`              `input.css` (Tailwind theme + `.tb` Block button), `dist/` (index.html, app.js,
  fonts, generated app.css).
- Cargo target dir is redirected to `~/.cache/limen/target` (see `.cargo/config.toml`).

## Build / run
- Styles: `npm run css` (regenerates `ui/dist/app.css`; needed after changing classes in `views.rs`).
- Dev: `cargo run -p limen`. Release: `cargo build --release -p limen`
  → `~/.cache/limen/target/release/limen` (frontend is embedded in the binary).
- Tests: `cargo test --workspace` (130 pass; live Modrinth and keyring tests are `#[ignore]`).
- Debug builds only: `LIMEN_AUTO='search create'` or
  `LIMEN_AUTO='view_rewind {"worldId":"modrinth:Fabric 26.3/Country Roads"}'` opens a view at
  start (used for screenshots without input injection). `LIMEN_AUTO='dev_view_fix_plan_demo'` /
  `LIMEN_AUTO='dev_view_fix_result_demo'` render the Fix it plan/result screens with the real shape
  the Profet's Modpack fix produced — no scan, no network, for looking at the screens only.

## Data locations
- Library cache: `~/.cache/limen/library.json`. Save points: `~/.local/share/limen/rewind`.
- Game files: `~/.local/share/limen/game`. Game logs: `~/.local/share/limen/logs`.
- Config (Microsoft app ID): `~/.config/limen/config.json`.

## Play / sign-in switches
- `LIMEN_OFFLINE=<player name>`: test start without Microsoft sign-in (singleplayer only). The
  player's UUID is read from the pack's `usercache.json`; refused if the name is not in it.
- `LIMEN_WRAP='gamescope --backend headless --'`: command prefix for the game.
- Debug builds only: `LIMEN_TEST_GAMEDIR=<dir>` overrides the game dir (used for the off-screen
  end-to-end test on a copy of a world); `LIMEN_AUTO='act_play {"worldId":"..."}'`.
- When killing test processes, never `pgrep -f` a string that is also in the launching shell's
  command line (the env vars are): match `pgrep -x gamescope-wl` / `-x limen` instead.

## Measured on this PC (2026-12-05)
- Fresh scan of 20 packs / 26 worlds: 53-60 ms in the app (4-8 MB ATLauncher instance.json files
  dominate). From cache: 2 ms, then a background rescan patches the home screen.
- Modrinth search: ~250 ms cold, ~150 ms warm connection.
- Save point of Country Roads (103 files, 105 MB): 254 ms, reflinked.
- Game files for 26.3 Fabric, first time: 2.8 s (5078 of 5224 files cloned from other launchers,
  146 downloaded, 95 MB); afterwards 53 ms. Spawn to "joined the game": 9.4 s (headless gamescope).

## Real vs not built
Real: scan/import view of other launchers, world-first home with last screenshot, crash detection
(newest crash report vs logs/latest.log mtime), Modrinth search, save points (make / list / go back).
Real since 2026-12-05 (later): Play for Vanilla/Fabric/Quilt packs straight into the world
(`--quickPlaySingleplayer`), running strip + Stop, Microsoft sign-in screens.
Real since 2026-12-05 (fix it): one-click fix for Fabric mod clashes — see below.
Blocked on the user: Azure app registration + Mojang approval (https://aka.ms/mce-reviewappid);
until then sign-in cannot complete (403 at login_with_xbox → `NotApproved`).
Not built: Forge/NeoForge start, last-moment screenshot helper (planned: javaagent), installing packs/mods, CurseForge/FTB/ATLauncher/Technic search (API keys),
"will it run" check, friends/join, settings.

## Start failures (added after the user's first real test, 2026-12-05)
- Real result: Modrinth "Fabric 26.3" (154 mods) → Country Roads started fine in offline test mode.
  CurseForge "Profet's Modpack" refuses to start: Fabric "Incompatible mods found!" (BBE needs
  Sodium >= 0.9.3-beta.3; Distant Horizons 3.4.0 breaks Iris < 1.11.99). Same error in CurseForge
  since 2026-12-04 20:41, so it is the pack, not the launcher.
- `mod_clash()` in `app/src/main.rs` now wraps `lm_fix::parse_clash` (structured `problems` + `paths`,
  not just the two display-string lists). Used by `find_crashes` (reads the first 256 KB of
  `logs/latest.log`, shows "Will not start: mods clash" on home) and by `play.rs` (game exits →
  "failed" event with `views::start_failed`).
- Both the home-side crash sheet and the post-Play `start_failed` panel have been seen live, and
  both now show a "Fix it" button when a clash was detected.

## Fix it — one-click repair for mod clashes (2026-12-05)
- Flow: "Fix it" on the crash sheet or the failed-start panel → `view_fix_start` refuses if the pack
  is currently running, else shows a busy panel and does the rest in the background, with progress
  over a `fix` event (mirrors `play`'s event pattern in `ui/dist/app.js`): looks up every mod Fabric
  named on Modrinth (by the sha1 of its present jar, via `version_file` — not by project slug, which
  does not always match the mod id), picks the newest version that satisfies the requirement
  (release preferred, beta only when no release fits), falls back to Fabric's own "remove" suggestion
  when nothing fits, downloads the fix, test-drives it on a reflinked copy of `mods/` + `config/` in
  `~/.cache/limen/` (off-screen `gamescope --backend headless`, offline session, real asset/library
  cache reused), and only then shows the plan with the test-drive result. If the test reveals a new
  clash, it resolves and applies that too on the same copy and tries once more (final). "Apply this
  fix" only appears when the test drive actually started the pack; it then takes a save point of the
  real `mods/` folder first (so "Undo" restores it exactly) and applies the same already-downloaded,
  already-tested bytes to the real pack.
- Verified for real, on a disposable copy of "Profet's Modpack" (never the live pack — see the
  incident note below): plan was "Update Sodium from 0.9.2 to 0.9.3" + "Remove Iris: no version that
  fits yet exists" (no 1.11.99+ Iris exists for 26.3/Fabric yet); the fixed copy got past Fabric's
  mod resolution in 1.6 s. Both the plan screen and the result screen have been seen live
  (`LIMEN_AUTO='dev_view_fix_plan_demo'` / `'dev_view_fix_result_demo'`).
- **Incident, fixed and now covered by regression tests**: the first live dry run (mistakenly run
  against the real pack, not a copy) found that `apply_actions` trusted the directory a plan's
  `ResolvedFile::path` was built against, rather than the `mods_dir` it was actually told to act on —
  so applying a plan *built* against the real pack but *applied* to a test copy deleted two real
  files (`iris-fabric-1.11.7+mc26.3.jar`, `sodium-fabric-0.9.2+mc26.3.jar`) from the real pack instead
  of the copy. Both were restored byte-for-byte (re-downloaded from Modrinth, sha1-verified against
  the originals) with the user's help, since Claude is refused write access to real packs even to fix
  its own mistake. Fixed in `apply.rs` (`rerooted()`: every file op re-roots the *filename* under the
  given `mods_dir` and refuses — rather than guesses — if no such file exists there); see
  `apply::tests::remove_never_touches_the_directory_the_plan_was_built_against` and
  `update_rewrites_the_old_file_inside_mods_dir_not_wherever_the_plan_points`. A second bug found in
  the same session (not safety-critical, just wrong): the test drive's "did it start" check looked
  for `Loading N mods:` as its own line, but Minecraft's log is log4j XML — the real line is
  `    <log4j:Message><![CDATA[Loading 134 mods:` — so a successful boot was never detected and the
  test drive silently ran to the 90 s timeout. Fixed in `testdrive.rs` (`is_mods_loaded_line`,
  tested against the real line), alongside switching the boot watcher to race the log-watching loop
  against the process exiting on its own (`tokio::select!`), so a crash for an unrelated reason is
  reported as `DiedEarly` instead of also waiting out the full timeout.
- All further verification after the incident used a disposable copy of the real pack's `mods/` and
  `config/` (built by reading the real pack, never by writing to it), under `/tmp`, not the pack
  itself.

## Known gaps
- Play was verified end to end only on a vanilla 26.3 copy in a temp dir, off-screen, offline
  session. Never run against a real modded pack, never with a real online session.
- Real Microsoft sign-in has never run (no app ID). Portal steps in the account panel are from memory.
- A brand-new game dir needs `onboardAccessibility:false` in options.txt or quick play stalls on the
  accessibility screen (not an issue for imported packs, which have options.txt).
- `KillHandle::kill` sends SIGTERM only. Java comes from other launchers' folders when the major
  version matches (falls back to /usr/lib/jvm).
- Restore ("Go back here") is covered by crate tests on temp dirs only; never run on a real world.
- Search returns mods and packs mixed by relevance; for "create" the top hits are all mods.
- Hero image is the newest file in the pack's screenshots folder (full-size PNG, not downscaled).
- CurseForge `timePlayed` unit is a guess (ms). Prism support is fixture-tested only.
- One test save point of "Country Roads" exists in the store from verification.
- Fix it matches a Modrinth version to the mod id Fabric reported by extracting the version string
  from the *filename*, using the present jar's own filename as a template (the one thing known for
  certain: the present version is a literal substring of the present filename). Works for every mod
  seen so far (Sodium, Iris); a mod whose filename doesn't embed its version this way is reported
  "could not tell this mod's version from its file name" rather than guessed.
- The parser recognises three Fabric requirement phrasings (`requires version X or later`,
  `is incompatible with any version before X`, `is incompatible with version X or earlier` — the
  last found live, mid-session); an unrecognised phrasing is silently dropped from the structured
  plan (the test drive still catches the resulting wrong plan and reports honestly, it just costs an
  extra round).
- Only ever tried against one real clash (Sodium/Iris/BBE/Distant Horizons on Fabric). The "not on
  Modrinth" and "second clash after a fix" paths are covered by unit tests with a fake Modrinth
  source, not by another real pack.
- CurseForge mods need an API key the project does not have, so a clash involving one is reported
  as "not on Modrinth" even when it's really on CurseForge only — technically true, slightly
  misleading about *why*.
