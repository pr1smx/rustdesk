use hbb_common::{
    config::{Config, RENDEZVOUS_PORT},
    log, ResultType,
};
use serde_derive::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::HashMap,
    net::{TcpStream, ToSocketAddrs},
    path::PathBuf,
    sync::Mutex,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const EMBEDDED_SERVERS_JSON: &str =
    include_str!(concat!(env!("OUT_DIR"), "/custom_servers_embedded.json"));

const OPTION_AUTO_SWITCH: &str = "custom-server-auto-switch";
pub const OPTION_PROFILES_JSON: &str = "custom-server-profiles-json";
pub const OPTION_MULTI_REGISTER: &str = "custom-server-multi-register";
const OPTION_MANUAL_PINNED: &str = "custom-server-manual-pinned";
const OPTION_LAST_UI_SWITCH_TS: &str = "custom-server-switch-ts";
const DEFAULT_PRIORITY: u8 = 5;
const MAX_PRIORITY: u8 = 9;
const DEFAULT_PROBE_TIMEOUT_MS: u64 = 1800;
const DEFAULT_FAILOVER_COOLDOWN_SECS: u64 = 8;
const FAILBACK_UI_GRACE_SECS: u64 = 90;
const PROBE_CACHE_TTL_SECS: u64 = 15;

fn default_priority() -> u8 {
    DEFAULT_PRIORITY
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerProfile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// Weight from 0 to 9; higher value means higher priority.
    #[serde(default = "default_priority")]
    pub priority: u8,
    #[serde(default)]
    pub id_server: String,
    #[serde(default)]
    pub relay_server: String,
    #[serde(default)]
    pub api_server: String,
    #[serde(default)]
    pub key: String,
}

impl ServerProfile {
    pub fn is_configured(&self) -> bool {
        !self.id.trim().is_empty() && !self.id_server.trim().is_empty()
    }

