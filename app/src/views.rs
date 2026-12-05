use crate::fix::TestDrive;
use crate::{Clash, Crash, Data};
use lm_fix::{Action, AppliedChange, ChangeKind};
use lm_rewind::SavePoint;
use lm_scan::{Instance, Source, World};
use lm_search::{Hit, Kind};
use maud::{Markup, PreEscaped, html};

const PLAY: PreEscaped<&str> = PreEscaped(
    r#"<svg aria-hidden="true" width="0.8em" height="0.8em" viewBox="0 0 16 16" fill="currentColor"><path d="M3 1.5l11 6.5-11 6.5z"/></svg>"#,
);
const DOOR: PreEscaped<&str> = PreEscaped(
    r##"<svg aria-hidden="true" width="22" height="26" viewBox="0 0 22 26" shape-rendering="crispEdges"><rect width="22" height="26" fill="#34332E"/><rect x="4" y="4" width="14" height="22" fill="#FFD21F"/><rect x="13" y="14" width="3" height="3" fill="#141412"/></svg>"##,
);
const CHECK: PreEscaped<&str> = PreEscaped(
    r#"<svg aria-hidden="true" width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="2"><path d="M2 7.5l3.2 3L12 3.5"/></svg>"#,
);

const SCRIM: &str = "fixed inset-x-0 bottom-0 top-14 z-20 bg-black/70 cursor-default";
const PANEL: &str = "fixed z-[25] bg-panel border border-edge";
const H2: &str = "text-sm font-semibold flex items-center gap-2";
const TAG: &str = "text-xs font-semibold tracking-[0.08em]";

fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn world_args(id: &str) -> String {
    serde_json::json!({ "worldId": id }).to_string()
}

fn world_icon(w: &World) -> Option<String> {
    w.icon
        .as_ref()
        .map(|_| format!("limimg://localhost/world/{}?t={}", enc(&w.id), w.last_played_ms))
}

pub fn ago(now: i64, then: i64) -> String {
    let s = ((now - then) / 1000).max(0);
    let plural = |n: i64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match s {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => plural(s / 3600, "hour"),
        86_400..172_800 => "yesterday".to_owned(),
        172_800..1_209_600 => plural(s / 86_400, "day"),
        1_209_600..5_184_000 => plural(s / 604_800, "week"),
        5_184_000..63_072_000 => plural(s / 2_592_000, "month"),
        _ => plural(s / 31_536_000, "year"),
    }
}

pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

fn big(n: u64) -> String {
    match n {
        1_000_000.. => format!("{:.1}M", n as f64 / 1e6),
        1_000.. => format!("{:.0}k", n as f64 / 1e3),
        _ => n.to_string(),
    }
}

pub fn source_app(s: Source) -> &'static str {
    match s {
        Source::Modrinth => "Modrinth App",
        Source::CurseForge => "CurseForge",
        Source::ATLauncher => "ATLauncher",
        Source::Prism => "Prism Launcher",
        Source::Vanilla => "Minecraft Launcher",
    }
}

fn pack_line(inst: &Instance, w: &World) -> String {
    let version = w.mc_version.as_deref().or(inst.mc_version.as_deref());
    let mut s = inst.name.clone();
    if let Some(v) = version
        && !inst.name.contains(v)
    {
        s.push_str(" · ");
        if let Some(l) = &inst.loader {
            s.push_str(l);
            s.push(' ');
        }
        s.push_str(v);
    }
    s
}

pub fn shell(
    d: &Data,
    now: i64,
    hero_points: usize,
    player: Option<&str>,
    playing: Option<&(String, i64)>,
) -> Markup {
    html! {
        header class="h-14 shrink-0 px-6 flex items-center gap-6 border-b border-line bg-ground relative z-30" {
            div class="flex items-center gap-2.5 font-pixel font-bold text-lg" { (DOOR) "Limen" }
            div class="flex-1" {
                label for="search" class="sr-only" { "Search your worlds and Modrinth" }
                input id="search" type="search" autocomplete="off" spellcheck="false"
                    placeholder="Search your worlds, and every pack and mod on Modrinth   ( / )"
                    class="well w-full h-9 px-3 text-bone placeholder:text-mute outline-none focus-visible:outline-2";
            }
            div id="account" { (account_chip(player)) }
        }
        main id="main" class="flex-1 min-h-0 px-6 pt-4 pb-3 flex flex-col gap-3.5" {
            (home(d, now, hero_points, playing))
        }
    }
}

