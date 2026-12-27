#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod ltc;

use backend::{
    extract_resolume_col, fetch_resolume_comp, fire_cue, fmt_frames, format_resolume_col_name,
    init_shared, is_valid_resolume_trigger_arg, list_audio_inputs, list_interfaces, list_midi_map,
    list_midi_out_map, normalize_osc_cue, open_ltc_internal, open_midi_internal,
    open_midi_thru_internal, parse_numpad_tc, parse_offset, parse_tc, parse_tc_prefix,
    ping_resolume_api, push_log, set_resolume_column_name, snapshot_save_payload,
    split_osc_command, stop_ltc_internal, tc_from_frames, tc_step_segment, tc_to_frames,
    write_save_atomic, Cfg, Cue, NetIf, ResolumeColumnItem, ResolumeComp, SaveFile, Shared,
};
use eframe::egui;
use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static ID_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn new_id() -> String {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = ID_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{:08x}_{:x}", (n & 0xFFFF_FFFF) as u32, seq)
}

fn sync_host_subnet(iface_ip: &str, host: &mut String) {
    if iface_ip.is_empty() || iface_ip == "0.0.0.0" {
        return;
    }
    let ip_parts: Vec<&str> = iface_ip.split('.').collect();
    if ip_parts.len() != 4 {
        return;
    }
    let hp: Vec<&str> = host.trim().split('.').collect();
    let last = if hp.len() == 4 && hp[3].chars().all(|c| c.is_ascii_digit()) {
        hp[3]
    } else {
        "1"
    };
    *host = format!("{}.{}.{}.{}", ip_parts[0], ip_parts[1], ip_parts[2], last);
}

fn tc_widget(
    ui: &mut egui::Ui,
    id_salt: &str,
    val: &mut String,
    with_sign: bool,
    fps: f64,
) -> bool {
    let nom = fps.round().max(1.0) as i64;
    let mut changed = false;

    let edit_id = egui::Id::new((id_salt, "tc_edit_buf"));
    let focus_id = egui::Id::new((id_salt, "tc_edit_focus"));
    let input_id = egui::Id::new((id_salt, "tc_edit_input"));

    let mut edit_buf: Option<String> = ui.ctx().data(|d| d.get_temp::<String>(edit_id));
    let cur_frames = tc_to_frames(val, nom);
    let formatted = tc_from_frames(cur_frames, nom, with_sign);
    let (neg, segs) = {
        let is_neg = with_sign && (formatted.starts_with('-') || val.trim().starts_with('-'));
        let core = formatted.trim_start_matches('-');
        let parts: Vec<&str> = core.split(':').collect();
        let arr = if parts.len() == 4 {
            [parts[0], parts[1], parts[2], parts[3]]
        } else {
            ["00", "00", "00", "00"]
        };
        (is_neg, arr)
    };

    let seg_w = 21.0_f32;
    let colon_w = 6.0_f32;
    let sign_w = 18.0_f32;
    let gap = 1.0_f32;
    let base_w = 4.0 * seg_w + 3.0 * colon_w + 6.0 * gap;
    let inner_w = if with_sign { sign_w + gap + base_w } else { base_w };
    let mut enter_edit = false;
    let mut sign_clicked = false;
    let mut sign_rect: Option<egui::Rect> = None;
    let mut any_dragged = false;
    let was_editing = edit_buf.is_some();

    let frame_resp = egui::Frame::none()
        .fill(egui::Color32::from_rgb(34, 38, 47))
        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(50, 55, 68)))
        .inner_margin(egui::Margin::symmetric(4.0, 2.0))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            if let Some(mut buf) = edit_buf.take() {
                let need_focus = ui.ctx().data(|d| d.get_temp::<bool>(focus_id)).unwrap_or(false);
                let resp = ui.add_sized(
                    [inner_w, 20.0],
                    egui::TextEdit::singleline(&mut buf)
                        .id(input_id)
                        .frame(false)
                        .horizontal_align(egui::Align::Center)
                        .font(egui::TextStyle::Monospace),
                );
                if need_focus {
                    resp.request_focus();
                    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), input_id) {
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(buf.chars().count()),
                        )));
                        state.store(ui.ctx(), input_id);
                    }
                    ui.ctx().data_mut(|d| d.remove::<bool>(focus_id));
                }
                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if esc {
                    ui.ctx().data_mut(|d| d.remove::<String>(edit_id));
                } else if enter || (resp.lost_focus() && !need_focus) {
                    if buf.trim().is_empty() {
                        if *val != "00:00:00:00" {
                            *val = "00:00:00:00".to_string();
                            changed = true;
                        }
                    } else if let Some(mut next_tc) = parse_numpad_tc(&buf, &formatted, nom, with_sign) {
                        if with_sign
                            && neg
                            && cur_frames == 0
                            && !buf.trim().starts_with('+')
                            && !buf.trim().starts_with('-')
                            && tc_to_frames(&next_tc, nom) > 0
                            && !next_tc.starts_with('-')
                        {
                            next_tc = format!("-{next_tc}");
                        }
                        if *val != next_tc {
                            *val = next_tc;
                            changed = true;
                        }
                    }
                    ui.ctx().data_mut(|d| d.remove::<String>(edit_id));
                } else {
                    ui.ctx().data_mut(|d| d.insert_temp(edit_id, buf));
                }
            } else {
                ui.spacing_mut().item_spacing.x = gap;
                ui.horizontal(|ui| {
                    if with_sign {
                        let (srect, sresp) = ui.allocate_exact_size(egui::vec2(sign_w, 20.0), egui::Sense::click());
                        sign_rect = Some(srect);
                        let sq = egui::Rect::from_center_size(srect.center(), egui::vec2(18.0, 18.0));
                        let (fill, border, fg, sign_lbl) = if neg {
                            let f = if sresp.hovered() && ui.is_enabled() {
                                egui::Color32::from_rgb(138, 56, 56)
                            } else {
                                egui::Color32::from_rgb(112, 46, 46)
                            };
                            (
                                f,
                                egui::Color32::from_rgb(196, 82, 82),
                                egui::Color32::from_rgb(255, 220, 220),
                                "-",
                            )
                        } else {
                            let f = if sresp.hovered() && ui.is_enabled() {
                                egui::Color32::from_rgb(48, 108, 68)
                            } else {
                                egui::Color32::from_rgb(38, 86, 54)
                            };
                            (
                                f,
                                egui::Color32::from_rgb(68, 148, 92),
                                egui::Color32::from_rgb(210, 245, 220),
                                "+",
                            )
                        };
                        ui.painter().rect(sq, egui::Rounding::ZERO, fill, egui::Stroke::new(1.0_f32, border));
                        ui.painter().text(
                            sq.center(),
                            egui::Align2::CENTER_CENTER,
                            sign_lbl,
                            egui::FontId::monospace(13.0),
                            fg,
                        );
                        if sresp.on_hover_text("Click to toggle sign (+/-)").clicked() && ui.is_enabled() {
                            if cur_frames == 0 {
                                *val = if neg {
                                    "00:00:00:00".into()
                                } else {
                                    "-00:00:00:00".into()
                                };
                            } else {
                                *val = tc_from_frames(-cur_frames, nom, true);
                            }
                            changed = true;
                            sign_clicked = true;
                        }
                    }
                    for i in 0..4 {
                        if i > 0 {
                            let (crect, cresp) = ui.allocate_exact_size(
                                egui::vec2(colon_w, 20.0),
                                egui::Sense::click(),
                            );
                            ui.painter().text(
                                crect.center(),
                                egui::Align2::CENTER_CENTER,
                                ":",
                                egui::TextStyle::Monospace.resolve(ui.style()),
                                egui::Color32::GRAY,
                            );
                            if cresp.clicked() {
                                enter_edit = true;
                            }
                        }
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(seg_w, 20.0),
                            egui::Sense::click_and_drag(),
                        );
                        if resp.hovered() || resp.dragged() {
                            ui.painter().rect_filled(
                                rect,
                                egui::Rounding::ZERO,
                                egui::Color32::from_rgb(46, 52, 66),
                            );
                        }
                        if resp.dragged() {
                            any_dragged = true;
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                        }
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            segs[i],
                            egui::TextStyle::Monospace.resolve(ui.style()),
                            ui.visuals().text_color(),
                        );
                        let resp = resp.on_hover_text("Drag up/down: scrub (Shift: fine) · Shift+Scroll: ±1 · Click: type · Alt+Click: reset");

                        if ui.is_enabled() {
                            // #1 Drag scrubbing + #3 Rollover/carry
                            if resp.dragged() {
                                let drag_id = egui::Id::new((id_salt, i, "drag_acc"));
                                let mut acc = ui.ctx().data(|d| d.get_temp::<f32>(drag_id)).unwrap_or(0.0);
                                let d = resp.drag_delta();
                                acc += -d.y + d.x;
                                let thresh = if ui.input(|inp| inp.modifiers.shift) { 12.0 } else { 6.0 };
                                let mut step = 0i64;
                                while acc.abs() >= thresh {
                                    step += if acc > 0.0 { 1 } else { -1 };
                                    acc -= acc.signum() * thresh;
                                }
                                ui.ctx().data_mut(|d| d.insert_temp(drag_id, acc));
                                if step != 0 {
                                    *val = tc_step_segment(&formatted, i, step, nom, with_sign);
                                    changed = true;
                                }
                            } else if resp.drag_stopped() {
                                let drag_id = egui::Id::new((id_salt, i, "drag_acc"));
                                ui.ctx().data_mut(|d| d.remove::<f32>(drag_id));
                            }

                            // Shift + MouseWheel (strictly ±1 per wheel notch) + #3 Rollover/carry
                            if resp.hovered() && ui.input(|inp| inp.modifiers.shift) {
                                let acc_id = egui::Id::new((id_salt, i, "wheel_acc"));
                                let mut acc = ui.ctx().data(|d| d.get_temp::<f32>(acc_id)).unwrap_or(0.0);
                                let mut step = 0i64;
                                let mut touched = false;
                                ui.input(|inp| {
                                    for ev in &inp.events {
                                        if let egui::Event::MouseWheel { unit, delta, .. } = ev {
                                            let v = if delta.y.abs() >= delta.x.abs() {
                                                delta.y
                                            } else {
                                                delta.x
                                            };
                                            if v.abs() <= 0.0 {
                                                continue;
                                            }
                                            touched = true;
                                            match unit {
                                                egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                                                    step += if v > 0.0 { 1 } else { -1 };
                                                }
                                                egui::MouseWheelUnit::Point => {
                                                    acc += v;
                                                    while acc.abs() >= 24.0 {
                                                        step += if acc > 0.0 { 1 } else { -1 };
                                                        acc -= acc.signum() * 24.0;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                });
                                if touched {
                                    ui.ctx().data_mut(|d| d.insert_temp(acc_id, acc));
                                }
                                if step != 0 {
                                    *val = tc_step_segment(&formatted, i, step, nom, with_sign);
                                    changed = true;
                                }
                            }

                            // Short click enters #4 Numpad edit mode
                            if resp.clicked() {
                                enter_edit = true;
                            }
                        }
                    }
                });
            }
        });

    if ui.is_enabled() && !was_editing && !sign_clicked && !any_dragged {
        let click_rect = if let Some(sr) = sign_rect {
            egui::Rect::from_min_max(
                egui::pos2(sr.right(), frame_resp.response.rect.top()),
                frame_resp.response.rect.max,
            )
        } else {
            frame_resp.response.rect
        };
        let box_clicked = ui
            .interact(click_rect, egui::Id::new((id_salt, "tc_box_click")), egui::Sense::click())
            .clicked();
        if enter_edit || box_clicked {
            if ui.input(|i| i.modifiers.alt) {
                if *val != "00:00:00:00" {
                    *val = "00:00:00:00".to_string();
                    changed = true;
                }
            } else {
                ui.ctx().data_mut(|d| {
                    let seed = if with_sign && neg && cur_frames == 0 {
                        "-00:00:00:00".to_string()
                    } else {
                        formatted.clone()
                    };
                    d.insert_temp(edit_id, seed);
                    d.insert_temp(focus_id, true);
                });
            }
        }
    }

    changed
}

const MINI_SIZE: egui::Vec2 = egui::vec2(336.0, 96.0);
const MINI_MIN_SIZE: egui::Vec2 = egui::vec2(320.0, 90.0);

fn move_to_corner(ctx: &egui::Context, corner: &str) -> Option<egui::Pos2> {
    let mon = ctx.input(|i| i.viewport().monitor_size)?;
    let margin_x = 16.0;
    let margin_top = 36.0;
    let margin_bottom = 52.0;
    let title_h = 30.0;
    let x = match corner {
        "tl" | "bl" => margin_x,
        _ => (mon.x - MINI_SIZE.x - margin_x).max(0.0),
    };
    let y = match corner {
        "tl" | "tr" => margin_top,
        _ => (mon.y - MINI_SIZE.y - title_h - margin_bottom).max(0.0),
    };
    let pos = egui::pos2(x, y);
    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
    Some(pos)
}

fn restore_full_window(
    ctx: &egui::Context,
    saved_pos: Option<egui::Pos2>,
    saved_size: Option<egui::Vec2>,
) -> Option<egui::Pos2> {
    let mut size = saved_size.unwrap_or(egui::vec2(1200.0, 800.0));
    let mon = ctx.input(|i| i.viewport().monitor_size);
    if let Some(m) = mon {
        size.x = size.x.clamp(860.0, (m.x - 32.0).max(860.0));
        size.y = size.y.clamp(560.0, (m.y - 96.0).max(560.0));
    }
    let mut pos = if let Some(p) = saved_pos {
        p
    } else if let Some(m) = mon {
        egui::pos2((m.x - size.x) * 0.5, (m.y - size.y) * 0.5)
    } else {
        egui::pos2(80.0, 60.0)
    };
    if let Some(m) = mon {
        pos.x = pos.x.clamp(16.0, (m.x - size.x - 16.0).max(16.0));
        pos.y = pos.y.clamp(36.0, (m.y - size.y - 30.0 - 48.0).max(36.0));
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(860.0, 560.0)));
    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
    Some(pos)
}

fn draw_corner_arrow(painter: &egui::Painter, rect: egui::Rect, corner: &str, col: egui::Color32) {
    let cx = rect.center().x;
    let cy = rect.center().y;
    let dx: f32 = if corner == "tl" || corner == "bl" { -1.0 } else { 1.0 };
    let dy: f32 = if corner == "tl" || corner == "tr" { -1.0 } else { 1.0 };
    let start = egui::pos2(cx - dx * 3.5, cy - dy * 3.5);
    let tip = egui::pos2(cx + dx * 4.0, cy + dy * 4.0);
    let stroke = egui::Stroke::new(1.5_f32, col);
    painter.line_segment([start, tip], stroke);
    painter.line_segment([tip, egui::pos2(tip.x - dx * 4.2, tip.y)], stroke);
    painter.line_segment([tip, egui::pos2(tip.x, tip.y - dy * 4.2)], stroke);
}