    pub fn probe_addr(&self) -> String {
        normalize_host_port(&self.id_server, RENDEZVOUS_PORT as u16)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerProfilesConfig {
    #[serde(default = "default_true")]
    pub auto_switch_enabled: bool,
    /// When true (default), `RendezvousMediator` registers on ALL configured servers concurrently
    /// so peers bound only to a single secondary server (e.g. S2/S3) can still discover and connect here.
    #[serde(default = "default_true")]
    pub multi_register_enabled: bool,
    #[serde(default = "default_probe_timeout_ms")]
    pub probe_timeout_ms: u64,
    #[serde(default = "default_failover_cooldown_secs")]
    pub failover_cooldown_secs: u64,
    #[serde(default)]
    pub profiles: Vec<ServerProfile>,
}

fn default_true() -> bool {
    true
}

fn default_probe_timeout_ms() -> u64 {
    DEFAULT_PROBE_TIMEOUT_MS
}

fn default_failover_cooldown_secs() -> u64 {
    DEFAULT_FAILOVER_COOLDOWN_SECS
}

impl Default for ServerProfilesConfig {
    fn default() -> Self {
        Self {
            auto_switch_enabled: true,
            multi_register_enabled: true,
            probe_timeout_ms: DEFAULT_PROBE_TIMEOUT_MS,
            failover_cooldown_secs: DEFAULT_FAILOVER_COOLDOWN_SECS,
            profiles: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileProbeResult {
    pub id: String,
    pub name: String,
    pub priority: u8,
    pub id_server: String,
    pub relay_server: String,
    pub reachable: bool,
    pub latency_ms: Option<u64>,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfilesStatusPayload {
    pub active_id: String,
    pub auto_switch_enabled: bool,
    pub profiles: Vec<ProfileProbeResult>,
}

#[derive(Default)]
struct ProbeCache {
    results: HashMap<String, (bool, Option<u64>)>,
    updated_at: Option<Instant>,
}

lazy_static::lazy_static! {
    static ref PROBE_CACHE: Mutex<ProbeCache> = Mutex::new(ProbeCache::default());
    static ref LAST_AUTO_SWITCH: Mutex<Option<Instant>> = Mutex::new(None);
    /// In-memory map of `peer_id -> highest-weight profile_id` where the peer was last seen online.
    static ref PEER_DISCOVERED_PROFILES: Mutex<HashMap<String, String>> = Mutex::new(HashMap::new());
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_manual_pinned() -> bool {
    parse_auto_switch_flag(Config::get_option(OPTION_MANUAL_PINNED).as_str(), false)
}

pub fn normalize_host_port(raw: &str, default_port: u16) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with('[') {
        if trimmed.contains("]:") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}:{default_port}")
        }
    } else if trimmed.matches(':').count() == 1 {
        trimmed.to_owned()
    } else if trimmed.contains(':') {
        format!("[{trimmed}]:{default_port}")
    } else {
        format!("{trimmed}:{default_port}")
    }
}

/// Converts an `id_server` (e.g. `10.0.0.1`, `10.0.0.1:21116`, `[::1]:21116`) to its
/// RustDesk `hbbs` TCP online-query endpoint (`port - 1`, default `21115`).
pub fn online_query_addr(id_server: &str) -> Option<String> {
    let normalized = normalize_host_port(id_server, RENDEZVOUS_PORT as u16);
    if normalized.is_empty() {
        return None;
    }
    let (host, port_str) = normalized.rsplit_once(':')?;
    let port: u16 = port_str.parse().ok()?;
    if port == 0 {
        return None;
    }
    Some(format!("{host}:{}", port - 1))
}

/// Returns profiles sorted deterministically by weight (0..=9 descending), then original index.
pub fn ordered_profiles(profiles: &[ServerProfile]) -> Vec<ServerProfile> {
    let mut indexed: Vec<(usize, ServerProfile)> = profiles.iter().cloned().enumerate().collect();
    indexed.sort_by_key(|(idx, p)| (Reverse(p.priority.min(MAX_PRIORITY)), *idx));
    indexed.into_iter().map(|(_, p)| p).collect()
}

/// Aggregates online peer IDs returned by multiple isolated servers.
/// `per_server_onlines` MUST be passed in priority-descending order; when a peer is online
/// on multiple servers, the highest-weight server wins deterministically.
pub fn aggregate_multi_server_online_states(
    ids: &[String],
    per_server_onlines: &[(String, Vec<String>)],
) -> (Vec<String>, Vec<String>, HashMap<String, String>) {
    let mut discovered: HashMap<String, String> = HashMap::new();
    for (profile_id, server_onlines) in per_server_onlines {
        for peer_id in server_onlines {
            discovered
                .entry(peer_id.clone())
                .or_insert_with(|| profile_id.clone());
        }
    }
    let mut onlines = Vec::new();
    let mut offlines = Vec::new();
    for id in ids {
        if discovered.contains_key(id) {
            onlines.push(id.clone());
        } else {
            offlines.push(id.clone());
        }
    }
    (onlines, offlines, discovered)
}

#[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
fn push_discovered_peer_profiles_event(snapshot: &HashMap<String, String>) {
    let event = serde_json::json!({
        "name": "peer_server_profiles_updated",
        "peers": snapshot,
    })
    .to_string();
    let _ = crate::flutter::push_global_event(crate::flutter::APP_TYPE_MAIN, event);
}

#[cfg(not(any(target_os = "android", target_os = "ios", feature = "flutter")))]
fn push_discovered_peer_profiles_event(_snapshot: &HashMap<String, String>) {}

pub fn update_discovered_peer_profiles(discovered: &HashMap<String, String>) {
    if discovered.is_empty() {
        return;
    }
    let mut changed = false;
    let snapshot = {
        let Ok(mut map) = PEER_DISCOVERED_PROFILES.lock() else {
            return;
        };
        for (peer_id, profile_id) in discovered {
            if map.get(peer_id).map(|v| v.as_str()) != Some(profile_id.as_str()) {
                map.insert(peer_id.clone(), profile_id.clone());
                changed = true;
            }
        }
        if !changed {
            return;
        }
        map.clone()
    };
    push_discovered_peer_profiles_event(&snapshot);
}

pub fn clear_discovered_peer_profiles() {
    let snapshot = {
        let Ok(mut map) = PEER_DISCOVERED_PROFILES.lock() else {
            return;
        };
        if map.is_empty() {
            return;
        }
        map.clear();
        map.clone()
    };
    push_discovered_peer_profiles_event(&snapshot);
}

pub fn get_discovered_peer_profiles_json() -> String {
    let snapshot = PEER_DISCOVERED_PROFILES
        .lock()
        .map(|m| m.clone())
        .unwrap_or_default();
    serde_json::to_string(&snapshot).unwrap_or_else(|_| "{}".to_owned())
}

/// Performs a fast concurrent `OnlineRequest` across all configured servers to locate
/// the highest-weight server where `peer_id` is currently online.
pub fn locate_peer_profile_id(peer_id: &str) -> String {
    let trimmed = peer_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let cfg = load_config_for_ui();
    if cfg.profiles.len() < 2 {
        return String::new();
    }
    let timeout = Duration::from_millis(cfg.probe_timeout_ms.clamp(600, 2500));
    let ids = vec![trimmed.to_owned()];
    let Ok(rt) = hbb_common::tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return String::new();
    };
    match rt.block_on(crate::client::peer_online::query_online_states_multi_server(&ids, timeout)) {
        Ok((_, _, discovered)) => discovered.get(trimmed).cloned().unwrap_or_default(),
        Err(err) => {
            log::debug!("locate_peer_profile_id({}) failed: {}", trimmed, err);
            String::new()
        }
    }
}

fn sanitize_config(mut cfg: ServerProfilesConfig) -> ServerProfilesConfig {
    let mut cleaned = Vec::new();
    for (idx, mut p) in cfg.profiles.into_iter().enumerate() {
        p.id_server = p.id_server.trim().to_owned();
        p.relay_server = p.relay_server.trim().to_owned();
        p.api_server = p.api_server.trim().to_owned();
        p.key = p.key.trim().to_owned();
        p.name = p.name.trim().to_owned();
        p.id = p.id.trim().to_owned();
        p.priority = p.priority.min(MAX_PRIORITY);
        if p.id_server.is_empty() {
            continue;
        }
        if p.id.is_empty() {
            p.id = format!("net{}", idx + 1);
        }
        if p.name.is_empty() {
            p.name = format!("网络{}", idx + 1);
        }
        // Ensure unique IDs
        let base_id = p.id.clone();
        let mut suffix = 2usize;
        while cleaned
            .iter()
            .any(|existing: &ServerProfile| existing.id == p.id)
        {
            p.id = format!("{base_id}_{suffix}");
            suffix += 1;
        }
        cleaned.push(p);
    }
    cfg.profiles = cleaned;
    cfg.probe_timeout_ms = cfg.probe_timeout_ms.clamp(300, 10_000);
    cfg.failover_cooldown_secs = cfg.failover_cooldown_secs.clamp(3, 300);
    cfg
}

fn external_override_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join("servers.json"));
        }
    }
    if let Some(dir) = Config::file().parent() {
        paths.push(dir.join("servers.json"));
    }
    paths
}