pub fn home(d: &Data, now: i64, hero_points: usize, playing: Option<&(String, i64)>) -> Markup {
    let worlds = d.lib.worlds_by_recency();
    let Some(((inst, w), rest)) = worlds.split_first() else {
        return html! {
            div class="flex-1 flex flex-col items-center justify-center gap-3 text-center" {
                h1 class="font-pixel font-bold text-4xl" { "No worlds found yet" }
                p class="text-soft text-sm max-w-md" {
                    "Limen looked in the Modrinth App, CurseForge, ATLauncher, Prism Launcher and the Minecraft Launcher and found no worlds on this PC."
                }
                button class="tb md" data-act="act_rescan" data-target="#main" data-busy="Looking…" { span class="f" { "Look again" } }
            }
        };
    };
    let shot = d
        .hero_shot
        .as_ref()
        .filter(|(id, _)| *id == inst.id)
        .map(|_| format!("limimg://localhost/shot/{}?t={}", enc(&inst.id), w.last_played_ms));
    let args = world_args(&w.id);
    html! {
        @if let Some((name, started)) = playing {
            div class="well shrink-0 px-4 py-2 flex items-center justify-between gap-4" {
                div class="flex items-center gap-2.5 min-w-0" {
                    span class="mark full" {}
                    span class="font-semibold truncate" { "Minecraft is running: " (name) }
                    span class="text-mute shrink-0" { "started " (ago(now, *started)) }
                }
                button class="tb" data-act="act_stop" data-target="none" data-confirm="Really stop?" {
                    span class="f" { "Stop the game" }
                }
            }
        }
        div class="flex-1 min-h-[320px] flex gap-4" {
            section class="relative flex-1 min-w-0 overflow-hidden border border-line bg-pit" {
                @if let Some(src) = &shot {
                    img class="absolute inset-0 size-full object-cover" src=(src) alt="";
                } @else if let Some(src) = world_icon(w) {
                    img class="absolute inset-0 size-full object-cover pix" src=(src) alt="";
                }
                div class={"absolute left-5 top-4 bg-ground/90 px-2 py-1 " (TAG)} { "WHERE YOU LEFT OFF" }
                div class="absolute inset-x-0 bottom-0 bg-ground border-t border-line px-6 pt-4 pb-5 flex flex-col gap-3.5" {
                    div class="min-w-0" {
                        h1 class="font-pixel font-bold text-[46px] leading-[1.05] truncate" { (w.name) }
                        div class="mt-1.5 text-soft text-sm truncate" {
                            @if let Some(day) = w.day { "Day " (day) " · " }
                            "last played " (ago(now, w.last_played_ms)) " · " (pack_line(inst, w))
                            " · found in " (source_app(inst.source))
                        }
                    }
                    div class="flex items-center gap-4" {
                        button class="tb p lg w-[260px]" data-act="act_play" data-args=(args) {
                            span class="f" { (PLAY) "Play" }
                        }
                        button class="tb md" data-act="view_rewind" data-args=(args) {
                            span class="f" {
                                "Rewind · " (hero_points) " save point" @if hero_points != 1 { "s" }
                            }
                        }
                        div class="text-soft" { (w.game_mode.label()) @if w.hardcore { " · Hardcore" } }
                    }
                }
            }
            aside class="w-[344px] shrink-0 flex flex-col gap-4" {
                (needs_you(d, now))
                (on_this_pc(d))
            }
        }
        @if !rest.is_empty() {
            div class="flex items-baseline justify-between" {
                h2 class="text-sm font-semibold" { "Your other worlds" }
                a class="font-medium" data-act="view_worlds" { "All " (worlds.len()) " worlds" }
            }
            div class="grid grid-cols-5 gap-4" {
                @for (inst, w) in rest.iter().take(5) {
                    div class="group relative h-[196px] min-w-0 overflow-hidden border border-line bg-pit" {
                        @if let Some(src) = world_icon(w) {
                            img class="absolute inset-x-0 top-0 w-full h-[142px] object-cover pix brightness-90 group-hover:brightness-110 transition-[filter] duration-100"
                                src=(src) alt="";
                        }
                        div class="absolute inset-x-0 bottom-0 h-[56px] bg-ground border-t border-line pl-3 pr-2.5 flex items-center gap-2.5" {
                            div class="flex-1 min-w-0" {
                                div class="font-pixel font-bold text-[17px] leading-tight truncate" { (w.name) }
                                div class="text-mute text-xs truncate" { (inst.name) " · " (ago(now, w.last_played_ms)) }
                            }
                            button class="tb w-11" data-act="act_play" data-args=(world_args(&w.id))
                                aria-label={"Play " (w.name)} title="Play" {
                                span class="f text-[17px]" { (PLAY) }
                            }
                        }
                    }
                }
            }
        }
        footer class="flex items-center justify-between text-mute text-xs" {
            div {
                "Found " (d.lib.instances.len()) " packs and " (d.lib.world_count()) " worlds on this PC in "
                (d.lib.scan_ms) " ms"
            }
            a data-act="act_rescan" data-target="#main" { "Look again" }
        }
    }
}

