use crate::ltc::LtcDecoder;
use chrono::Local;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use rosc::{encoder, OscMessage, OscPacket, OscType};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Cfg {
    #[serde(default = "def_iface")]
    pub iface: String,
    #[serde(default = "def_host")]
    pub host: String,
    #[serde(default = "def_osc_port")]
    pub port: u16,
    #[serde(default = "def_iface")]
    pub udp_iface: String,
    #[serde(default = "def_host")]
    pub udp_host: String,
    #[serde(default = "def_udp_port")]
    pub udp_port: u16,
    #[serde(default = "def_offset")]
    pub offset: String,
    #[serde(default)]
    pub midi: String,
    #[serde(default)]
    pub midi_thru: String,
    #[serde(default)]
    pub always_on_top: bool,
    #[serde(default = "def_corner")]
    pub mini_corner: String,
    #[serde(default = "def_host")]
    pub resolume_host: String,
    #[serde(default = "def_res_port")]
    pub resolume_port: u16,
    #[serde(default)]
    pub resolume_smart_remap: bool,
    #[serde(default)]
    pub simple_mode: bool,
    #[serde(default = "def_tc_source")]
    pub tc_source: String,
    #[serde(default)]
    pub ltc_device: String,
    #[serde(default = "def_ltc_channel")]
    pub ltc_channel: u16,
}

fn def_tc_source() -> String { "mtc".into() }
fn def_ltc_channel() -> u16 { 1 }

fn def_corner() -> String { "tr".into() }
fn def_res_port() -> u16 { 8080 }

fn def_iface() -> String { "0.0.0.0".into() }
fn def_host() -> String { "127.0.0.1".into() }
fn def_osc_port() -> u16 { 8000 }
fn def_udp_port() -> u16 { 55503 }
fn def_offset() -> String { "00:00:00:00".into() }