fn load_config_with_option_json(option_json: &str) -> ServerProfilesConfig {
    // 1. Runtime external servers.json file (if present next to exe or in config dir)
    for path in external_override_paths() {
        if let Ok(content) = std::fs::read_to_string(&path) {
            match serde_json::from_str::<ServerProfilesConfig>(&content) {
                Ok(cfg) => {
                    let cfg = sanitize_config(cfg);
                    if !cfg.profiles.is_empty() {
                        return cfg;
                    }
                }
                Err(err) => {
                    log::warn!("Failed to parse override {}: {}", path.display(), err);
                }
            }
        }
    }

    // 2. GUI-configured profiles persisted in RustDesk shared Config options (synced over IPC)
    if !option_json.trim().is_empty() {
        match serde_json::from_str::<ServerProfilesConfig>(option_json) {
            Ok(cfg) => return sanitize_config(cfg),
            Err(err) => {
                log::warn!("Failed to parse GUI custom-server-profiles-json: {}", err);
            }
        }
    }

    // 3. Compile-time embedded defaults (custom_servers.json / CUSTOM_SERVERS_JSON)
    match serde_json::from_str::<ServerProfilesConfig>(EMBEDDED_SERVERS_JSON) {
        Ok(cfg) => sanitize_config(cfg),
        Err(err) => {
            log::warn!("Failed to parse embedded custom_servers.json: {}", err);
            ServerProfilesConfig::default()
        }
    }
}

pub fn load_config() -> ServerProfilesConfig {
    let option_json = Config::get_option(OPTION_PROFILES_JSON);
    load_config_with_option_json(&option_json)
}

pub fn load_config_for_ui() -> ServerProfilesConfig {
    let option_json = crate::ui_interface::get_option(OPTION_PROFILES_JSON);
    load_config_with_option_json(&option_json)
}

fn parse_auto_switch_flag(opt: &str, default_val: bool) -> bool {
    match opt {
        "N" | "n" | "0" | "false" => false,
        "Y" | "y" | "1" | "true" => true,
        _ => default_val,
    }
}

pub fn is_auto_switch_enabled(cfg: &ServerProfilesConfig) -> bool {
    let opt = Config::get_option(OPTION_AUTO_SWITCH);
    parse_auto_switch_flag(opt.as_str(), cfg.auto_switch_enabled)
}

pub fn is_auto_switch_enabled_for_ui(cfg: &ServerProfilesConfig) -> bool {
    let opt = crate::ui_interface::get_option(OPTION_AUTO_SWITCH);
    parse_auto_switch_flag(opt.as_str(), cfg.auto_switch_enabled)
}

pub fn is_multi_register_enabled(cfg: &ServerProfilesConfig) -> bool {
    let opt = Config::get_option(OPTION_MULTI_REGISTER);
    parse_auto_switch_flag(opt.as_str(), cfg.multi_register_enabled)
}

pub fn is_multi_register_enabled_for_ui(cfg: &ServerProfilesConfig) -> bool {
    let opt = crate::ui_interface::get_option(OPTION_MULTI_REGISTER);
    parse_auto_switch_flag(opt.as_str(), cfg.multi_register_enabled)
}

/// Filters configured profiles to those not already covered by `primary_hosts`, deduplicating
/// by normalized `host:port` (case-insensitive) in priority-descending order.
pub fn filter_secondary_profiles(
    profiles: &[ServerProfile],
    primary_hosts: &[String],
) -> Vec<ServerProfile> {
    let mut seen: std::collections::HashSet<String> = primary_hosts
        .iter()
        .map(|h| normalize_host_port(h, RENDEZVOUS_PORT as u16).to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect();

    let mut out = Vec::new();
    for p in ordered_profiles(profiles) {
        let norm = normalize_host_port(&p.id_server, RENDEZVOUS_PORT as u16).to_ascii_lowercase();
        if norm.is_empty() || !seen.insert(norm) {
            continue;
        }
        out.push(p);
    }
    out
}

/// Returns secondary server profiles that should run concurrent background `RendezvousMediator`
/// instances alongside `primary_hosts` so clients bound only to S2/S3 can reach this device.
pub fn secondary_profiles_for_registration(primary_hosts: &[String]) -> Vec<ServerProfile> {
    let cfg = load_config();
    if cfg.profiles.len() < 2 || !is_multi_register_enabled(&cfg) {
        return Vec::new();
    }
    filter_secondary_profiles(&cfg.profiles, primary_hosts)
}

pub fn match_active_profile_id(
    profiles: &[ServerProfile],
    current_id_server: &str,
    current_key: &str,
) -> String {
    let cur_norm = normalize_host_port(current_id_server, RENDEZVOUS_PORT as u16);
    if cur_norm.is_empty() {
        return String::new();
    }
    if let Some(exact) = profiles.iter().find(|p| {
        normalize_host_port(&p.id_server, RENDEZVOUS_PORT as u16).eq_ignore_ascii_case(&cur_norm)
            && p.key.trim() == current_key.trim()
    }) {
        return exact.id.clone();
    }
    profiles
        .iter()
        .find(|p| {
            normalize_host_port(&p.id_server, RENDEZVOUS_PORT as u16)
                .eq_ignore_ascii_case(&cur_norm)
        })
        .map(|p| p.id.clone())
        .unwrap_or_default()
}

pub fn active_profile_id(profiles: &[ServerProfile]) -> String {
    let cur_id = Config::get_option("custom-rendezvous-server");
    let cur_key = Config::get_option("key");
    match_active_profile_id(profiles, &cur_id, &cur_key)
}

pub fn probe_tcp_endpoint(addr: &str, timeout: Duration) -> (bool, Option<u64>) {
    if addr.trim().is_empty() {
        return (false, None);
    }
    let resolved = match addr.to_socket_addrs() {
        Ok(addrs) => addrs.collect::<Vec<_>>(),
        Err(_) => return (false, None),
    };
    if resolved.is_empty() {
        return (false, None);
    }
    let start = Instant::now();
    for sock_addr in resolved {
        if TcpStream::connect_timeout(&sock_addr, timeout).is_ok() {
            let ms = start.elapsed().as_millis().max(1) as u64;
            return (true, Some(ms));
        }
    }
    (false, None)
}

pub fn probe_profiles_concurrently(
    profiles: &[ServerProfile],
    timeout_ms: u64,
) -> HashMap<String, (bool, Option<u64>)> {
    let timeout = Duration::from_millis(timeout_ms.clamp(300, 10_000));
    let mut handles = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let id = profile.id.clone();
        let addr = profile.probe_addr();
        handles.push(thread::spawn(move || {
            let res = probe_tcp_endpoint(&addr, timeout);
            (id, res)
        }));
    }
    let mut out = HashMap::with_capacity(profiles.len());
    for handle in handles {
        if let Ok((id, res)) = handle.join() {
            out.insert(id, res);
        }
    }
    if let Ok(mut cache) = PROBE_CACHE.lock() {
        cache.results = out.clone();
        cache.updated_at = Some(Instant::now());
    }
    out
}

