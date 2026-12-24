//! The Rune view: dashboard, history table, mini strip and setup form, ported from the old
//! TypeScript frontend (`views/dashboard.ts`, `history.ts`, `mini.ts`, `setup.ts`).
//!
//! Everything is plain `El` trees: the ring is two stacked circles, the sparkline and
//! histograms are bars, the TTL bar is a filled track. Colors come from the active skin's
//! palette (hex map), exactly like the CSS variables they replace.

use rune::shape::Shape;
use rune::tok;
use rune::{
    col, el, row, text, text_input, Color, El, PopupAnchor, PopupItem, PopupMenu, ScrollSpec, TextStyle,
    Cx, Tx,
};

use crate::app::{Page, State, ViewTab};
use crate::config::Theme;
use crate::format::{format_ago, format_bytes, format_count, format_duration, format_ms};
use crate::monitor::{Connection, ModelCard};
use crate::skins::Skin;
use crate::state::ModelState;

/// The twelve palette colors, from the skin's hex map (the old CSS variables).
pub struct Pal {
    pub bg: Color,
    pub panel: Color,
    pub text: Color,
    pub muted: Color,
    pub border: Color,
    pub track: Color,
    pub grey: Color,
    pub green: Color,
    pub amber: Color,
    pub amber_text: Color,
    pub blue: Color,
    pub red: Color,
}

fn hex(s: &str) -> Color {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return Color::srgb_u8(128, 128, 128);
    }
    let Ok(v) = u32::from_str_radix(s, 16) else {
        return Color::srgb_u8(128, 128, 128);
    };
    Color::srgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn pal(skin: Option<&Skin>, dark: bool) -> Pal {
    let table = skin.map(|k| if dark { &k.dark } else { &k.light });
    let get = |key: &str, fallback: Color| {
        table
            .and_then(|m| m.get(key))
            .map(|s| hex(s))
            .unwrap_or(fallback)
    };
    let t = tok::theme(dark);
    Pal {
        bg: get("bg", t.bg),
        panel: get("panel", t.card),
        text: get("text", t.text),
        muted: get("muted", t.text_secondary),
        border: get("border", t.separator),
        track: get("track", t.control_track),
        grey: get("grey", t.text_secondary),
        green: get("green", tok::accent(4, dark)),
        amber: get("amber", tok::accent(3, dark)),
        amber_text: get("amberText", tok::accent(3, dark)),
        blue: get("blue", tok::accent(0, dark)),
        red: get("red", tok::accent(2, dark)),
    }
}