impl Default for Cfg {
    fn default() -> Self {
        Self {
            iface: def_iface(),
            host: def_host(),
            port: def_osc_port(),
            udp_iface: def_iface(),
            udp_host: def_host(),
            udp_port: def_udp_port(),
            offset: def_offset(),
            midi: String::new(),
            midi_thru: String::new(),
            always_on_top: false,
            mini_corner: def_corner(),
            resolume_host: def_host(),
            resolume_port: def_res_port(),
            resolume_smart_remap: false,
            simple_mode: false,
            tc_source: def_tc_source(),
            ltc_device: String::new(),
            ltc_channel: def_ltc_channel(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Cue {
    pub id: String,
    #[serde(default = "def_proto")]
    pub proto: String,
    pub time: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "def_addr")]
    pub address: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub udp_msg: String,
    #[serde(default)]
    pub info: String,
    #[serde(default)]
    pub resolume_col_id: String,
    #[serde(default = "def_true")]
    pub enabled: bool,
    #[serde(skip)]
    pub fired: bool,
    #[serde(skip)]
    pub frames_calc: i64,
    #[serde(skip)]
    pub last_fired_at: Option<Instant>,
}

fn def_proto() -> String { "osc".into() }
fn def_addr() -> String { "/cue".into() }
fn def_true() -> bool { true }

#[derive(Serialize, Deserialize)]
pub struct SaveFile {
    #[serde(default)]
    pub cues: Vec<Cue>,
    #[serde(default)]
    pub cfg: Cfg,
}

#[derive(Clone)]
pub struct NetIf {
    pub name: String,
    pub ip: String,
}

pub struct Inner {
    pub tc: String,
    pub frames: i64,
    pub fps: f64,
    pub running: bool,
    pub last: Option<Instant>,
    pub midi: Option<String>,
    pub midi_thru: Option<String>,
    pub muted: bool,
    pub log: Vec<String>,
    pub cfg: Cfg,
    pub cues: Vec<Cue>,
    pub qf: [u8; 8],
    pub osc_sock: Option<UdpSocket>,
    pub udp_sock: Option<UdpSocket>,
    pub data_path: PathBuf,
    pub _midi_conn: Option<MidiInputConnection<()>>,
    pub midi_thru_conn: Option<MidiOutputConnection>,
    pub ltc_device: Option<String>,
    pub ltc_level: Arc<AtomicU32>,
    pub ltc_stop: Option<Arc<AtomicBool>>,
    pub mtc_tx_phase: u8,
}

pub type Shared = Arc<Mutex<Inner>>;

const MAC_ROMAN_EXT: [char; 128] = [
    'Ä','Å','Ç','É','Ñ','Ö','Ü','á','à','â','ä','ã','å','ç','é','è',
    'ê','ë','í','ì','î','ï','ñ','ó','ò','ô','ö','õ','ú','ù','û','ü',
    '†','°','¢','£','§','•','¶','ß','®','©','™','´','¨','≠','Æ','Ø',
    '∞','±','≤','≥','¥','µ','∂','∑','∏','π','∫','ª','º','Ω','æ','ø',
    '¿','¡','¬','√','ƒ','≈','∆','«','»','…','\u{00A0}','À','Ã','Õ','Œ','œ',
    '–','—','“','”','‘','’','÷','◊','ÿ','Ÿ','⁄','€','‹','›','ﬁ','ﬂ',
    '‡','·','‚','„','‰','Â','Ê','Á','Ë','È','Í','Î','Ï','Ì','Ó','Ô',
    '\u{F8FF}','Ò','Ú','Û','Ù','ı','ˆ','˜','¯','˘','˙','˚','¸','˝','˛','ˇ',
];

pub fn fix_midi_name(s: &str) -> String {
    let trimmed = s.trim_end_matches('\0');
    let mut mac_bytes = Vec::with_capacity(trimmed.len());
    let mut ok = true;
    for ch in trimmed.chars() {
        let cp = ch as u32;
        if cp < 0x80 {
            mac_bytes.push(cp as u8);
        } else if let Some(idx) = MAC_ROMAN_EXT.iter().position(|&c| c == ch) {
            mac_bytes.push(0x80 + idx as u8);
        } else {
            ok = false;
            break;
        }
    }
    if ok {
        if let Ok(decoded) = String::from_utf8(mac_bytes) {
            if decoded != trimmed {
                return decoded;
            }
        }
    }
    trimmed.to_string()
}

pub fn fps_from_rate(rate: u8) -> f64 {
    match rate {
        0 => 24.0,
        1 => 25.0,
        2 => 29.97,
        _ => 30.0,
    }
}

pub fn parse_tc(s: &str, fps: f64) -> i64 {
    let norm = s.replace(';', ":");
    let parts: Vec<i64> = norm.split(':').filter_map(|x| x.trim().parse::<i64>().ok()).collect();
    if parts.len() != 4 {
        return 0;
    }
    let nom = fps.round() as i64;
    ((parts[0] * 60 + parts[1]) * 60 + parts[2]) * nom + parts[3]
}

pub fn parse_offset(s: &str, fps: f64) -> i64 {
    let t = s.trim();
    if t.is_empty() {
        return 0;
    }
    let (sign, rest) = if let Some(r) = t.strip_prefix('-') {
        (-1, r.trim())
    } else if let Some(r) = t.strip_prefix('+') {
        (1, r.trim())
    } else {
        (1, t)
    };
    if rest.is_empty() {
        return 0;
    }
    if !rest.contains(':') && !rest.contains(';') {
        return sign * rest.parse::<i64>().unwrap_or(0);
    }
    sign * parse_tc(rest, fps)
}

pub fn fmt_frames(frames: i64, nominal: i64) -> String {
    let sign = if frames < 0 { "-" } else { "" };
    let abs_f = frames.abs();
    let f = abs_f % nominal;
    let s = (abs_f / nominal) % 60;
    let m = (abs_f / (nominal * 60)) % 60;
    let h = (abs_f / (nominal * 3600)) % 24;
    format!("{sign}{h:02}:{m:02}:{s:02}:{f:02}")
}

pub fn tc_to_frames(s: &str, nom: i64) -> i64 {
    let nom = nom.max(1);
    let mut t = s.trim();
    if t.is_empty() {
        return 0;
    }
    let sign = if let Some(r) = t.strip_prefix('-') {
        t = r.trim();
        -1
    } else if let Some(r) = t.strip_prefix('+') {
        t = r.trim();
        1
    } else {
        1
    };
    let norm = t.replace([';', '.'], ":");
    let parts: Vec<i64> = norm
        .split(':')
        .filter_map(|x| x.trim().parse::<i64>().ok())
        .collect();
    if parts.len() != 4 {
        return 0;
    }
    sign * (((parts[0] * 60 + parts[1]) * 60 + parts[2]) * nom + parts[3])
}

pub fn tc_from_frames(frames: i64, nom: i64, with_sign: bool) -> String {
    let nom = nom.max(1);
    let max_frames = 24 * 3600 * nom - 1;
    let clamped = if with_sign {
        frames.clamp(-max_frames, max_frames)
    } else {
        frames.clamp(0, max_frames)
    };
    let sign = if clamped < 0 { "-" } else { "" };
    let abs_f = clamped.abs();
    let f = abs_f % nom;
    let s = (abs_f / nom) % 60;
    let m = (abs_f / (nom * 60)) % 60;
    let h = abs_f / (nom * 3600);
    format!("{sign}{h:02}:{m:02}:{s:02}:{f:02}")
}

pub fn tc_step_segment(val: &str, seg_idx: usize, delta: i64, nom: i64, with_sign: bool) -> String {
    let nom = nom.max(1);
    let unit = match seg_idx {
        0 => 3600 * nom,
        1 => 60 * nom,
        2 => nom,
        _ => 1,
    };
    let cur = tc_to_frames(val, nom);
    tc_from_frames(cur + delta * unit, nom, with_sign)
}

fn numpad_digits_to_frames(digits: &str, nom: i64) -> Option<i64> {
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let tail: String = if digits.len() > 8 {
        digits.chars().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect()
    } else {
        format!("{:0>8}", digits)
    };
    let h = tail[0..2].parse::<i64>().ok()?;
    let m = tail[2..4].parse::<i64>().ok()?;
    let s = tail[4..6].parse::<i64>().ok()?;
    let f = tail[6..8].parse::<i64>().ok()?;
    Some(((h * 60 + m) * 60 + s) * nom + f)
}

pub fn parse_numpad_tc(input: &str, current_val: &str, nom: i64, with_sign: bool) -> Option<String> {
    let nom = nom.max(1);
    let t = input.trim();
    if t.is_empty() {
        return None;
    }
    let (sign_opt, rest) = if let Some(r) = t.strip_prefix('+') {
        (Some(1i64), r.trim())
    } else if let Some(r) = t.strip_prefix('-') {
        (Some(-1i64), r.trim())
    } else {
        (None, t)
    };
    if rest.is_empty() {
        return None;
    }

    let has_sep = rest.contains(':') || rest.contains(';') || rest.contains('.');
    let delta_frames = if has_sep {
        let norm = rest.replace([';', '.'], ":");
        let parts: Vec<&str> = norm.split(':').collect();
        if parts.is_empty() || parts.len() > 4 {
            return None;
        }
        let mut nums = Vec::with_capacity(parts.len());
        for p in parts {
            let ps = p.trim();
            if ps.is_empty() || !ps.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            nums.push(ps.parse::<i64>().ok()?);
        }
        let (h, m, s, f) = match nums.as_slice() {
            [s_v] => (0, 0, *s_v, 0),
            [m_v, s_v] => (0, *m_v, *s_v, 0),
            [m_v, s_v, f_v] => (0, *m_v, *s_v, *f_v),
            [h_v, m_v, s_v, f_v] => (*h_v, *m_v, *s_v, *f_v),
            _ => return None,
        };
        ((h * 60 + m) * 60 + s) * nom + f
    } else {
        numpad_digits_to_frames(rest, nom)?
    };

    let target = match (with_sign, sign_opt) {
        (false, Some(sgn)) => tc_to_frames(current_val, nom) + sgn * delta_frames,
        (false, None) => delta_frames,
        (true, Some(1)) => tc_to_frames(current_val, nom) + delta_frames,
        (true, Some(-1)) => {
            if has_sep {
                -delta_frames
            } else {
                tc_to_frames(current_val, nom) - delta_frames
            }
        }
        (true, _) => delta_frames,
    };
    Some(tc_from_frames(target, nom, with_sign))
}

pub fn parse_args(s: &str) -> Vec<OscType> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    for ch in s.chars() {
        match in_quote {
            Some(q) if ch == q => in_quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => in_quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
        .into_iter()
        .map(|t| {
            if let Ok(i) = t.parse::<i32>() {
                OscType::Int(i)
            } else if let Ok(f) = t.parse::<f32>() {
                OscType::Float(f)
            } else {
                OscType::String(t)
            }
        })
        .collect()
}

pub fn push_log(inner: &mut Inner, msg: String) {
    let ts = Local::now().format("%H:%M:%S").to_string();
    inner.log.push(format!("{ts} {msg}"));
    if inner.log.len() > 30 {
        let drain = inner.log.len() - 30;
        inner.log.drain(0..drain);
    }
}

fn make_bound_udp(iface: &str) -> Result<UdpSocket, String> {
    let ip: Ipv4Addr = iface.parse().unwrap_or(Ipv4Addr::UNSPECIFIED);
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).map_err(|e| e.to_string())?;
    sock.set_broadcast(true).map_err(|e| e.to_string())?;
    sock.bind(&SocketAddr::new(IpAddr::V4(ip), 0).into()).map_err(|e| e.to_string())?;
    Ok(sock.into())
}

pub fn send_osc(inner: &mut Inner, addr: &str, args_str: &str) {
    if inner.osc_sock.is_none() {
        match make_bound_udp(&inner.cfg.iface) {
            Ok(s) => inner.osc_sock = Some(s),
            Err(e) => {
                push_log(inner, format!("OSC error: {e}"));
                return;
            }
        }
    }
    let args = parse_args(args_str);
    let pkt = OscPacket::Message(OscMessage {
        addr: addr.to_string(),
        args,
    });
    match encoder::encode(&pkt) {
        Ok(bytes) => {
            let target = format!("{}:{}", inner.cfg.host, inner.cfg.port);
            if let Some(sock) = &inner.osc_sock {
                if let Err(e) = sock.send_to(&bytes, &target) {
                    inner.osc_sock = None;
                    push_log(inner, format!("OSC error: {e}"));
                } else {
                    push_log(inner, format!("OSC → {target} {addr} [{args_str}]"));
                }
            }
        }
        Err(e) => push_log(inner, format!("OSC encode error: {e}")),
    }
}

pub fn send_udp(inner: &mut Inner, payload: &str) {
    if inner.udp_sock.is_none() {
        match make_bound_udp(&inner.cfg.udp_iface) {
            Ok(s) => inner.udp_sock = Some(s),
            Err(e) => {
                push_log(inner, format!("UDP error: {e}"));
                return;
            }
        }
    }
    let target = format!("{}:{}", inner.cfg.udp_host, inner.cfg.udp_port);
    if let Some(sock) = &inner.udp_sock {
        if let Err(e) = sock.send_to(payload.as_bytes(), &target) {
            inner.udp_sock = None;
            push_log(inner, format!("UDP error: {e}"));
        } else {
            push_log(inner, format!("UDP → {target} '{payload}'"));
        }
    }
}

pub fn split_osc_command(cmd: &str) -> (&str, &str) {
    let trimmed = cmd.trim();
    match trimmed.find(|c: char| c.is_whitespace() || c == '=') {
        Some(idx) => {
            let addr = trimmed[..idx].trim();
            let rest = trimmed[idx..].trim_start();
            let args = rest.strip_prefix('=').unwrap_or(rest).trim();
            (addr, args)
        }
        None => (trimmed, ""),
    }
}

pub fn normalize_osc_cue(c: &mut Cue) {
    if c.proto == "udp" {
        return;
    }
    let (addr, inline_args) = split_osc_command(&c.address);
    let final_args = if !inline_args.is_empty() {
        inline_args.to_string()
    } else {
        c.args.trim().to_string()
    };
    c.address = if final_args.is_empty() {
        addr.to_string()
    } else {
        format!("{addr} = {final_args}")
    };
    c.args.clear();
}

pub fn fire_cue(inner: &mut Inner, c: &Cue) {
    if inner.muted {
        let target = if c.proto == "udp" { &c.udp_msg } else { &c.address };
        push_log(inner, format!("MUTED (skipped) → {target}"));
        return;
    }
    if c.proto == "udp" {
        send_udp(inner, &c.udp_msg);
    } else {
        let (addr, inline_args) = split_osc_command(&c.address);
        let final_args = if !inline_args.is_empty() { inline_args } else { c.args.trim() };
        send_osc(inner, addr, final_args);
    }
}

pub fn on_time(inner: &mut Inner, h: i64, m: i64, s: i64, f: i64, rate: u8) {
    let fps = fps_from_rate(rate);
    let nominal = fps.round() as i64;
    let off = parse_offset(&inner.cfg.offset, fps);
    let cur = ((h * 60 + m) * 60 + s) * nominal + f + off;
    let prev = inner.frames;

    for c in &mut inner.cues {
        c.frames_calc = parse_tc(&c.time, fps);
    }
    let was_running = inner.running;
    if !was_running || cur < prev - nominal / 2 {
        for c in &mut inner.cues {
            if c.frames_calc >= cur {
                c.fired = false;
            }
        }
    }
    let now = Instant::now();
    inner.tc = fmt_frames(cur, nominal);
    inner.frames = cur;
    inner.fps = fps;
    inner.last = Some(now);
    inner.running = true;

    let max_late = if was_running { (nominal / 2).max(4) } else { 2 };
    let mut to_fire: Vec<Cue> = Vec::new();
    for c in &mut inner.cues {
        if c.enabled && !c.fired && c.frames_calc <= cur {
            c.fired = true;
            if cur - c.frames_calc <= max_late {
                c.last_fired_at = Some(now);
                to_fire.push(c.clone());
            }
        }
    }
    for c in to_fire {
        let target = if c.proto == "udp" { &c.udp_msg } else { &c.address };
        let lbl = if c.label.is_empty() { String::new() } else { format!(" [{}]", c.label) };
        let cur_tc = inner.tc.clone();
        push_log(inner, format!("Cue {}{} triggered {} at {}", c.time, lbl, target, cur_tc));
        fire_cue(inner, &c);
    }
}

pub fn on_midi_bytes(inner: &mut Inner, msg: &[u8]) {
    if let Some(conn) = inner.midi_thru_conn.as_mut() {
        let _ = conn.send(msg);
    }
    if msg.len() == 2 && msg[0] == 0xF1 {
        let qf_type = (msg[1] >> 4) & 0x07;
        let qf_val = msg[1] & 0x0F;
        inner.qf[qf_type as usize] = qf_val;
        if qf_type == 7 {
            let mut f = (inner.qf[0] | (inner.qf[1] << 4)) as i64;
            let mut s = (inner.qf[2] | (inner.qf[3] << 4)) as i64;
            let mut m = (inner.qf[4] | (inner.qf[5] << 4)) as i64;
            let mut h = (inner.qf[6] | ((inner.qf[7] & 1) << 4)) as i64;
            let rate = (inner.qf[7] >> 1) & 3;
            f += 2;
            let nom = fps_from_rate(rate).round() as i64;
            if f >= nom {
                f -= nom;
                s += 1;
                if s >= 60 { s = 0; m += 1; }
                if m >= 60 { m = 0; h = (h + 1) % 24; }
            }
            on_time(inner, h, m, s, f, rate);
        }
    } else if msg.len() >= 10 && msg[0] == 0xF0 && msg[1..5] == [0x7F, 0x7F, 0x01, 0x01] {
        let hh = msg[5];
        let m = msg[6] as i64;
        let s = msg[7] as i64;
        let f = msg[8] as i64;
        let rate = (hh >> 5) & 3;
        let h = (hh & 0x1F) as i64;
        on_time(inner, h, m, s, f, rate);
    }
}

pub fn snapshot_save_payload(inner: &Inner) -> Option<(PathBuf, String)> {
    let sf = SaveFile {
        cues: inner.cues.clone(),
        cfg: inner.cfg.clone(),
    };
    serde_json::to_string_pretty(&sf)
        .ok()
        .map(|json| (inner.data_path.clone(), json))
}

pub fn write_save_atomic(path: &std::path::Path, json: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let bak_path = path.with_extension("json.bak");
    let tmp_path = path.with_extension("json.tmp");
    if path.exists() {
        let _ = fs::copy(path, &bak_path);
    }
    if fs::write(&tmp_path, json).is_ok() {
        if fs::rename(&tmp_path, path).is_err() {
            let _ = fs::remove_file(path);
            if fs::rename(&tmp_path, path).is_err() {
                let _ = fs::write(path, json);
                let _ = fs::remove_file(&tmp_path);
            }
        }
    } else {
        let _ = fs::write(path, json);
    }
}

#[allow(dead_code)]
pub fn save_to_disk(inner: &Inner) {
    if let Some((path, json)) = snapshot_save_payload(inner) {
        write_save_atomic(&path, &json);
    }
}

pub fn list_midi_map() -> (Vec<String>, HashMap<String, usize>) {
    let mut names = Vec::new();
    let mut map = HashMap::new();
    if let Ok(mut mi) = MidiInput::new("mtc-list") {
        mi.ignore(Ignore::None);
        for (idx, p) in mi.ports().into_iter().enumerate() {
            if let Ok(raw) = mi.port_name(&p) {
                let disp = fix_midi_name(&raw);
                if !map.contains_key(&disp) {
                    names.push(disp.clone());
                    map.insert(disp, idx);
                }
            }
        }
    }
    (names, map)
}

pub fn list_interfaces() -> Vec<NetIf> {
    let mut ifs = vec![NetIf { name: "Any (0.0.0.0)".into(), ip: "0.0.0.0".into() }];
    if let Ok(addrs) = if_addrs::get_if_addrs() {
        for a in addrs {
            if let IpAddr::V4(v4) = a.ip() {
                ifs.push(NetIf { name: format!("{} ({})", a.name, v4), ip: v4.to_string() });
            }
        }
    }
    ifs
}

pub fn open_midi_internal(shared: &Shared, name: &str) -> Result<(), String> {
    {
        let mut inner = shared.lock().unwrap();
        inner._midi_conn = None;
        inner.midi = None;
    }
    if name.is_empty() {
        return Ok(());
    }
    let (_, map) = list_midi_map();
    let idx = *map.get(name).ok_or_else(|| format!("MIDI device not found: {name}"))?;
    let mut mi = MidiInput::new("mtc-to-osc-egui").map_err(|e| e.to_string())?;
    mi.ignore(Ignore::None);
    let ports = mi.ports();
    let port = ports.get(idx).ok_or_else(|| "MIDI port index out of range".to_string())?;
    let shared_cb = Arc::clone(shared);
    let conn = mi
        .connect(
            port,
            "mtc-in",
            move |_ts, bytes, _| {
                if let Ok(mut inner) = shared_cb.lock() {
                    on_midi_bytes(&mut inner, bytes);
                }
            },
            (),
        )
        .map_err(|e| e.to_string())?;
    let mut inner = shared.lock().unwrap();
    inner._midi_conn = Some(conn);
    inner.midi = Some(name.to_string());
    if inner.midi_thru.as_deref() == Some(name) || inner.cfg.midi_thru == name {
        inner.midi_thru_conn = None;
        inner.midi_thru = None;
        inner.cfg.midi_thru.clear();
        push_log(&mut inner, "MIDI Thru disabled (same port as MTC Device)".into());
    }
    push_log(&mut inner, format!("MIDI: {name}"));
    Ok(())
}

pub fn list_midi_out_map() -> (Vec<String>, HashMap<String, usize>) {
    let mut names = Vec::new();
    let mut map = HashMap::new();
    if let Ok(mo) = MidiOutput::new("mtc-out-list") {
        for (idx, p) in mo.ports().into_iter().enumerate() {
            if let Ok(raw) = mo.port_name(&p) {
                let disp = fix_midi_name(&raw);
                if !map.contains_key(&disp) {
                    names.push(disp.clone());
                    map.insert(disp, idx);
                }
            }
        }
    }
    (names, map)
}

pub fn open_midi_thru_internal(shared: &Shared, name: &str) -> Result<(), String> {
    {
        let mut inner = shared.lock().unwrap();
        inner.midi_thru_conn = None;
        inner.midi_thru = None;
    }
    if name.is_empty() {
        return Ok(());
    }
    {
        let inner = shared.lock().unwrap();
        if inner.cfg.tc_source != "ltc"
            && (inner.midi.as_deref() == Some(name) || inner.cfg.midi == name)
        {
            return Err("MIDI Thru cannot use the same port as MTC Device (feedback loop)".into());
        }
    }
    let (_, map) = list_midi_out_map();
    let idx = *map.get(name).ok_or_else(|| format!("MIDI output device not found: {name}"))?;
    let mo = MidiOutput::new("mtc-to-osc-thru").map_err(|e| e.to_string())?;
    let ports = mo.ports();
    let port = ports.get(idx).ok_or_else(|| "MIDI output port index out of range".to_string())?;
    let conn = mo.connect(port, "mtc-thru").map_err(|e| e.to_string())?;
    let mut inner = shared.lock().unwrap();
    inner.midi_thru_conn = Some(conn);
    inner.midi_thru = Some(name.to_string());
    push_log(&mut inner, format!("MIDI Thru: {name}"));
    Ok(())
}

pub fn list_audio_inputs() -> Vec<(String, u16)> {
    let mut out: Vec<(String, u16)> = Vec::new();
    let host = cpal::default_host();
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            if let Ok(name) = d.name() {
                let name = name.trim().to_string();
                if name.is_empty() || out.iter().any(|(n, _)| n == &name) {
                    continue;
                }
                let max_ch = d
                    .default_input_config()
                    .map(|c| c.channels())
                    .ok()
                    .or_else(|| {
                        d.supported_input_configs()
                            .ok()
                            .and_then(|cfgs| cfgs.map(|c| c.channels()).max())
                    })
                    .unwrap_or(1)
                    .max(1);
                out.push((name, max_ch));
            }
        }
    }
    out
}