fn clear_probe_cache() {
    if let Ok(mut cache) = PROBE_CACHE.lock() {
        cache.results.clear();
        cache.updated_at = None;
    }
}

fn get_or_refresh_probe_results(
    cfg: &ServerProfilesConfig,
    force_refresh: bool,
) -> HashMap<String, (bool, Option<u64>)> {
    if !force_refresh {
        if let Ok(cache) = PROBE_CACHE.lock() {
            if let Some(updated_at) = cache.updated_at {
                if updated_at.elapsed() < Duration::from_secs(PROBE_CACHE_TTL_SECS)
                    && !cache.results.is_empty()
                {
                    return cache.results.clone();
                }
            }
        }
    }
    probe_profiles_concurrently(&cfg.profiles, cfg.probe_timeout_ms)
}

/// Picks the best reachable profile deterministically by:
/// 1) Highest `priority` (weight 0..=9, higher wins)
/// 2) Earlier index in `profiles` (deterministic tie-breaker so two computers with
///    the same weights converge on the exact same server instead of splitting on latency jitter)
pub fn pick_best_reachable_profile<'a>(
    profiles: &'a [ServerProfile],
    probe_results: &HashMap<String, (bool, Option<u64>)>,
    exclude_id: Option<&str>,
) -> Option<&'a ServerProfile> {
    profiles
        .iter()
        .enumerate()
        .filter(|(_, p)| exclude_id.map_or(true, |ex| p.id != ex))
        .filter(|(_, p)| {
            probe_results
                .get(&p.id)
                .map(|(reachable, _)| *reachable)
                .unwrap_or(false)
        })
        .min_by_key(|(idx, p)| (Reverse(p.priority.min(MAX_PRIORITY)), *idx))
        .map(|(_, p)| p)
}

fn pick_highest_priority_fallback<'a>(profiles: &'a [ServerProfile]) -> Option<&'a ServerProfile> {
    profiles
        .iter()
        .enumerate()
        .min_by_key(|(idx, p)| (Reverse(p.priority.min(MAX_PRIORITY)), *idx))
        .map(|(_, p)| p)
}

fn write_profile_into_options(opts: &mut HashMap<String, String>, profile: &ServerProfile) {
    let set_or_remove = |map: &mut HashMap<String, String>, k: &str, v: &str| {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            map.remove(k);
        } else {
            map.insert(k.to_owned(), trimmed.to_owned());
        }
    };
    set_or_remove(opts, "custom-rendezvous-server", &profile.id_server);
    set_or_remove(opts, "relay-server", &profile.relay_server);
    set_or_remove(opts, "api-server", &profile.api_server);
    set_or_remove(opts, "key", &profile.key);
}

/// Applies a profile directly inside the background/service process (`RendezvousMediator`).
fn apply_profile_in_service_inner(profile: &ServerProfile, clear_manual_pin: bool) -> bool {
    let mut opts = Config::get_options();
    let before_id = opts
        .get("custom-rendezvous-server")
        .cloned()
        .unwrap_or_default();
    let before_relay = opts.get("relay-server").cloned().unwrap_or_default();
    let before_api = opts.get("api-server").cloned().unwrap_or_default();
    let before_key = opts.get("key").cloned().unwrap_or_default();
    let before_pin = opts.get(OPTION_MANUAL_PINNED).cloned().unwrap_or_default();

    write_profile_into_options(&mut opts, profile);
    if clear_manual_pin {
        opts.insert(OPTION_MANUAL_PINNED.to_owned(), "N".to_owned());
        opts.remove(OPTION_LAST_UI_SWITCH_TS);
    }

    let changed = before_id
        != opts
            .get("custom-rendezvous-server")
            .cloned()
            .unwrap_or_default()
        || before_relay != opts.get("relay-server").cloned().unwrap_or_default()
        || before_api != opts.get("api-server").cloned().unwrap_or_default()
        || before_key != opts.get("key").cloned().unwrap_or_default()
        || (clear_manual_pin && before_pin != "N");

    if changed {
        Config::set_options(opts);
        log::info!(
            "Switched active server profile to '{}' (weight {}, {})",
            profile.name,
            profile.priority,
            profile.id_server
        );
    }
    changed
}