fn needs_you(d: &Data, now: i64) -> Markup {
    html! {
        section class="shrink-0 bg-panel border border-line px-4 py-3.5 flex flex-col gap-2.5 overflow-hidden" {
            @if d.crashes.is_empty() {
                h2 class=(H2) { span class="mark full" {} "Nothing needs you" }
                p class="text-mute" {
                    "None of your " (d.lib.instances.len()) " packs crashed the last time they ran."
                }
            } @else {
                h2 class=(H2) { span class="mark hollow" {} "Needs you · " (d.crashes.len()) }
                @for (i, c) in d.crashes.iter().take(2).enumerate() {
                    @if i > 0 { div class="h-px bg-line" {} }
                    div class="flex items-center gap-3" {
                        div class="flex-1 min-w-0" {
                            div class="font-semibold truncate" { (c.instance_name) }
                            div class="text-mute truncate" {
                                @if c.clash.is_some() { "Will not start: mods clash" } @else { "Crashed last time, " (ago(now, c.when_ms)) }
                            }
                        }
                        button class="tb w w-[84px]" data-act="view_crash"
                            data-args=(serde_json::json!({ "instanceId": c.instance_id }).to_string()) {
                            span class="f" { "Look" }
                        }
                    }
                }
                @if d.crashes.len() > 2 {
                    div class="text-mute" { "and " (d.crashes.len() - 2) " more" }
                }
            }
        }
    }
}

fn on_this_pc(d: &Data) -> Markup {
    let sources = [
        Source::Modrinth,
        Source::CurseForge,
        Source::ATLauncher,
        Source::Prism,
        Source::Vanilla,
    ];
    html! {
        section class="flex-1 min-h-0 bg-panel border border-line px-4 py-3.5 flex flex-col gap-2 overflow-hidden" {
            h2 class=(H2) { span class="mark full" {} "Brought in from this PC" }
            @for s in sources {
                @let packs = d.lib.instances.iter().filter(|i| i.source == s).count();
                @let worlds: usize = d.lib.instances.iter().filter(|i| i.source == s).map(|i| i.worlds.len()).sum();
                @if packs > 0 {
                    div class="flex justify-between gap-3" {
                        div class="font-medium" { (source_app(s)) }
                        div class="text-mute" {
                            (packs) " pack" @if packs != 1 { "s" } " · "
                            (worlds) " world" @if worlds != 1 { "s" }
                        }
                    }
                }
            }
            p class="mt-auto text-mute" { "Nothing was moved or copied. Your other launchers still work." }
        }
    }
}

fn world_row(inst: &Instance, w: &World, now: i64) -> Markup {
    let args = world_args(&w.id);
    html! {
        div class="flex items-center gap-3 py-2 border-t border-line" {
            @if let Some(src) = world_icon(w) {
                img class="size-11 shrink-0 pix bg-pit" src=(src) alt="" loading="lazy";
            } @else {
                div class="size-11 shrink-0 bg-pit" {}
            }
            div class="flex-1 min-w-0" {
                div class="text-[15px] font-semibold truncate" { (w.name) }
                div class="text-mute truncate" {
                    (pack_line(inst, w)) " · " (source_app(inst.source)) " · " (ago(now, w.last_played_ms))
                }
            }
            button class="tb" data-act="view_rewind" data-args=(args) { span class="f" { "Rewind" } }
            button class="tb w-[92px]" data-act="act_play" data-args=(args) { span class="f" { (PLAY) "Play" } }
        }
    }
}