pub fn stop_ltc_internal(shared: &Shared) {
    if let Ok(mut inner) = shared.lock() {
        if let Some(flag) = inner.ltc_stop.take() {
            flag.store(true, Ordering::Relaxed);
        }
        inner.ltc_device = None;
        inner.ltc_level.store(0.0_f32.to_bits(), Ordering::Relaxed);
    }
}

fn send_ltc_as_mtc_thru(
    inner: &mut Inner,
    h: i64,
    m: i64,
    s: i64,
    f: i64,
    rate: u8,
    jumped: bool,
) {
    let Some(conn) = inner.midi_thru_conn.as_mut() else {
        return;
    };
    let r = rate & 0x03;
    let hb = (h.clamp(0, 23)) as u8;
    let mb = (m.clamp(0, 59)) as u8;
    let sb = (s.clamp(0, 59)) as u8;
    let fb = (f.clamp(0, 29)) as u8;
    let hr_byte = (r << 5) | (hb & 0x1F);

    if jumped {
        let full = [0xF0, 0x7F, 0x7F, 0x01, 0x01, hr_byte, mb, sb, fb, 0xF7];
        let _ = conn.send(&full);
        inner.mtc_tx_phase = 0;
    }

    let qf_msgs: [(u8, u8); 4] = if inner.mtc_tx_phase == 0 {
        [
            (0, fb & 0x0F),
            (1, (fb >> 4) & 0x01),
            (2, sb & 0x0F),
            (3, (sb >> 4) & 0x03),
        ]
    } else {
        [
            (4, mb & 0x0F),
            (5, (mb >> 4) & 0x03),
            (6, hr_byte & 0x0F),
            (7, (hr_byte >> 4) & 0x07),
        ]
    };
    for (t, v) in qf_msgs {
        let _ = conn.send(&[0xF1, (t << 4) | (v & 0x0F)]);
    }
    inner.mtc_tx_phase ^= 1;
}