fn is_dark(s: &State, cx: &Cx<State>) -> bool {
    match s.settings.as_ref().map(|st| st.theme) {
        Some(Theme::Light) => false,
        Some(Theme::Dark) => true,
        _ => cx.system_dark(),
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = is_dark(s, cx);
    let p = pal(s.skin(), dark);
    let root = col().w_full().h_full().fill(p.bg);
    match s.page {
        Page::Mini => root.child(mini(s, &p, dark)),
        Page::Setup => root.child(setup(s, &p, dark, cx)),
        Page::Dashboard => root.child(dashboard(s, &p, dark)),
    }
}

// ---------------------------------------------------------------- dashboard

fn dashboard(s: &State, p: &Pal, dark: bool) -> El {
    let mut root = col().w_full().h_full().gap(10.0).padding(12.0).scroll(ScrollSpec::default());
    root = root.child(header(s, p, dark));
    root = root.child(tabs(s, p));
    let body = match s.view {
        ViewTab::Models => models_tab(s, p, dark),
        ViewTab::History => history_tab(s, p),
    };
    root = root.child(body);
    root = root.child(
        el()
            .w_full()
            .py(6.0)
            .center()
            .child(
                text(format!("Llama Swatch v{}", env!("CARGO_PKG_VERSION")))
                    .font(TextStyle::new(10.0, 400.0))
                    .color(p.muted),
            ),
    );
    // Banner and toast overlay the bottom of the window instead of sitting in the flow, so
    // showing or hiding them never pushes content down (`.notices` in styles.css).
    let mut notices = col().w_full().gap(8.0).px(20.0).sticky_bottom(12.0);
    for banner in banners(s, p) {
        notices = notices.child(banner);
    }
    if let Some(toast) = &s.toast {
        notices = notices.child(
            el()
                .w_full()
                .px(12.0)
                .py(8.0)
                .radius(10.0)
                .fill(p.panel.mix(p.red, 0.10))
                .border(1.0, p.red.alpha(0.4))
                .child(text(toast.clone()).font(TextStyle::new(12.0, 400.0)).color(p.red)),
        );
    }
    root = root.child(notices);
    root
}

fn header(s: &State, p: &Pal, dark: bool) -> El {
    let (dot, label) = match s.snapshot.as_ref().map(|snap| &snap.connection) {
        Some(Connection::Connected { .. }) => (p.green, "Connected"),
        Some(Connection::Connecting) => (p.blue, "Connecting…"),
        Some(Connection::Unauthorized) => (p.amber, "Unauthorized"),
        Some(Connection::Unreachable { .. }) => (p.red, "Unreachable"),
        Some(Connection::Error { .. }) => (p.red, "Error"),
        None => (p.grey, "Connecting…"),
    };
    let badge: Option<(&str, Color)> = match s.snapshot.as_ref().map(|snap| snap.event_stream) {
        Some(crate::events::EventStream::Live) => Some(("live", p.green)),
        Some(crate::events::EventStream::Connected) => Some(("waiting for events", p.muted)),
        Some(crate::events::EventStream::Unreadable) => Some(("events unreadable", p.amber_text)),
        _ => Some(("polling", p.muted)),
    };
    let mut meta = Vec::new();
    if let Some(v) = s.snapshot.as_ref().and_then(|snap| snap.version.as_ref()) {
        meta.push(format!("llama-swap {v}"));
    }
    if let Some(Connection::Connected { latency_ms }) = s.snapshot.as_ref().map(|snap| &snap.connection) {
        meta.push(format!("{latency_ms} ms"));
    }
    let host = s.settings.as_ref().map(|st| st.base_url.clone()).unwrap_or_default();
    let mut line1 = row().gap(8.0).items_center().child(text(label).font(TextStyle::new(13.0, 700.0)).color(p.text));
    if let Some((btext, bcolor)) = badge {
        line1 = line1
            .child(
                text(btext)
                    .font(TextStyle::new(10.0, 600.0))
                    .color(bcolor)
                    .px(6.0)
                    .py(1.0)
                    .radius(6.0)
                    .fill(p.track),
            );
    }
    let mut line2 = row().gap(8.0).items_center();
    if !host.is_empty() {
        line2 = line2.child(text(host).font(TextStyle::new(11.0, 400.0)).color(p.muted).truncate());
    }
    if !meta.is_empty() {
        line2 = line2.child(text(meta.join(" · ")).font(TextStyle::new(11.0, 400.0)).color(p.muted));
    }
    let mut row_el = row().w_full().items_center().gap(8.0);
    row_el = row_el
        .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
        .child(col().gap(2.0).child(line1).child(line2))
        .child(el().grow(1.0))
        .child(
            el()
                .role("button")
                .label(if s.pinned { "Stop keeping on top" } else { "Keep on top" })
                .px(8.0)
                .py(4.0)
                .radius(6.0)
                .fill(if s.pinned { p.panel } else { p.track })
                .child(text(if s.pinned { "📌" } else { "📌" }).font(TextStyle::new(12.0, 400.0)).color(if s.pinned { p.blue } else { p.muted }))
                .on_press(|s: &mut State| s.pinned = !s.pinned),
        )
        .child(
            el()
                .role("button")
                .label("Settings")
                .px(8.0)
                .py(4.0)
                .radius(6.0)
                .fill(p.track)
                .child(text("⚙").font(TextStyle::new(13.0, 400.0)).color(p.muted))
                .on_press(|s: &mut State| {
                    s.page = Page::Setup;
                }),
        );
    let _ = dark;
    row_el
}

/// The bottom-overlay notices, ported from `dashboard.ts`: the connection banner, the
/// one-time update-check notice, the update-available notice. Colors follow `.banner`,
/// `.banner-info` and the unauthorized variant in styles.css.
fn banners(s: &State, p: &Pal) -> Vec<El> {
    let mut out = Vec::new();
    if let Some(conn) = s.snapshot.as_ref().map(|snap| &snap.connection) {
        match conn {
            Connection::Unauthorized => out.push(banner_styled(
                p,
                "llama-swap rejected the API key.",
                p.panel.mix(p.red, 0.12),
                p.red.alpha(0.4),
                None,
            )),
            Connection::Unreachable { message } | Connection::Error { message } => {
                let seen = s
                    .snapshot
                    .as_ref()
                    .and_then(|snap| snap.last_ok_ms)
                    .map(|ms| format!(" · last seen {}", format_ago(ms, now_ms())))
                    .unwrap_or_default();
                out.push(banner_styled(
                    p,
                    &format!("{message}{seen}"),
                    p.panel.mix(p.amber, 0.14),
                    p.amber.alpha(0.4),
                    None,
                ));
            }
            _ => {}
        }
    }
    if let Some(note) = &s.snapshot.as_ref().and_then(|snap| snap.version_note.as_ref()) {
        out.push(banner_styled(p, note, p.panel.mix(p.amber, 0.14), p.amber.alpha(0.4), None));
    }
    if let Some(note) = &s.skin_note {
        out.push(banner_styled(p, note, p.panel.mix(p.amber, 0.14), p.amber.alpha(0.4), None));
    }
    if let Some(update) = &s.update {
        if s.update_dismissed.as_deref() != Some(update.tag.as_str()) {
            let tag = update.tag.clone();
            let url = crate::update::release_url(&update.tag);
            let actions = row().gap(8.0).items_center().child(
                el()
                    .role("button")
                    .label("Open release page")
                    .px(8.0)
                    .py(2.0)
                    .radius(6.0)
                    .fill(p.panel)
                    .border(1.0, p.border)
                    .child(text("Open release page").font(TextStyle::new(12.0, 600.0)).color(p.blue))
                    .href(url.clone().unwrap_or_default()),
            );
            out.push(banner_styled(
                p,
                &format!("llama-swatch {} is available", update.tag),
                p.panel.mix(p.blue, 0.12),
                p.blue.alpha(0.4),
                Some(
                    actions
                        .child(
                            el()
                                .role("button")
                                .label("Dismiss")
                                .px(8.0)
                                .py(2.0)
                                .radius(6.0)
                                .fill(p.panel)
                                .border(1.0, p.border)
                                .child(text("Dismiss").font(TextStyle::new(12.0, 600.0)).color(p.muted))
                                .on_press(move |s: &mut State| {
                                    s.update_dismissed = Some(tag.clone());
                                }),
                        ),
                ),
            ));
        }
    }
    if s.check_notice {
        out.push(banner_styled(
            p,
            "Llama Swatch now checks GitHub for a new release at startup. GitHub sees only your IP address and the app version.",
            p.panel.mix(p.blue, 0.12),
            p.blue.alpha(0.4),
            Some(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(
                        el()
                            .role("button")
                            .label("Keep on")
                            .px(8.0)
                            .py(2.0)
                            .radius(6.0)
                            .fill(p.panel)
                            .border(1.0, p.border)
                            .child(text("Keep on").font(TextStyle::new(12.0, 600.0)).color(p.blue))
                            .on_press(|s: &mut State| {
                                s.check_notice = false;
                                s.check_answer = Some(true);
                            }),
                    )
                    .child(
                        el()
                            .role("button")
                            .label("Turn off")
                            .px(8.0)
                            .py(2.0)
                            .radius(6.0)
                            .fill(p.panel)
                            .border(1.0, p.border)
                            .child(text("Turn off").font(TextStyle::new(12.0, 600.0)).color(p.muted))
                            .on_press(|s: &mut State| {
                                s.check_notice = false;
                                s.check_answer = Some(false);
                            }),
                    )
            ),
        ));    }
    out
}

fn banner_styled(p: &Pal, text_str: &str, bg: Color, border: Color, actions: Option<El>) -> El {
    let mut b = el()
        .w_full()
        .items_center()
        .gap(12.0)
        .px(14.0)
        .py(10.0)
        .radius(10.0)
        .fill(bg)
        .border(1.0, border)
        .child(text(text_str.to_string()).font(TextStyle::new(12.0, 400.0)).color(p.text));
    if let Some(a) = actions {
        b = b.child(el().grow(1.0)).child(a);
    }
    b
}

fn tabs(s: &State, p: &Pal) -> El {
    let tab = |label: &'static str, on: bool, p: &Pal| {
        el()
            .role("tab")
            .label(label)
            .checked(on)
            .px(12.0)
            .py(4.0)
            .radius(6.0)
            .fill(if on { p.panel } else { Color::srgba_u8(0, 0, 0, 0) })
            .child(text(label).font(TextStyle::new(12.0, 600.0)).color(if on { p.text } else { p.muted }))
            .on_press(move |s: &mut State| s.view = if label == "Models" { ViewTab::Models } else { ViewTab::History })
    };
    row().gap(6.0)
        .child(tab("Models", s.view == ViewTab::Models, p))
        .child(tab("History", s.view == ViewTab::History, p))
}