pub fn worlds(d: &Data, now: i64) -> Markup {
    let all = d.lib.worlds_by_recency();
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-20 w-[780px] max-h-[calc(100vh-112px)] flex flex-col"} {
            div class="px-7 pt-6 pb-3 flex items-baseline justify-between" {
                h2 class="font-pixel font-bold text-[28px]" { "All " (all.len()) " worlds" }
                a data-act="close" class="text-mute" { "Close" }
            }
            div class="px-7 pb-5 overflow-y-auto" {
                @for (inst, w) in &all { (world_row(inst, w, now)) }
            }
        }
    }
}

pub fn search_local(d: &Data, query: &str, now: i64) -> Markup {
    let q = query.trim().to_lowercase();
    let all = d.lib.worlds_by_recency();
    let mine: Vec<_> = all
        .iter()
        .filter(|(inst, w)| w.name.to_lowercase().contains(&q) || inst.name.to_lowercase().contains(&q))
        .take(4)
        .collect();
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-[62px] w-[780px] max-h-[calc(100vh-86px)] overflow-y-auto px-4 py-3.5 flex flex-col gap-1"} {
            @if !mine.is_empty() {
                div class={"text-mute pb-1.5 " (TAG)} { "YOURS" }
                @for (inst, w) in mine { (world_row(inst, w, now)) }
                div class="h-3" {}
            }
            div id="remote" {
                div class={"text-mute " (TAG)} { "ON MODRINTH" }
                div class="py-3 text-mute border-t border-line mt-1.5" { "Searching…" }
            }
        }
    }
}

pub fn search_remote(hits: &[Hit], ms: u128) -> Markup {
    html! {
        div class="flex justify-between text-mute pb-1.5" {
            div class=(TAG) { "ON MODRINTH" }
            div class="text-xs" { (hits.len()) " results in " (ms) " ms" }
        }
        @if hits.is_empty() {
            div class="py-3 text-mute border-t border-line" { "Nothing on Modrinth matches that." }
        }
        @for h in hits {
            div class="flex items-center gap-3 py-2 border-t border-line" {
                @if let Some(src) = &h.icon_url {
                    img class="size-11 shrink-0 bg-pit" src=(src) alt="" loading="lazy";
                } @else {
                    div class="size-11 shrink-0 bg-pit" {}
                }
                div class="flex-1 min-w-0" {
                    div class="text-[15px] font-semibold truncate" {
                        (h.title)
                        span class="ml-2 align-middle text-[11px] font-semibold text-soft border border-dim px-1.5 py-px" {
                            @match h.kind { Kind::Modpack => "PACK", Kind::Mod => "MOD" }
                        }
                    }
                    div class="text-mute truncate" { (h.description) }
                }
                div class="w-[150px] shrink-0 text-right text-mute text-xs leading-snug" {
                    div { (big(h.downloads)) " downloads" }
                    div class="truncate" {
                        @if let Some(v) = h.mc_versions.first() { (v) }
                        @if !h.loaders.is_empty() { " · " (h.loaders.join(", ")) }
                    }
                }
                button class="tb w-[92px]" data-act="act_open" data-target="none"
                    data-args=(serde_json::json!({ "what": "url", "id": h.page_url }).to_string()) {
                    span class="f" { "See page" }
                }
            }
        }
        p class="pt-3 text-mute text-xs border-t border-line" {
            "Installing from here is not built yet. CurseForge, FTB, ATLauncher and Technic are not connected yet."
        }
    }
}