pub fn open_ltc_internal(
    shared: &Shared,
    device_name: &str,
    channel_1based: u16,
) -> Result<(), String> {
    stop_ltc_internal(shared);
    if device_name.is_empty() {
        return Ok(());
    }

    let stop = Arc::new(AtomicBool::new(false));
    let stop_thr = Arc::clone(&stop);
    let level_arc = shared.lock().unwrap().ltc_level.clone();
    let shared_thr = Arc::clone(shared);
    let target_name = device_name.to_string();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<u16, String>>();

    thread::spawn(move || {
        let host = cpal::default_host();
        let dev = match host.input_devices() {
            Ok(mut devs) => devs.find(|d| d.name().ok().as_deref().map(str::trim) == Some(target_name.as_str())),
            Err(e) => {
                let _ = ready_tx.send(Err(format!("Audio host error: {e}")));
                return;
            }
        };
        let Some(dev) = dev else {
            let _ = ready_tx.send(Err(format!("Audio input device not found: {target_name}")));
            return;
        };
        let sup_cfg = match dev.default_input_config() {
            Ok(c) => c,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("Audio input config error: {e}")));
                return;
            }
        };
        let sample_format = sup_cfg.sample_format();
        let config: cpal::StreamConfig = sup_cfg.into();
        let sr = config.sample_rate.0;
        let channels = (config.channels as usize).max(1);
        let ch_idx = ((channel_1based.max(1) as usize) - 1).min(channels - 1);
        let actual_ch = (ch_idx + 1) as u16;

        let mut decoder = LtcDecoder::new(sr);
        let level_cb = Arc::clone(&level_arc);
        let shared_cb = Arc::clone(&shared_thr);
        let handle_frame = move |frame: crate::ltc::LtcFrame| {
            if let Ok(mut inner) = shared_cb.lock() {
                let nom = fps_from_rate(frame.rate).round() as i64;
                let off = parse_offset(&inner.cfg.offset, fps_from_rate(frame.rate));
                let cur = ((frame.h * 60 + frame.m) * 60 + frame.s) * nom + frame.f + off;
                let jumped = !inner.running || (cur - inner.frames).abs() > 2;
                on_time(&mut inner, frame.h, frame.m, frame.s, frame.f, frame.rate);
                send_ltc_as_mtc_thru(
                    &mut inner,
                    frame.h,
                    frame.m,
                    frame.s,
                    frame.f,
                    frame.rate,
                    jumped,
                );
            }
        };

        let err_fn = |err| {
            let _ = err;
        };

        let stream_res = match sample_format {
            cpal::SampleFormat::F32 => dev.build_input_stream(
                &config,
                move |data: &[f32], _| {
                    let mut peak = 0.0_f32;
                    for frame in data.chunks(channels) {
                        if let Some(&s) = frame.get(ch_idx) {
                            let a = s.abs();
                            if a > peak {
                                peak = a;
                            }
                            if let Some(f) = decoder.push_sample(s) {
                                handle_frame(f);
                            }
                        }
                    }
                    level_cb.store(peak.to_bits(), Ordering::Relaxed);
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::I16 => dev.build_input_stream(
                &config,
                move |data: &[i16], _| {
                    let mut peak = 0.0_f32;
                    for frame in data.chunks(channels) {
                        if let Some(&raw) = frame.get(ch_idx) {
                            let s = raw as f32 / 32768.0_f32;
                            let a = s.abs();
                            if a > peak {
                                peak = a;
                            }
                            if let Some(f) = decoder.push_sample(s) {
                                handle_frame(f);
                            }
                        }
                    }
                    level_cb.store(peak.to_bits(), Ordering::Relaxed);
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U16 => dev.build_input_stream(
                &config,
                move |data: &[u16], _| {
                    let mut peak = 0.0_f32;
                    for frame in data.chunks(channels) {
                        if let Some(&raw) = frame.get(ch_idx) {
                            let s = (raw as f32 - 32768.0_f32) / 32768.0_f32;
                            let a = s.abs();
                            if a > peak {
                                peak = a;
                            }
                            if let Some(f) = decoder.push_sample(s) {
                                handle_frame(f);
                            }
                        }
                    }
                    level_cb.store(peak.to_bits(), Ordering::Relaxed);
                },
                err_fn,
                None,
            ),
            other => {
                let _ = ready_tx.send(Err(format!("Unsupported audio format: {other:?}")));
                return;
            }
        };

        let stream = match stream_res {
            Ok(s) => s,
            Err(e) => {
                let _ = ready_tx.send(Err(format!("Audio stream error: {e}")));
                return;
            }
        };
        if let Err(e) = stream.play() {
            let _ = ready_tx.send(Err(format!("Audio play error: {e}")));
            return;
        }
        let _ = ready_tx.send(Ok(actual_ch));
        while !stop_thr.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(50));
        }
        drop(stream);
        level_arc.store(0.0_f32.to_bits(), Ordering::Relaxed);
    });

    match ready_rx.recv_timeout(Duration::from_secs(4)) {
        Ok(Ok(ch)) => {
            let mut inner = shared.lock().unwrap();
            inner.ltc_stop = Some(stop);
            inner.ltc_device = Some(device_name.to_string());
            push_log(&mut inner, format!("LTC: {device_name} (Ch {ch})"));
            Ok(())
        }
        Ok(Err(e)) => Err(e),
        Err(_) => {
            stop.store(true, Ordering::Relaxed);
            Err("Timed out opening audio input".into())
        }
    }
}