fn models_tab(s: &State, p: &Pal, dark: bool) -> El {
    let mut body = col().w_full().gap(if s.compact { 6.0 } else { 12.0 });
    match &s.snapshot {
        None => body = body.child(
            text(if s.configured { "loading…" } else { "not configured" })
                .font(TextStyle::new(13.0, 400.0))
                .color(p.muted),
        ),
        Some(snap) => {
            let loaded = snap.models.iter().filter(|c| c.state != ModelState::NotLoaded).count();
            let mut toolbar = row().gap(10.0).items_center().py(2.0);
            if loaded == 0 {
                if let Some(best) = snap
                    .models
                    .iter()
                    .filter(|c| c.last_request_at_ms.is_some())
                    .max_by_key(|c| c.last_request_at_ms.unwrap_or(0))
                {
                    let id = best.id.clone();
                    toolbar = toolbar.child(
                        el()
                            .role("button")
                            .label(format!("Reload {}", best.name))
                            .px(8.0)
                            .py(3.0)
                            .radius(6.0)
                            .fill(p.track)
                            .child(text(format!("Reload {}", best.name)).font(TextStyle::new(11.0, 500.0)).color(p.text))
                            .on_press(move |s: &mut State| crate::app::load_model(s, id.clone())),
                    );
                }
            }
            body = body.child(
                toolbar
                    .child(
                        text(format!("{loaded} of {} loaded", snap.models.len()))
                            .font(TextStyle::new(11.0, 400.0))
                            .color(p.muted),
                    )
                    .child(check("Compact", s.compact, p, |s: &mut State| s.compact = !s.compact))
                    .child(check("Loaded only", s.loaded_only, p, |s: &mut State| s.loaded_only = !s.loaded_only)),
            );
            if snap.models.is_empty() {
                body = body.child(
                    text("No models reported yet.").font(TextStyle::new(13.0, 400.0)).color(p.muted),
                );
            }
            let mut shown = 0;
            for card in &snap.models {
                if s.loaded_only && card.state == ModelState::NotLoaded {
                    continue;
                }
                body = body.child(model_card(s, card, p, dark));
                shown += 1;
            }
            if shown == 0 && !snap.models.is_empty() {
                body = body.child(
                    text("No models loaded.").font(TextStyle::new(13.0, 400.0)).color(p.muted),
                );
            }
            body = body.child(stats_section(snap, p));
        }
    }
    col().w_full().h_full().scroll(ScrollSpec::default()).child(col().w_full().gap(10.0).child(body))
}