pub fn apply_profile_in_service(profile: &ServerProfile) -> bool {
    apply_profile_in_service_inner(profile, false)
}

/// Called once when `RendezvousMediator::start_all` starts.
/// - If no custom server is set yet, probes all profiles and picks the highest-weight reachable one.
/// - If auto-switch is enabled, also ensures we start on the highest-weight reachable server
///   so two machines configured with the same weights automatically converge on the same server.
pub fn ensure_initial_profile_selected() {
    let cfg = load_config();
    if cfg.profiles.is_empty() {
        return;
    }
    let current = Config::get_option("custom-rendezvous-server");
    if !current.trim().is_empty() && !is_auto_switch_enabled(&cfg) {
        return;
    }
    let results = probe_profiles_concurrently(&cfg.profiles, cfg.probe_timeout_ms);
    if let Some(best) = pick_best_reachable_profile(&cfg.profiles, &results, None) {
        apply_profile_in_service(best);
    } else if current.trim().is_empty() {
        if let Some(first) = pick_highest_priority_fallback(&cfg.profiles) {
            apply_profile_in_service(first);
        }
    }
}

/// Called inside `RendezvousMediator::start_all` after a rendezvous connection failure/disconnect.
/// If auto-switch is enabled, the current profile is unreachable, and another configured profile
/// IS reachable, switches to the highest-weight reachable profile so the next iteration connects immediately.
pub fn maybe_auto_failover_on_disconnect() -> bool {
    let cfg = load_config();
    if cfg.profiles.len() < 2 || !is_auto_switch_enabled(&cfg) {
        return false;
    }
    let cooldown = Duration::from_secs(cfg.failover_cooldown_secs.max(3));
    if let Ok(last) = LAST_AUTO_SWITCH.lock() {
        if let Some(ts) = *last {
            if ts.elapsed() < cooldown {
                return false;
            }
        }
    }

    let current_id = active_profile_id(&cfg.profiles);
    let results = probe_profiles_concurrently(&cfg.profiles, cfg.probe_timeout_ms);

    // Never failover if the current server is still reachable over TCP.
    if !current_id.is_empty() {
        if let Some((true, _)) = results.get(&current_id) {
            return false;
        }
    }

    // Current server is unreachable: clear manual pin so future failback works once primary returns.
    let exclude = if current_id.is_empty() {
        None
    } else {
        Some(current_id.as_str())
    };
    if let Some(candidate) = pick_best_reachable_profile(&cfg.profiles, &results, exclude) {
        if apply_profile_in_service_inner(candidate, true) {
            if let Ok(mut last) = LAST_AUTO_SWITCH.lock() {
                *last = Some(Instant::now());
            }
            return true;
        }
    }
    false
}