#[derive(Clone)]
pub struct ResolumeColumnItem {
    pub col: u32,
    pub col_id: String,
    pub label: String,
    pub info: String,
    pub parsed_tc: Option<String>,
    pub raw_name: String,
}

pub fn is_valid_resolume_trigger_arg(args: &str) -> bool {
    let a = args.trim();
    a.is_empty() || a == "1" || a == "1.0" || a.eq_ignore_ascii_case("true")
}

pub fn extract_resolume_col(addr: &str) -> Option<u32> {
    let (addr_only, args) = split_osc_command(addr);
    if !is_valid_resolume_trigger_arg(args) {
        return None;
    }
    let parts: Vec<&str> = addr_only.trim_start_matches('/').split('/').collect();
    match parts.as_slice() {
        ["composition", "columns", col, "connect"] => col.parse::<u32>().ok(),
        _ => None,
    }
}

fn parse_tc_token(tok: &str) -> Option<String> {
    if !tok.starts_with('/') {
        return None;
    }
    let core = tok.trim_start_matches('/').trim_end_matches('/');
    if core.is_empty() {
        return None;
    }
    let parts: Vec<&str> = core.split([':', '.', ';']).collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut vals = [0i32; 4];
    let maxs = [23, 59, 59, 29];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let v = p.parse::<i32>().ok()?;
        vals[i] = v.clamp(0, maxs[i]);
    }
    Some(format!("{:02}:{:02}:{:02}:{:02}", vals[0], vals[1], vals[2], vals[3]))
}

pub fn parse_tc_prefix(name: &str) -> Option<(String, String)> {
    let tokens: Vec<&str> = name.trim().split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }
    if let Some(tc) = parse_tc_token(tokens[tokens.len() - 1]) {
        return Some((tc, tokens[..tokens.len() - 1].join(" ")));
    }
    if tokens.len() > 1 {
        if let Some(tc) = parse_tc_token(tokens[0]) {
            return Some((tc, tokens[1..].join(" ")));
        }
    }
    None
}

fn shorten_default_col_name(base: &str) -> String {
    let trimmed = base.trim();
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.len() == 2 {
        let first = parts[0].to_ascii_lowercase();
        let is_num_or_hash = parts[1] == "#"
            || (!parts[1].is_empty() && parts[1].chars().all(|c| c.is_ascii_digit()));
        if (first == "column" || first == "col") && is_num_or_hash {
            return format!("C{}", parts[1]);
        }
    }
    trimmed.to_string()
}

pub fn format_resolume_col_name(tc: &str, current_name: &str) -> String {
    let base = match parse_tc_prefix(current_name) {
        Some((_, rest)) => rest,
        None => current_name.trim().to_string(),
    };
    let base = shorten_default_col_name(&base);
    if base.is_empty() {
        format!("/{tc}")
    } else {
        format!("{base} /{tc}")
    }
}

pub fn set_resolume_column_name(
    host: &str,
    port: u16,
    col_1based: u32,
    new_name: &str,
) -> Result<(), String> {
    let addr = format!("{host}:{port}")
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or_else(|| "Unable to resolve host".to_string())?;
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_millis(1500)).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let body = serde_json::json!({ "name": { "value": new_name } }).to_string();
    let req = format!(
        "PUT /api/v1/composition/columns/{col_1based} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let resp = String::from_utf8_lossy(&raw);
    let status = resp.lines().next().unwrap_or("");
    if status.contains(" 200") || status.contains(" 204") {
        Ok(())
    } else {
        Err(format!("HTTP error: {status}"))
    }
}

#[derive(Clone, Default)]
pub struct ResolumeComp {
    pub columns: Vec<String>,
    pub column_ids: Vec<String>,
    pub layers: Vec<(String, Vec<String>)>,
}

impl ResolumeComp {
    pub fn info_for_column(&self, col_1based: u32) -> String {
        let col = col_1based.max(1);
        let idx = (col - 1) as usize;
        let raw_name = self.columns.get(idx).map(|s| s.as_str()).unwrap_or("").trim();
        let base_name = match parse_tc_prefix(raw_name) {
            Some((_, rest)) => rest,
            None => raw_name.to_string(),
        };
        let col_name = base_name.replace('#', &col.to_string());
        let mut clips = Vec::new();
        for (l_idx, (_, layer_clips)) in self.layers.iter().enumerate() {
            if let Some(name) = layer_clips.get(idx) {
                let name = name.trim();
                if !name.is_empty() {
                    clips.push(format!("L{}: {}", l_idx + 1, name));
                }
            }
        }
        let has_custom_col = !col_name.is_empty()
            && col_name != format!("Column {col}")
            && col_name != format!("C{col}")
            && col_name != format!("Col {col}");
        if clips.is_empty() {
            if has_custom_col {
                format!("{col_name} (empty)")
            } else {
                format!("Col {col} (empty)")
            }
        } else if has_custom_col {
            format!("{col_name} — {}", clips.join(", "))
        } else {
            clips.join(", ")
        }
    }

    pub fn info_for_clip(&self, layer_1based: u32, clip_1based: u32) -> String {
        let l = layer_1based.max(1);
        let c = clip_1based.max(1);
        let name = self
            .layers
            .get((l - 1) as usize)
            .and_then(|(_, clips)| clips.get((c - 1) as usize))
            .map(|s| s.trim())
            .unwrap_or("");
        if name.is_empty() {
            format!("L{l} C{c}: (empty)")
        } else {
            format!("L{l} C{c}: {name}")
        }
    }

    pub fn info_for_layer(&self, layer_1based: u32) -> String {
        let l = layer_1based.max(1);
        let name = self
            .layers
            .get((l - 1) as usize)
            .map(|(n, _)| n.trim())
            .unwrap_or("");
        if name.is_empty() {
            format!("Layer {l}")
        } else {
            format!("Layer {l}: {name}")
        }
    }

    pub fn info_for_osc_addr(&self, addr: &str) -> Option<String> {
        let (addr_only, args) = split_osc_command(addr);
        if !is_valid_resolume_trigger_arg(args) {
            return None;
        }
        let parts: Vec<&str> = addr_only.trim_start_matches('/').split('/').collect();
        match parts.as_slice() {
            ["composition", "columns", col, "connect"] => {
                col.parse::<u32>().ok().map(|c| self.info_for_column(c))
            }
            ["composition", "layers", layer, "clips", clip, "connect"] => {
                let l = layer.parse::<u32>().ok()?;
                let c = clip.parse::<u32>().ok()?;
                Some(self.info_for_clip(l, c))
            }
            ["composition", "layers", layer, "clear"] => {
                layer.parse::<u32>().ok().map(|l| self.info_for_layer(l))
            }
            _ => None,
        }
    }

    pub fn column_id_for_1based(&self, col_1based: u32) -> String {
        let idx = (col_1based.max(1) - 1) as usize;
        self.column_ids.get(idx).cloned().unwrap_or_default()
    }

    pub fn clips_signature(&self, col_1based: u32) -> String {
        let idx = (col_1based.max(1) - 1) as usize;
        let mut clips = Vec::new();
        for (l_idx, (_, layer_clips)) in self.layers.iter().enumerate() {
            if let Some(name) = layer_clips.get(idx) {
                let name = name.trim();
                if !name.is_empty() {
                    clips.push(format!("L{}: {}", l_idx + 1, name));
                }
            }
        }
        clips.join(", ")
    }