fn model_card(s: &State, card: &ModelCard, p: &Pal, dark: bool) -> El {
    let (pill, pill_color) = state_pill(card, p);
    // Ring and pill colors follow the card's `data-state` CSS variables: amber loading,
    // green idle, blue busy, red stalled, grey for everything else.
    let ring_color = match card.state {
        ModelState::Loading { .. } => p.amber,
        ModelState::Idle { .. } => p.green,
        ModelState::Busy { .. } => p.blue,
        ModelState::Stalled { .. } => p.red,
        _ => p.grey,
    };
    let (frac, ring_label) = match &card.state {
        ModelState::Loading { elapsed_s, .. } => (
            Some(((*elapsed_s as f32) / 120.0).clamp(0.0, 1.0)),
            format!("{elapsed_s}s"),
        ),
        ModelState::Busy { requests, .. } => (Some(0.3), requests.to_string()),
        ModelState::Stalled { .. } => (Some(1.0), "!".to_string()),
        ModelState::Idle { .. } | ModelState::Loaded | ModelState::NotLoaded | ModelState::Unloading => {
            (Some(1.0), String::new())
        }
    };
    let detail = match &card.state {
        ModelState::Busy {
            streaming,
            waiting_first_token,
            awaiting_reply,
            last_output_s,
            first_token_long,
            awaiting_long,
            ..
        } => {
            let mut parts: Vec<String> = Vec::new();
            if *streaming > 0 {
                parts.push(format!("{streaming} streaming"));
            }
            if *waiting_first_token > 0 {
                parts.push(format!("{waiting_first_token} started"));
            }
            if *awaiting_reply > 0 {
                parts.push(format!("{awaiting_reply} pending"));
            }
            let mut rest: Vec<String> = Vec::new();
            match last_output_s {
                Some(s) => rest.push(format!("last output {} ago", format_duration(*s as f64))),
                None => rest.push("waiting".to_string()),
            }
            if let Some(tok) = card.tok_s_history.last().filter(|t| **t > 0.0) {
                rest.push(format!("{tok:.1} tok/s"));
            }
            let mut line = parts.join(" · ");
            if *first_token_long || *awaiting_long {
                if !line.is_empty() {
                    line.push_str(" · ");
                }
                line.push_str(if *first_token_long { "waiting long" } else { "reply slow" });
            }
            if !line.is_empty() {
                line.push_str(" · ");
            }
            line + &rest.join(" · ")
        }
        ModelState::Loading { elapsed_s, slow } => {
            let mut line = format!("Loading {}", format_duration(*elapsed_s as f64));
            if *slow {
                line.push_str(" · slow load");
            }
            line
        }
        ModelState::Idle { uptime_s } => {
            let mut line = format!("Up {}", format_duration(*uptime_s as f64));
            if let Some(tok) = card.tok_s_history.last().filter(|t| **t > 0.0) {
                line.push_str(&format!(" · last {tok:.1} tok/s"));
            }
            line
        }
        ModelState::NotLoaded => match card.last_request_at_ms {
            Some(ms) => format!("Last used {}", format_ago(ms, now_ms())),
            None => String::new(),
        },
        ModelState::Loaded => "no live data".to_string(),
        ModelState::Stalled { reason } => reason.clone(),
        ModelState::Unloading => "Stopping…".to_string(),
    };
    let stalled = matches!(card.state, ModelState::Stalled { .. });
    let border = if stalled { p.red } else { p.border };
    // Compact is a single 40px row per model; the full card is a 14px-padded column.
    let mut col_el = if s.compact {
        row().w_full().items_center().gap(10.0).px(10.0).radius(10.0).fill(p.panel).border(1.0, border)
    } else {
        col().w_full().gap(8.0).px(14.0).py(14.0).radius(14.0).fill(p.panel).border(1.0, border)
    };
    if matches!(card.state, ModelState::NotLoaded) {
        col_el = col_el.opacity(0.55);
    }
    let menu_id = card.id.clone();
    col_el = col_el.key(card.id.clone()).on_secondary_press(move |_s: &mut State, _, tx: &mut Tx| {
        let id = menu_id.clone();
        let menu = PopupMenu::new()
            .item(PopupItem::new("load", "Load"))
            .item(PopupItem::new("unload", "Unload"));
        tx.popup_menu(menu, PopupAnchor::Key(menu_id.clone()), move |s: &mut State, pick, _| {
            match pick {
                Some("load") => crate::app::load_model(s, id.clone()),
                Some("unload") => crate::app::unload_model(s, id.clone()),
                _ => {}
            }
        });
    });
    let mut head = row().w_full().items_center().gap(12.0);
    head = head
        .child(ring(
            frac,
            ring_color,
            p,
            if s.compact { "" } else { &ring_label },
            matches!(card.state, ModelState::NotLoaded),
            s.compact,
        ))
        .child(
            col().gap(2.0).child(
                text(card.name.clone()).font(TextStyle::new(13.0, 600.0)).color(p.text).truncate(),
            ),
        );
    if s.compact && !detail.is_empty() {
        head = head
            .child(el().grow(1.0))
            .child(
                text(detail.clone())
                    .font(TextStyle::new(12.0, 400.0))
                    .color(p.muted)
                    .truncate(),
            );
    } else {
        head = head.child(el().grow(1.0));
    }
    head = head.child(
        el()
            .px(8.0)
            .py(2.0)
            .radius(999.0)
            .fill(p.track)
            .child(text(pill).font(TextStyle::new(12.0, 600.0)).color(pill_color)),
    );
    col_el = col_el.child(head);
    if !s.compact {
        if !detail.is_empty() {
            col_el = col_el.child(text(detail).font(TextStyle::new(11.0, 400.0)).color(p.muted));
        }
        let spark_on = matches!(card.state, ModelState::Busy { .. } | ModelState::Idle { .. } | ModelState::Loaded)
            && card.tok_s_history.len() >= 2;
        if spark_on {
            col_el = col_el.child(spark(&card.tok_s_history, ring_color));
        }
        if matches!(card.state, ModelState::Idle { .. }) {
            if let (Some(rem), Some(total)) = (card.ttl_remaining_s, card.ttl_s) {
                col_el = col_el.child(ttl_bar(rem, total, p));
            }
        }
        let sub = match s.snapshot.as_ref() {
            Some(snap) if !matches!(snap.connection, Connection::Connected { .. } | Connection::Connecting) => snap
                .last_ok_ms
                .map(|ms| format!("Last seen {}", format_ago(ms, now_ms())))
                .unwrap_or_default(),
            Some(_) if matches!(card.state, ModelState::Idle { .. }) => card
                .ttl_remaining_s
                .map(|rem| format!("Unloads in ~{} (estimate)", format_duration(rem as f64)))
                .unwrap_or_default(),
            _ => String::new(),
        };
        if !sub.is_empty() {
            col_el = col_el.child(text(sub).font(TextStyle::new(10.0, 400.0)).color(p.muted));
        }
    }
    let _ = dark;
    col_el
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn state_pill(card: &ModelCard, p: &Pal) -> (String, Color) {
    match &card.state {
        ModelState::Loading { .. } => ("Loading".into(), p.amber),
        ModelState::Idle { .. } => ("Idle".into(), p.green),
        ModelState::Busy { .. } => ("Busy".into(), p.blue),
        ModelState::Stalled { .. } => ("Stalled".into(), p.red),
        ModelState::NotLoaded => ("Not loaded".into(), p.grey),
        ModelState::Loaded => ("Loaded".into(), p.grey),
        ModelState::Unloading => ("Unloading".into(), p.grey),
    }
}

/// The status ring, ported from `components/ring.ts`: a 64×64 SVG-equivalent — a track circle
/// (stroke 6, or 2 when not loaded) with a state-colored arc drawn as a fraction of the
/// circumference, and a centered label (elapsed seconds, request count, or "!").
fn ring(frac: Option<f32>, color: Color, p: &Pal, label: &str, not_loaded: bool, small: bool) -> El {
    let size = if small { 24.0 } else { 64.0 };
    let scale = size / 64.0;
    let track_w = if not_loaded { 2.0 } else { 6.0 } * scale;
    let track = p.track;
    let ring = el()
        .size(size, size)
        .shape_with(move |[w, h], _| {
            let cx = w / 2.0;
            let cy = h / 2.0;
            let r = 26.0 * (w.min(h) / 64.0);
            let n = 64usize;
            let pt = |i: usize| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                [cx + r * a.cos(), cy + r * a.sin()]
            };
            let circle: Vec<[f32; 2]> = (0..=n).map(pt).collect();
            let mut sh = Shape::new().stroke_with(circle, true, track_w, rune::shape::LineCap::Round, track);
            if let Some(f) = frac {
                let end = (f.clamp(0.0, 1.0) * n as f32).round() as usize;
                if end > 0 {
                    let arc: Vec<[f32; 2]> = (0..=end).map(pt).collect();
                    // notLoaded draws its arc at stroke-width 2, like the CSS override.
                    sh = sh.stroke(arc, if not_loaded { 2.0 } else { 6.0 } * scale, color);
                }
            }
            sh
        });
    if label.is_empty() {
        ring
    } else {
        let big = label == "!";
        ring.child(
            el()
                .w_full()
                .h_full()
                .center()
                .child(
                    text(label.to_string())
                        .font(TextStyle::new(if big { 24.0 } else { 15.0 }, 600.0))
                        .color(if big { p.red } else { p.text }),
                ),
        )
    }
}