fn corner_picker(ui: &mut egui::Ui, corner: &mut String) -> bool {
    let mut changed = false;
    ui.allocate_ui_with_layout(egui::vec2(34.0, 34.0), egui::Layout::top_down(egui::Align::LEFT), |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
        for row in [("tl", "tr"), ("bl", "br")] {
            ui.allocate_ui_with_layout(egui::vec2(34.0, 16.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                for key in [row.0, row.1] {
                    let selected = corner.as_str() == key;
                    let tip = match key {
                        "tl" => "Top-Left corner",
                        "tr" => "Top-Right corner",
                        "bl" => "Bottom-Left corner",
                        _ => "Bottom-Right corner",
                    };
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::click());
                    let bg = if selected {
                        egui::Color32::from_rgb(38, 62, 44)
                    } else if resp.hovered() {
                        egui::Color32::from_rgb(48, 54, 66)
                    } else {
                        egui::Color32::from_rgb(30, 34, 42)
                    };
                    let border = if selected {
                        egui::Color32::from_rgb(68, 220, 100)
                    } else {
                        egui::Color32::from_rgb(56, 62, 76)
                    };
                    let arrow_col = if selected {
                        egui::Color32::from_rgb(68, 255, 100)
                    } else if resp.hovered() {
                        egui::Color32::from_rgb(220, 225, 232)
                    } else {
                        egui::Color32::from_rgb(138, 145, 158)
                    };
                    ui.painter().rect(rect, 0.0, bg, egui::Stroke::new(1.0_f32, border));
                    draw_corner_arrow(ui.painter(), rect, key, arrow_col);
                    if resp.on_hover_text(tip).clicked() {
                        *corner = key.to_string();
                        changed = true;
                    }
                }
            });
        }
    });
    changed
}

fn osc_message_layouter(
    ui: &egui::Ui,
    text: &str,
    wrap_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap_width;
    let font_id = egui::TextStyle::Body.resolve(ui.style());
    let addr_fmt = egui::TextFormat {
        font_id: font_id.clone(),
        color: ui.visuals().text_color(),
        ..Default::default()
    };
    let sep_fmt = egui::TextFormat {
        font_id: font_id.clone(),
        color: egui::Color32::from_rgb(110, 118, 132),
        ..Default::default()
    };
    let arg_fmt = egui::TextFormat {
        font_id,
        color: egui::Color32::from_rgb(230, 205, 145),
        background: egui::Color32::TRANSPARENT,
        ..Default::default()
    };

    // Keep leading whitespace + OSC address token in addr_fmt
    let lead_ws = text.find(|c: char| !c.is_whitespace()).unwrap_or(text.len());
    let addr_end = text[lead_ws..]
        .find(|c: char| c.is_whitespace() || c == '=')
        .map(|i| lead_ws + i)
        .unwrap_or(text.len());
    if addr_end > 0 {
        job.append(&text[..addr_end], 0.0, addr_fmt.clone());
    }

    // Highlight optional '=' separator as dimmed gray, and argument tokens in clean accent color
    let rest = &text[addr_end..];
    let mut idx = 0;
    let mut saw_eq = false;
    while idx < rest.len() {
        let ch = rest[idx..].chars().next().unwrap();
        if ch.is_whitespace() {
            let start = idx;
            while idx < rest.len() && rest[idx..].chars().next().unwrap().is_whitespace() {
                idx += rest[idx..].chars().next().unwrap().len_utf8();
            }
            job.append(&rest[start..idx], 0.0, addr_fmt.clone());
        } else if ch == '=' && !saw_eq {
            saw_eq = true;
            job.append(&rest[idx..idx + 1], 0.0, sep_fmt.clone());
            idx += 1;
        } else {
            let start = idx;
            let mut in_quote: Option<char> = None;
            while idx < rest.len() {
                let c = rest[idx..].chars().next().unwrap();
                match in_quote {
                    Some(q) if c == q => {
                        in_quote = None;
                        idx += c.len_utf8();
                    }
                    Some(_) => idx += c.len_utf8(),
                    None if c == '"' || c == '\'' => {
                        in_quote = Some(c);
                        idx += c.len_utf8();
                    }
                    None if c.is_whitespace() => break,
                    None => idx += c.len_utf8(),
                }
            }
            job.append(&rest[start..idx], 0.0, arg_fmt.clone());
        }
    }

    ui.fonts(|f| f.layout_job(job))
}

fn flash_alpha(last_fired_at: Option<std::time::Instant>) -> f32 {
    let Some(t) = last_fired_at else {
        return 0.0;
    };
    let elapsed = t.elapsed().as_secs_f32();
    if elapsed < 1.5 {
        (1.0 - elapsed / 1.5).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn truncate_name(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count > max_chars {
        let keep = max_chars.saturating_sub(3);
        let prefix: String = s.chars().take(keep).collect();
        format!("{prefix}...")
    } else {
        s.to_string()
    }
}

fn split_layer_prefix(s: &str) -> Option<(String, String)> {
    let rest = s.strip_prefix('L')?;
    let (num, tail) = rest.split_once(": ")?;
    if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
        Some((num.to_string(), tail.to_string()))
    } else {
        None
    }
}

fn split_purple_layer_prefix(s: &str) -> Option<(String, String)> {
    // "L<l> C<c>: <text>" (from Resolume Trigger Clip)
    if let Some(rest) = s.strip_prefix('L') {
        if let Some((lc, tail)) = rest.split_once(": ") {
            if let Some((l, c)) = lc.split_once(" C") {
                if !l.is_empty()
                    && !c.is_empty()
                    && l.chars().all(|ch| ch.is_ascii_digit())
                    && c.chars().all(|ch| ch.is_ascii_digit())
                {
                    return Some((l.to_string(), tail.to_string()));
                }
            }
        }
    }
    // "Layer <l>: <text>" or "Layer <l>" (from Resolume Clear Layer)
    if let Some(rest) = s.strip_prefix("Layer ") {
        if let Some((num, tail)) = rest.split_once(": ") {
            if !num.is_empty() && num.chars().all(|ch| ch.is_ascii_digit()) {
                return Some((num.to_string(), tail.to_string()));
            }
        } else if !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()) {
            return Some((rest.to_string(), format!("Layer {rest}")));
        }
    }
    None
}

fn parse_layer_entries(s: &str) -> Vec<(Option<(String, bool)>, String)> {
    let mut out: Vec<(Option<(String, bool)>, String)> = Vec::new();
    for part in s.split(", ") {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((num, text)) = split_layer_prefix(part) {
            out.push((Some((num, false)), text));
        } else if let Some((num, text)) = split_purple_layer_prefix(part) {
            out.push((Some((num, true)), text));
        } else if let Some(last) = out.last_mut() {
            last.1.push_str(", ");
            last.1.push_str(part);
        } else {
            out.push((None, part.to_string()));
        }
    }
    out
}

fn is_default_col_prefix(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    for pfx in ["column ", "col ", "c"] {
        if let Some(num) = lower.strip_prefix(pfx) {
            if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
                return true;
            }
        }
    }
    false
}

fn badge_width(num: &str) -> f32 {
    15.0_f32.max(num.len() as f32 * 7.0 + 6.0)
}

fn draw_layer_badge(ui: &mut egui::Ui, num: &str, purple: bool) -> egui::Response {
    let h = 15.0_f32;
    let w = badge_width(num);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    let (bg, fg) = if purple {
        (
            egui::Color32::from_rgb(96, 62, 130),
            egui::Color32::from_rgb(232, 220, 245),
        )
    } else {
        (
            egui::Color32::from_rgb(38, 106, 138),
            egui::Color32::from_rgb(215, 232, 245),
        )
    };
    ui.painter().rect_filled(rect, egui::Rounding::ZERO, bg);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        num,
        egui::FontId::proportional(10.5),
        fg,
    );
    resp
}

fn split_cue_info_prefix(info: &str) -> (Option<String>, &str) {
    match info.split_once(" — ") {
        Some((pfx, rest)) => {
            let cleaned = match parse_tc_prefix(pfx) {
                Some((_, b)) => b,
                None => pfx.trim().to_string(),
            };
            if is_default_col_prefix(&cleaned) {
                (None, rest)
            } else {
                (Some(cleaned), rest)
            }
        }
        None => (None, info),
    }
}

fn render_cue_info_fit(ui: &mut egui::Ui, info: &str, max_w: f32) {
    ui.allocate_ui_with_layout(
        egui::vec2(max_w, 22.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let box_rect = ui.max_rect();
            ui.painter().rect(
                box_rect,
                egui::Rounding::ZERO,
                egui::Color32::from_rgb(18, 21, 27),
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 46, 56)),
            );
            ui.set_clip_rect(ui.clip_rect().intersect(box_rect.shrink(1.0)));
            if info.trim().is_empty() {
                return;
            }
            ui.add_space(5.0);
            let gap = 4.0_f32;
            let text_col = egui::Color32::from_rgb(160, 190, 218);
            let pfx_col = egui::Color32::from_rgb(185, 195, 210);
            let font_id = egui::FontId::proportional(11.0);
            ui.spacing_mut().item_spacing.x = gap;

            let (col_prefix, body) = split_cue_info_prefix(info);
            let entries = parse_layer_entries(body);
            let mut used_w = 0.0_f32;
            let budget = (max_w - 10.0).max(0.0);

            if let Some(pfx) = col_prefix {
                let pfx_txt = format!("{pfx} —");
                let pw = ui.fonts(|f| f.layout_no_wrap(pfx_txt.clone(), font_id.clone(), pfx_col).size().x);
                ui.label(egui::RichText::new(pfx_txt).size(11.0).color(pfx_col));
                used_w += pw + gap;
            }

            let mut collapse_idx = entries.len();
            for (i, (layer_opt, text)) in entries.iter().enumerate() {
                let rem_badges_w: f32 = entries[i + 1..]
                    .iter()
                    .map(|(lo, _)| lo.as_ref().map(|(n, _)| badge_width(n) + gap).unwrap_or(0.0))
                    .sum();
                let sep_w = if i > 0 { 4.0_f32 } else { 0.0_f32 };
                let this_badge_w = layer_opt.as_ref().map(|(n, _)| badge_width(n) + gap).unwrap_or(0.0);
                let shown_40 = truncate_name(text, 40);
                let tw_40 = ui.fonts(|f| f.layout_no_wrap(shown_40.clone(), font_id.clone(), text_col).size().x);

                let chosen_text = if used_w + sep_w + this_badge_w + tw_40 + gap + rem_badges_w <= budget {
                    Some(shown_40)
                } else if i == 0 {
                    // Try progressively shorter label for the very first entry
                    let mut picked = None;
                    for cap in [32usize, 24, 16, 12, 8] {
                        let s = truncate_name(text, cap);
                        let tw = ui.fonts(|f| f.layout_no_wrap(s.clone(), font_id.clone(), text_col).size().x);
                        if used_w + sep_w + this_badge_w + tw + gap + rem_badges_w <= budget {
                            picked = Some(s);
                            break;
                        }
                    }
                    picked
                } else {
                    None
                };

                if let Some(shown) = chosen_text {
                    if i > 0 {
                        ui.add_space(4.0);
                        used_w += 4.0;
                    }
                    if let Some((num, purple)) = layer_opt {
                        draw_layer_badge(ui, num, *purple).on_hover_text(format!("Layer {num}: {text}"));
                        used_w += badge_width(num) + gap;
                    }
                    let tw = ui.fonts(|f| f.layout_no_wrap(shown.clone(), font_id.clone(), text_col).size().x);
                    let truncated = shown != *text;
                    let resp = ui.label(egui::RichText::new(shown).size(11.0).color(text_col));
                    if truncated {
                        resp.on_hover_text(text);
                    }
                    used_w += tw + gap;
                } else {
                    collapse_idx = i;
                    break;
                }
            }

            if collapse_idx < entries.len() {
                if collapse_idx > 0 {
                    ui.add_space(2.0);
                }
                for (layer_opt, text) in &entries[collapse_idx..] {
                    if let Some((num, purple)) = layer_opt {
                        draw_layer_badge(ui, num, *purple).on_hover_text(format!("Layer {num}: {text}"));
                    }
                }
            }
        },
    );
}

fn render_simple_cmd(ui: &mut egui::Ui, cue: &Cue, max_w: f32) {
    let res_bg = egui::Color32::from_rgb(38, 106, 138);
    let res_fg = egui::Color32::from_rgb(215, 232, 245);
    let photon_bg = egui::Color32::from_rgb(96, 62, 130);
    let photon_fg = egui::Color32::from_rgb(232, 220, 245);
    let custom_bg = egui::Color32::from_rgb(62, 66, 76);
    let custom_fg = egui::Color32::from_rgb(205, 210, 220);

    let (badge_text, badge_bg, badge_fg, detail_text, raw_cmd, is_custom) = if cue.proto == "udp" {
        let raw = cue.udp_msg.as_str();
        let trimmed = raw.trim();
        let photon_id = trimmed
            .strip_prefix("<vyv> CUE_EXEC_ID ")
            .and_then(|r| r.strip_suffix(" </vyv>"))
            .and_then(|n| n.trim().parse::<u32>().ok());
        if let Some(id) = photon_id {
            ("PHOTON", photon_bg, photon_fg, format!("Cue {id}"), raw, false)
        } else {
            ("CUSTOM", custom_bg, custom_fg, String::new(), raw, true)
        }
    } else {
        let raw = cue.address.as_str();
        let (path, args) = split_osc_command(raw);
        let mut classified: Option<(&str, egui::Color32, egui::Color32, String)> = None;
        if is_valid_resolume_trigger_arg(args) {
            if let Some(col) = extract_resolume_col(raw) {
                classified = Some(("RES", res_bg, res_fg, format!("Col {col}")));
            } else {
                let parts: Vec<&str> = path.split('/').collect();
                match parts.as_slice() {
                    ["", "composition", "layers", l, "clips", c, "connect"] => {
                        if let (Ok(layer), Ok(clip)) = (l.parse::<u32>(), c.parse::<u32>()) {
                            if layer >= 1 && clip >= 1 {
                                classified = Some(("RES", res_bg, res_fg, format!("C{clip} L{layer}")));
                            }
                        }
                    }
                    ["", "composition", "layers", l, "clear"] => {
                        if let Ok(layer) = l.parse::<u32>() {
                            if layer >= 1 {
                                classified = Some(("RES", res_bg, res_fg, format!("Clear L{layer}")));
                            }
                        }
                    }
                    _ if path == "/composition/disconnectall" => {
                        classified = Some(("RES", res_bg, res_fg, "Stop All".into()));
                    }
                    _ => {}
                }
            }
        }
        if let Some((b, bg, fg, d)) = classified {
            (b, bg, fg, d, raw, false)
        } else {
            ("CUSTOM", custom_bg, custom_fg, String::new(), raw, true)
        }
    };

    let ir = ui.allocate_ui_with_layout(
        egui::vec2(max_w, 22.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(max_w);
            ui.set_max_width(max_w);
            let box_rect = ui.max_rect();
            ui.painter().rect(
                box_rect,
                egui::Rounding::same(2.0),
                egui::Color32::from_rgb(18, 21, 27),
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 46, 56)),
            );
            ui.set_clip_rect(ui.clip_rect().intersect(box_rect.shrink(1.0)));
            ui.add_space(5.0);
            ui.spacing_mut().item_spacing.x = 6.0;

            let badge_font = egui::FontId::proportional(9.5);
            let badge_w = ui.fonts(|f| f.layout_no_wrap(badge_text.to_string(), badge_font.clone(), badge_fg).size().x) + 8.0;
            let (pill_rect, _) = ui.allocate_exact_size(egui::vec2(badge_w, 15.0), egui::Sense::hover());
            ui.painter().rect_filled(pill_rect, egui::Rounding::same(2.0), badge_bg);
            ui.painter().text(
                pill_rect.center(),
                egui::Align2::CENTER_CENTER,
                badge_text,
                badge_font,
                badge_fg,
            );

            if !detail_text.is_empty() {
                let detail_col = if is_custom {
                    egui::Color32::from_rgb(185, 192, 205)
                } else {
                    egui::Color32::from_rgb(215, 222, 232)
                };
                ui.add(
                    egui::Label::new(egui::RichText::new(&detail_text).size(11.5).color(detail_col))
                        .truncate(),
                );
            }
        },
    );
    if !raw_cmd.trim().is_empty() {
        ui.interact(ir.response.rect, ui.id().with(("simple_cmd_tip", &cue.id)), egui::Sense::hover())
            .on_hover_text(raw_cmd);
    }
}