pub fn rewind(w: &World, points: &[SavePoint], in_use: bool, note: Option<&str>, now: i64) -> Markup {
    let args = world_args(&w.id);
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-24 w-[700px] max-h-[calc(100vh-128px)] overflow-y-auto px-7 py-6 flex flex-col gap-3"} {
            div class="flex items-baseline justify-between gap-4" {
                h2 class="font-pixel font-bold text-[28px] truncate" { "Rewind " (w.name) }
                a data-act="close" class="text-mute" { "Close" }
            }
            p class="text-soft text-sm" {
                "A save point is a full copy of this world as it is right now. Going back always saves today's world first, so nothing is lost."
            }
            @if in_use {
                p class="well px-3.5 py-3 text-soft" {
                    "This world is open in Minecraft right now. You can make a save point, but close the game before going back."
                }
            }
            @if let Some(n) = note {
                p class="px-3.5 py-3 text-ground bg-bone font-medium flex items-center gap-2" { (CHECK) (n) }
            }
            div {
                button class="tb w md" data-act="act_snapshot" data-args=(args) data-busy="Saving…" {
                    span class="f" { "Make a save point now" }
                }
            }
            div {
                div class="min-h-11 flex items-center gap-3.5 py-2 border-t border-line" {
                    span class="mark full" {}
                    div class="w-[150px] shrink-0 font-semibold" { "Now" }
                    div class="flex-1 text-soft" { "The world as it is" }
                    div class="w-[132px] shrink-0 text-center text-mute font-semibold" { "You are here" }
                }
                @for p in points {
                    div class="min-h-11 flex items-center gap-3.5 py-2 border-t border-line" {
                        span class={"mark " (if p.reason == "Before going back" { "hollow" } else { "grey" })} {}
                        div class="w-[150px] shrink-0 font-semibold" { (ago(now, p.created_ms)) }
                        div class="flex-1 min-w-0 text-soft truncate" { (p.reason) " · " (size(p.bytes)) }
                        button class="tb w-[132px]" data-act="act_restore" data-confirm="Really go back?"
                            data-busy="Going back…"
                            data-args=(serde_json::json!({ "worldId": w.id, "id": p.id }).to_string()) {
                            span class="f" { "Go back here" }
                        }
                    }
                }
                @if points.is_empty() {
                    div class="py-3 border-t border-line text-mute" { "No save points yet." }
                }
            }
        }
    }
}

pub fn notice(tag: &str, title: &str, body: &str) -> Markup {
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-32 w-[560px] px-7 py-6 flex flex-col gap-3.5"} {
            div class={"flex items-center gap-2 " (TAG)} { span class="mark hollow" {} (tag) }
            h2 class="font-pixel font-bold text-[28px] leading-tight" { (title) }
            p class="text-soft text-sm leading-relaxed" { (body) }
            div { button class="tb md" data-act="close" { span class="f" { "OK" } } }
        }
    }
}

pub fn play_progress(world: &str) -> Markup {
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-32 w-[560px] px-7 py-6 flex flex-col gap-3.5"} {
            div class={"flex items-center gap-2 " (TAG)} { span class="mark full" {} "STARTING" }
            h2 class="font-pixel font-bold text-[28px] leading-tight truncate" { (world) }
            div class="well h-3.5 p-[3px]" {
                div id="play-bar" class="h-full bg-bone" style="width:0%" {}
            }
            div id="play-status" class="text-soft text-sm" { "Getting ready…" }
            p class="text-mute" { "Game files other launchers already put on this PC are reused, not downloaded again." }
        }
    }
}

pub fn account_chip(player: Option<&str>) -> Markup {
    html! {
        button class="tb" data-act="view_account" {
            span class="f" {
                @if let Some(name) = player { (name) } @else { "Sign in" }
            }
        }
    }
}

pub fn account(has_app_id: bool, player: Option<&str>, note: Option<&str>) -> Markup {
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-24 w-[600px] max-h-[calc(100vh-128px)] overflow-y-auto px-7 py-6 flex flex-col gap-3.5"} {
            div class="flex items-baseline justify-between gap-4" {
                h2 class="font-pixel font-bold text-[28px]" { "Your Minecraft account" }
                a data-act="close" class="text-mute" { "Close" }
            }
            @if let Some(n) = note {
                p class="well px-3.5 py-3 text-soft" { (n) }
            }
            @if let Some(name) = player {
                p class="text-soft text-sm" { "Signed in as " span class="text-bone font-semibold" { (name) } "." }
                div { button class="tb md" data-act="act_signout" data-confirm="Really sign out?" { span class="f" { "Sign out" } } }
            } @else if has_app_id {
                p class="text-soft text-sm leading-relaxed" {
                    "Signing in happens on Microsoft's own page in your browser. Limen never sees your password. It only gets a pass that lets it start the game as you."
                }
                div {
                    button class="tb w md" data-act="act_signin_begin" data-busy="Asking Microsoft…" {
                        span class="f" { "Sign in with Microsoft" }
                    }
                }
            } @else {
                p class="text-soft text-sm leading-relaxed" {
                    "Before anyone can sign in, this launcher needs its own app ID from Microsoft. It is free, you do it once, and only the launcher's owner can do it."
                }
                ol class="text-soft text-sm leading-relaxed list-decimal pl-5 flex flex-col gap-1.5" {
                    li {
                        "Open the " a data-act="act_open" data-target="none"
                            data-args=(serde_json::json!({ "what": "url", "id": "https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade" }).to_string()) { "Microsoft app page" }
                        " and choose New registration."
                    }
                    li { "Name it anything. Under account types pick personal Microsoft accounts only. Leave the redirect address empty." }
                    li { "In Authentication, switch on Allow public client flows and save." }
                    li { "Copy the Application (client) ID from the Overview page and paste it below." }
                    li {
                        "Ask Microsoft to let this app ID use Minecraft: fill in "
                        a data-act="act_open" data-target="none"
                            data-args=(serde_json::json!({ "what": "url", "id": "https://aka.ms/mce-reviewappid" }).to_string()) { "this form" }
                        ". Until they approve it, sign-in stops at the last step."
                    }
                }
                label for="app-id" class="font-semibold" { "Application (client) ID" }
                div class="flex gap-3" {
                    input id="app-id" type="text" autocomplete="off" spellcheck="false"
                        placeholder="00000000-0000-0000-0000-000000000000"
                        class="well flex-1 h-9 px-3 text-bone placeholder:text-dim outline-none focus-visible:outline-2 select-text";
                    button class="tb w" data-act="act_save_client_id" data-input="#app-id" { span class="f" { "Save" } }
                }
            }
        }
    }
}