/// Token-rate history as the original sparkline: a 1.5 pt polyline with a 15% fill beneath it,
/// stretched to the card width (`components/sparkline.ts`).
fn spark(values: &[f64], color: Color) -> El {
    let values: Vec<f64> = values.to_vec();
    el().w_full().h(32.0).shape_with(move |[w, h], _| {
        let n = values.len();
        if n < 2 {
            return Shape::new();
        }
        let max = values.iter().cloned().fold(f64::MIN, f64::max);
        let min = values.iter().cloned().fold(f64::MAX, f64::min);
        let span = (max - min).max(1.0);
        let step = w / (n - 1) as f32;
        let pts: Vec<[f32; 2]> = values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                [
                    i as f32 * step,
                    h - 2.0 - ((v - min) / span * (h - 4.0) as f64) as f32,
                ]
            })
            .collect();
        let mut fill_pts = vec![[0.0, h]];
        fill_pts.extend_from_slice(&pts);
        fill_pts.push([w, h]);
        Shape::new()
            .fill(fill_pts, color.alpha(0.15))
            .stroke(pts, 1.5, color)
    })
}

fn ttl_bar(rem: u64, total: u64, p: &Pal) -> El {
    let frac = if total == 0 { 0.0 } else { (rem as f32 / total as f32).clamp(0.0, 1.0) };
    let fill_w = (frac * 100.0) as f32;
    el()
        .w_full()
        .h(4.0)
        .radius(2.0)
        .fill(p.track)
        .child(el().w_frac(fill_w / 100.0).h(4.0).radius(2.0).fill(p.green))
}

fn stat_tile(label: &str, value: String, sub: String, p: &Pal) -> El {
    col()
        .gap(2.0)
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(p.panel)
        .border(1.0, p.border)
        .child(text(label.to_uppercase()).font(TextStyle::new(10.0, 600.0)).color(p.muted))
        .child(text(value).font(TextStyle::new(14.0, 600.0)).color(p.text))
        .child(if sub.is_empty() {
            el()
        } else {
            text(sub).font(TextStyle::new(10.0, 400.0)).color(p.muted)
        })
}

fn stats_section(snap: &crate::monitor::Snapshot, p: &Pal) -> El {
    let st = snap.stats.as_ref();
    let lr = snap.last_request.as_ref();
    let requests = st
        .map(|st| format_count(st.total_requests.unsigned_abs()))
        .unwrap_or_else(|| "—".to_string());
    let (input_v, input_sub) = match lr {
        Some(lr) => (
            format_count(lr.input_tokens.unsigned_abs()),
            format!("{} cached", format_count(lr.cache_tokens.unsigned_abs())),
        ),
        None => ("—".to_string(), String::new()),
    };
    let output_sub = snap
        .streamed_bytes
        .map(|b| format!("Streaming {}", format_bytes(b.unsigned_abs())))
        .unwrap_or_default();
    let output_v = lr
        .map(|lr| format_count(lr.output_tokens.unsigned_abs()))
        .unwrap_or_else(|| "—".to_string());
    let (speed_v, speed_sub) = match st.and_then(|st| st.gen.as_ref()) {
        Some(gen) if !gen.bins.is_empty() => (
            format!("{:.1} tok/s", gen.p50),
            format!("p95 {:.1} · p99 {:.1}", gen.p95, gen.p99),
        ),
        _ => ("—".to_string(), String::new()),
    };
    let tiles = row()
        .gap(8.0)
        .child(stat_tile("Requests", requests, String::new(), p))
        .child(stat_tile("Last input", input_v, input_sub, p))
        .child(stat_tile("Last output", output_v, output_sub, p))
        .child(stat_tile("Generation p50", speed_v, speed_sub, p));
    let hist: El = match st {
        None => col().child(
            text(if snap.stats_available {
                "Waiting for metrics…".to_string()
            } else {
                "This llama-swap version does not report metrics.".to_string()
            })
            .font(TextStyle::new(11.0, 400.0))
            .color(p.muted),
        ),
        Some(st) => match st.gen.as_ref() {
            Some(gen) if !gen.bins.is_empty() => hist_box("Generation speed (tok/s)", gen, p),
            _ => col().child(
                text("No generation requests yet.").font(TextStyle::new(11.0, 400.0)).color(p.muted),
            ),
        },
    };
    col().w_full().gap(8.0).child(tiles).child(hist)
}