fn render_cue_info_compact(ui: &mut egui::Ui, info: &str) {
    let (col_prefix, body) = split_cue_info_prefix(info);
    let entries = parse_layer_entries(body);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if let Some(pfx) = col_prefix {
            ui.label(
                egui::RichText::new(format!("{pfx} —"))
                    .size(11.0)
                    .color(egui::Color32::from_rgb(185, 195, 210)),
            );
        }
        if let Some((layer_opt, text)) = entries.first() {
            if let Some((num, purple)) = layer_opt {
                draw_layer_badge(ui, num, *purple).on_hover_text(format!("Layer {num}: {text}"));
            }
            let shown = truncate_name(text, 40);
            let truncated = shown != *text;
            let resp = ui.label(
                egui::RichText::new(shown)
                    .size(11.0)
                    .color(egui::Color32::from_rgb(160, 190, 218)),
            );
            if truncated {
                resp.on_hover_text(text);
            }
        }
        if entries.len() > 1 {
            ui.add_space(2.0);
            for (layer_opt, text) in &entries[1..] {
                if let Some((num, purple)) = layer_opt {
                    draw_layer_badge(ui, num, *purple).on_hover_text(format!("Layer {num}: {text}"));
                }
            }
        }
    });
}

fn on_indicator(ui: &mut egui::Ui, enabled: &mut bool, width: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click());
    let sq = egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0));
    let (fill, border) = if *enabled {
        let f = if resp.hovered() {
            egui::Color32::from_rgb(76, 230, 112)
        } else {
            egui::Color32::from_rgb(56, 200, 92)
        };
        (f, egui::Color32::from_rgb(90, 240, 125))
    } else {
        let f = if resp.hovered() {
            egui::Color32::from_rgb(58, 63, 74)
        } else {
            egui::Color32::from_rgb(42, 46, 54)
        };
        (f, egui::Color32::from_rgb(66, 72, 84))
    };
    ui.painter().rect(sq, egui::Rounding::ZERO, fill, egui::Stroke::new(1.0_f32, border));
    let tip = if *enabled { "Enabled (click to disable)" } else { "Disabled (click to enable)" };
    if resp.on_hover_text(tip).clicked() {
        *enabled = !*enabled;
        true
    } else {
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OscPreset {
    Custom,
    ResolumeColumn,
    ResolumeClip,
    ResolumeClearLayer,
    ResolumeDisconnectAll,
}

impl OscPreset {
    fn name(self) -> &'static str {
        match self {
            Self::Custom => "Custom",
            Self::ResolumeColumn => "Resolume: Trigger Column",
            Self::ResolumeClip => "Resolume: Trigger Clip",
            Self::ResolumeClearLayer => "Resolume: Clear Layer",
            Self::ResolumeDisconnectAll => "Resolume: Disconnect All",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UdpPreset {
    Custom,
    PhotonCueExec,
}

impl UdpPreset {
    fn name(self) -> &'static str {
        match self {
            Self::Custom => "Custom",
            Self::PhotonCueExec => "Photon: Execute Cue",
        }
    }
}

struct AddModal {
    open: bool,
    edit_id: Option<String>,
    is_range: bool,
    is_udp: bool,
    preset: OscPreset,
    res_layer: u32,
    res_col: u32,
    res_clip: u32,
    udp_preset: UdpPreset,
    photon_cue_id: u32,
    address: String,
    udp_msg: String,
    enabled: bool,
    time: String,
    start: String,
    end: String,
    step: String,
    err: String,
}

impl AddModal {
    fn from_cue(cue: &Cue) -> Self {
        let mut m = Self::default();
        m.open = true;
        m.edit_id = Some(cue.id.clone());
        m.is_range = false;
        m.is_udp = cue.proto == "udp";
        m.enabled = cue.enabled;
        m.time = cue.time.clone();
        m.address = cue.address.clone();
        m.udp_msg = cue.udp_msg.clone();

        if m.is_udp {
            let trimmed = cue.udp_msg.trim();
            if let Some(rest) = trimmed.strip_prefix("<vyv> CUE_EXEC_ID ") {
                if let Some(num_str) = rest.strip_suffix(" </vyv>") {
                    if let Ok(id) = num_str.trim().parse::<u32>() {
                        m.udp_preset = UdpPreset::PhotonCueExec;
                        m.photon_cue_id = id;
                    }
                }
            }
        } else {
            let (path, args) = split_osc_command(&cue.address);
            if is_valid_resolume_trigger_arg(args) {
                if let Some(col) = extract_resolume_col(&cue.address) {
                    m.preset = OscPreset::ResolumeColumn;
                    m.res_col = col;
                } else {
                    let parts: Vec<&str> = path.split('/').collect();
                    match parts.as_slice() {
                        ["", "composition", "layers", l, "clips", c, "connect"] => {
                            if let (Ok(layer), Ok(clip)) = (l.parse::<u32>(), c.parse::<u32>()) {
                                if layer >= 1 && clip >= 1 {
                                    m.preset = OscPreset::ResolumeClip;
                                    m.res_layer = layer;
                                    m.res_clip = clip;
                                }
                            }
                        }
                        ["", "composition", "layers", l, "clear"] => {
                            if let Ok(layer) = l.parse::<u32>() {
                                if layer >= 1 {
                                    m.preset = OscPreset::ResolumeClearLayer;
                                    m.res_layer = layer;
                                }
                            }
                        }
                        _ if path == "/composition/disconnectall" => {
                            m.preset = OscPreset::ResolumeDisconnectAll;
                        }
                        _ => {
                            m.preset = OscPreset::Custom;
                        }
                    }
                }
            } else {
                m.preset = OscPreset::Custom;
            }
        }

        m
    }

    fn resolved_osc(&self) -> (String, String) {
        match self.preset {
            OscPreset::Custom => (
                if self.address.trim().is_empty() { "/cue".into() } else { self.address.trim().to_string() },
                String::new(),
            ),
            OscPreset::ResolumeColumn => (
                format!("/composition/columns/{}/connect = 1", self.res_col.max(1)),
                format!("Col {}", self.res_col.max(1)),
            ),
            OscPreset::ResolumeClip => (
                format!("/composition/layers/{}/clips/{}/connect = 1", self.res_layer.max(1), self.res_clip.max(1)),
                format!("L{} C{}", self.res_layer.max(1), self.res_clip.max(1)),
            ),
            OscPreset::ResolumeClearLayer => (
                format!("/composition/layers/{}/clear = 1", self.res_layer.max(1)),
                format!("Clear L{}", self.res_layer.max(1)),
            ),
            OscPreset::ResolumeDisconnectAll => (
                "/composition/disconnectall = 1".into(),
                "Disconnect All".into(),
            ),
        }
    }

    fn resolved_udp(&self) -> (String, String) {
        match self.udp_preset {
            UdpPreset::Custom => (self.udp_msg.clone(), String::new()),
            UdpPreset::PhotonCueExec => (
                format!("<vyv> CUE_EXEC_ID {} </vyv>", self.photon_cue_id),
                format!("CUE {}", self.photon_cue_id),
            ),
        }
    }
}

impl Default for AddModal {
    fn default() -> Self {
        Self {
            open: false,
            edit_id: None,
            is_range: false,
            is_udp: false,
            preset: OscPreset::Custom,
            res_layer: 1,
            res_col: 1,
            res_clip: 1,
            udp_preset: UdpPreset::Custom,
            photon_cue_id: 0,
            address: "/cue = 1".into(),
            udp_msg: "<vyv> CUE_EXEC_ID 0 </vyv>".into(),
            enabled: true,
            time: "00:00:00:00".into(),
            start: "00:00:00:00".into(),
            end: "00:00:00:00".into(),
            step: "00:10:00:00".into(),
            err: String::new(),
        }
    }
}

struct ImportColsModal {
    open: bool,
    items: Vec<(ResolumeColumnItem, bool)>,
    total_non_empty: usize,
}

impl Default for ImportColsModal {
    fn default() -> Self {
        Self {
            open: false,
            items: Vec::new(),
            total_non_empty: 0,
        }
    }
}

#[derive(Clone)]
enum ApiStatus {
    Unknown,
    Online(String),
    Offline(String),
}

enum ResolumeFetchKind {
    Sync,
    Import,
    FetchModal,
}

struct ResolumeFetchDone {
    kind: ResolumeFetchKind,
    host: String,
    port: u16,
    result: Result<ResolumeComp, String>,
}

struct App {
    shared: Shared,
    midi_devices: Vec<String>,
    midi_out_devices: Vec<String>,
    audio_inputs: Vec<(String, u16)>,
    interfaces: Vec<NetIf>,
    cfg_edit: Cfg,
    port_str: String,
    res_port_str: String,
    udp_port_str: String,
    resolume_comp: Option<ResolumeComp>,
    res_api_status: std::sync::Arc<std::sync::Mutex<ApiStatus>>,
    res_api_last_ping: Option<std::time::Instant>,
    res_api_ping_in_flight: std::sync::Arc<std::sync::atomic::AtomicBool>,
    res_fetch_in_flight: bool,
    res_fetch_rx: Option<std::sync::mpsc::Receiver<ResolumeFetchDone>>,
    pending_tc_writes: std::collections::HashMap<u32, (String, std::time::Instant)>,
    undo_stack: Vec<Vec<Cue>>,
    add_modal: AddModal,
    import_cols_modal: ImportColsModal,
    selected_ids: std::collections::HashSet<String>,
    shift_open: bool,
    shift_delta: String,
    delete_sel_confirm: bool,
    clear_confirm: bool,
    open_menu_id: Option<String>,
    locked: bool,
    minimize_to_clock: bool,
    saved_full_pos: Option<egui::Pos2>,
    saved_full_size: Option<egui::Vec2>,
    pending_pos: Option<egui::Pos2>,
    status_err: String,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(22, 24, 29);
        visuals.extreme_bg_color = egui::Color32::from_rgb(13, 15, 19);
        visuals.widgets.noninteractive.rounding = egui::Rounding::ZERO;
        visuals.widgets.inactive.rounding = egui::Rounding::ZERO;
        visuals.widgets.hovered.rounding = egui::Rounding::ZERO;
        visuals.widgets.active.rounding = egui::Rounding::ZERO;
        visuals.window_rounding = egui::Rounding::ZERO;
        cc.egui_ctx.set_visuals(visuals);
        cc.egui_ctx.style_mut(|s| {
            s.spacing.scroll = egui::style::ScrollStyle::solid();
        });

        let shared = init_shared();
        let (midi_devices, _) = list_midi_map();
        let (midi_out_devices, _) = list_midi_out_map();
        let audio_inputs = list_audio_inputs();
        let interfaces = list_interfaces();
        let cfg_edit = shared.lock().unwrap().cfg.clone();
        if cfg_edit.always_on_top {
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        }
        let port_str = cfg_edit.port.to_string();
        let res_port_str = cfg_edit.resolume_port.to_string();
        let udp_port_str = cfg_edit.udp_port.to_string();

        Self {
            shared,
            midi_devices,
            midi_out_devices,
            audio_inputs,
            interfaces,
            cfg_edit,
            port_str,
            res_port_str,
            udp_port_str,
            resolume_comp: None,
            res_api_status: std::sync::Arc::new(std::sync::Mutex::new(ApiStatus::Unknown)),
            res_api_last_ping: None,
            res_api_ping_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            res_fetch_in_flight: false,
            res_fetch_rx: None,
            pending_tc_writes: std::collections::HashMap::new(),
            undo_stack: Vec::new(),
            add_modal: AddModal::default(),
            import_cols_modal: ImportColsModal::default(),
            selected_ids: std::collections::HashSet::new(),
            shift_open: false,
            shift_delta: "00:00:00:00".into(),
            delete_sel_confirm: false,
            clear_confirm: false,
            open_menu_id: None,
            locked: false,
            minimize_to_clock: false,
            saved_full_pos: None,
            saved_full_size: None,
            pending_pos: None,
            status_err: String::new(),
        }
    }

    fn save_cfg(&mut self) {
        self.cfg_edit.port = self.port_str.parse::<u16>().unwrap_or(8000);
        self.cfg_edit.resolume_port = self.res_port_str.parse::<u16>().unwrap_or(8080);
        self.cfg_edit.udp_port = self.udp_port_str.parse::<u16>().unwrap_or(55503);
        let payload = {
            let mut inner = self.shared.lock().unwrap();
            inner.cfg = self.cfg_edit.clone();
            inner.osc_sock = None;
            inner.udp_sock = None;
            snapshot_save_payload(&inner)
        };
        if let Some((path, json)) = payload {
            write_save_atomic(&path, &json);
        }
    }

    fn queue_resolume_tc_write(&mut self, col: u32, new_name: String) {
        if let Some(comp) = self.resolume_comp.as_mut() {
            if let Some(slot) = comp.columns.get_mut((col - 1) as usize) {
                *slot = new_name.clone();
            }
        }
        self.pending_tc_writes
            .insert(col, (new_name, std::time::Instant::now()));
    }

    fn flush_pending_tc_writes(&mut self) {
        let ready_cols: Vec<u32> = self
            .pending_tc_writes
            .iter()
            .filter(|(_, (_, t))| t.elapsed() >= Duration::from_millis(300))
            .map(|(&col, _)| col)
            .collect();
        if ready_cols.is_empty() {
            return;
        }
        let batch: Vec<(u32, String)> = ready_cols
            .into_iter()
            .filter_map(|col| self.pending_tc_writes.remove(&col).map(|(name, _)| (col, name)))
            .collect();
        if !batch.is_empty() {
            let h = self.cfg_edit.resolume_host.clone();
            let p = self.cfg_edit.resolume_port;
            std::thread::spawn(move || {
                for (col, name) in batch {
                    let _ = set_resolume_column_name(&h, p, col, &name);
                }
            });
        }
    }

    fn start_resolume_fetch(&mut self, kind: ResolumeFetchKind) {
        if self.res_fetch_in_flight {
            return;
        }
        self.save_cfg();
        self.res_fetch_in_flight = true;
        let host = self.cfg_edit.resolume_host.clone();
        let port = self.cfg_edit.resolume_port;
        let (tx, rx) = std::sync::mpsc::channel();
        self.res_fetch_rx = Some(rx);
        std::thread::spawn(move || {
            let result = fetch_resolume_comp(&host, port);
            let _ = tx.send(ResolumeFetchDone {
                kind,
                host,
                port,
                result,
            });
        });
    }

    fn trigger_resolume_ping(&mut self) {
        if self
            .res_api_ping_in_flight
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        self.res_api_last_ping = Some(std::time::Instant::now());
        let host = self.cfg_edit.resolume_host.clone();
        let port = self.cfg_edit.resolume_port;
        let status = std::sync::Arc::clone(&self.res_api_status);
        let in_flight = std::sync::Arc::clone(&self.res_api_ping_in_flight);
        std::thread::spawn(move || {
            let next = match ping_resolume_api(&host, port) {
                Ok(info) => ApiStatus::Online(info),
                Err(e) => ApiStatus::Offline(e),
            };
            if let Ok(mut slot) = status.lock() {
                *slot = next;
            }
            in_flight.store(false, std::sync::atomic::Ordering::SeqCst);
        });
    }

    fn mark_resolume_ok(&self) {
        if let Ok(mut slot) = self.res_api_status.lock() {
            if !matches!(*slot, ApiStatus::Online(_)) {
                *slot = ApiStatus::Online("Connected".into());
            }
        }
    }

    fn mark_resolume_err(&self, err: &str) {
        if let Ok(mut slot) = self.res_api_status.lock() {
            *slot = ApiStatus::Offline(err.to_string());
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(40));

        if self
            .res_api_last_ping
            .map(|t| t.elapsed() >= Duration::from_secs(5))
            .unwrap_or(true)
        {
            self.trigger_resolume_ping();
        }

        if let Some(pos) = self.pending_pos.take() {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }

        let (tc, fps, running, cur_midi, cur_midi_thru, muted, log_lines, mut cues) = {
            let inner = self.shared.lock().unwrap();
            (
                inner.tc.clone(),
                inner.fps,
                inner.running,
                inner.midi.clone().unwrap_or_default(),
                inner.midi_thru.clone().unwrap_or_default(),
                inner.muted,
                inner.log.clone(),
                inner.cues.clone(),
            )
        };
        self.flush_pending_tc_writes();
        self.selected_ids.retain(|id| cues.iter().any(|c| c.id == *id));
        let cues_before_frame = cues.clone();
        let mut cues_dirty = false;
        let mut push_undo_this_frame = false;
        let mut did_undo = false;

        // Poll async Resolume REST API fetch results
        let fetch_done = match &self.res_fetch_rx {
            Some(rx) => match rx.try_recv() {
                Ok(msg) => Some(msg),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.res_fetch_in_flight = false;
                    self.res_fetch_rx = None;
                    None
                }
            },
            None => None,
        };
        if let Some(done) = fetch_done {
            self.res_fetch_in_flight = false;
            self.res_fetch_rx = None;
            match (done.kind, done.result) {
                (ResolumeFetchKind::Import, Ok(comp)) => {
                    self.mark_resolume_ok();
                    let all_non_empty = comp.non_empty_columns();
                    let total_non_empty = all_non_empty.len();
                    let items = all_non_empty
                        .into_iter()
                        .filter(|it| {
                            !cues.iter().any(|c| c.proto != "udp" && extract_resolume_col(&c.address) == Some(it.col))
                        })
                        .map(|it| (it, true))
                        .collect();
                    self.resolume_comp = Some(comp);
                    self.import_cols_modal = ImportColsModal {
                        open: true,
                        items,
                        total_non_empty,
                    };
                    self.status_err.clear();
                }
                (ResolumeFetchKind::Import, Err(e)) => {
                    self.mark_resolume_err(&e);
                    self.status_err = format!("Resolume API: {e}");
                }
                (ResolumeFetchKind::Sync, Ok(mut comp)) => {
                    let cols = comp.columns.len();
                    let layers = comp.layers.len();
                    let mut remap_logs: Vec<String> = Vec::new();
                    let mut tc_updates: Vec<(u32, String)> = Vec::new();
                    let mut pushed_cnt = 0usize;
                    let mut cues_changed = false;
                    for c in &mut cues {
                        if c.proto == "udp" {
                            continue;
                        }
                        let before_addr = c.address.clone();
                        let before_time = c.time.clone();
                        let before_enabled = c.enabled;
                        let before_label = c.label.clone();
                        let before_info = c.info.clone();
                        let before_col_id = c.resolume_col_id.clone();

                        let old_col_opt = extract_resolume_col(&c.address);
                        if let Some(old_col) = old_col_opt {
                            let mut final_col = old_col;
                            if self.cfg_edit.resolume_smart_remap {
                                if c.resolume_col_id.is_empty() && c.info.is_empty() {
                                    c.resolume_col_id = comp.column_id_for_1based(old_col);
                                    c.info = comp.info_for_column(old_col);
                                } else if let Some((new_col, new_id, new_info)) =
                                    comp.remap_column(&c.resolume_col_id, &c.info)
                                {
                                    if new_col != old_col {
                                        let (_, args_tail) = split_osc_command(&c.address);
                                        c.address = if args_tail.is_empty() {
                                            format!("/composition/columns/{new_col}/connect")
                                        } else {
                                            format!("/composition/columns/{new_col}/connect = {args_tail}")
                                        };
                                        remap_logs.push(format!(
                                            "Remapped '{}' (Experimental): Col {} -> Col {}",
                                            c.label, old_col, new_col
                                        ));
                                    }
                                    final_col = new_col;
                                    c.resolume_col_id = new_id;
                                    c.info = new_info;
                                } else if let Some(info) = comp.info_for_osc_addr(&c.address) {
                                    c.info = info;
                                }
                            } else {
                                if let Some(info) = comp.info_for_osc_addr(&c.address) {
                                    c.info = info;
                                }
                                if c.resolume_col_id.is_empty() {
                                    c.resolume_col_id = comp.column_id_for_1based(old_col);
                                }
                            }
                            let raw_col_name = comp
                                .columns
                                .get((final_col - 1) as usize)
                                .cloned()
                                .unwrap_or_default();
                            if c.label.trim().is_empty() || c.label.contains('#') {
                                c.label = comp.label_for_column(final_col);
                            }
                            if let Some((tc, _)) = parse_tc_prefix(&raw_col_name) {
                                if c.time != tc {
                                    c.time = tc.clone();
                                    c.enabled = true;
                                    c.fired = false;
                                    remap_logs.push(format!(
                                        "Synced time from Resolume Col {}: {}",
                                        final_col, tc
                                    ));
                                }
                                let normalized = format_resolume_col_name(&tc, &raw_col_name);
                                if normalized != raw_col_name.trim() {
                                    tc_updates.push((final_col, normalized.clone()));
                                    if let Some(slot) = comp.columns.get_mut((final_col - 1) as usize) {
                                        *slot = normalized;
                                    }
                                }
                            } else if c.enabled || c.time != "00:00:00:00" {
                                let cur_for_fmt = if raw_col_name.trim().is_empty() {
                                    c.label.as_str()
                                } else {
                                    raw_col_name.as_str()
                                };
                                let new_name = format_resolume_col_name(&c.time, cur_for_fmt);
                                if new_name != raw_col_name.trim() {
                                    tc_updates.push((final_col, new_name.clone()));
                                    if let Some(slot) = comp.columns.get_mut((final_col - 1) as usize) {
                                        *slot = new_name;
                                    }
                                    pushed_cnt += 1;
                                }
                            }
                        } else {
                            c.resolume_col_id.clear();
                            c.info = comp.info_for_osc_addr(&c.address).unwrap_or_default();
                        }

                        if c.address != before_addr
                            || c.time != before_time
                            || c.enabled != before_enabled
                            || c.label != before_label
                            || c.info != before_info
                            || c.resolume_col_id != before_col_id
                        {
                            cues_changed = true;
                        }
                    }
                    if !tc_updates.is_empty() {
                        let h = done.host;
                        let p = done.port;
                        std::thread::spawn(move || {
                            for (col, norm) in tc_updates {
                                let _ = set_resolume_column_name(&h, p, col, &norm);
                            }
                        });
                    }
                    self.resolume_comp = Some(comp);
                    cues_dirty = true;
                    if cues_changed {
                        push_undo_this_frame = true;
                    }
                    self.status_err.clear();
                    let mut inner = self.shared.lock().unwrap();
                    for line in remap_logs {
                        push_log(&mut inner, line);
                    }
                    if pushed_cnt > 0 {
                        push_log(&mut inner, format!("Wrote /TC to {pushed_cnt} Resolume column(s)"));
                    }
                    push_log(&mut inner, format!("Resolume synced ({cols} cols, {layers} layers)"));
                    self.mark_resolume_ok();
                }
                (ResolumeFetchKind::Sync, Err(e)) => {
                    self.mark_resolume_err(&e);
                    self.status_err = format!("Resolume API: {e}");
                }
                (ResolumeFetchKind::FetchModal, Ok(comp)) => {
                    self.mark_resolume_ok();
                    self.resolume_comp = Some(comp);
                    self.add_modal.err.clear();
                }
                (ResolumeFetchKind::FetchModal, Err(e)) => {
                    self.mark_resolume_err(&e);
                    self.add_modal.err = format!("Resolume API: {e}");
                }
            }
        }

        // Global Undo shortcut (Cmd/Ctrl+Z)
        let undo_shortcut = !self.locked
            && !self.undo_stack.is_empty()
            && !ctx.wants_keyboard_input()
            && ctx.input(|i| i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::Z));
        if undo_shortcut {
            if let Some(prev) = self.undo_stack.pop() {
                cues = prev;
                cues_dirty = true;
                did_undo = true;
                if let Ok(mut inner) = self.shared.lock() {
                    push_log(&mut inner, "Undo: restored cues".into());
                }
            }
        }

        if self.minimize_to_clock {
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(egui::Color32::from_rgb(22, 24, 29)).inner_margin(egui::Margin::symmetric(10.0, 8.0)))
                .show(ctx, |ui| {
                    let tc_color = if running {
                        egui::Color32::from_rgb(68, 255, 68)
                    } else {
                        egui::Color32::from_rgb(136, 136, 136)
                    };
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(&tc).size(38.0).strong().monospace().color(tc_color));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if corner_picker(ui, &mut self.cfg_edit.mini_corner) {
                                move_to_corner(ctx, &self.cfg_edit.mini_corner);
                                self.save_cfg();
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let mute_btn = if muted {
                            egui::Button::new(egui::RichText::new("MUTED").strong().color(egui::Color32::WHITE))
                                .fill(egui::Color32::from_rgb(122, 34, 34))
                                .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(204, 68, 68)))
                        } else {
                            egui::Button::new("Mute")
                        };
                        if ui.add_sized([58.0, 20.0], mute_btn).clicked() {
                            let mut inner = self.shared.lock().unwrap();
                            inner.muted = !muted;
                            let m = inner.muted;
                            push_log(&mut inner, if m { "Output MUTED".into() } else { "Output UNMUTED".into() });
                        }
                        if ui.checkbox(&mut self.cfg_edit.always_on_top, "On Top").changed() {
                            let lvl = if self.cfg_edit.always_on_top {
                                egui::WindowLevel::AlwaysOnTop
                            } else {
                                egui::WindowLevel::Normal
                            };
                            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(lvl));
                            self.save_cfg();
                        }
                        ui.label(egui::RichText::new(format!("{fps} fps")).size(11.0).color(egui::Color32::GRAY));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Full UI").clicked() {
                                self.minimize_to_clock = false;
                                self.pending_pos = restore_full_window(ctx, self.saved_full_pos, self.saved_full_size);
                            }
                        });
                    });
                });
            return;
        }

        // Top sticky header
        egui::TopBottomPanel::top("sticky_hdr")
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(22, 24, 29))
                    .inner_margin(egui::Margin::symmetric(18.0, 10.0))
                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(43, 47, 58))),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        let tc_color = if running {
                            egui::Color32::from_rgb(68, 255, 68)
                        } else {
                            egui::Color32::from_rgb(136, 136, 136)
                        };
                        ui.label(egui::RichText::new(&tc).size(48.0).strong().monospace().color(tc_color));
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {} fps",
                                    if running { "Running" } else { "Stopped" },
                                    fps
                                ))
                                .size(12.0)
                                .color(egui::Color32::GRAY),
                            );
                            if !self.status_err.is_empty() {
                                ui.label(egui::RichText::new("·").size(12.0).color(egui::Color32::GRAY));
                                let err_max_w = (ctx.screen_rect().width() - 480.0).max(140.0);
                                ui.allocate_ui_with_layout(
                                    egui::vec2(err_max_w, 16.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(&self.status_err)
                                                    .size(12.0)
                                                    .color(egui::Color32::from_rgb(255, 100, 100)),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(&self.status_err);
                                    },
                                );
                            }
                        });
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mute_btn = if muted {
                            egui::Button::new(egui::RichText::new("MUTED").strong().color(egui::Color32::WHITE))
                                .fill(egui::Color32::from_rgb(122, 34, 34))
                                .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(204, 68, 68)))
                        } else {
                            egui::Button::new("Mute Output")
                        };
                        if ui.add_sized([92.0, 22.0], mute_btn).clicked() {
                            let mut inner = self.shared.lock().unwrap();
                            inner.muted = !muted;
                            let m = inner.muted;
                            push_log(&mut inner, if m { "Output MUTED".into() } else { "Output UNMUTED".into() });
                        }

                        let lock_btn = if self.locked {
                            egui::Button::new(egui::RichText::new("LOCKED").strong().color(egui::Color32::WHITE))
                                .fill(egui::Color32::from_rgb(122, 86, 24))
                                .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(218, 165, 60)))
                        } else {
                            egui::Button::new("Lock")
                        };
                        if ui
                            .add_sized([68.0, 22.0], lock_btn)
                            .on_hover_text("Show Mode: lock editing of cues, timecodes, and settings")
                            .clicked()
                        {
                            self.locked = !self.locked;
                            if self.locked {
                                self.add_modal.open = false;
                                self.add_modal.edit_id = None;
                                self.import_cols_modal.open = false;
                                self.shift_open = false;
                                self.delete_sel_confirm = false;
                                self.clear_confirm = false;
                                self.open_menu_id = None;
                            }
                            let mut inner = self.shared.lock().unwrap();
                            push_log(&mut inner, if self.locked { "UI LOCKED (Show Mode)".into() } else { "UI UNLOCKED".into() });
                        }

                        if ui.button("Mini").clicked() {
                            let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
                            if let Some(r) = outer {
                                self.saved_full_pos = Some(r.min);
                            }
                            if let Some(r) = inner {
                                self.saved_full_size = Some(r.size());
                            }
                            self.minimize_to_clock = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(MINI_MIN_SIZE));
                            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(MINI_SIZE));
                            self.pending_pos = move_to_corner(ctx, &self.cfg_edit.mini_corner);
                        }

                        ui.menu_button("Settings", |ui| {
                            if ui.checkbox(&mut self.cfg_edit.always_on_top, "Always on Top").changed() {
                                let lvl = if self.cfg_edit.always_on_top {
                                    egui::WindowLevel::AlwaysOnTop
                                } else {
                                    egui::WindowLevel::Normal
                                };
                                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(lvl));
                                self.save_cfg();
                            }

                            if ui
                                .checkbox(&mut self.cfg_edit.simple_mode, "Simple Mode")
                                .on_hover_text("Show compact badges instead of raw OSC/UDP commands")
                                .changed()
                            {
                                self.save_cfg();
                            }

                            ui.separator();

                            if ui.button("Export JSON").clicked() {
                                ui.close_menu();
                                if let Some(path) = rfd::FileDialog::new()
                                    .set_file_name("mtc-to-osc.json")
                                    .add_filter("JSON", &["json"])
                                    .save_file()
                                {
                                    let json = {
                                        let inner = self.shared.lock().unwrap();
                                        serde_json::to_string_pretty(&SaveFile {
                                            cues: inner.cues.clone(),
                                            cfg: inner.cfg.clone(),
                                        })
                                    };
                                    match json {
                                        Ok(txt) => {
                                            if let Err(e) = fs::write(&path, txt) {
                                                self.status_err = format!("Export error: {e}");
                                            }
                                        }
                                        Err(e) => self.status_err = format!("Export error: {e}"),
                                    }
                                }
                            }

                            if ui.add_enabled(!self.locked, egui::Button::new("Import JSON")).clicked() {
                                ui.close_menu();
                                if let Some(path) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file() {
                                    match fs::read_to_string(&path)
                                        .map_err(|e| e.to_string())
                                        .and_then(|s| serde_json::from_str::<SaveFile>(&s).map_err(|e| e.to_string()))
                                    {
                                        Ok(sf) => {
                                            let (imp_on_top, imp_src, imp_midi, imp_ltc, imp_ch, imp_thru, payload) = {
                                                let mut inner = self.shared.lock().unwrap();
                                                inner.cfg = sf.cfg.clone();
                                                inner.cues = sf.cues.into_iter().map(|mut c| {
                                                    normalize_osc_cue(&mut c);
                                                    c.fired = false;
                                                    c.frames_calc = parse_tc(&c.time, inner.fps);
                                                    c
                                                }).collect();
                                                inner.osc_sock = None;
                                                inner.udp_sock = None;
                                                let payload = snapshot_save_payload(&inner);
                                                (
                                                    sf.cfg.always_on_top,
                                                    sf.cfg.tc_source.clone(),
                                                    sf.cfg.midi.clone(),
                                                    sf.cfg.ltc_device.clone(),
                                                    sf.cfg.ltc_channel,
                                                    sf.cfg.midi_thru.clone(),
                                                    payload,
                                                )
                                            };
                                            if let Some((p, json)) = payload {
                                                write_save_atomic(&p, &json);
                                            }
                                            self.undo_stack.push(cues_before_frame.clone());
                                            if self.undo_stack.len() > 30 {
                                                let drain = self.undo_stack.len() - 30;
                                                self.undo_stack.drain(0..drain);
                                            }
                                            self.cfg_edit = sf.cfg;
                                            self.port_str = self.cfg_edit.port.to_string();
                                            self.res_port_str = self.cfg_edit.resolume_port.to_string();
                                            self.udp_port_str = self.cfg_edit.udp_port.to_string();
                                            let lvl = if imp_on_top {
                                                egui::WindowLevel::AlwaysOnTop
                                            } else {
                                                egui::WindowLevel::Normal
                                            };
                                            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(lvl));
                                            if imp_src == "ltc" {
                                                let _ = open_midi_internal(&self.shared, "");
                                                self.audio_inputs = list_audio_inputs();
                                                let _ = open_ltc_internal(&self.shared, &imp_ltc, imp_ch);
                                            } else {
                                                stop_ltc_internal(&self.shared);
                                                let _ = open_midi_internal(&self.shared, &imp_midi);
                                            }
                                            let _ = open_midi_thru_internal(&self.shared, &imp_thru);
                                            self.status_err.clear();
                                        }
                                        Err(e) => self.status_err = format!("Import error: {e}"),
                                    }
                                }
                            }
                        });
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(egui::Color32::from_rgb(22, 24, 29)).inner_margin(16.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                    .show(ui, |ui| {
                    let content_w = (ui.available_width() - 6.0).max(400.0);
                    let card_inner_w = (content_w - 22.0).max(360.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(content_w, 0.0),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                    ui.set_width(content_w);
                    ui.set_max_width(content_w);
                    // MIDI / Timecode
                    ui.add_enabled_ui(!self.locked, |ui| {
                        egui::Frame::none()
                            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 46, 55)))
                            .inner_margin(10.0)
                            .show(ui, |ui| {
                                ui.set_width(card_inner_w);
                                let narrow = content_w < if self.cfg_edit.tc_source == "ltc" { 910.0 } else { 780.0 };
                                let render_part1 = |this: &mut App, ui: &mut egui::Ui| {
                                    ui.label("Source:");
                                    let is_ltc = this.cfg_edit.tc_source == "ltc";
                                    if ui.selectable_label(!is_ltc, "MTC").clicked() && is_ltc {
                                        this.cfg_edit.tc_source = "mtc".into();
                                        stop_ltc_internal(&this.shared);
                                        if let Err(e) = open_midi_internal(&this.shared, &this.cfg_edit.midi) {
                                            this.status_err = e;
                                        } else {
                                            this.status_err.clear();
                                        }
                                        this.save_cfg();
                                    }
                                    if ui.selectable_label(is_ltc, "LTC").clicked() && !is_ltc {
                                        this.cfg_edit.tc_source = "ltc".into();
                                        let _ = open_midi_internal(&this.shared, "");
                                        this.audio_inputs = list_audio_inputs();
                                        if !this.cfg_edit.ltc_device.is_empty() {
                                            if let Err(e) = open_ltc_internal(
                                                &this.shared,
                                                &this.cfg_edit.ltc_device,
                                                this.cfg_edit.ltc_channel,
                                            ) {
                                                this.status_err = e;
                                            } else {
                                                this.status_err.clear();
                                            }
                                        } else {
                                            this.status_err.clear();
                                        }
                                        this.save_cfg();
                                    }

                                    ui.add_space(10.0);
                                    let is_ltc = this.cfg_edit.tc_source == "ltc";
                                    if is_ltc {
                                        ui.label("Audio In:");
                                        let cur_ltc = this.cfg_edit.ltc_device.clone();
                                        let sel_label = if cur_ltc.is_empty() { "— none —" } else { cur_ltc.as_str() };
                                        let mut picked_ltc: Option<String> = None;
                                        egui::ComboBox::from_id_salt("ltc_cb")
                                            .width(160.0)
                                            .selected_text(sel_label)
                                            .show_ui(ui, |ui| {
                                                if ui.selectable_label(cur_ltc.is_empty(), "— none —").clicked() {
                                                    picked_ltc = Some(String::new());
                                                }
                                                for (d, _) in &this.audio_inputs {
                                                    if ui.selectable_label(cur_ltc == *d, d).clicked() {
                                                        picked_ltc = Some(d.clone());
                                                    }
                                                }
                                            });
                                        if let Some(name) = picked_ltc {
                                            let max_ch = this
                                                .audio_inputs
                                                .iter()
                                                .find(|(n, _)| n == &name)
                                                .map(|(_, c)| *c)
                                                .unwrap_or(2)
                                                .max(1);
                                            let clamped_ch = this.cfg_edit.ltc_channel.clamp(1, max_ch);
                                            match open_ltc_internal(&this.shared, &name, clamped_ch) {
                                                Ok(()) => {
                                                    this.cfg_edit.ltc_device = name;
                                                    this.cfg_edit.ltc_channel = clamped_ch;
                                                    this.save_cfg();
                                                    this.status_err.clear();
                                                }
                                                Err(e) => this.status_err = e,
                                            }
                                        }

                                        let max_ch = this
                                            .audio_inputs
                                            .iter()
                                            .find(|(n, _)| n == &this.cfg_edit.ltc_device)
                                            .map(|(_, c)| *c)
                                            .unwrap_or(2)
                                            .max(1);
                                        let ch_label = |ch: u16| -> String {
                                            match ch {
                                                1 => "Ch 1 (L)".into(),
                                                2 => "Ch 2 (R)".into(),
                                                _ => format!("Ch {ch}"),
                                            }
                                        };
                                        let cur_ch = this.cfg_edit.ltc_channel.clamp(1, max_ch);
                                        let mut picked_ch: Option<u16> = None;
                                        egui::ComboBox::from_id_salt("ltc_ch_cb")
                                            .width(74.0)
                                            .selected_text(ch_label(cur_ch))
                                            .show_ui(ui, |ui| {
                                                for ch in 1..=max_ch {
                                                    if ui.selectable_label(cur_ch == ch, ch_label(ch)).clicked() {
                                                        picked_ch = Some(ch);
                                                    }
                                                }
                                            });
                                        if let Some(ch) = picked_ch {
                                            this.cfg_edit.ltc_channel = ch;
                                            if !this.cfg_edit.ltc_device.is_empty() {
                                                if let Err(e) = open_ltc_internal(&this.shared, &this.cfg_edit.ltc_device, ch) {
                                                    this.status_err = e;
                                                } else {
                                                    this.status_err.clear();
                                                }
                                            }
                                            this.save_cfg();
                                        }

                                        // Compact VU signal level meter
                                        let level_bits = this.shared.lock().unwrap().ltc_level.load(std::sync::atomic::Ordering::Relaxed);
                                        let level = f32::from_bits(level_bits).clamp(0.0, 1.0);
                                        let (vu_rect, vu_resp) = ui.allocate_exact_size(egui::vec2(48.0, 14.0), egui::Sense::hover());
                                        ui.painter().rect(
                                            vu_rect,
                                            egui::Rounding::ZERO,
                                            egui::Color32::from_rgb(13, 15, 19),
                                            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(48, 53, 64)),
                                        );
                                        let fill_frac = level.sqrt().clamp(0.0, 1.0);
                                        if fill_frac > 0.01 {
                                            let inner = vu_rect.shrink(2.0);
                                            let bar_w = inner.width() * fill_frac;
                                            let bar_col = if level >= 0.92 {
                                                egui::Color32::from_rgb(230, 72, 72)
                                            } else if level >= 0.7 {
                                                egui::Color32::from_rgb(230, 190, 60)
                                            } else {
                                                egui::Color32::from_rgb(64, 210, 96)
                                            };
                                            let bar_rect = egui::Rect::from_min_size(inner.min, egui::vec2(bar_w, inner.height()));
                                            ui.painter().rect_filled(bar_rect, egui::Rounding::ZERO, bar_col);
                                        }
                                        let vu_tip = if level > 0.0001 {
                                            format!("LTC Signal: {:.1} dBFS", 20.0 * level.log10())
                                        } else {
                                            "LTC Signal: No signal".into()
                                        };
                                        vu_resp.on_hover_text(vu_tip);
                                    } else {
                                        ui.label("MTC Device:");
                                        let sel_label = if cur_midi.is_empty() { "— none —" } else { &cur_midi };
                                        let mut picked: Option<String> = None;
                                        egui::ComboBox::from_id_salt("midi_cb")
                                            .width(160.0)
                                            .selected_text(sel_label)
                                            .show_ui(ui, |ui| {
                                                if ui.selectable_label(cur_midi.is_empty(), "— none —").clicked() {
                                                    picked = Some(String::new());
                                                }
                                                for d in &this.midi_devices {
                                                    if ui.selectable_label(cur_midi == *d, d).clicked() {
                                                        picked = Some(d.clone());
                                                    }
                                                }
                                            });
                                        if let Some(name) = picked {
                                            match open_midi_internal(&this.shared, &name) {
                                                Ok(()) => {
                                                    if !name.is_empty() && this.cfg_edit.midi_thru == name {
                                                        this.cfg_edit.midi_thru.clear();
                                                    }
                                                    this.cfg_edit.midi = name;
                                                    this.save_cfg();
                                                    this.status_err.clear();
                                                }
                                                Err(e) => this.status_err = e,
                                            }
                                        }
                                    }
                                    if ui.button("Refresh").on_hover_text("Refresh MIDI and audio devices").clicked() {
                                        this.midi_devices = list_midi_map().0;
                                        this.midi_out_devices = list_midi_out_map().0;
                                        this.audio_inputs = list_audio_inputs();
                                    }
                                };

                                let render_part2 = |this: &mut App, ui: &mut egui::Ui| {
                                    let is_ltc = this.cfg_edit.tc_source == "ltc";
                                    let thru_hdr = ui.label("MIDI Thru:");
                                    if is_ltc {
                                        thru_hdr.on_hover_text("Converts incoming LTC to MTC on this MIDI output");
                                    }
                                    let thru_label = if cur_midi_thru.is_empty() { "— none —" } else { &cur_midi_thru };
                                    let mut picked_thru: Option<String> = None;
                                    egui::ComboBox::from_id_salt("midi_thru_cb")
                                        .width(160.0)
                                        .selected_text(thru_label)
                                        .show_ui(ui, |ui| {
                                            if ui.selectable_label(cur_midi_thru.is_empty(), "— none —").clicked() {
                                                picked_thru = Some(String::new());
                                            }
                                            for d in &this.midi_out_devices {
                                                let is_loop = !is_ltc && !cur_midi.is_empty() && cur_midi == *d;
                                                let resp = ui
                                                    .add_enabled(
                                                        !is_loop,
                                                        egui::SelectableLabel::new(cur_midi_thru == *d, d),
                                                    )
                                                    .on_disabled_hover_text("Same port as MTC Device (would cause MIDI loop)");
                                                if !is_loop && resp.clicked() {
                                                    picked_thru = Some(d.clone());
                                                }
                                            }
                                        });
                                    if let Some(name) = picked_thru {
                                        match open_midi_thru_internal(&this.shared, &name) {
                                            Ok(()) => {
                                                this.cfg_edit.midi_thru = name;
                                                this.save_cfg();
                                                this.status_err.clear();
                                            }
                                            Err(e) => this.status_err = e,
                                        }
                                    }

                                    ui.add_space(14.0);
                                    ui.label("Offset:");
                                    let mut off_val = this.cfg_edit.offset.clone();
                                    if tc_widget(ui, "offset", &mut off_val, true, fps) {
                                        this.cfg_edit.offset = off_val;
                                        this.save_cfg();
                                    }
                                };

                                let row_w = ui.available_width();
                                if narrow {
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(row_w, 24.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            render_part1(self, ui);
                                        },
                                    );
                                    ui.add_space(4.0);
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(row_w, 26.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            render_part2(self, ui);
                                        },
                                    );
                                } else {
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(row_w, 26.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            render_part1(self, ui);
                                            ui.add_space(10.0);
                                            render_part2(self, ui);
                                        },
                                    );
                                }
                            });

                    ui.add_space(8.0);

                    // OSC, UDP, and Resolume API side-by-side
                    ui.columns(3, |cols| {
                        let col_inner_w = (cols[0].available_width() - 22.0).max(120.0);
                        // OSC
                        egui::Frame::none()
                            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 46, 55)))
                            .inner_margin(10.0)
                            .show(&mut cols[0], |ui| {
                                let w = col_inner_w;
                                ui.set_width(w);
                                ui.set_min_height(84.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.label(egui::RichText::new("OSC").size(12.0).color(egui::Color32::GRAY));
                                });
                                ui.add_space(4.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.label("Interface:");
                                    let cur_name = self.interfaces.iter().find(|i| i.ip == self.cfg_edit.iface).map(|i| i.name.as_str()).unwrap_or(&self.cfg_edit.iface);
                                    let mut new_if: Option<String> = None;
                                    let cb_w = (ui.available_width() - 4.0).max(80.0);
                                    egui::ComboBox::from_id_salt("osc_if")
                                        .width(cb_w)
                                        .selected_text(cur_name)
                                        .show_ui(ui, |ui| {
                                            for iface in &self.interfaces {
                                                if ui.selectable_label(self.cfg_edit.iface == iface.ip, &iface.name).clicked() {
                                                    new_if = Some(iface.ip.clone());
                                                }
                                            }
                                        });
                                    if let Some(ip) = new_if {
                                        self.cfg_edit.iface = ip.clone();
                                        sync_host_subnet(&ip, &mut self.cfg_edit.host);
                                        self.save_cfg();
                                    }
                                });
                                ui.add_space(4.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.label("Host:");
                                    let host_w = (ui.available_width() - 102.0).clamp(70.0, 135.0);
                                    if ui.add_sized([host_w, 22.0], egui::TextEdit::singleline(&mut self.cfg_edit.host)).lost_focus() {
                                        self.save_cfg();
                                    }
                                    ui.label("Port:");
                                    if ui.add_sized([56.0, 22.0], egui::TextEdit::singleline(&mut self.port_str)).lost_focus() {
                                        self.save_cfg();
                                    }
                                });
                            });

                        // UDP
                        egui::Frame::none()
                            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 46, 55)))
                            .inner_margin(10.0)
                            .show(&mut cols[1], |ui| {
                                let w = col_inner_w;
                                ui.set_width(w);
                                ui.set_min_height(84.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.label(egui::RichText::new("UDP").size(12.0).color(egui::Color32::GRAY));
                                });
                                ui.add_space(4.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.label("Interface:");
                                    let cur_name = self.interfaces.iter().find(|i| i.ip == self.cfg_edit.udp_iface).map(|i| i.name.as_str()).unwrap_or(&self.cfg_edit.udp_iface);
                                    let mut new_if: Option<String> = None;
                                    let cb_w = (ui.available_width() - 4.0).max(80.0);
                                    egui::ComboBox::from_id_salt("udp_if")
                                        .width(cb_w)
                                        .selected_text(cur_name)
                                        .show_ui(ui, |ui| {
                                            for iface in &self.interfaces {
                                                if ui.selectable_label(self.cfg_edit.udp_iface == iface.ip, &iface.name).clicked() {
                                                    new_if = Some(iface.ip.clone());
                                                }
                                            }
                                        });
                                    if let Some(ip) = new_if {
                                        self.cfg_edit.udp_iface = ip.clone();
                                        sync_host_subnet(&ip, &mut self.cfg_edit.udp_host);
                                        self.save_cfg();
                                    }
                                });
                                ui.add_space(4.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.label("Host:");
                                    let host_w = (ui.available_width() - 102.0).clamp(70.0, 135.0);
                                    if ui.add_sized([host_w, 22.0], egui::TextEdit::singleline(&mut self.cfg_edit.udp_host)).lost_focus() {
                                        self.save_cfg();
                                    }
                                    ui.label("Port:");
                                    if ui.add_sized([56.0, 22.0], egui::TextEdit::singleline(&mut self.udp_port_str)).lost_focus() {
                                        self.save_cfg();
                                    }
                                });
                            });

                        // Resolume API
                        egui::Frame::none()
                            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 46, 55)))
                            .inner_margin(10.0)
                            .show(&mut cols[2], |ui| {
                                let w = col_inner_w;
                                ui.set_width(w);
                                ui.set_min_height(84.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    let api_status = self.res_api_status.lock().unwrap().clone();
                                    let (sq_fill, sq_border, sq_tip) = match api_status {
                                        ApiStatus::Online(info) => (
                                            egui::Color32::from_rgb(56, 200, 92),
                                            egui::Color32::from_rgb(90, 240, 125),
                                            format!("Resolume API: Online ({info})"),
                                        ),
                                        ApiStatus::Offline(err) => (
                                            egui::Color32::from_rgb(200, 56, 56),
                                            egui::Color32::from_rgb(240, 95, 95),
                                            format!("Resolume API: Offline ({err})"),
                                        ),
                                        ApiStatus::Unknown => (
                                            egui::Color32::from_rgb(58, 63, 74),
                                            egui::Color32::from_rgb(86, 92, 106),
                                            "Resolume API: Checking...".to_string(),
                                        ),
                                    };
                                    let (sq_rect, sq_resp) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                                    ui.painter().rect(
                                        sq_rect,
                                        egui::Rounding::ZERO,
                                        sq_fill,
                                        egui::Stroke::new(1.0_f32, sq_border),
                                    );
                                    sq_resp.on_hover_text(sq_tip);
                                    ui.add_space(2.0);
                                    ui.label(egui::RichText::new("Resolume API").size(12.0).color(egui::Color32::GRAY));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let imp_lbl = if self.res_fetch_in_flight { "Import..." } else { "Import" };
                                        if ui
                                            .add_enabled(!self.res_fetch_in_flight, egui::Button::new(imp_lbl))
                                            .on_hover_text("Fetch non-empty columns from Resolume and create cues")
                                            .clicked()
                                        {
                                            self.start_resolume_fetch(ResolumeFetchKind::Import);
                                        }
                                        let sync_lbl = if self.res_fetch_in_flight { "Sync..." } else { "Sync" };
                                        if ui
                                            .add_enabled(!self.res_fetch_in_flight, egui::Button::new(sync_lbl))
                                            .on_hover_text("Sync clips, column names, and /TC with Resolume REST API (pulls /TC from Resolume, or writes /TC when missing)")
                                            .clicked()
                                        {
                                            self.start_resolume_fetch(ResolumeFetchKind::Sync);
                                        }
                                    });
                                });
                                ui.add_space(4.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.label("Host:");
                                    let host_w = (ui.available_width() - 4.0).max(80.0);
                                    if ui.add_sized([host_w, 22.0], egui::TextEdit::singleline(&mut self.cfg_edit.resolume_host)).lost_focus() {
                                        self.save_cfg();
                                        self.trigger_resolume_ping();
                                    }
                                });
                                ui.add_space(4.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.label("Port:");
                                    if ui.add_sized([56.0, 22.0], egui::TextEdit::singleline(&mut self.res_port_str)).lost_focus() {
                                        self.save_cfg();
                                        self.trigger_resolume_ping();
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui
                                            .checkbox(&mut self.cfg_edit.resolume_smart_remap, "Auto-remap")
                                            .on_hover_text("Experimental: when columns are inserted, deleted, or moved in Resolume, Sync automatically updates cue column numbers by persistent Column ID or unique clip list.")
                                            .changed()
                                        {
                                            self.save_cfg();
                                        }
                                    });
                                });
                            });
                    });
                    });

                    ui.add_space(10.0);

                    // Cues
                    egui::Frame::none()
                        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 46, 55)))
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.set_width(card_inner_w);
                            let osc_indices: Vec<usize> = cues.iter().enumerate().filter(|(_, c)| c.proto != "udp").map(|(i, _)| i).collect();
                            let udp_indices: Vec<usize> = cues.iter().enumerate().filter(|(_, c)| c.proto == "udp").map(|(i, _)| i).collect();

                            let mut action_dup: Option<usize> = None;
                            let mut action_del: Option<usize> = None;
                            let mut action_test: Option<Cue> = None;
                            let mut action_edit: Option<usize> = None;

                            let avail = (card_inner_w - 2.0).max(360.0);
                            let sel_w = 20.0;
                            let on_w = 22.0;
                            let tc_w = 124.0;
                            let act_w = 32.0;
                            let gap = 6.0;
                            let fixed_w = sel_w + on_w + tc_w + act_w + gap * 5.0;
                            let flex = (avail - fixed_w).max(260.0);
                            let (addr_w, lbl_w) = if self.cfg_edit.simple_mode {
                                let aw = 124.0_f32.min(flex * 0.45);
                                (aw, (flex - aw).max(120.0))
                            } else {
                                (flex * 0.32, flex * 0.68)
                            };

                            ui.label(egui::RichText::new(format!("OSC Cues ({})", osc_indices.len())).size(12.0).color(egui::Color32::GRAY));
                            if !osc_indices.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = gap;
                                    ui.add_sized([on_w, 18.0], egui::Label::new(egui::RichText::new("On").size(12.0).color(egui::Color32::GRAY)));
                                    ui.add_sized([tc_w, 18.0], egui::Label::new(egui::RichText::new("Time (HH:MM:SS:FF)").size(12.0).color(egui::Color32::GRAY)));
                                    ui.add_sized(
                                        [addr_w, 18.0],
                                        egui::Label::new(
                                            egui::RichText::new(if self.cfg_edit.simple_mode { "Command" } else { "OSC Message" })
                                                .size(12.0)
                                                .color(egui::Color32::GRAY),
                                        ),
                                    );
                                    ui.add_sized([lbl_w, 18.0], egui::Label::new(egui::RichText::new("Info").size(12.0).color(egui::Color32::GRAY)));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let mut all_osc = osc_indices.iter().all(|&i| self.selected_ids.contains(&cues[i].id));
                                        if ui.add_enabled(!self.locked, egui::Checkbox::without_text(&mut all_osc)).on_hover_text("Select all OSC cues").changed() {
                                            for &i in &osc_indices {
                                                if all_osc {
                                                    self.selected_ids.insert(cues[i].id.clone());
                                                } else {
                                                    self.selected_ids.remove(&cues[i].id);
                                                }
                                            }
                                        }
                                    });
                                });

                                for idx in osc_indices {
                                    let id_str = cues[idx].id.clone();
                                    let alpha = flash_alpha(cues[idx].last_fired_at);
                                    let row_fill = if alpha > 0.0 {
                                        egui::Color32::from_rgba_unmultiplied(46, 180, 82, (alpha * 95.0) as u8)
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    };
                                    let row_stroke = egui::Stroke::new(
                                        1.0_f32,
                                        if alpha > 0.0 {
                                            egui::Color32::from_rgba_unmultiplied(68, 220, 100, (alpha * 160.0) as u8)
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        },
                                    );
                                    egui::Frame::none()
                                        .fill(row_fill)
                                        .stroke(row_stroke)
                                        .inner_margin(egui::Margin::symmetric(0.0, 1.0))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = gap;
                                                if ui.add_enabled_ui(!self.locked, |ui| on_indicator(ui, &mut cues[idx].enabled, on_w)).inner {
                                                    push_undo_this_frame = true;
                                                    cues_dirty = true;
                                                }
                                                ui.allocate_ui_with_layout(egui::vec2(tc_w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                    ui.add_enabled_ui(!self.locked, |ui| {
                                                        if tc_widget(ui, &id_str, &mut cues[idx].time, false, fps) {
                                                            push_undo_this_frame = true;
                                                            cues_dirty = true;
                                                            if let Some(col) = extract_resolume_col(&cues[idx].address) {
                                                                let cur_name = self
                                                                    .resolume_comp
                                                                    .as_ref()
                                                                    .and_then(|comp| comp.columns.get((col - 1) as usize))
                                                                    .map(|s| s.as_str())
                                                                    .unwrap_or(&cues[idx].label);
                                                                let new_name = format_resolume_col_name(&cues[idx].time, cur_name);
                                                                self.queue_resolume_tc_write(col, new_name);
                                                            }
                                                        }
                                                    });
                                                });
                                                if self.cfg_edit.simple_mode {
                                                    render_simple_cmd(ui, &cues[idx], addr_w);
                                                } else {
                                                    let mut osc_layouter = |ui: &egui::Ui, s: &str, wrap_w: f32| osc_message_layouter(ui, s, wrap_w);
                                                    let addr_resp = ui.add_enabled(
                                                        !self.locked,
                                                        egui::TextEdit::singleline(&mut cues[idx].address)
                                                            .hint_text("/cue = 1")
                                                            .layouter(&mut osc_layouter)
                                                            .desired_width(addr_w),
                                                    );
                                                    let orig_id = egui::Id::new((&id_str, "osc_orig_addr"));
                                                    if addr_resp.gained_focus() {
                                                        let (a, args) = split_osc_command(&cues[idx].address);
                                                        let orig_cmd = cues[idx].address.clone();
                                                        ui.ctx().data_mut(|d| d.insert_temp(orig_id, orig_cmd));
                                                        let editable = if args.is_empty() {
                                                            a.to_string()
                                                        } else {
                                                            format!("{a} {args}")
                                                        };
                                                        if cues[idx].address != editable {
                                                            cues[idx].address = editable;
                                                            cues_dirty = true;
                                                        }
                                                    }
                                                    if addr_resp.changed() {
                                                        cues_dirty = true;
                                                    }
                                                    if addr_resp.lost_focus() {
                                                        normalize_osc_cue(&mut cues[idx]);
                                                        let orig_opt = ui.ctx().data(|d| d.get_temp::<String>(orig_id));
                                                        ui.ctx().data_mut(|d| d.remove::<String>(orig_id));
                                                        if orig_opt.as_deref() != Some(cues[idx].address.as_str()) {
                                                            push_undo_this_frame = true;
                                                            if let Some(col) = extract_resolume_col(&cues[idx].address) {
                                                                if let Some(comp) = &self.resolume_comp {
                                                                    cues[idx].info = comp.info_for_column(col);
                                                                    cues[idx].resolume_col_id = comp.column_id_for_1based(col);
                                                                } else {
                                                                    cues[idx].info.clear();
                                                                    cues[idx].resolume_col_id.clear();
                                                                }
                                                            } else {
                                                                cues[idx].resolume_col_id.clear();
                                                                cues[idx].info = self
                                                                    .resolume_comp
                                                                    .as_ref()
                                                                    .and_then(|comp| comp.info_for_osc_addr(&cues[idx].address))
                                                                    .unwrap_or_default();
                                                            }
                                                        }
                                                        cues_dirty = true;
                                                    }
                                                }
                                                render_cue_info_fit(ui, &cues[idx].info, lbl_w);
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    let mut is_sel = self.selected_ids.contains(&id_str);
                                                    if ui.add_enabled_ui(!self.locked, |ui| ui.add_sized([sel_w, 22.0], egui::Checkbox::without_text(&mut is_sel))).inner.changed() {
                                                        if is_sel {
                                                            self.selected_ids.insert(id_str.clone());
                                                        } else {
                                                            self.selected_ids.remove(&id_str);
                                                        }
                                                    }
                                                    let btn_resp = ui.button("...");
                                                    let is_open = self.open_menu_id.as_deref() == Some(id_str.as_str());
                                                    if btn_resp.clicked() {
                                                        self.open_menu_id = if is_open { None } else { Some(id_str.clone()) };
                                                    }
                                                    if self.open_menu_id.as_deref() == Some(id_str.as_str()) {
                                                        if !ui.clip_rect().intersects(btn_resp.rect) {
                                                            self.open_menu_id = None;
                                                        } else {
                                                            let screen_bottom = ui.ctx().screen_rect().bottom();
                                                            let menu_y = if btn_resp.rect.bottom() + 112.0 > screen_bottom {
                                                                (btn_resp.rect.top() - 108.0).max(8.0)
                                                            } else {
                                                                btn_resp.rect.bottom() + 2.0
                                                            };
                                                            let menu_pos = egui::pos2(
                                                                (btn_resp.rect.right() - 84.0).max(8.0),
                                                                menu_y,
                                                            );
                                                            let menu_resp = egui::Area::new(egui::Id::new(("cue_menu", &id_str)))
                                                                .order(egui::Order::Foreground)
                                                                .fixed_pos(menu_pos)
                                                                .show(ui.ctx(), |ui| {
                                                                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                                                                        ui.set_min_width(76.0);
                                                                        if ui.button("Test").clicked() {
                                                                            action_test = Some(cues[idx].clone());
                                                                            self.open_menu_id = None;
                                                                        }
                                                                        if ui.add_enabled(!self.locked, egui::Button::new("Edit")).clicked() {
                                                                            action_edit = Some(idx);
                                                                            self.open_menu_id = None;
                                                                        }
                                                                        if ui.add_enabled(!self.locked, egui::Button::new("Duplicate")).clicked() {
                                                                            action_dup = Some(idx);
                                                                            self.open_menu_id = None;
                                                                        }
                                                                        if ui.add_enabled(!self.locked, egui::Button::new(egui::RichText::new("Delete").color(egui::Color32::from_rgb(255, 110, 110)))).clicked() {
                                                                            action_del = Some(idx);
                                                                            self.open_menu_id = None;
                                                                        }
                                                                    });
                                                                });
                                                            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                                                            if esc || (menu_resp.response.clicked_elsewhere() && !btn_resp.clicked()) {
                                                                self.open_menu_id = None;
                                                            }
                                                        }
                                                    }
                                                });
                                            });
                                        });
                                    ui.add_space(2.0);
                                }
                            }

                            ui.add_space(10.0);
                            ui.label(egui::RichText::new(format!("UDP Cues ({})", udp_indices.len())).size(12.0).color(egui::Color32::GRAY));
                            if !udp_indices.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = gap;
                                    ui.add_sized([on_w, 18.0], egui::Label::new(egui::RichText::new("On").size(12.0).color(egui::Color32::GRAY)));
                                    ui.add_sized([tc_w, 18.0], egui::Label::new(egui::RichText::new("Time (HH:MM:SS:FF)").size(12.0).color(egui::Color32::GRAY)));
                                    ui.add_sized(
                                        [addr_w, 18.0],
                                        egui::Label::new(
                                            egui::RichText::new(if self.cfg_edit.simple_mode { "Command" } else { "UDP Message" })
                                                .size(12.0)
                                                .color(egui::Color32::GRAY),
                                        ),
                                    );
                                    ui.add_sized([lbl_w, 18.0], egui::Label::new(egui::RichText::new("Info").size(12.0).color(egui::Color32::GRAY)));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let mut all_udp = udp_indices.iter().all(|&i| self.selected_ids.contains(&cues[i].id));
                                        if ui.add_enabled(!self.locked, egui::Checkbox::without_text(&mut all_udp)).on_hover_text("Select all UDP cues").changed() {
                                            for &i in &udp_indices {
                                                if all_udp {
                                                    self.selected_ids.insert(cues[i].id.clone());
                                                } else {
                                                    self.selected_ids.remove(&cues[i].id);
                                                }
                                            }
                                        }
                                    });
                                });

                                for idx in udp_indices {
                                    let id_str = cues[idx].id.clone();
                                    let alpha = flash_alpha(cues[idx].last_fired_at);
                                    let row_fill = if alpha > 0.0 {
                                        egui::Color32::from_rgba_unmultiplied(46, 180, 82, (alpha * 95.0) as u8)
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    };
                                    let row_stroke = egui::Stroke::new(
                                        1.0_f32,
                                        if alpha > 0.0 {
                                            egui::Color32::from_rgba_unmultiplied(68, 220, 100, (alpha * 160.0) as u8)
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        },
                                    );
                                    egui::Frame::none()
                                        .fill(row_fill)
                                        .stroke(row_stroke)
                                        .inner_margin(egui::Margin::symmetric(0.0, 1.0))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = gap;
                                                if ui.add_enabled_ui(!self.locked, |ui| on_indicator(ui, &mut cues[idx].enabled, on_w)).inner {
                                                    push_undo_this_frame = true;
                                                    cues_dirty = true;
                                                }
                                                ui.allocate_ui_with_layout(egui::vec2(tc_w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                                    ui.add_enabled_ui(!self.locked, |ui| {
                                                        if tc_widget(ui, &id_str, &mut cues[idx].time, false, fps) {
                                                            push_undo_this_frame = true;
                                                            cues_dirty = true;
                                                        }
                                                    });
                                                });
                                                if self.cfg_edit.simple_mode {
                                                    render_simple_cmd(ui, &cues[idx], addr_w);
                                                } else {
                                                    let udp_resp = ui.add_enabled(
                                                        !self.locked,
                                                        egui::TextEdit::singleline(&mut cues[idx].udp_msg).desired_width(addr_w),
                                                    );
                                                    let udp_orig_id = egui::Id::new((&id_str, "udp_orig_msg"));
                                                    if udp_resp.gained_focus() {
                                                        let orig_msg = cues[idx].udp_msg.clone();
                                                        ui.ctx().data_mut(|d| d.insert_temp(udp_orig_id, orig_msg));
                                                    }
                                                    if udp_resp.changed() {
                                                        cues_dirty = true;
                                                    }
                                                    if udp_resp.lost_focus() {
                                                        let orig_opt = ui.ctx().data(|d| d.get_temp::<String>(udp_orig_id));
                                                        ui.ctx().data_mut(|d| d.remove::<String>(udp_orig_id));
                                                        if orig_opt.as_deref() != Some(cues[idx].udp_msg.as_str()) {
                                                            push_undo_this_frame = true;
                                                        }
                                                        cues_dirty = true;
                                                    }
                                                }
                                                render_cue_info_fit(ui, &cues[idx].info, lbl_w);
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    let mut is_sel = self.selected_ids.contains(&id_str);
                                                    if ui.add_enabled_ui(!self.locked, |ui| ui.add_sized([sel_w, 22.0], egui::Checkbox::without_text(&mut is_sel))).inner.changed() {
                                                        if is_sel {
                                                            self.selected_ids.insert(id_str.clone());
                                                        } else {
                                                            self.selected_ids.remove(&id_str);
                                                        }
                                                    }
                                                    let btn_resp = ui.button("...");
                                                    let is_open = self.open_menu_id.as_deref() == Some(id_str.as_str());
                                                    if btn_resp.clicked() {
                                                        self.open_menu_id = if is_open { None } else { Some(id_str.clone()) };
                                                    }
                                                    if self.open_menu_id.as_deref() == Some(id_str.as_str()) {
                                                        if !ui.clip_rect().intersects(btn_resp.rect) {
                                                            self.open_menu_id = None;
                                                        } else {
                                                            let screen_bottom = ui.ctx().screen_rect().bottom();
                                                            let menu_y = if btn_resp.rect.bottom() + 112.0 > screen_bottom {
                                                                (btn_resp.rect.top() - 108.0).max(8.0)
                                                            } else {
                                                                btn_resp.rect.bottom() + 2.0
                                                            };
                                                            let menu_pos = egui::pos2(
                                                                (btn_resp.rect.right() - 84.0).max(8.0),
                                                                menu_y,
                                                            );
                                                            let menu_resp = egui::Area::new(egui::Id::new(("cue_menu", &id_str)))
                                                                .order(egui::Order::Foreground)
                                                                .fixed_pos(menu_pos)
                                                                .show(ui.ctx(), |ui| {
                                                                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                                                                        ui.set_min_width(76.0);
                                                                        if ui.button("Test").clicked() {
                                                                            action_test = Some(cues[idx].clone());
                                                                            self.open_menu_id = None;
                                                                        }
                                                                        if ui.add_enabled(!self.locked, egui::Button::new("Edit")).clicked() {
                                                                            action_edit = Some(idx);
                                                                            self.open_menu_id = None;
                                                                        }
                                                                        if ui.add_enabled(!self.locked, egui::Button::new("Duplicate")).clicked() {
                                                                            action_dup = Some(idx);
                                                                            self.open_menu_id = None;
                                                                        }
                                                                        if ui.add_enabled(!self.locked, egui::Button::new(egui::RichText::new("Delete").color(egui::Color32::from_rgb(255, 110, 110)))).clicked() {
                                                                            action_del = Some(idx);
                                                                            self.open_menu_id = None;
                                                                        }
                                                                    });
                                                                });
                                                            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                                                            if esc || (menu_resp.response.clicked_elsewhere() && !btn_resp.clicked()) {
                                                                self.open_menu_id = None;
                                                            }
                                                        }
                                                    }
                                                });
                                            });
                                        });
                                    ui.add_space(2.0);
                                }
                            }

                            if let Some(cue) = action_test {
                                let mut inner = self.shared.lock().unwrap();
                                let now = std::time::Instant::now();
                                if let Some(slot) = inner.cues.iter_mut().find(|c| c.id == cue.id) {
                                    slot.last_fired_at = Some(now);
                                }
                                fire_cue(&mut inner, &cue);
                            }
                            if let Some(idx) = action_edit {
                                self.add_modal = AddModal::from_cue(&cues[idx]);
                            }
                            if let Some(idx) = action_dup {
                                push_undo_this_frame = true;
                                let mut copy = cues[idx].clone();
                                copy.id = new_id();
                                copy.fired = false;
                                copy.last_fired_at = None;
                                cues.insert(idx + 1, copy);
                                cues_dirty = true;
                            }
                            if let Some(idx) = action_del {
                                push_undo_this_frame = true;
                                cues.remove(idx);
                                cues_dirty = true;
                            }

                            ui.add_space(10.0);
                            ui.add_enabled_ui(!self.locked, |ui| {
                                ui.horizontal(|ui| {
                                    if ui.button("Add").clicked() {
                                        self.add_modal = AddModal { open: true, ..Default::default() };
                                    }
                                    if ui.button("Sort by Time").clicked() {
                                        push_undo_this_frame = true;
                                        let f = fps;
                                        cues.sort_by_key(|c| parse_tc(&c.time, f));
                                        cues_dirty = true;
                                    }
                                    if ui.button("Clear").clicked() && !cues.is_empty() {
                                        self.clear_confirm = true;
                                    }
                                    if ui
                                        .add_enabled(!self.undo_stack.is_empty(), egui::Button::new("Undo"))
                                        .on_hover_text("Undo last cue change (Cmd/Ctrl+Z)")
                                        .clicked()
                                    {
                                        if let Some(prev) = self.undo_stack.pop() {
                                            cues = prev;
                                            cues_dirty = true;
                                            did_undo = true;
                                            if let Ok(mut inner) = self.shared.lock() {
                                                push_log(&mut inner, "Undo: restored cues".into());
                                            }
                                        }
                                    }
                                    if !self.selected_ids.is_empty() {
                                        ui.add_space(12.0);
                                        if ui.button(format!("Shift Selected ({})", self.selected_ids.len())).clicked() {
                                            self.shift_open = true;
                                        }
                                        if ui.button(egui::RichText::new("Delete Selected").color(egui::Color32::from_rgb(255, 110, 110))).clicked() {
                                            self.delete_sel_confirm = true;
                                        }
                                        if ui.button("Deselect").clicked() {
                                            self.selected_ids.clear();
                                        }
                                    }
                                });
                            });
                        });

                    ui.add_space(10.0);

                    // Log header + box
                    ui.allocate_ui_with_layout(
                        egui::vec2(content_w, 22.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(egui::RichText::new("Log").size(12.0).color(egui::Color32::GRAY));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Clear Log").clicked() {
                                    self.shared.lock().unwrap().log.clear();
                                }
                            });
                        },
                    );
                    egui::Frame::none()
                        .fill(egui::Color32::from_rgb(13, 15, 19))
                        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(38, 42, 51)))
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.set_width((content_w - 18.0).max(360.0));
                            egui::ScrollArea::vertical()
                                .id_salt("log_scroll")
                                .max_height(140.0)
                                .auto_shrink([false, false])
                                .stick_to_bottom(true)
                                .show(ui, |ui| {
                                    ui.set_min_height(120.0);
                                    for line in &log_lines {
                                        ui.label(egui::RichText::new(line).monospace().size(12.0));
                                    }
                                });
                        });
                        },
                    );
                });
            });

        // New / Edit Cue Modal
        if self.add_modal.open {
            let mut open = self.add_modal.open;
            let is_edit = self.add_modal.edit_id.is_some();
            if is_edit {
                self.add_modal.is_range = false;
            }
            let win_title = if is_edit { "Edit Cue" } else { "New Cue" };
            egui::Window::new(win_title)
                .id(egui::Id::new("cue_modal_win"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .min_width(450.0)
                .max_width(450.0)
                .show(ctx, |ui| {
                    ui.set_width(450.0);
                    if is_edit {
                        ui.label(
                            egui::RichText::new(if self.add_modal.is_udp { "UDP Cue" } else { "OSC Cue" })
                                .size(12.0)
                                .color(egui::Color32::GRAY),
                        );
                    } else {
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.add_modal.is_range, false, "Single Cue");
                            ui.selectable_value(&mut self.add_modal.is_range, true, "Range");
                            ui.add_space(12.0);
                            ui.selectable_value(&mut self.add_modal.is_udp, false, "OSC");
                            ui.selectable_value(&mut self.add_modal.is_udp, true, "UDP");
                        });
                    }
                    ui.add_space(6.0);
                    egui::Grid::new("add_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                        if self.add_modal.is_udp {
                            ui.label("Preset:");
                            egui::ComboBox::from_id_salt("udp_preset_cb")
                                .width(210.0)
                                .selected_text(self.add_modal.udp_preset.name())
                                .show_ui(ui, |ui| {
                                    for p in [UdpPreset::Custom, UdpPreset::PhotonCueExec] {
                                        ui.selectable_value(&mut self.add_modal.udp_preset, p, p.name());
                                    }
                                });
                            ui.end_row();

                            match self.add_modal.udp_preset {
                                UdpPreset::Custom => {
                                    ui.label("UDP Message:");
                                    ui.add(egui::TextEdit::singleline(&mut self.add_modal.udp_msg).desired_width(320.0));
                                    ui.end_row();
                                }
                                UdpPreset::PhotonCueExec => {
                                    ui.label("Cue ID:");
                                    ui.add(egui::DragValue::new(&mut self.add_modal.photon_cue_id).range(0..=9999));
                                    ui.end_row();
                                    let (preview_msg, _) = self.add_modal.resolved_udp();
                                    ui.label("UDP Preview:");
                                    ui.label(
                                        egui::RichText::new(preview_msg)
                                            .monospace()
                                            .size(11.0)
                                            .color(egui::Color32::GRAY),
                                    );
                                    ui.end_row();
                                }
                            }
                        } else {
                            ui.label("Preset:");
                            ui.horizontal(|ui| {
                                egui::ComboBox::from_id_salt("osc_preset_cb")
                                    .width(210.0)
                                    .selected_text(self.add_modal.preset.name())
                                    .show_ui(ui, |ui| {
                                        for p in [
                                            OscPreset::Custom,
                                            OscPreset::ResolumeColumn,
                                            OscPreset::ResolumeClip,
                                            OscPreset::ResolumeClearLayer,
                                            OscPreset::ResolumeDisconnectAll,
                                        ] {
                                            ui.selectable_value(&mut self.add_modal.preset, p, p.name());
                                        }
                                    });
                                let fetch_lbl = if self.res_fetch_in_flight { "..." } else { "Fetch" };
                                if self.add_modal.preset != OscPreset::Custom
                                    && ui
                                        .add_enabled(!self.res_fetch_in_flight, egui::Button::new(fetch_lbl))
                                        .on_hover_text("Fetch names from Resolume REST API")
                                        .clicked()
                                {
                                    self.start_resolume_fetch(ResolumeFetchKind::FetchModal);
                                }
                            });
                            ui.end_row();

                            match self.add_modal.preset {
                                OscPreset::Custom => {
                                    ui.label("OSC Message:");
                                    let mut osc_layouter = |ui: &egui::Ui, s: &str, wrap_w: f32| osc_message_layouter(ui, s, wrap_w);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut self.add_modal.address)
                                            .hint_text("/cue = 1 0.5")
                                            .desired_width(320.0)
                                            .layouter(&mut osc_layouter),
                                    );
                                    if resp.gained_focus() {
                                        let (a, args) = split_osc_command(&self.add_modal.address);
                                        let editable = if args.is_empty() {
                                            a.to_string()
                                        } else {
                                            format!("{a} {args}")
                                        };
                                        if self.add_modal.address != editable {
                                            self.add_modal.address = editable;
                                        }
                                    }
                                    if resp.lost_focus() {
                                        let (a, args) = split_osc_command(&self.add_modal.address);
                                        self.add_modal.address = if args.is_empty() {
                                            a.to_string()
                                        } else {
                                            format!("{a} = {args}")
                                        };
                                    }
                                    ui.end_row();
                                }
                                OscPreset::ResolumeColumn => {
                                    ui.label("Column #:");
                                    ui.add(egui::DragValue::new(&mut self.add_modal.res_col).range(1..=999));
                                    ui.end_row();
                                }
                                OscPreset::ResolumeClip => {
                                    ui.label("Layer #:");
                                    ui.add(egui::DragValue::new(&mut self.add_modal.res_layer).range(1..=999));
                                    ui.end_row();
                                    ui.label("Clip #:");
                                    ui.add(egui::DragValue::new(&mut self.add_modal.res_clip).range(1..=999));
                                    ui.end_row();
                                }
                                OscPreset::ResolumeClearLayer => {
                                    ui.label("Layer #:");
                                    ui.add(egui::DragValue::new(&mut self.add_modal.res_layer).range(1..=999));
                                    ui.end_row();
                                }
                                OscPreset::ResolumeDisconnectAll => {}
                            }
                            if self.add_modal.preset != OscPreset::Custom {
                                let (preview_addr, _) = self.add_modal.resolved_osc();
                                ui.label("OSC Preview:");
                                ui.allocate_ui_with_layout(
                                    egui::vec2(320.0, 18.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(&preview_addr)
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(egui::Color32::GRAY),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(&preview_addr);
                                    },
                                );
                                ui.end_row();
                                ui.label("Resolume Info:");
                                let res_info = self
                                    .resolume_comp
                                    .as_ref()
                                    .and_then(|comp| comp.info_for_osc_addr(&preview_addr))
                                    .unwrap_or_default();
                                if !res_info.is_empty() {
                                    render_cue_info_fit(ui, &res_info, 320.0);
                                } else {
                                    let placeholder = if self.resolume_comp.is_some() {
                                        "Empty"
                                    } else {
                                        "Not synced (click Fetch)"
                                    };
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(320.0, 22.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new(placeholder)
                                                    .size(11.0)
                                                    .color(egui::Color32::from_rgb(100, 106, 118)),
                                            );
                                        },
                                    );
                                }
                                ui.end_row();
                            }
                        }
                        ui.label("Enabled:");
                        ui.checkbox(&mut self.add_modal.enabled, "");
                        ui.end_row();

                        if !self.add_modal.is_range {
                            ui.label("Time:");
                            tc_widget(ui, "add_time", &mut self.add_modal.time, false, fps);
                            ui.end_row();
                        } else {
                            ui.label("Start Time:");
                            tc_widget(ui, "add_start", &mut self.add_modal.start, false, fps);
                            ui.end_row();

                            ui.label("End Time:");
                            tc_widget(ui, "add_end", &mut self.add_modal.end, false, fps);
                            ui.end_row();

                            ui.label("Step:");
                            tc_widget(ui, "add_step", &mut self.add_modal.step, false, fps);
                            ui.end_row();
                        }
                    });

                    let mut range_calc: Option<(i64, i64, i64, i64)> = None;
                    let mut range_err: Option<String> = None;
                    let mut range_msg: Option<String> = None;
                    if self.add_modal.is_range {
                        let nom = fps.round() as i64;
                        let st = parse_tc(&self.add_modal.start, fps);
                        let en = parse_tc(&self.add_modal.end, fps);
                        let sp = parse_tc(&self.add_modal.step, fps);
                        if sp <= 0 {
                            range_err = Some("Step must be > 0".into());
                        } else if en < st {
                            range_err = Some("End Time must be >= Start Time".into());
                        } else {
                            let count = (en - st) / sp + 1;
                            if count > 2000 {
                                range_err = Some(format!("Too many cues ({count}, max 2000)"));
                            } else {
                                range_msg = Some(format!("Will add {count} cue(s)"));
                                range_calc = Some((nom, st, en, sp));
                            }
                        }
                    }

                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 18.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            if let Some(err) = &range_err {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(err)
                                            .size(12.0)
                                            .color(egui::Color32::from_rgb(255, 100, 100)),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(err);
                            } else if !self.add_modal.err.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&self.add_modal.err)
                                            .size(12.0)
                                            .color(egui::Color32::from_rgb(255, 100, 100)),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&self.add_modal.err);
                            } else if let Some(msg) = &range_msg {
                                ui.label(egui::RichText::new(msg).size(12.0).color(egui::Color32::GRAY));
                            }
                        },
                    );

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            self.add_modal.open = false;
                            self.add_modal.edit_id = None;
                        }
                        if ui.button(if is_edit { "Save" } else { "Create" }).clicked() {
                            let proto = if self.add_modal.is_udp { "udp" } else { "osc" };
                            let (osc_addr, auto_lbl) = self.add_modal.resolved_osc();
                            let (udp_msg, udp_auto_lbl) = self.add_modal.resolved_udp();
                            let lbl = if self.add_modal.is_udp {
                                udp_auto_lbl
                            } else {
                                auto_lbl
                            };
                            let base_info = if !self.add_modal.is_udp {
                                self.resolume_comp
                                    .as_ref()
                                    .and_then(|comp| comp.info_for_osc_addr(&osc_addr))
                                    .unwrap_or_default()
                            } else {
                                String::new()
                            };
                            let base_col_id = if !self.add_modal.is_udp {
                                extract_resolume_col(&osc_addr)
                                    .and_then(|col| {
                                        self.resolume_comp
                                            .as_ref()
                                            .map(|comp| comp.column_id_for_1based(col))
                                    })
                                    .unwrap_or_default()
                            } else {
                                String::new()
                            };
                            let mut base = Cue {
                                id: String::new(),
                                proto: proto.into(),
                                time: String::new(),
                                label: lbl,
                                address: osc_addr,
                                args: String::new(),
                                udp_msg,
                                info: base_info,
                                resolume_col_id: base_col_id,
                                enabled: self.add_modal.enabled,
                                fired: false,
                                frames_calc: 0,
                                last_fired_at: None,
                            };
                            normalize_osc_cue(&mut base);
                            if let Some(edit_id) = self.add_modal.edit_id.clone() {
                                if let Some(slot) = cues.iter_mut().find(|c| c.id == edit_id) {
                                    let old_time = slot.time.clone();
                                    let old_addr = slot.address.clone();
                                    let old_col = extract_resolume_col(&slot.address);
                                    slot.enabled = base.enabled;
                                    slot.time = self.add_modal.time.clone();
                                    if !self.add_modal.is_udp {
                                        slot.address = base.address;
                                        slot.args = base.args;
                                        if !base.label.is_empty() {
                                            slot.label = base.label;
                                        }
                                        if self.resolume_comp.is_some() || slot.address != old_addr {
                                            slot.info = base.info;
                                            slot.resolume_col_id = base.resolume_col_id;
                                        }
                                        if let Some(col) = extract_resolume_col(&slot.address) {
                                            if slot.time != old_time || old_col != Some(col) {
                                                let cur_name = self
                                                    .resolume_comp
                                                    .as_ref()
                                                    .and_then(|comp| comp.columns.get((col - 1) as usize))
                                                    .map(|s| s.as_str())
                                                    .unwrap_or(&slot.label);
                                                let new_name = format_resolume_col_name(&slot.time, cur_name);
                                                self.queue_resolume_tc_write(col, new_name);
                                            }
                                        }
                                    } else {
                                        slot.udp_msg = base.udp_msg;
                                        if !base.label.is_empty() {
                                            slot.label = base.label;
                                        }
                                    }
                                    push_undo_this_frame = true;
                                    cues_dirty = true;
                                }
                                self.add_modal.open = false;
                                self.add_modal.edit_id = None;
                            } else if !self.add_modal.is_range {
                                let mut c = base;
                                c.id = new_id();
                                c.time = self.add_modal.time.clone();
                                if c.proto != "udp" {
                                    if let Some(col) = extract_resolume_col(&c.address) {
                                        let cur_name = self
                                            .resolume_comp
                                            .as_ref()
                                            .and_then(|comp| comp.columns.get((col - 1) as usize))
                                            .map(|s| s.as_str())
                                            .unwrap_or(&c.label);
                                        let new_name = format_resolume_col_name(&c.time, cur_name);
                                        self.queue_resolume_tc_write(col, new_name);
                                    }
                                }
                                cues.push(c);
                                push_undo_this_frame = true;
                                cues_dirty = true;
                                self.add_modal.open = false;
                            } else if let Some((nom, st, en, sp)) = range_calc {
                                let mut t = st;
                                let mut n = 0u32;
                                while t <= en {
                                    let mut c = base.clone();
                                    c.id = format!("{}_{n}", new_id());
                                    c.time = fmt_frames(t, nom);
                                    cues.push(c);
                                    t += sp;
                                    n += 1;
                                }
                                push_undo_this_frame = true;
                                cues_dirty = true;
                                self.add_modal.open = false;
                            }
                        }
                    });
                });
            if !open {
                self.add_modal.open = false;
                self.add_modal.edit_id = None;
            }
        }

        // Shift Selected Cues Modal
        if self.shift_open {
            egui::Window::new("Shift Selected Cues")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(format!("Shift {} selected cue(s) by:", self.selected_ids.len()));
                    ui.add_space(4.0);
                    tc_widget(ui, "shift_delta", &mut self.shift_delta, true, fps);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            self.shift_open = false;
                        }
                        if ui.button("Apply").clicked() {
                            let delta = parse_offset(&self.shift_delta, fps);
                            let nom = fps.round() as i64;
                            let mut count = 0usize;
                            for c in &mut cues {
                                if self.selected_ids.contains(&c.id) {
                                    let new_f = (parse_tc(&c.time, fps) + delta).max(0);
                                    c.time = fmt_frames(new_f, nom);
                                    c.fired = false;
                                    if c.proto != "udp" {
                                        if let Some(col) = extract_resolume_col(&c.address) {
                                            let cur_name = self
                                                .resolume_comp
                                                .as_ref()
                                                .and_then(|comp| comp.columns.get((col - 1) as usize))
                                                .map(|s| s.as_str())
                                                .unwrap_or(&c.label);
                                            let new_name = format_resolume_col_name(&c.time, cur_name);
                                            self.queue_resolume_tc_write(col, new_name);
                                        }
                                    }
                                    count += 1;
                                }
                            }
                            if count > 0 {
                                push_undo_this_frame = true;
                                cues_dirty = true;
                                let mut inner = self.shared.lock().unwrap();
                                push_log(&mut inner, format!("Shifted {count} cue(s) by {}", self.shift_delta));
                            }
                            self.shift_open = false;
                        }
                    });
                });
        }

        // Import Resolume Columns Modal
        if self.import_cols_modal.open {
            let mut open = self.import_cols_modal.open;
            egui::Window::new("Import Resolume Columns")
                .open(&mut open)
                .collapsible(false)
                .resizable(true)
                .default_size([560.0, 380.0])
                .min_width(480.0)
                .show(ctx, |ui| {
                    if self.import_cols_modal.items.is_empty() {
                        ui.set_min_width(460.0);
                        if self.import_cols_modal.total_non_empty == 0 {
                            ui.label("No non-empty columns found in Resolume composition.");
                        } else {
                            ui.label(format!(
                                "All {} non-empty column(s) are already in cues.",
                                self.import_cols_modal.total_non_empty
                            ));
                        }
                        ui.add_space(8.0);
                        if ui.button("Close").clicked() {
                            self.import_cols_modal.open = false;
                        }
                    } else {
                        let new_count = self.import_cols_modal.items.len();
                        let total = self.import_cols_modal.total_non_empty;
                        ui.horizontal(|ui| {
                            if ui.button("Select All").clicked() {
                                for (_, checked) in &mut self.import_cols_modal.items {
                                    *checked = true;
                                }
                            }
                            if ui.button("Deselect All").clicked() {
                                for (_, checked) in &mut self.import_cols_modal.items {
                                    *checked = false;
                                }
                            }
                            ui.add_space(8.0);
                            let count_txt = if new_count < total {
                                format!("{new_count} new of {total} non-empty column(s)")
                            } else {
                                format!("Found {total} non-empty column(s)")
                            };
                            ui.label(
                                egui::RichText::new(count_txt)
                                    .size(12.0)
                                    .color(egui::Color32::GRAY),
                            );
                        });
                        ui.add_space(6.0);
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for (item, checked) in &mut self.import_cols_modal.items {
                                ui.horizontal(|ui| {
                                    ui.checkbox(checked, "");
                                    ui.label(egui::RichText::new(format!("Col {}", item.col)).strong());
                                    if let Some(tc) = &item.parsed_tc {
                                        ui.label(
                                            egui::RichText::new(format!("/{tc}"))
                                                .size(11.0)
                                                .monospace()
                                                .color(egui::Color32::from_rgb(68, 220, 100)),
                                        );
                                    }
                                    if item.label != format!("Col {}", item.col) && item.label != format!("C{}", item.col) {
                                        ui.label(&item.label);
                                    }
                                    render_cue_info_compact(ui, &item.info);
                                });
                            }
                        });
                        let to_add = self
                            .import_cols_modal
                            .items
                            .iter()
                            .filter(|(_, checked)| *checked)
                            .count();
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").clicked() {
                                self.import_cols_modal.open = false;
                            }
                            if ui.add_sized([92.0, 22.0], egui::Button::new(format!("Import ({to_add})"))).clicked() {
                                let mut added = 0usize;
                                for (item, checked) in &self.import_cols_modal.items {
                                    if !*checked {
                                        continue;
                                    }
                                    let addr = format!("/composition/columns/{}/connect = 1", item.col);
                                    let (cue_time, cue_enabled) = if let Some(tc) = &item.parsed_tc {
                                        let normalized = format_resolume_col_name(tc, &item.raw_name);
                                        if normalized != item.raw_name.trim() {
                                            let h = self.cfg_edit.resolume_host.clone();
                                            let p = self.cfg_edit.resolume_port;
                                            let col = item.col;
                                            std::thread::spawn(move || {
                                                let _ = set_resolume_column_name(&h, p, col, &normalized);
                                            });
                                        }
                                        (tc.clone(), true)
                                    } else {
                                        ("00:00:00:00".into(), false)
                                    };
                                    cues.push(Cue {
                                        id: format!("{}_{}", new_id(), item.col),
                                        proto: "osc".into(),
                                        time: cue_time,
                                        label: item.label.clone(),
                                        address: addr,
                                        args: String::new(),
                                        udp_msg: String::new(),
                                        info: item.info.clone(),
                                        resolume_col_id: item.col_id.clone(),
                                        enabled: cue_enabled,
                                        fired: false,
                                        frames_calc: 0,
                                        last_fired_at: None,
                                    });
                                    added += 1;
                                }
                                if added > 0 {
                                    push_undo_this_frame = true;
                                    cues_dirty = true;
                                    let mut inner = self.shared.lock().unwrap();
                                    push_log(&mut inner, format!("Imported {added} Resolume column(s)"));
                                }
                                self.import_cols_modal.open = false;
                            }
                        });
                    }
                });
            if !open {
                self.import_cols_modal.open = false;
            }
        }

        // Delete Selected Confirmation Modal
        if self.delete_sel_confirm {
            if self.selected_ids.is_empty() {
                self.delete_sel_confirm = false;
            } else {
                egui::Window::new("Delete Selected Cues")
                    .collapsible(false)
                    .resizable(false)
                    .show(ctx, |ui| {
                        ui.label(format!("Delete {} selected cue(s)?", self.selected_ids.len()));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").clicked() {
                                self.delete_sel_confirm = false;
                            }
                            if ui.button(egui::RichText::new("Delete").color(egui::Color32::from_rgb(255, 110, 110))).clicked() {
                                let before = cues.len();
                                cues.retain(|c| !self.selected_ids.contains(&c.id));
                                let deleted = before - cues.len();
                                self.selected_ids.clear();
                                self.delete_sel_confirm = false;
                                if deleted > 0 {
                                    push_undo_this_frame = true;
                                    cues_dirty = true;
                                    let mut inner = self.shared.lock().unwrap();
                                    push_log(&mut inner, format!("Deleted {deleted} selected cue(s)"));
                                }
                            }
                        });
                    });
            }
        }

        // Clear Confirmation Modal
        if self.clear_confirm {
            egui::Window::new("Clear Cues")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(format!("Delete all {} cue(s)?", cues.len()));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            self.clear_confirm = false;
                        }
                        if ui.button("Delete All").clicked() {
                            push_undo_this_frame = true;
                            cues.clear();
                            cues_dirty = true;
                            self.clear_confirm = false;
                        }
                    });
                });
        }

        if push_undo_this_frame && !did_undo {
            self.undo_stack.push(cues_before_frame);
            if self.undo_stack.len() > 30 {
                let drain = self.undo_stack.len() - 30;
                self.undo_stack.drain(0..drain);
            }
        }

        if cues_dirty {
            let payload = {
                let mut inner = self.shared.lock().unwrap();
                let old: std::collections::HashMap<String, Cue> =
                    inner.cues.iter().map(|c| (c.id.clone(), c.clone())).collect();
                let f = inner.fps;
                for c in &mut cues {
                    if let Some(prev) = old.get(&c.id) {
                        c.fired = if prev.time == c.time { prev.fired } else { false };
                        c.last_fired_at = prev.last_fired_at;
                    }
                    c.frames_calc = parse_tc(&c.time, f);
                }
                inner.cues = cues;
                snapshot_save_payload(&inner)
            };
            if let Some((path, json)) = payload {
                write_save_atomic(&path, &json);
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let icon = egui::IconData {
        rgba: include_bytes!("../assets/icon_64.rgba").to_vec(),
        width: 64,
        height: 64,
    };
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("MTC → OSC / UDP")
            .with_icon(std::sync::Arc::new(icon))
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "MTC to OSC",
        opts,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