pub fn signin_code(code: &str, url: &str, minutes: u64) -> Markup {
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-24 w-[600px] px-7 py-6 flex flex-col gap-3.5"} data-auto="act_signin_finish" {
            div class={"flex items-center gap-2 " (TAG)} { span class="mark full" {} "WAITING FOR YOU" }
            h2 class="font-pixel font-bold text-[28px] leading-tight" { "Type this code on Microsoft's page" }
            div class="well px-4 py-3 font-pixel font-bold text-[40px] tracking-[0.12em] text-center select-text" { (code) }
            div class="flex items-center gap-3" {
                button class="tb w md" data-act="act_open" data-target="none"
                    data-args=(serde_json::json!({ "what": "url", "id": url }).to_string()) {
                    span class="f" { "Open Microsoft's page" }
                }
                button class="tb md" data-copy=(code) { span class="f" { "Copy the code" } }
            }
            p class="text-mute" {
                "The code works for " (minutes) " minutes. This window finishes by itself once you are done in the browser."
            }
        }
    }
}

pub fn signin_failed(message: &str, waiting_for_microsoft: bool) -> Markup {
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-32 w-[560px] px-7 py-6 flex flex-col gap-3.5"} {
            div class={"flex items-center gap-2 " (TAG)} { span class="mark hollow" {} "SIGN-IN DID NOT FINISH" }
            p class="text-soft text-sm leading-relaxed select-text" { (message) }
            @if waiting_for_microsoft {
                p class="text-soft text-sm leading-relaxed" {
                    "Your part worked. Microsoft has not yet approved this launcher's app ID for Minecraft. If you have not asked yet, "
                    a data-act="act_open" data-target="none"
                        data-args=(serde_json::json!({ "what": "url", "id": "https://aka.ms/mce-reviewappid" }).to_string()) { "fill in this form" }
                    ". Then try again when they answer."
                }
            }
            div class="flex gap-3" {
                button class="tb w md" data-act="act_signin_begin" data-busy="Asking Microsoft…" { span class="f" { "Try again" } }
                button class="tb md" data-act="close" { span class="f" { "Close" } }
            }
        }
    }
}

fn clash_lists(clash: &Clash) -> Markup {
    html! {
        @if !clash.reasons.is_empty() {
            div {
                div class="font-semibold text-[15px] mb-1.5" { "What does not fit" }
                ul class="well px-3.5 py-3 text-soft text-sm leading-relaxed flex flex-col gap-2 select-text" {
                    @for r in &clash.reasons { li { (r) } }
                }
            }
        }
        @if !clash.fixes.is_empty() {
            div {
                div class="font-semibold text-[15px] mb-1.5" { "What the mod loader suggests" }
                ul class="well px-3.5 py-3 text-soft text-sm leading-relaxed flex flex-col gap-2 select-text" {
                    @for f in &clash.fixes { li { (f) } }
                }
            }
        }
    }
}