fn hist_box(title: &str, h: &crate::api::Histogram, p: &Pal) -> El {
    let max = h.bins.iter().cloned().max().unwrap_or(1).max(1) as f32;
    let mut bars = row().h(40.0).gap(1.0).items_end();
    for b in &h.bins {
        let bh = (*b as f32 / max * 40.0).max(1.0);
        bars = bars.child(el().w(4.0).h(bh).radius(1.0).fill(p.blue));
    }
    col()
        .gap(4.0)
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(p.panel)
        .border(1.0, p.border)
        .child(text(title).font(TextStyle::new(11.0, 600.0)).color(p.muted))
        .child(bars)
}

fn check(label: &str, on: bool, p: &Pal, f: impl Fn(&mut State) + 'static) -> El {
    el()
        .role("checkbox")
        .label(label)
        .checked(on)
        .gap(6.0)
        .items_center()
        .child(el().size(14.0, 14.0).radius(3.0).fill(if on { p.blue } else { p.track }).child(
            if on { text("✓").font(TextStyle::new(10.0, 700.0)).color(p.panel) } else { el() },
        ))
        .child(text(label).font(TextStyle::new(12.0, 400.0)).color(p.text))
        .on_press(move |s: &mut State| f(s))
}

// ---------------------------------------------------------------- history

/// Token counts; llama-swap sends -1 when the upstream reported none, shown as unknown.
fn tokens(n: i64) -> String {
    if n < 0 {
        return "—".to_string();
    }
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Local HH:MM:SS, as `formatTime` in `views/history.ts`.
fn format_time(ms: Option<i64>) -> String {
    match ms.and_then(|t| chrono::DateTime::from_timestamp_millis(t)) {
        Some(t) => {
            let l = t.with_timezone(&chrono::Local);
            l.format("%H:%M:%S").to_string()
        }
        None => "—".to_string(),
    }
}

fn is_stream(r: &crate::api::ActivityRow) -> bool {
    r.content_type.to_lowercase().starts_with("text/event-stream")
}

fn history_tab(s: &State, p: &Pal) -> El {
    // Filter by exact model, like the original <select>; swaps are judged on the full list.
    let rows: Vec<&crate::api::ActivityRow> = s
        .history
        .rows
        .iter()
        .filter(|r| match &s.history.model {
            Some(m) => &r.model == m,
            None => true,
        })
        .collect();
    let shown: Vec<(&&crate::api::ActivityRow, bool)> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| !s.history.swaps_only || ((*r).cache_tokens == 0))
        .map(|(i, r)| {
            // A row is a swap when the next row down (older) is a different model and it
            // reused no cache; the oldest row has no predecessor, so never a swap.
            let prev = rows.get(i + 1);
            let swap = prev.map_or(false, |pr| pr.model != (*r).model && (*r).cache_tokens == 0);
            (r, swap)
        })
        .collect();
    let note = match (&s.history.error, s.history.rows.is_empty()) {
        (Some(e), false) => (format!("Could not refresh: {e}"), true),
        _ => ("200 most recent · refreshes every 5 s".to_string(), false),
    };
    let mut body = col().w_full();
    let last = shown.len().saturating_sub(1);
    for (i, (r, swap)) in shown.iter().enumerate() {
        body = body.child(history_row(r, *swap, i == last, p));
    }
    if shown.is_empty() {
        let msg = match (&s.history.error, s.history.rows.is_empty()) {
            (Some(e), true) => format!("Could not load history: {e}"),
            (None, true) => "No requests recorded yet.".to_string(),
            _ => "No rows match the filter.".to_string(),
        };
        body = body.child(
            el()
                .w_full()
                .px(10.0)
                .py(18.0)
                .center()
                .child(text(msg).font(TextStyle::new(12.0, 400.0)).color(p.muted)),
        );
    }
    // The model <select>: a button opening the sorted model list, "All models" first.
    let mut models: Vec<String> = s.history.rows.iter().map(|r| r.model.clone()).collect();
    models.sort();
    models.dedup();
    if let Some(m) = &s.history.model {
        if !models.contains(m) {
            models.push(m.clone());
        }
    }
    let select_label = s.history.model.clone().unwrap_or_else(|| "All models".to_string());
    let toolbar = row()
        .gap(14.0)
        .items_center()
        .h(32.0)
        .child(
            el()
                .role("combobox")
                .label("Filter by model")
                .w(200.0)
                .px(8.0)
                .py(5.0)
                .radius(8.0)
                .fill(p.panel)
                .border(1.0, p.border)
                .child(text(select_label).font(TextStyle::new(12.0, 400.0)).color(p.text).truncate())
                .on_press(move |_s: &mut State, tx: &mut Tx| {
                    let mut menu = PopupMenu::new().item(PopupItem::new("", "All models"));
                    for m in &models {
                        menu = menu.item(PopupItem::new(m.as_str(), m.as_str()));
                    }
                    tx.popup_menu(menu, PopupAnchor::Key("history-filter".to_string()), move |s: &mut State, pick, _| {
                        s.history.model = pick.filter(|m| !m.is_empty()).map(str::to_string);
                    });
                }),
        )
        .child(check("Swaps only", s.history.swaps_only, p, |s: &mut State| {
            s.history.swaps_only = !s.history.swaps_only
        }))
        .child(el().grow(1.0))
        .child(
            text(note.0)
                .font(TextStyle::new(12.0, 400.0))
                .color(if note.1 { p.red } else { p.muted })
                .truncate(),
        );
    let header = row()
        .w_full()
        .py(6.0)
        .child(text("TIME").font(TextStyle::new(12.0, 600.0)).color(p.muted).w(84.0).px(10.0))
        .child(text("MODEL").font(TextStyle::new(12.0, 600.0)).color(p.muted).grow(1.0).px(10.0))
        .child(text("MODE").font(TextStyle::new(12.0, 600.0)).color(p.muted).w(76.0).px(10.0))
        .child(text("STATUS").font(TextStyle::new(12.0, 600.0)).color(p.muted).w(80.0).px(10.0))
        .child(text("INPUT").font(TextStyle::new(12.0, 600.0)).color(p.muted).w(76.0).align(rune::Align::End).px(10.0))
        .child(text("CACHED").font(TextStyle::new(12.0, 600.0)).color(p.muted).w(76.0).align(rune::Align::End).px(10.0))
        .child(text("OUTPUT").font(TextStyle::new(12.0, 600.0)).color(p.muted).w(76.0).align(rune::Align::End).px(10.0))
        .child(text("TOK/S").font(TextStyle::new(12.0, 600.0)).color(p.muted).w(68.0).align(rune::Align::End).px(10.0))
        .child(text("DURATION").font(TextStyle::new(12.0, 600.0)).color(p.muted).w(96.0).align(rune::Align::End).px(10.0));
    col()
        .w_full()
        .h_full()
        .gap(12.0)
        .child(toolbar)
        .child(
            col()
                .w_full()
                .h_full()
                .radius(14.0)
                .fill(p.panel)
                .border(1.0, p.border)
                .child(
                    col()
                        .w_full()
                        .h_full()
                        .min_w(780.0)
                        .scroll_xy()
                        .child(header)
                        .child(body),
                ),
        )
}