    pub fn remap_column(&self, saved_col_id: &str, saved_info: &str) -> Option<(u32, String, String)> {
        if !saved_col_id.is_empty() {
            if let Some(idx) = self.column_ids.iter().position(|id| id == saved_col_id) {
                let col = (idx + 1) as u32;
                return Some((col, saved_col_id.to_string(), self.info_for_column(col)));
            }
        }
        let want_clips = saved_info
            .split_once(" — ")
            .map(|(_, r)| r)
            .unwrap_or(saved_info)
            .trim();
        if !want_clips.is_empty() && !want_clips.ends_with("(empty)") {
            let max_clips = self.layers.iter().map(|(_, clips)| clips.len()).max().unwrap_or(0);
            let total = self.columns.len().max(max_clips);
            let matches: Vec<u32> = (1..=total as u32)
                .filter(|&col| self.clips_signature(col) == want_clips)
                .collect();
            if matches.len() == 1 {
                let col = matches[0];
                return Some((col, self.column_id_for_1based(col), self.info_for_column(col)));
            }
        }
        None
    }

    pub fn label_for_column(&self, col_1based: u32) -> String {
        let col = col_1based.max(1);
        let idx = (col - 1) as usize;
        let raw_name = self.columns.get(idx).map(|s| s.trim()).unwrap_or("");
        let base = match parse_tc_prefix(raw_name) {
            Some((_, rest)) => rest,
            None => raw_name.to_string(),
        };
        let expanded = base.replace('#', &col.to_string());
        if expanded.is_empty() || expanded == format!("Column {col}") {
            format!("C{col}")
        } else {
            expanded
        }
    }

    pub fn non_empty_columns(&self) -> Vec<ResolumeColumnItem> {
        let max_clips = self.layers.iter().map(|(_, clips)| clips.len()).max().unwrap_or(0);
        let total = self.columns.len().max(max_clips);
        let mut out = Vec::new();
        for idx in 0..total {
            let has_clip = self
                .layers
                .iter()
                .any(|(_, clips)| clips.get(idx).map(|s| !s.trim().is_empty()).unwrap_or(false));
            if has_clip {
                let col = (idx + 1) as u32;
                let raw_name = self.columns.get(idx).map(|s| s.trim()).unwrap_or("");
                let parsed_tc = parse_tc_prefix(raw_name).map(|(tc, _)| tc);
                let label = self.label_for_column(col);
                let info = self.info_for_column(col);
                let col_id = self.column_id_for_1based(col);
                out.push(ResolumeColumnItem {
                    col,
                    col_id,
                    label,
                    info,
                    parsed_tc,
                    raw_name: raw_name.to_string(),
                });
            }
        }
        out
    }
}

fn decode_chunked(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < body.len() {
        let rest = &body[pos..];
        let Some(crlf) = rest.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_str = std::str::from_utf8(&rest[..crlf])
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let Ok(len) = usize::from_str_radix(size_str, 16) else {
            break;
        };
        if len == 0 {
            break;
        }
        pos += crlf + 2;
        if pos + len > body.len() {
            out.extend_from_slice(&body[pos..]);
            break;
        }
        out.extend_from_slice(&body[pos..pos + len]);
        pos += len + 2;
    }
    out
}