pub fn crash_sheet(c: &Crash, now: i64) -> Markup {
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " right-0 top-14 bottom-0 w-[460px] border-y-0 border-r-0 p-7 flex flex-col gap-4 overflow-y-auto"} {
            div class={"flex items-center gap-2 " (TAG)} {
                span class="mark hollow" {}
                @if c.clash.is_some() { "WILL NOT START" } @else { "CRASHED LAST TIME" }
            }
            h2 class="font-pixel font-bold text-3xl leading-tight" { (c.instance_name) }
            @if let Some(clash) = &c.clash {
                p class="text-soft text-sm leading-relaxed" { (c.description) " Last tried " (ago(now, c.when_ms)) "." }
                (clash_lists(clash))
                div {
                    button class="tb w md" data-act="view_fix_start"
                        data-args=(serde_json::json!({ "instanceId": c.instance_id }).to_string())
                        data-busy="Checking…" {
                        span class="f" { "Fix it" }
                    }
                }
            } @else {
                div {
                    div class="font-semibold text-[15px] mb-1.5" { "What the game said" }
                    div class="well px-3.5 py-3 text-soft text-sm leading-relaxed select-text" { (c.description) }
                    div class="mt-1.5 text-mute" { "It stopped " (ago(now, c.when_ms)) "." }
                }
                p class="text-soft text-sm leading-relaxed" {
                    "Explaining the cause in plain words and fixing it with one click is not built yet. For now you can read the full report."
                }
            }
            div class="mt-auto flex flex-col gap-3 pt-2" {
                button class="tb w lg w-full" data-act="act_open" data-target="none"
                    data-args=(serde_json::json!({ "what": "crash", "id": c.instance_id }).to_string()) {
                    span class="f" { "Open the report" }
                }
                a data-act="close" class="text-mute self-end" { "Not now" }
            }
        }
    }
}

pub fn start_failed(instance_id: &str, world: &str, clash: Option<&Clash>, seconds: u64) -> Markup {
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-20 w-[640px] max-h-[calc(100vh-112px)] overflow-y-auto px-7 py-6 flex flex-col gap-4"} {
            div class={"flex items-center gap-2 " (TAG)} { span class="mark hollow" {} "THE GAME DID NOT START" }
            h2 class="font-pixel font-bold text-[28px] leading-tight truncate" { (world) }
            @if let Some(clash) = clash {
                p class="text-soft text-sm leading-relaxed" {
                    "Some mods in this pack do not fit together, so the game refused to start. Your world was not touched."
                }
                (clash_lists(clash))
                div {
                    button class="tb w md" data-act="view_fix_start"
                        data-args=(serde_json::json!({ "instanceId": instance_id }).to_string())
                        data-busy="Checking…" {
                        span class="f" { "Fix it" }
                    }
                }
            } @else {
                p class="text-soft text-sm leading-relaxed" {
                    "Minecraft closed by itself after " (seconds) " seconds. Your world was not changed by the launcher. The reason could not be read automatically yet."
                }
            }
            div { button class="tb md" data-act="close" { span class="f" { "OK" } } }
        }
    }
}

fn clean_version(v: &str) -> &str {
    v.split('+').next().unwrap_or(v)
}

fn action_line(a: &Action) -> Markup {
    html! {
        li {
            @match a {
                Action::Update { display, from_version, to_version, beta, .. } => {
                    "Update " (display) " from " (clean_version(from_version)) " to " (clean_version(to_version))
                    @if *beta { " (a test version — no finished release fits yet)" }
                    "."
                }
                Action::Remove { display, .. } => {
                    "Remove " (display) ": no version that fits yet exists."
                }
                Action::Unresolvable { display, reason, .. } => {
                    (display) " can't be fixed automatically yet: " (reason)
                }
            }
        }
    }
}

fn change_line(c: &AppliedChange) -> Markup {
    html! {
        li {
            @match &c.kind {
                ChangeKind::Updated { from, to } => {
                    "Updated " (c.display) " from " (clean_version(from)) " to " (clean_version(to)) "."
                }
                ChangeKind::Removed { .. } => {
                    "Removed " (c.display) "."
                }
            }
        }
    }
}

pub fn fix_progress(name: &str) -> Markup {
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-32 w-[560px] px-7 py-6 flex flex-col gap-3.5"} {
            div class={"flex items-center gap-2 " (TAG)} { span class="mark full" {} "LOOKING FOR A FIX" }
            h2 class="font-pixel font-bold text-[28px] leading-tight truncate" { (name) }
            div id="fix-status" class="text-soft text-sm" { "Looking at what's wrong…" }
            p class="text-mute" { "Nothing on this pack changes until you see the plan and press Apply." }
        }
    }
}