fn history_row(r: &crate::api::ActivityRow, swap: bool, last: bool, p: &Pal) -> El {
    let tps = if r.tokens_per_second > 0.0 {
        format!("{:.1}", r.tokens_per_second)
    } else {
        "—".to_string()
    };
    let mut row_el = row()
        .w_full()
        .items_center()
        .py(6.0)
        .fill(if swap { p.amber.alpha(0.14) } else { Color::srgba_u8(0, 0, 0, 0) });
    if !last {
        row_el = row_el.border_sides([0.0, 0.0, 1.0, 0.0], p.border);
    }
    row_el = row_el
        .child(text(format_time(r.timestamp_ms)).font(TextStyle::new(12.0, 400.0)).color(p.text).w(84.0).px(10.0))
        .child(
            row().gap(6.0).grow(1.0).items_center().px(10.0).child(if swap {
                el()
                    .px(6.0)
                    .radius(999.0)
                    .fill(p.amber.alpha(0.18))
                    .child(text("⇄ swap").font(TextStyle::new(11.0, 600.0)).color(p.amber))
            } else {
                el()
            })
            .child(text(r.model.clone()).font(TextStyle::new(12.0, 400.0)).color(p.text).truncate()),
        )
        .child(
            text(if is_stream(r) { "stream" } else { "json" })
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text)
                .w(76.0)
                .px(10.0),
        )
        .child(text(r.status.to_string()).font(TextStyle::new(12.0, 400.0)).color(p.text).w(80.0).px(10.0))
        .child(text(tokens(r.input_tokens)).font(TextStyle::new(12.0, 400.0)).color(p.text).w(76.0).align(rune::Align::End).px(10.0))
        .child(text(tokens(r.cache_tokens)).font(TextStyle::new(12.0, 400.0)).color(p.text).w(76.0).align(rune::Align::End).px(10.0))
        .child(text(tokens(r.output_tokens)).font(TextStyle::new(12.0, 400.0)).color(p.text).w(76.0).align(rune::Align::End).px(10.0))
        .child(text(tps).font(TextStyle::new(12.0, 400.0)).color(p.text).w(68.0).align(rune::Align::End).px(10.0))
        .child(text(format_ms(r.duration_ms as f64)).font(TextStyle::new(12.0, 400.0)).color(p.text).w(96.0).align(rune::Align::End).px(10.0));
    row_el
}

// ---------------------------------------------------------------- mini

fn mini(s: &State, p: &Pal, dark: bool) -> El {
    let snap = s.snapshot.as_ref();
    let shown = s
        .mini_shown
        .as_ref()
        .or_else(|| snap.and_then(|snap| snap.mini_order.first()))
        .cloned();
    let name = shown.unwrap_or_else(|| "no models".to_string());
    let dot = snap.map(|_| p.green).unwrap_or(p.grey);
    let row_el = row()
        .w_full()
        .h(36.0)
        .items_center()
        .gap(8.0)
        .px(10.0)
        .fill(p.panel)
        .border(1.0, p.border)
        .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
        .child(text(name).font(TextStyle::new(12.0, 600.0)).color(p.text).truncate())
        .child(el().grow(1.0))
        .child(
            el()
                .role("button")
                .label("Cycle models")
                .px(6.0)
                .child(text("↻").font(TextStyle::new(13.0, 400.0)).color(p.muted))
                .on_press(|s: &mut State| {
                    if let Some(snap) = &s.snapshot {
                        if snap.mini_order.len() >= 2 {
                            let idx = s
                                .mini_shown
                                .as_ref()
                                .and_then(|id| snap.mini_order.iter().position(|m| m == id))
                                .unwrap_or(0);
                            s.mini_shown = Some(snap.mini_order[(idx + 1) % snap.mini_order.len()].clone());
                        }
                    }
                }),
        )
        .child(
            el()
                .role("button")
                .label("Mini menu")
                .px(6.0)
                .child(text("⋯").font(TextStyle::new(13.0, 600.0)).color(p.muted))
                .on_secondary_press(|s: &mut State, _, tx: &mut Tx| {
                    let menu = PopupMenu::new()
                        .item(PopupItem::new("full", "Full dashboard"))
                        .item(PopupItem::new("cycle", "Cycle models").checked(s.settings.as_ref().is_some_and(|st| st.mini_cycle)));
                    tx.popup_menu(menu, PopupAnchor::Point(300.0, 10.0), |s: &mut State, pick, _| {
                        match pick {
                            Some("full") => s.page = Page::Dashboard,
                            Some("cycle") => {
                                if let Some(st) = s.settings.as_mut() {
                                    st.mini_cycle = !st.mini_cycle;
                                }
                            }
                            _ => {}
                        }
                    });
                }),
        );
    let _ = dark;
    col().w_full().h_full().center().child(row_el)
}

// ---------------------------------------------------------------- setup