pub fn parse_resolume_json(json_str: &str) -> Result<ResolumeComp, String> {
    let val: serde_json::Value = serde_json::from_str(json_str).map_err(|e| e.to_string())?;
    let mut columns = Vec::new();
    let mut column_ids = Vec::new();
    if let Some(arr) = val.get("columns").and_then(|v| v.as_array()) {
        for c in arr {
            let name = c
                .get("name")
                .and_then(|n| n.get("value"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let id = c
                .get("id")
                .map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
                .unwrap_or_default();
            columns.push(name);
            column_ids.push(id);
        }
    }
    let mut layers = Vec::new();
    if let Some(arr) = val.get("layers").and_then(|v| v.as_array()) {
        for l in arr {
            let l_name = l
                .get("name")
                .and_then(|n| n.get("value"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mut clips = Vec::new();
            if let Some(c_arr) = l.get("clips").and_then(|v| v.as_array()) {
                for clip in c_arr {
                    let c_name = clip
                        .get("name")
                        .and_then(|n| n.get("value"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    clips.push(c_name);
                }
            }
            layers.push((l_name, clips));
        }
    }
    Ok(ResolumeComp { columns, column_ids, layers })
}

pub fn fetch_resolume_comp(host: &str, port: u16) -> Result<ResolumeComp, String> {
    let addr = format!("{host}:{port}")
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or_else(|| "Unable to resolve host".to_string())?;
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_millis(1500)).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let req = format!(
        "GET /api/v1/composition HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "Invalid HTTP response".to_string())?;
    let headers = String::from_utf8_lossy(&raw[..split]);
    let status_line = headers.lines().next().unwrap_or("");
    if !status_line.contains("200") {
        return Err(format!("HTTP error: {status_line}"));
    }
    let body = &raw[split + 4..];
    let decoded = if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(body)
    } else {
        body.to_vec()
    };
    let text = String::from_utf8(decoded).map_err(|e| e.to_string())?;
    parse_resolume_json(&text)
}

pub fn ping_resolume_api(host: &str, port: u16) -> Result<String, String> {
    let h = host.trim();
    if h.is_empty() || port == 0 {
        return Err("Invalid host or port".into());
    }
    let addr = (h, port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or_else(|| "Cannot resolve host".to_string())?;
    let timeout = Duration::from_millis(1200);
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!(
        "GET /api/v1/product HTTP/1.1\r\nHost: {h}:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "Invalid HTTP response".to_string())?;
    let headers = String::from_utf8_lossy(&raw[..split]);
    let status_line = headers.lines().next().unwrap_or("");
    if !status_line.contains("200") {
        return Err(format!("HTTP error: {status_line}"));
    }
    let body = &raw[split + 4..];
    let decoded = if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(body)
    } else {
        body.to_vec()
    };
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&decoded) {
        let name = val.get("name").and_then(|v| v.as_str()).unwrap_or("Resolume");
        let maj = val.get("major").and_then(|v| v.as_u64());
        let min = val.get("minor").and_then(|v| v.as_u64());
        let mic = val.get("micro").and_then(|v| v.as_u64());
        if let (Some(a), Some(b), Some(c)) = (maj, min, mic) {
            return Ok(format!("{name} {a}.{b}.{c}"));
        }
        return Ok(name.to_string());
    }
    Ok("Connected".into())
}

pub fn default_data_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let legacy = dir.join("cues.json");
            let in_mac_bundle = cfg!(target_os = "macos")
                && exe.to_string_lossy().contains(".app/Contents/MacOS/");
            if in_mac_bundle {
                let home = std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("."));
                let app_sup = home
                    .join("Library")
                    .join("Application Support")
                    .join("MTC-to-OSC");
                let target = app_sup.join("cues.json");
                let _ = fs::create_dir_all(&app_sup);
                if !target.exists() && legacy.exists() {
                    if fs::copy(&legacy, &target).is_ok() {
                        let _ = fs::remove_file(&legacy);
                    }
                }
                return target;
            }
            if fs::OpenOptions::new().create(true).append(true).open(&legacy).is_ok() {
                return legacy;
            }
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".mtc-to-osc").join("cues.json")
}

pub fn init_shared() -> Shared {
    let data_path = default_data_path();
    let bak_path = data_path.with_extension("json.bak");
    let mut cfg = Cfg::default();
    let mut cues = Vec::new();
    let mut startup_logs: Vec<String> = Vec::new();
    let mut loaded_main = false;
    if data_path.exists() {
        match fs::read_to_string(&data_path)
            .map_err(|e| e.to_string())
            .and_then(|raw| serde_json::from_str::<SaveFile>(&raw).map_err(|e| e.to_string()))
        {
            Ok(sf) => {
                cfg = sf.cfg;
                cues = sf.cues;
                loaded_main = true;
            }
            Err(e) => {
                startup_logs.push(format!("Warning: failed to load cues.json ({e})"));
            }
        }
    }
    if !loaded_main && bak_path.exists() {
        if let Ok(raw) = fs::read_to_string(&bak_path) {
            if let Ok(sf) = serde_json::from_str::<SaveFile>(&raw) {
                cfg = sf.cfg;
                cues = sf.cues;
                startup_logs.push("Restored cues from backup (cues.json.bak)".into());
            }
        }
    }
    for c in &mut cues {
        normalize_osc_cue(c);
    }
    let shared = Arc::new(Mutex::new(Inner {
        tc: "00:00:00:00".into(),
        frames: 0,
        fps: 25.0,
        running: false,
        last: None,
        midi: None,
        midi_thru: None,
        muted: false,
        log: Vec::new(),
        cfg: cfg.clone(),
        cues,
        qf: [0; 8],
        osc_sock: None,
        udp_sock: None,
        data_path,
        _midi_conn: None,
        midi_thru_conn: None,
        ltc_device: None,
        ltc_level: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
        ltc_stop: None,
        mtc_tx_phase: 0,
    }));

    if !startup_logs.is_empty() {
        let mut inner = shared.lock().unwrap();
        for msg in startup_logs {
            push_log(&mut inner, msg);
        }
    }

    if cfg.tc_source == "ltc" {
        if !cfg.ltc_device.is_empty() {
            if let Err(e) = open_ltc_internal(&shared, &cfg.ltc_device, cfg.ltc_channel) {
                let mut inner = shared.lock().unwrap();
                push_log(&mut inner, format!("LTC auto-connect failed: {e}"));
            }
        }
    } else if !cfg.midi.is_empty() {
        if let Err(e) = open_midi_internal(&shared, &cfg.midi) {
            let mut inner = shared.lock().unwrap();
            push_log(&mut inner, format!("MIDI auto-connect failed: {e}"));
        }
    }
    if !cfg.midi_thru.is_empty() {
        if let Err(e) = open_midi_thru_internal(&shared, &cfg.midi_thru) {
            let mut inner = shared.lock().unwrap();
            push_log(&mut inner, format!("MIDI Thru auto-connect failed: {e}"));
        }
    }

    let wd = Arc::clone(&shared);
    thread::spawn(move || {
        let mut ticks: u32 = 0;
        loop {
            thread::sleep(Duration::from_millis(200));
            ticks = ticks.wrapping_add(1);
            if let Ok(mut inner) = wd.lock() {
                if inner.running {
                    if let Some(last) = inner.last {
                        if last.elapsed() > Duration::from_millis(400) {
                            inner.running = false;
                        }
                    }
                }
            }
            if ticks % 10 == 0 {
                let (tc_src, want_in, has_in, running, want_thru, has_thru, want_ltc, has_ltc, ltc_ch) =
                    match wd.lock() {
                        Ok(inner) => (
                            inner.cfg.tc_source.clone(),
                            inner.cfg.midi.clone(),
                            inner.midi.is_some(),
                            inner.running,
                            inner.cfg.midi_thru.clone(),
                            inner.midi_thru.is_some(),
                            inner.cfg.ltc_device.clone(),
                            inner.ltc_device.is_some(),
                            inner.cfg.ltc_channel,
                        ),
                        Err(_) => continue,
                    };
                if tc_src == "ltc" {
                    if !want_ltc.is_empty() && !running {
                        let present = list_audio_inputs().iter().any(|(n, _)| n == &want_ltc);
                        if !has_ltc && present {
                            let _ = open_ltc_internal(&wd, &want_ltc, ltc_ch);
                        } else if has_ltc && !present {
                            stop_ltc_internal(&wd);
                            if let Ok(mut inner) = wd.lock() {
                                push_log(&mut inner, format!("LTC disconnected: {want_ltc} (waiting to reconnect...)"));
                            }
                        }
                    }
                } else if !want_in.is_empty() && !running {
                    let present = list_midi_map().1.contains_key(&want_in);
                    if !has_in && present {
                        let _ = open_midi_internal(&wd, &want_in);
                    } else if has_in && !present {
                        if let Ok(mut inner) = wd.lock() {
                            inner._midi_conn = None;
                            inner.midi = None;
                            push_log(&mut inner, format!("MIDI disconnected: {want_in} (waiting to reconnect...)"));
                        }
                    }
                }
                if !want_thru.is_empty() && (tc_src == "ltc" || want_thru != want_in) {
                    let present = list_midi_out_map().1.contains_key(&want_thru);
                    if !has_thru && present {
                        let _ = open_midi_thru_internal(&wd, &want_thru);
                    } else if has_thru && !present {
                        if let Ok(mut inner) = wd.lock() {
                            inner.midi_thru_conn = None;
                            inner.midi_thru = None;
                            push_log(&mut inner, format!("MIDI Thru disconnected: {want_thru} (waiting to reconnect...)"));
                        }
                    }
                }
            }
        }
    });

    shared
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_send_osc_and_udp() {
        let srv = UdpSocket::bind("127.0.0.1:0").unwrap();
        srv.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let port = srv.local_addr().unwrap().port();

        let mut inner = Inner {
            tc: "00:00:00:00".into(),
            frames: 0,
            fps: 25.0,
            running: false,
            last: None,
            midi: None,
            midi_thru: None,
            muted: false,
            log: Vec::new(),
            cfg: Cfg {
                iface: "127.0.0.1".into(),
                host: "127.0.0.1".into(),
                port,
                udp_iface: "127.0.0.1".into(),
                udp_host: "127.0.0.1".into(),
                udp_port: port,
                offset: "00:00:00:00".into(),
                midi: String::new(),
                midi_thru: String::new(),
                always_on_top: false,
                mini_corner: def_corner(),
                resolume_host: def_host(),
                resolume_port: def_res_port(),
                resolume_smart_remap: false,
                simple_mode: false,
                tc_source: def_tc_source(),
                ltc_device: String::new(),
                ltc_channel: def_ltc_channel(),
            },
            cues: Vec::new(),
            qf: [0; 8],
            osc_sock: None,
            udp_sock: None,
            data_path: PathBuf::from("cues.json"),
            _midi_conn: None,
            midi_thru_conn: None,
            ltc_device: None,
            ltc_level: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            ltc_stop: None,
            mtc_tx_phase: 0,
        };

        let osc_cue = Cue {
            id: "1".into(), proto: "osc".into(), time: "00:00:00:00".into(),
            label: String::new(), address: "/test = 1 0.5".into(), args: String::new(),
            udp_msg: String::new(), info: String::new(), resolume_col_id: String::new(),
            enabled: true, fired: false, frames_calc: 0, last_fired_at: None,
        };
        fire_cue(&mut inner, &osc_cue);
        let mut buf = [0u8; 256];
        let (n, _) = srv.recv_from(&mut buf).unwrap();
        assert!(n > 0 && buf[..n].starts_with(b"/test"));

        let udp_cue = Cue {
            id: "2".into(), proto: "udp".into(), time: "00:00:00:00".into(),
            label: String::new(), address: String::new(), args: String::new(),
            udp_msg: "<vyv> CUE_EXEC_ID 0 </vyv>".into(), info: String::new(), resolume_col_id: String::new(),
            enabled: true, fired: false, frames_calc: 0, last_fired_at: None,
        };
        fire_cue(&mut inner, &udp_cue);
        let (n2, _) = srv.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n2], b"<vyv> CUE_EXEC_ID 0 </vyv>");
    }

    #[test]
    fn test_shift_clamp_zero() {
        let base = parse_tc("00:00:02:00", 25.0);
        let delta = parse_offset("-00:00:05:00", 25.0);
        let shifted = (base + delta).max(0);
        assert_eq!(shifted, 0);
        assert_eq!(fmt_frames(shifted, 25), "00:00:00:00");
    }

    #[test]
    fn test_parse_resolume_json() {
        let sample = r#"{
            "columns": [
                {"name": {"value": "Column 1"}},
                {"name": {"value": "Intro"}},
                {"name": {"value": "Empty Col"}}
            ],
            "layers": [
                {"name": {"value": "BG"}, "clips": [{"name": {"value": "A.mov"}}, {"name": {"value": "BG_Intro.mov"}}, {"name": {"value": ""}}]},
                {"name": {"value": "Titles"}, "clips": [{"name": {"value": ""}}, {"name": {"value": "Title.mov"}}, {"name": {"value": "   "}}]}
            ]
        }"#;
        let comp = parse_resolume_json(sample).unwrap();
        assert_eq!(comp.info_for_osc_addr("/composition/columns/2/connect").as_deref(), Some("Intro — L1: BG_Intro.mov, L2: Title.mov"));
        assert_eq!(comp.info_for_osc_addr("/composition/columns/2/connect = 1").as_deref(), Some("Intro — L1: BG_Intro.mov, L2: Title.mov"));
        assert_eq!(extract_resolume_col("/composition/columns/2/connect = 1"), Some(2));
        assert_eq!(extract_resolume_col("/composition/columns/24/connect = вав"), None);
        assert_eq!(comp.info_for_osc_addr("/composition/columns/1/connect = вав"), None);
        assert_eq!(comp.info_for_osc_addr("/composition/columns/1/connect = 0"), None);
        assert!(comp.info_for_osc_addr("/composition/columns/1/connect = 1").is_some());
        assert_eq!(split_osc_command("/composition/columns/2/connect=1"), ("/composition/columns/2/connect", "1"));
        assert_eq!(split_osc_command("/composition/columns/2/connect 1"), ("/composition/columns/2/connect", "1"));
        assert_eq!(comp.info_for_osc_addr("/composition/columns/1/connect").as_deref(), Some("L1: A.mov"));
        assert_eq!(comp.info_for_osc_addr("/composition/layers/2/clips/2/connect").as_deref(), Some("L2 C2: Title.mov"));
        assert_eq!(comp.info_for_osc_addr("/composition/layers/1/clear").as_deref(), Some("Layer 1: BG"));
        assert_eq!(comp.info_for_osc_addr("/composition/disconnectall"), None);
        let non_empty = comp.non_empty_columns();
        assert_eq!(non_empty.len(), 2);
        assert_eq!(non_empty[0].col, 1);
        assert_eq!(non_empty[0].label, "C1");
        assert_eq!(non_empty[0].info, "L1: A.mov");
        assert_eq!(non_empty[1].col, 2);
        assert_eq!(non_empty[1].label, "Intro");
        assert_eq!(non_empty[1].info, "Intro — L1: BG_Intro.mov, L2: Title.mov");
        let hash_sample = r#"{
            "columns": [{"name": {"value": "Column #"}}],
            "layers": [{"name": {"value": "BG"}, "clips": [{"name": {"value": "A.mov"}}]}]
        }"#;
        let hash_comp = parse_resolume_json(hash_sample).unwrap();
        assert_eq!(hash_comp.label_for_column(1), "C1");
        assert_eq!(hash_comp.non_empty_columns()[0].label, "C1");

        let tc_sample = r#"{
            "columns": [
                {"name": {"value": "C# /01:00:00:00"}},
                {"name": {"value": "Intro /01:00:00:00"}}
            ],
            "layers": [{"name": {"value": "BG"}, "clips": [{"name": {"value": "A.mov"}}, {"name": {"value": "A.mov"}}]}]
        }"#;
        let tc_comp = parse_resolume_json(tc_sample).unwrap();
        assert_eq!(tc_comp.info_for_column(1), "L1: A.mov");
        assert_eq!(tc_comp.info_for_column(2), "Intro — L1: A.mov");
    }

    #[test]
    fn test_tc_rollover_and_numpad() {
        assert_eq!(tc_step_segment("00:00:59:24", 3, 1, 25, false), "00:01:00:00");
        assert_eq!(tc_step_segment("00:01:00:00", 2, -1, 25, false), "00:00:59:00");
        assert_eq!(tc_step_segment("00:00:00:00", 3, -1, 25, false), "00:00:00:00");
        assert_eq!(tc_step_segment("00:00:00:00", 2, -1, 25, true), "-00:00:01:00");
        assert_eq!(tc_step_segment("00:00:59:29", 3, 1, 30, false), "00:01:00:00");

        assert_eq!(parse_numpad_tc("15", "00:00:00:00", 25, false).as_deref(), Some("00:00:00:15"));
        assert_eq!(parse_numpad_tc("13000", "00:00:00:00", 25, false).as_deref(), Some("00:01:30:00"));
        assert_eq!(parse_numpad_tc("1:30", "00:00:00:00", 25, false).as_deref(), Some("00:01:30:00"));
        assert_eq!(parse_numpad_tc("+500", "00:01:00:00", 25, false).as_deref(), Some("00:01:05:00"));
        assert_eq!(parse_numpad_tc("-10000", "00:01:30:00", 25, false).as_deref(), Some("00:00:30:00"));
        assert_eq!(parse_numpad_tc("-500", "00:00:00:00", 25, true).as_deref(), Some("-00:00:05:00"));
        assert_eq!(parse_numpad_tc("+500", "00:00:02:00", 25, true).as_deref(), Some("00:00:07:00"));
        assert_eq!(parse_numpad_tc("+200", "-00:00:05:00", 25, true).as_deref(), Some("-00:00:03:00"));
        assert_eq!(parse_numpad_tc("-100", "00:00:05:00", 25, true).as_deref(), Some("00:00:04:00"));
        assert_eq!(parse_numpad_tc("-00:00:05:00", "-00:00:05:00", 25, true).as_deref(), Some("-00:00:05:00"));
    }

    #[test]
    fn test_resolume_smart_remap() {
        let shifted = r#"{
            "columns": [
                {"id": 100, "name": {"value": "Column 1"}},
                {"id": 999, "name": {"value": "Inserted"}},
                {"id": 200, "name": {"value": "Intro"}}
            ],
            "layers": [
                {"name": {"value": "BG"}, "clips": [{"name": {"value": "A.mov"}}, {"name": {"value": "New.mov"}}, {"name": {"value": "BG_Intro.mov"}}]},
                {"name": {"value": "Titles"}, "clips": [{"name": {"value": ""}}, {"name": {"value": ""}}, {"name": {"value": "Title.mov"}}]}
            ]
        }"#;
        let comp = parse_resolume_json(shifted).unwrap();
        // Remap by persistent column ID (Col 2 -> Col 3)
        let r1 = comp.remap_column("200", "Intro — L1: BG_Intro.mov, L2: Title.mov").unwrap();
        assert_eq!(r1.0, 3);
        assert_eq!(r1.1, "200");
        // Fallback remap by unique clip signature when column ID is missing/different
        let r2 = comp.remap_column("", "Intro — L1: BG_Intro.mov, L2: Title.mov").unwrap();
        assert_eq!(r2.0, 3);
        assert_eq!(r2.1, "200");
    }

    #[test]
    fn test_tc_prefix_and_format() {
        assert_eq!(parse_tc_prefix("C1 /01:00"), Some(("01:00:00:00".into(), "C1".into())));
        assert_eq!(parse_tc_prefix("Column 1 /01:00"), Some(("01:00:00:00".into(), "Column 1".into())));
        assert_eq!(parse_tc_prefix("Intro /02:30:15.5"), Some(("02:30:15:05".into(), "Intro".into())));
        assert_eq!(parse_tc_prefix("/01:00"), Some(("01:00:00:00".into(), "".into())));
        assert_eq!(parse_tc_prefix("/01:00 Intro"), Some(("01:00:00:00".into(), "Intro".into())));
        assert_eq!(parse_tc_prefix("Column 1"), None);
        assert_eq!(parse_tc_prefix("Intro / Outro"), None);
        assert_eq!(format_resolume_col_name("01:00:00:00", "Column 1"), "C1 /01:00:00:00");
        assert_eq!(format_resolume_col_name("01:00:00:00", "Column #"), "C# /01:00:00:00");
        assert_eq!(format_resolume_col_name("01:00:00:00", "Column # /00:00:00:00"), "C# /01:00:00:00");
        assert_eq!(format_resolume_col_name("02:00:00:00", "C# /01:00:00:00"), "C# /02:00:00:00");
        assert_eq!(format_resolume_col_name("01:00:00:00", "Col 12"), "C12 /01:00:00:00");
        assert_eq!(format_resolume_col_name("01:30:00:00", "Intro"), "Intro /01:30:00:00");
        assert_eq!(format_resolume_col_name("02:00:00:00", "C1 /01:00:00:00"), "C1 /02:00:00:00");
        assert_eq!(format_resolume_col_name("02:00:00:00", "/01:00 Intro"), "Intro /02:00:00:00");
        assert_eq!(format_resolume_col_name("00:05:10:00", ""), "/00:05:10:00");
    }
}