pub fn fix_plan(instance_id: &str, name: &str, actions: &[Action], test_drive: &TestDrive, can_apply: bool) -> Markup {
    let args = serde_json::json!({ "instanceId": instance_id }).to_string();
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-20 w-[640px] max-h-[calc(100vh-112px)] overflow-y-auto px-7 py-6 flex flex-col gap-4"} {
            div class={"flex items-center gap-2 " (TAG)} { span class="mark full" {} "FIX IT" }
            h2 class="font-pixel font-bold text-[28px] leading-tight truncate" { (name) }
            @if actions.is_empty() {
                p class="text-soft text-sm leading-relaxed" { "Limen could not find anything here it knows how to fix." }
            } @else {
                div {
                    div class="font-semibold text-[15px] mb-1.5" { "The plan" }
                    ul class="well px-3.5 py-3 text-soft text-sm leading-relaxed flex flex-col gap-2 select-text" {
                        @for a in actions { (action_line(a)) }
                    }
                }
            }
            @match test_drive {
                TestDrive::Started { seconds } => {
                    p class="px-3.5 py-3 text-ground bg-bone font-medium flex items-center gap-2" {
                        (CHECK)
                        "Tried it on a copy of the pack: it starts (ready in " (format!("{seconds:.0}")) " s)."
                    }
                }
                TestDrive::StillFails { note, clash } => {
                    p class="well px-3.5 py-3 text-soft text-sm leading-relaxed" {
                        "Tried it on a copy of the pack: it still won't start — " (note) "."
                    }
                    @if let Some(c) = clash && !c.reasons.is_empty() {
                        div {
                            div class="font-semibold text-[15px] mb-1.5" { "What is still wrong" }
                            ul class="well px-3.5 py-3 text-soft text-sm leading-relaxed flex flex-col gap-2 select-text" {
                                @for r in &c.reasons { li { (r) } }
                            }
                        }
                    }
                }
                TestDrive::NotTried => {}
            }
            div class="mt-auto flex items-center gap-3 pt-2" {
                @if can_apply {
                    button class="tb p lg w-[260px]" data-act="act_fix_apply" data-args=(args) data-busy="Fixing…" {
                        span class="f" { "Apply this fix" }
                    }
                }
                a data-act="close" class="text-mute" { @if can_apply { "Not now" } @else { "Close" } }
            }
        }
    }
}

pub fn fix_result(instance_id: &str, name: &str, applied: &[AppliedChange], save_point_id: &str) -> Markup {
    let undo_args = serde_json::json!({ "instanceId": instance_id, "savePointId": save_point_id }).to_string();
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-32 w-[560px] px-7 py-6 flex flex-col gap-3.5"} {
            div class={"flex items-center gap-2 " (TAG)} { span class="mark full" {} "FIXED" }
            h2 class="font-pixel font-bold text-[28px] leading-tight truncate" { (name) }
            @if applied.is_empty() {
                p class="text-soft text-sm leading-relaxed" { "Nothing needed changing." }
            } @else {
                ul class="well px-3.5 py-3 text-soft text-sm leading-relaxed flex flex-col gap-2 select-text" {
                    @for c in applied { (change_line(c)) }
                }
            }
            p class="text-mute" { "The next time you press Play, it should start." }
            div class="flex items-center gap-3" {
                button class="tb w md" data-act="act_fix_undo" data-args=(undo_args) data-busy="Undoing…" data-confirm="Really undo?" {
                    span class="f" { "Undo" }
                }
                button class="tb md" data-act="close" { span class="f" { "OK" } }
            }
        }
    }
}

pub fn error(message: &str) -> Markup {
    html! {
        button class=(SCRIM) data-act="close" aria-label="Close" {}
        div class={(PANEL) " left-1/2 -translate-x-1/2 top-32 w-[520px] px-7 py-6 flex flex-col gap-3.5"} {
            div class={"flex items-center gap-2 " (TAG)} { span class="mark hollow" {} "THAT DID NOT WORK" }
            p class="text-soft text-sm leading-relaxed select-text" { (message) }
            div { button class="tb md" data-act="close" { span class="f" { "OK" } } }
        }
    }
}