fn field(label: &'static str, edit: &rune::TextEdit, p: &Pal, bind: impl for<'a> Fn(&'a mut State) -> &'a mut rune::TextEdit + 'static) -> El {
    col()
        .gap(3.0)
        .child(text(label).font(TextStyle::new(11.0, 600.0)).color(p.muted))
        .child(
            text_input(edit, TextStyle::new(13.0, 400.0))
                .single_line()
                .w_full()
                .px(8.0)
                .py(6.0)
                .radius(6.0)
                .fill(p.panel)
                .border(1.0, p.border)
                .on_edit(bind),
        )
}

fn setup(s: &State, p: &Pal, dark: bool, cx: &mut Cx<State>) -> El {
    let mut col_el = col().w_full().h_full().gap(10.0).padding(16.0).scroll(ScrollSpec::default());
    col_el = col_el
        .child(text("llama-swatch").font(TextStyle::new(16.0, 700.0)).color(p.text))
        .child(field("Server URL", &s.form.url, p, |s: &mut State| &mut s.form.url));
    if s.form.url.text.starts_with("http://") {
        col_el = col_el.child(
            text("Plain HTTP: the API key travels unencrypted.").font(TextStyle::new(11.0, 500.0)).color(p.amber_text),
        );
    }
    col_el = col_el
        .child(field("API key (optional)", &s.form.key, p, |s: &mut State| &mut s.form.key))
        .child(check("remove saved key", s.form.remove_key, p, |s: &mut State| s.form.remove_key = !s.form.remove_key))
        .child(
            row()
                .gap(8.0)
                .child(field("Poll (s)", &s.form.poll_s, p, |s: &mut State| &mut s.form.poll_s))
                .child(field("Load (s)", &s.form.load_s, p, |s: &mut State| &mut s.form.load_s)),
        )
        .child(
            row()
                .gap(8.0)
                .child(field("Stop (s)", &s.form.stop_s, p, |s: &mut State| &mut s.form.stop_s))
                .child(field("First byte (s)", &s.form.first_byte_s, p, |s: &mut State| &mut s.form.first_byte_s)),
        )
        .child(field("Stream stall (s)", &s.form.stall_s, p, |s: &mut State| &mut s.form.stall_s))
        .child(check("check for updates", s.form.check_updates, p, |s: &mut State| {
            s.form.check_updates = !s.form.check_updates
        }))
        .child(check("mini rotates models", s.form.mini_cycle, p, |s: &mut State| {
            s.form.mini_cycle = !s.form.mini_cycle
        }));
    // Theme + skin pickers.
    let theme_menu = PopupMenu::new()
        .item(PopupItem::new("system", "System").checked(s.form.theme == "system"))
        .item(PopupItem::new("light", "Light").checked(s.form.theme == "light"))
        .item(PopupItem::new("dark", "Dark").checked(s.form.theme == "dark"));
    col_el = col_el.child(
        el()
            .role("button")
            .label("Theme")
            .px(10.0)
            .py(5.0)
            .radius(6.0)
            .fill(p.panel)
            .border(1.0, p.border)
            .child(text(format!("Theme: {}", s.form.theme)).font(TextStyle::new(12.0, 500.0)).color(p.text))
            .on_secondary_press(move |_s: &mut State, _, tx: &mut Tx| {
                let menu = theme_menu.clone();
                tx.popup_menu(menu, PopupAnchor::Point(20.0, 20.0), |s: &mut State, pick, _| {
                    if let Some(pick) = pick {
                        s.form.theme = pick.to_string();
                    }
                });
            }),
    );
    if let Some(list) = &s.skins {
        let mut menu = PopupMenu::new();
        for skin in &list.skins {
            menu = menu.item(PopupItem::new(skin.id.clone(), skin.name.clone()).checked(s.form.skin == skin.id));
        }
        col_el = col_el.child(
            el()
                .role("button")
                .label("Skin")
                .px(10.0)
                .py(5.0)
                .radius(6.0)
                .fill(p.panel)
                .border(1.0, p.border)
                .child(
                    text(format!("Skin: {}", s.form.skin))
                        .font(TextStyle::new(12.0, 500.0))
                        .color(p.text)
                        .truncate(),
                )
                .on_secondary_press(move |_s: &mut State, _, tx: &mut Tx| {
                    let menu = menu.clone();
                    tx.popup_menu(menu, PopupAnchor::Point(20.0, 60.0), |s: &mut State, pick, _| {
                        if let Some(pick) = pick {
                            s.form.skin = pick.to_string();
                        }
                    });
                }),
        );
    }
    col_el = col_el
        .child(
            row()
                .gap(8.0)
                .child(
                    el()
                        .role("button")
                        .label("Back")
                        .px(12.0)
                        .py(6.0)
                        .radius(6.0)
                        .fill(p.track)
                        .child(text("Back").font(TextStyle::new(12.0, 600.0)).color(p.text))
                        .on_press(|s: &mut State| s.page = Page::Dashboard),
                )
                .child(
                    el()
                        .role("button")
                        .label("Test connection")
                        .px(12.0)
                        .py(6.0)
                        .radius(6.0)
                        .fill(p.track)
                        .child(text("Test").font(TextStyle::new(12.0, 600.0)).color(p.text))
                        .on_press(|s: &mut State| crate::app::test_connection(s)),
                )
                .child(
                    el()
                        .role("button")
                        .label("Save")
                        .px(12.0)
                        .py(6.0)
                        .radius(6.0)
                        .fill(p.blue)
                        .child(text("Save").font(TextStyle::new(12.0, 600.0)).color(p.panel))
                        .on_press(|s: &mut State| crate::app::save_settings(s)),
                ),
        )
        .child(if let Some((msg, ok)) = &s.status {
            el().child(
                text(msg.clone())
                    .font(TextStyle::new(12.0, 500.0))
                    .color(if *ok { p.green } else { p.red }),
            )
        } else {
            el()
        });
    let _ = (dark, cx);
    col_el
}