/// Periodically called by `RendezvousMediator::start_all` (e.g. every 60s) to fail back to a
/// strictly higher-weight server once it recovers — ONLY when auto-switch is enabled, the user
/// did not manually pin a lower-weight server, and there are NO active remote sessions.
#[cfg(not(target_os = "ios"))]
pub fn maybe_auto_failback_to_higher_priority() -> bool {
    let cfg = load_config();
    if cfg.profiles.len() < 2 || !is_auto_switch_enabled(&cfg) || is_manual_pinned() {
        return false;
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if !crate::updater::has_no_active_conns() {
        return false;
    }
    #[cfg(target_os = "android")]
    if !crate::Connection::alive_conns().is_empty() {
        return false;
    }
    let last_ui_switch_ts = Config::get_option(OPTION_LAST_UI_SWITCH_TS)
        .parse::<u64>()
        .unwrap_or(0);
    if last_ui_switch_ts > 0
        && current_unix_secs().saturating_sub(last_ui_switch_ts) < FAILBACK_UI_GRACE_SECS
    {
        return false;
    }
    let cooldown = Duration::from_secs(cfg.failover_cooldown_secs.max(3));
    if let Ok(last) = LAST_AUTO_SWITCH.lock() {
        if let Some(ts) = *last {
            if ts.elapsed() < cooldown {
                return false;
            }
        }
    }

    let current_id = active_profile_id(&cfg.profiles);
    let current_priority = cfg
        .profiles
        .iter()
        .find(|p| p.id == current_id)
        .map(|p| p.priority.min(MAX_PRIORITY))
        .unwrap_or(0);

    let higher: Vec<ServerProfile> = cfg
        .profiles
        .iter()
        .filter(|p| p.id != current_id && p.priority.min(MAX_PRIORITY) > current_priority)
        .cloned()
        .collect();
    if higher.is_empty() {
        return false;
    }

    let results = probe_profiles_concurrently(&higher, cfg.probe_timeout_ms);
    if let Some(candidate) = pick_best_reachable_profile(&higher, &results, None) {
        if apply_profile_in_service(candidate) {
            if let Ok(mut last) = LAST_AUTO_SWITCH.lock() {
                *last = Some(Instant::now());
            }
            log::info!(
                "Higher-weight server '{}' (weight {}) recovered; failing back.",
                candidate.name,
                candidate.priority
            );
            return true;
        }
    }
    false
}

/// Returns the full editable `ServerProfilesConfig` JSON (including priority, key, api_server)
/// for the Flutter GUI management dialog (`main_get_common("server-profiles-config")`).
pub fn get_profiles_config_json() -> String {
    let mut cfg = load_config_for_ui();
    cfg.auto_switch_enabled = is_auto_switch_enabled_for_ui(&cfg);
    cfg.multi_register_enabled = is_multi_register_enabled_for_ui(&cfg);
    serde_json::to_string(&cfg).unwrap_or_else(|_| {
        r#"{"auto_switch_enabled":true,"multi_register_enabled":true,"profiles":[]}"#.to_owned()
    })
}

/// Saves GUI-edited server profiles into RustDesk's shared Config options (automatically synced
/// via IPC to the Windows/macOS/Linux background service), and activates the highest-weight
/// reachable profile when auto-switch is enabled or no server is currently active.
pub fn save_profiles_config_from_ui(raw_json: &str) -> ResultType<()> {
    let parsed: ServerProfilesConfig = serde_json::from_str(raw_json)?;
    let cfg = sanitize_config(parsed);
    let serialized = serde_json::to_string(&cfg)?;

    let options_json = crate::ui_interface::get_options();
    let mut map: HashMap<String, String> = serde_json::from_str(&options_json).unwrap_or_default();
    map.insert(OPTION_PROFILES_JSON.to_owned(), serialized);
    map.insert(
        OPTION_AUTO_SWITCH.to_owned(),
        if cfg.auto_switch_enabled {
            "Y".to_owned()
        } else {
            "N".to_owned()
        },
    );
    map.insert(
        OPTION_MULTI_REGISTER.to_owned(),
        if cfg.multi_register_enabled {
            "Y".to_owned()
        } else {
            "N".to_owned()
        },
    );

    map.insert(OPTION_MANUAL_PINNED.to_owned(), "N".to_owned());
    map.remove(OPTION_LAST_UI_SWITCH_TS);

    if !cfg.profiles.is_empty() {
        let cur_id = map
            .get("custom-rendezvous-server")
            .cloned()
            .unwrap_or_default();
        let cur_key = map.get("key").cloned().unwrap_or_default();
        let matched_id = match_active_profile_id(&cfg.profiles, &cur_id, &cur_key);
        if cfg.auto_switch_enabled || matched_id.is_empty() {
            let results = probe_profiles_concurrently(&cfg.profiles, cfg.probe_timeout_ms);
            if let Some(best) = pick_best_reachable_profile(&cfg.profiles, &results, None) {
                write_profile_into_options(&mut map, best);
            } else if matched_id.is_empty() {
                if let Some(fallback) = pick_highest_priority_fallback(&cfg.profiles) {
                    write_profile_into_options(&mut map, fallback);
                }
            }
        } else if let Some(active_profile) = cfg.profiles.iter().find(|p| p.id == matched_id) {
            write_profile_into_options(&mut map, active_profile);
        }
    }

    clear_probe_cache();
    clear_discovered_peer_profiles();
    crate::ui_interface::try_set_options(map)?;

    #[cfg(target_os = "android")]
    crate::rendezvous_mediator::RendezvousMediator::restart();
    #[cfg(any(target_os = "android", target_os = "ios"))]
    crate::common::test_rendezvous_server();

    Ok(())
}

/// Clears GUI-saved profiles so the client falls back to compile-time embedded defaults (if any).
pub fn reset_profiles_config_from_ui() -> ResultType<()> {
    let options_json = crate::ui_interface::get_options();
    let mut map: HashMap<String, String> = serde_json::from_str(&options_json).unwrap_or_default();
    map.remove(OPTION_PROFILES_JSON);
    map.remove(OPTION_AUTO_SWITCH);
    map.remove(OPTION_MULTI_REGISTER);
    map.remove(OPTION_MANUAL_PINNED);
    map.remove(OPTION_LAST_UI_SWITCH_TS);
    clear_probe_cache();
    clear_discovered_peer_profiles();
    crate::ui_interface::try_set_options(map)?;
    Ok(())
}

/// Builds JSON payload for Flutter UI (`main_get_common("server-profiles-status" | "server-profiles-probe")`),
/// sorted by weight descending (highest priority first).
pub fn get_profiles_status_json(force_probe: bool) -> String {
    let cfg = load_config_for_ui();
    let auto_switch = is_auto_switch_enabled_for_ui(&cfg);
    if cfg.profiles.is_empty() {
        return serde_json::to_string(&ProfilesStatusPayload {
            active_id: String::new(),
            auto_switch_enabled: auto_switch,
            profiles: Vec::new(),
        })
        .unwrap_or_else(|_| {
            r#"{"active_id":"","auto_switch_enabled":true,"profiles":[]}"#.to_owned()
        });
    }

    let current_id_server = crate::ui_interface::get_option("custom-rendezvous-server");
    let current_key = crate::ui_interface::get_option("key");
    let active_id = match_active_profile_id(&cfg.profiles, &current_id_server, &current_key);
    let probe_results = get_or_refresh_probe_results(&cfg, force_probe);

    let mut ordered: Vec<(usize, &ServerProfile)> = cfg.profiles.iter().enumerate().collect();
    ordered.sort_by_key(|(idx, p)| (Reverse(p.priority.min(MAX_PRIORITY)), *idx));

    let profiles = ordered
        .into_iter()
        .map(|(_, p)| {
            let (reachable, latency_ms) =
                probe_results.get(&p.id).copied().unwrap_or((false, None));
            ProfileProbeResult {
                id: p.id.clone(),
                name: p.name.clone(),
                priority: p.priority.min(MAX_PRIORITY),
                id_server: p.id_server.clone(),
                relay_server: p.relay_server.clone(),
                reachable,
                latency_ms,
                active: p.id == active_id,
            }
        })
        .collect();

    serde_json::to_string(&ProfilesStatusPayload {
        active_id,
        auto_switch_enabled: auto_switch,
        profiles,
    })
    .unwrap_or_else(|_| r#"{"active_id":"","auto_switch_enabled":true,"profiles":[]}"#.to_owned())
}

/// Switches profile from the Flutter UI process, forwarding via IPC to the Windows/macOS/Linux
/// background service and restarting `RendezvousMediator`.
/// - `manual_pin = true`: user explicitly clicked a server pill (blocks idle failback until server drops or Auto is toggled).
/// - `manual_pin = false`: automatic cross-server switch for connecting to a peer on another server (allows idle failback after grace window).
pub fn switch_profile_from_ui(profile_id: &str, manual_pin: bool) -> ResultType<bool> {
    let cfg = load_config_for_ui();
    let Some(profile) = cfg.profiles.iter().find(|p| p.id == profile_id) else {
        hbb_common::bail!("Unknown server profile id: {}", profile_id);
    };

    let options_json = crate::ui_interface::get_options();
    let mut map: HashMap<String, String> = serde_json::from_str(&options_json).unwrap_or_default();
    write_profile_into_options(&mut map, profile);
    map.insert(
        OPTION_MANUAL_PINNED.to_owned(),
        if manual_pin { "Y" } else { "N" }.to_owned(),
    );
    map.insert(
        OPTION_LAST_UI_SWITCH_TS.to_owned(),
        current_unix_secs().to_string(),
    );
    crate::ui_interface::try_set_options(map)?;

    #[cfg(target_os = "android")]
    crate::rendezvous_mediator::RendezvousMediator::restart();
    #[cfg(any(target_os = "android", target_os = "ios"))]
    crate::common::test_rendezvous_server();

    #[cfg(any(target_os = "android", target_os = "ios", feature = "flutter"))]
    {
        let event = serde_json::json!({
            "name": "server_profile_changed",
            "profile_id": profile.id,
            "profile_name": profile.name,
        })
        .to_string();
        let _ = crate::flutter::push_global_event(crate::flutter::APP_TYPE_MAIN, event);
    }

    Ok(true)
}

pub fn set_auto_switch_from_ui(enabled: bool) {
    let options_json = crate::ui_interface::get_options();
    let mut map: HashMap<String, String> = serde_json::from_str(&options_json).unwrap_or_default();
    map.insert(
        OPTION_AUTO_SWITCH.to_owned(),
        if enabled { "Y" } else { "N" }.to_owned(),
    );
    if enabled {
        map.insert(OPTION_MANUAL_PINNED.to_owned(), "N".to_owned());
        map.remove(OPTION_LAST_UI_SWITCH_TS);
    }
    let _ = crate::ui_interface::try_set_options(map);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn normalize_host_port_handles_ipv4_domain_and_ipv6() {
        assert_eq!(normalize_host_port("10.0.0.1", 21116), "10.0.0.1:21116");
        assert_eq!(
            normalize_host_port("10.0.0.1:21116", 21116),
            "10.0.0.1:21116"
        );
        assert_eq!(
            normalize_host_port("rd.example.com", 21116),
            "rd.example.com:21116"
        );
        assert_eq!(normalize_host_port("::1", 21116), "[::1]:21116");
        assert_eq!(normalize_host_port("[::1]:21116", 21116), "[::1]:21116");
    }

    #[test]
    fn sanitize_config_clamps_priority_and_dedups_ids() {
        let raw = ServerProfilesConfig {
            auto_switch_enabled: true,
            multi_register_enabled: true,
            probe_timeout_ms: 100,
            failover_cooldown_secs: 1,
            profiles: vec![
                ServerProfile {
                    id: "".into(),
                    name: "".into(),
                    priority: 99,
                    id_server: "10.0.0.1".into(),
                    relay_server: "".into(),
                    api_server: "".into(),
                    key: "k1".into(),
                },
                ServerProfile {
                    id: "net1".into(),
                    name: "B网".into(),
                    priority: 4,
                    id_server: "10.0.0.2".into(),
                    relay_server: "".into(),
                    api_server: "".into(),
                    key: "k2".into(),
                },
                ServerProfile {
                    id: "empty".into(),
                    name: "空行".into(),
                    priority: 8,
                    id_server: "   ".into(),
                    relay_server: "".into(),
                    api_server: "".into(),
                    key: "".into(),
                },
            ],
        };
        let cleaned = sanitize_config(raw);
        assert_eq!(cleaned.probe_timeout_ms, 300);
        assert_eq!(cleaned.failover_cooldown_secs, 3);
        assert_eq!(cleaned.profiles.len(), 2);
        assert_eq!(cleaned.profiles[0].id, "net1");
        assert_eq!(cleaned.profiles[0].name, "网络1");
        assert_eq!(cleaned.profiles[0].priority, 9);
        assert_eq!(cleaned.profiles[1].id, "net1_2");
        assert_eq!(cleaned.profiles[1].priority, 4);
    }

    #[test]
    fn pick_best_reachable_strictly_prefers_higher_priority_over_latency() {
        let profiles = vec![
            ServerProfile {
                id: "low_fast".into(),
                name: "低权重快线".into(),
                priority: 3,
                id_server: "10.0.0.1:21116".into(),
                relay_server: String::new(),
                api_server: String::new(),
                key: "k1".into(),
            },
            ServerProfile {
                id: "high_slow".into(),
                name: "高权重主线".into(),
                priority: 9,
                id_server: "10.0.0.2:21116".into(),
                relay_server: String::new(),
                api_server: String::new(),
                key: "k2".into(),
            },
            ServerProfile {
                id: "tie_second".into(),
                name: "同权重备线".into(),
                priority: 9,
                id_server: "10.0.0.3:21116".into(),
                relay_server: String::new(),
                api_server: String::new(),
                key: "k3".into(),
            },
        ];
        let mut results = HashMap::new();
        results.insert("low_fast".to_owned(), (true, Some(5)));
        results.insert("high_slow".to_owned(), (true, Some(80)));
        results.insert("tie_second".to_owned(), (true, Some(10)));

        // Weight 9 beats weight 3 even with higher latency; among equal weight 9, earlier index wins deterministically.
        let picked = pick_best_reachable_profile(&profiles, &results, None).unwrap();
        assert_eq!(picked.id, "high_slow");

        // When weight 9 #1 is unreachable, weight 9 #2 wins over weight 3.
        results.insert("high_slow".to_owned(), (false, None));
        let picked2 = pick_best_reachable_profile(&profiles, &results, None).unwrap();
        assert_eq!(picked2.id, "tie_second");
    }

    #[test]
    fn probe_and_pick_best_reachable_profile_works() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let open_port = listener.local_addr().unwrap().port();
        let closed_listener = TcpListener::bind("127.0.0.1:0").expect("bind temp");
        let closed_port = closed_listener.local_addr().unwrap().port();
        drop(closed_listener);

        let profiles = vec![
            ServerProfile {
                id: "offline".into(),
                name: "离线网".into(),
                priority: 9,
                id_server: format!("127.0.0.1:{closed_port}"),
                relay_server: String::new(),
                api_server: String::new(),
                key: "k1".into(),
            },
            ServerProfile {
                id: "online".into(),
                name: "在线网".into(),
                priority: 5,
                id_server: format!("127.0.0.1:{open_port}"),
                relay_server: String::new(),
                api_server: String::new(),
                key: "k2".into(),
            },
        ];

        let results = probe_profiles_concurrently(&profiles, 1000);
        assert!(!results.get("offline").unwrap().0);
        assert!(results.get("online").unwrap().0);

        let best = pick_best_reachable_profile(&profiles, &results, Some("offline"))
            .expect("should pick online profile");
        assert_eq!(best.id, "online");
    }

    #[test]
    fn online_query_addr_handles_ipv4_domain_ipv6_and_custom_ports() {
        assert_eq!(
            online_query_addr("10.0.0.1"),
            Some("10.0.0.1:21115".to_owned())
        );
        assert_eq!(
            online_query_addr("10.0.0.1:21116"),
            Some("10.0.0.1:21115".to_owned())
        );
        assert_eq!(
            online_query_addr("rd.example.com:31116"),
            Some("rd.example.com:31115".to_owned())
        );
        assert_eq!(online_query_addr("::1"), Some("[::1]:21115".to_owned()));
        assert_eq!(
            online_query_addr("[::1]:21116"),
            Some("[::1]:21115".to_owned())
        );
        assert_eq!(online_query_addr("10.0.0.1:0"), None);
        assert_eq!(online_query_addr("   "), None);
    }

    #[test]
    fn aggregate_multi_server_online_states_merges_and_prefers_higher_weight() {
        let ids = vec![
            "100001".to_owned(),
            "200002".to_owned(),
            "300003".to_owned(),
            "400004".to_owned(),
        ];
        // Passed in weight-descending order: s1 (W9) -> s2 (W6) -> s3 (W3)
        let per_server = vec![
            ("s1".to_owned(), vec!["100001".to_owned()]),
            (
                "s2".to_owned(),
                vec!["100001".to_owned(), "200002".to_owned()],
            ),
            ("s3".to_owned(), vec!["300003".to_owned()]),
        ];

        let (onlines, offlines, discovered) =
            aggregate_multi_server_online_states(&ids, &per_server);

        assert_eq!(onlines, vec!["100001", "200002", "300003"]);
        assert_eq!(offlines, vec!["400004"]);
        // 100001 online on both s1 and s2 -> higher-weight s1 wins
        assert_eq!(discovered.get("100001").map(|s| s.as_str()), Some("s1"));
        assert_eq!(discovered.get("200002").map(|s| s.as_str()), Some("s2"));
        assert_eq!(discovered.get("300003").map(|s| s.as_str()), Some("s3"));
        assert_eq!(discovered.get("400004"), None);
    }

    #[test]
    fn filter_secondary_profiles_excludes_primary_and_duplicates() {
        let profiles = vec![
            ServerProfile {
                id: "s1".into(),
                name: "yf".into(),
                priority: 9,
                id_server: "rd.mulisoft.com".into(),
                relay_server: String::new(),
                api_server: String::new(),
                key: "k1".into(),
            },
            ServerProfile {
                id: "s2".into(),
                name: "cu".into(),
                priority: 6,
                id_server: "curd.315349.xyz:21116".into(),
                relay_server: String::new(),
                api_server: String::new(),
                key: "k2".into(),
            },
            ServerProfile {
                id: "s3".into(),
                name: "ct".into(),
                priority: 3,
                id_server: "ctrd.315349.xyz".into(),
                relay_server: String::new(),
                api_server: String::new(),
                key: "k3".into(),
            },
            ServerProfile {
                id: "s2_dup".into(),
                name: "cu_dup".into(),
                priority: 2,
                id_server: "CURD.315349.XYZ".into(),
                relay_server: String::new(),
                api_server: String::new(),
                key: "k2".into(),
            },
        ];
        let secondary = filter_secondary_profiles(&profiles, &["rd.mulisoft.com:21116".to_owned()]);
        let ids: Vec<&str> = secondary.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["s2", "s3"]);
    }
}
