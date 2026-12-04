//! The title's level-of-detail, culling, shadow, volumetric and foliage
//! settings, overridden at load (`DARNER_LOD_SCALE`, `DARNER_SMALL_CULL`,
//! `DARNER_VEHICLE_LOD_BIAS`, `DARNER_WORLD_DIST_SCALE`, `DARNER_LOW_SHADOWS`,
//! `DARNER_SHADOW_CASCADES`, `DARNER_SHADOW_DIST`, `DARNER_GRASS_SHADOWS`,
//! `DARNER_SHADOW_EXTRAS`, `DARNER_LOW_VOLUMETRIC`,
//! `DARNER_VOLUMETRIC_QUALITY`, `DARNER_TREE_QUALITY`, `DARNER_TREE_TESS`,
//! `DARNER_FOLIAGE_TIER`, `DARNER_TESS_LOW`, `DARNER_ITER_TIER`; each off
//! without it): fewer and cheaper draws, which is what the GPU's frame is
//! made of here. Measured on 2026-12-04 (RTX 5070, Series S profile, DLSS
//! performance): 9,037 draws and 36.6 ms of GPU a frame at one spot, against
//! the 33.3 ms of 30 fps; no switch of ours had moved the draw count.
//!
//! Ported from VIctory-xmem (lobomfz/VIctory-xmem, `victory-loader/src/
//! detail.rs`), whose places and globals are ToLIManl/VIctory-Hydra's
//! (ecbd78be7, "Stage 14"). What they measured (RTX 3060, Ryzen 5 5600X,
//! 1080p at 0.667 scale; self-reported, one PC, other changes in the same
//! step): world draws 4,069 -> 2,674 a frame at 0.35 / 2.5 / 0.5, 2,369 with
//! 0.25 / 3.5 / 1.5 and lower shadows; the median 17.4 -> 21.7 fps.
//!
//! Most places are in `CSettingsManager::ApplySettings` (+0x22434a0,
//! game_scarlett_master.exe 1.0.2.1, the function `frame_rate` changes the
//! title's rate in): the reads that copy a setting from the live settings
//! into what the engine uses are made to give the value asked for instead.
//! Like `frame_rate`, a place is known by the length and BLAKE3 hash of the
//! title's bytes there, never the bytes (`docs/asset-policy.md`); only our
//! own instructions are written. A switch whose places do not all match
//! changes none of them, and says so.
//!
//! The title does not leave the LOD scale where ApplySettings put it: its
//! LOD start-up (+0x1df5040) stores 1.0 into it again (VIctory, once, some
//! 40 s into a run), while the distance made of it stays. So the globals
//! are also kept at what was asked for the rest of the run ([`hold`]).
//!
//! What the picture loses: `lodScale` sets how far detailed models are
//! drawn, `clamp(s, 0, 1) * 950 + 50` metres (0.35 is 382 m), so lower
//! models and their pop come nearer; `smallCullThreshold` (1.0 as shipped)
//! culls small objects sooner the higher it is; `vehicleLodBias` (0.0) picks
//! lower vehicle models the higher it is; the world distance scale shortens
//! the LOD0/1/2 switch distances (squared, as the title compares them).

#[cfg(windows)]
use crate::frame_rate::Patched;

/// A place in the image: its offset, what it is, and the length and BLAKE3
/// hash (hex) of the title's bytes there, compared before any write.
#[derive(Debug, Clone, Copy)]
pub struct Site {
    pub at: usize,
    pub what: &'static str,
    pub len: usize,
    pub hash: &'static str,
}

/// The global the engine reads the world LOD scale from; the call after
/// [`LOD_SCALE`] (+0x5edebc0) makes [`LOD_METRES_GLOBAL`] of it, from `xmm0`.
pub const LOD_SCALE_GLOBAL: usize = 0xa15e200;
pub const LOD_METRES_GLOBAL: usize = 0x6b520b0;
pub const SMALL_CULL_GLOBAL: usize = 0x684984c;
/// Stored by the vehicle LOD bias's setter (+0x5eef340), which
/// [`VEHICLE_LOD_BIAS`] calls and our code does not.
pub const VEHICLE_LOD_BIAS_GLOBAL: usize = 0x8fe0850;
/// The world LOD0/1/2 distance table [`WORLD_LOD_DIST_SCALE`] reads.
pub const WORLD_LOD_TABLE: usize = 0x7453e24;

/// `vmovss xmm0, [rsi+0xd4]` (`lodScale`) ; `vmovss [+0xa15e200], xmm0`.
pub const LOD_SCALE: Site = Site { at: 0x224360a, what: "world LOD scale", len: 16, hash: "c2ece5fdb8bc433a1b08c9d087d91c06f4ec1e5b3ea6e19f43d507306538acbb" };
/// `vmovss xmm0, [rsi+0x10c]` (`smallCullThreshold`) ; `vmovss [+0x684984c], xmm0`.
pub const SMALL_CULL: Site = Site { at: 0x2243651, what: "small-object cull threshold", len: 16, hash: "55595c4229f8f21a8feea4eb653b05d088e3fd84711c6df4f54bada883b05871" };
/// `vmovss xmm0, [rsi+0x184]` (`vehicleLodBias`) ; `call +0x5eef340`.
pub const VEHICLE_LOD_BIAS: Site = Site { at: 0x2243720, what: "vehicle LOD bias", len: 13, hash: "1e2d98e1dfae6dbd60a9855c513e995ce4f72d756ae5d824c4dc31b744996a8c" };
/// `GetShadowMapResolution`: a 1024 default in `esi`, then a tier-table
/// lookup (`[1536, 1280, 2048, 4096]`) at +12 that our code jumps over or
/// feeds a tier of its own.
pub const SHADOW_RES: Site = Site { at: 0x1ce8bb0, what: "shadow map resolution", len: 35, hash: "1b62f7f95aa09a7b003f6db7b2a06fa8048a1f755febd67ee5574f24d39ae3b9" };
/// `mov dword [rip+d], 4`: the active shadow cascade count; its value at +6.
pub const SHADOW_CASCADE_COUNT: Site = Site { at: 0x5705b63, what: "shadow cascade count", len: 10, hash: "cf9a3be4f2a53c6b1a474bed4c276e1ca300b1b181576efc6c941c291de18c0d" };
/// `vmovss xmm0, [rsi+0x1c4]`: the extended shadow distance.
pub const SHADOW_DIST_EXT: Site = Site { at: 0x5ad09fd, what: "extended shadow distance", len: 8, hash: "a67e77be851ac9f933391f899f33c8b9edeea1c727e3cfe5d45b6e1de35acbf3" };
/// `vmovss xmm0, [rsi+0xbc]`: the four-cascade shadow distance scale.
pub const SHADOW_DIST_CASCADES: Site = Site { at: 0x5ad0a66, what: "cascade shadow distance", len: 8, hash: "3302b86c402c9e5708346b0c9a257fb29925d493ccc218702034cbba350abeed" };
/// `mov ecx, [rsi+0x154]` (`shadowGrassShadows`) ; `call`.
pub const SHADOW_GRASS_CALL: Site = Site { at: 0x22436f4, what: "grass shadows", len: 11, hash: "6de2e987e88f7c27161ef972fe6dda3e47b8cba6991013d79665472bdf4cefd1" };
/// `mov cl, [rsi+0x150]` (`shadowAlphaTintedShadows`) at +0 and `mov al,
/// [rsi+0x159]` (`shadowParticleShadows`) at +20.
pub const SHADOW_ALPHA_PARTICLE: Site = Site { at: 0x5ad0a73, what: "alpha-tinted and particle shadows", len: 32, hash: "084914139665bf34d3e52ba7403169d5c553ded5c8a33ba9e8e47de445e7950a" };
/// The volumetric and reflection map size; its `setg al` at +16 left out,
/// the map is 128 px with 7 mips.
pub const VOLUMETRIC_RES: Site = Site { at: 0x1c9bea0, what: "volumetric map resolution", len: 46, hash: "58e483c6b343a77c0c1d6351442259ed1d1c5521a66e25b29cf8d2e8652fe9ba" };
/// `mov ecx, [rsi+0x194]` (`volumetricsRaymarchQuality`) ; ... ; `call`.
pub const VOL_RAYMARCH_CALL: Site = Site { at: 0x22436c7, what: "volumetrics raymarch quality", len: 14, hash: "ec61f875144cf61f7e8e8a96169c0aff3c3cbec4d8829dea2ddd2b948b7d3d7e" };
/// `mov ecx, [rsi+0x190]` (`volumetricsLightingQuality`) ; `call`.
pub const VOL_LIGHT_CALL: Site = Site { at: 0x22436d5, what: "volumetrics lighting quality", len: 11, hash: "6edc7e49f95c164c07cfc19e45f1cd7a926ed4553c4509a1bf53b679fc318658" };
/// `mov cl, [rsi+0x17c]` (`treeTessellationEnabled`) ; `call`.
pub const TREE_TESS_CALL: Site = Site { at: 0x22436e9, what: "tree tessellation", len: 11, hash: "2fe7a5c0d99dda04d8b3358887cffbae0ec66191eadd04522b7f6c621b5ea3d0" };
/// `mov ecx, [rsi+0x178]` (`treeQuality`) ; `call`, the first of two.
pub const TREE_QUAL_1_CALL: Site = Site { at: 0x22436ff, what: "tree quality (first)", len: 11, hash: "20556962e8b77d89f2539c0ec87dae45c2a2c283a51caca5398e0d006833100c" };
pub const TREE_QUAL_2_CALL: Site = Site { at: 0x2243715, what: "tree quality (second)", len: 11, hash: "2dd8bf8c32cd1440beb1b16ea8adeecab66b14c86c4831f4628df3b36183a018" };
/// `mov ecx, [rsi+0x180]` (the foliage distance tier) ; `call`.
pub const FOLIAGE_LOD_TIER: Site = Site { at: 0x224370a, what: "foliage distance tier", len: 11, hash: "a710c9d419a57e6bc1c84382549e5c8a11f8e32745ec217b74268b5d6b9ba115" };
/// `mov ecx, [rsi+0x80]` (`tessellation`) ; `mov edx, [rsi+0xb8]`
/// (`deepsurfaceQuality`) ; `call`.
pub const TESS_DEEPSURF_CALL: Site = Site { at: 0x2243738, what: "tessellation and deep surface quality", len: 17, hash: "42fb4117e857e92d5327612897de8787d1f9a7494ad0b5f80b6f6440121da065" };
/// `mov ecx, [rsi+0x60]` ; `mov edx, [rsi+0xd0]` ; `call +0x59d8fc0`: the
/// tier of a subsystem's iteration counts.
pub const SUBSYSTEM_ITER_TIER: Site = Site { at: 0x2243767, what: "subsystem iteration tier", len: 14, hash: "b557672c29f5a3f56503c5ebf98f0f4405a810e97e3b5cce971dc9109d6df90c" };
/// The three world LOD distances squared and stored, read one by one from
/// [`WORLD_LOD_TABLE`] and multiplied by the scale already in `xmm0`.
pub const WORLD_LOD_DIST_SCALE: Site = Site { at: 0x4fd06cb, what: "world LOD distance scale", len: 65, hash: "478927939230de048b43a462c49555bb5711b6b545be30743dc882a1e6353d8b" };

/// Our code at `offset` into `site`.
#[derive(Debug, Clone)]
pub struct Write {
    pub site: &'static Site,
    pub offset: usize,
    pub code: Vec<u8>,
}

/// One switch's ask: its writes (all or none), its value for the log, and
/// the globals kept at their values.
#[derive(Debug, Clone)]
pub struct Asked {
    pub switch: &'static str,
    pub value: String,
    pub writes: Vec<Write>,
    pub held: Vec<(usize, f32)>,
}

/// `rel32` from the end of an instruction at image offset `next` to `to`.
fn rel(to: usize, next: usize) -> [u8; 4] {
    ((to as i64 - next as i64) as i32).to_le_bytes()
}

/// `mov eax, scale ; mov [+0xa15e200], eax ; vmovd xmm0, eax ; nop` (16
/// bytes), so the call after it is handed the same value in `xmm0`.
pub fn lod_scale_code(scale: f32) -> Vec<u8> {
    let mut c = vec![0xb8];
    c.extend(scale.to_bits().to_le_bytes());
    c.extend([0x89, 0x05]);
    c.extend(rel(LOD_SCALE_GLOBAL, LOD_SCALE.at + c.len() + 4));
    c.extend([0xc5, 0xf9, 0x6e, 0xc0, 0x90]);
    c
}

/// `mov dword [rip+d], value` storing to `global` from `site`, padded with
/// `nop` to the site's length.
fn store_code(site: &Site, global: usize, value: f32) -> Vec<u8> {
    let mut c = vec![0xc7, 0x05];
    // (The displacement counts from the end of the instruction, past its
    // four bytes of value.)
    c.extend(rel(global, site.at + c.len() + 8));
    c.extend(value.to_bits().to_le_bytes());
    c.resize(site.len, 0x90);
    c
}

/// `mov ecx, tier ; nop` over a `mov ecx, [rsi+d]` (6 bytes); the call
/// after it is left as it is.
fn ecx(tier: u32) -> Vec<u8> {
    let mut c = vec![0xb9];
    c.extend(tier.to_le_bytes());
    c.push(0x90);
    c
}

/// The world LOD distances made of `scale` squared times the title's
/// factor in `xmm0` and its table, and stored the way the title stores
/// them (65 bytes, the rest `nop`).
pub fn world_dist_code(scale: f32) -> Vec<u8> {
    let at = WORLD_LOD_DIST_SCALE.at;
    let mut c = vec![0xb8];
    c.extend((scale * scale).to_bits().to_le_bytes()); // mov eax, s²
    c.extend([0xc5, 0xf9, 0x6e, 0xc8]); // vmovd xmm1, eax
    c.extend([0xc5, 0xfa, 0x59, 0xc1]); // vmulss xmm0, xmm0, xmm1
    c.extend([0xc5, 0xf8, 0xc6, 0xc0, 0x00]); // vshufps xmm0, xmm0, xmm0, 0
    c.extend([0xc5, 0xf8, 0x10, 0x0d]); // vmovups xmm1, [table]
    c.extend(rel(WORLD_LOD_TABLE, at + c.len() + 4));
    c.extend([0xc5, 0xf0, 0x59, 0xc9]); // vmulps xmm1, xmm1, xmm1
    c.extend([0xc5, 0xf0, 0x59, 0xc8]); // vmulps xmm1, xmm1, xmm0
    c.extend([0x48, 0x8b, 0x07]); // mov rax, [rdi]
    c.extend([0xc5, 0xf8, 0x13, 0x08]); // vmovlps [rax], xmm1
    c.extend([0xc4, 0xe3, 0x79, 0x17, 0x48, 0x08, 0x02]); // vextractps [rax+8], xmm1, 2
    c.resize(WORLD_LOD_DIST_SCALE.len, 0x90);
    c
}

fn is_off(spec: &str) -> bool {
    let s = spec.trim();
    s.is_empty() || s == "0" || s.eq_ignore_ascii_case("off")
}

/// A number in `range`; empty, `0` or `off` is `None` (the title's own).
pub fn parse(spec: &str, range: std::ops::RangeInclusive<f32>) -> Option<f32> {
    if is_off(spec) {
        return None;
    }
    spec.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v != 0.0 && range.contains(v))
}

fn one_of(spec: &str, words: &[&str]) -> bool {
    let s = spec.trim().to_ascii_lowercase();
    words.contains(&s.as_str())
}

fn tier(spec: &str) -> Option<u32> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "0" | "low" => Some(0),
        "1" | "med" => Some(1),
        "2" | "high" => Some(2),
        "3" | "ultra" => Some(3),
        _ => None,
    }
}

fn write(site: &'static Site, offset: usize, code: Vec<u8>) -> Write {
    Write { site, offset, code }
}

/// What the switches ask, read through `var` (the environment in a run).
/// A value out of range is said and left alone.
pub fn asked_with(var: impl Fn(&str) -> Option<String>) -> Vec<Asked> {
    let mut asked = Vec::new();
    let mut ask = |switch: &'static str, value: String, writes: Vec<Write>, held: Vec<(usize, f32)>| {
        asked.push(Asked { switch, value, writes, held });
    };
    let number = |switch: &str, range: std::ops::RangeInclusive<f32>| -> Option<f32> {
        let spec = var(switch)?;
        let value = parse(&spec, range.clone());
        if value.is_none() && !is_off(&spec) {
            eprintln!("detail: {switch}={spec}: expected {} to {}, or 0/off for the title's own", range.start(), range.end());
        }
        value
    };
    if let Some(s) = number("DARNER_LOD_SCALE", 0.05..=1.0) {
        let metres = s.clamp(0.0, 1.0) * 950.0 + 50.0;
        ask("DARNER_LOD_SCALE", format!("{s} ({metres:.0} m)"), vec![write(&LOD_SCALE, 0, lod_scale_code(s))], vec![(LOD_SCALE_GLOBAL, s), (LOD_METRES_GLOBAL, metres)]);
    }
    if let Some(t) = number("DARNER_SMALL_CULL", 0.25..=128.0) {
        ask("DARNER_SMALL_CULL", format!("{t}"), vec![write(&SMALL_CULL, 0, store_code(&SMALL_CULL, SMALL_CULL_GLOBAL, t))], vec![(SMALL_CULL_GLOBAL, t)]);
    }
    if let Some(b) = number("DARNER_VEHICLE_LOD_BIAS", -2.0..=4.0) {
        ask("DARNER_VEHICLE_LOD_BIAS", format!("{b}"), vec![write(&VEHICLE_LOD_BIAS, 0, store_code(&VEHICLE_LOD_BIAS, VEHICLE_LOD_BIAS_GLOBAL, b))], vec![(VEHICLE_LOD_BIAS_GLOBAL, b)]);
    }
    if let Some(s) = number("DARNER_WORLD_DIST_SCALE", 0.05..=1.0) {
        ask("DARNER_WORLD_DIST_SCALE", format!("{s:.2}"), vec![write(&WORLD_LOD_DIST_SCALE, 0, world_dist_code(s))], Vec::new());
    }
    if let Some(spec) = var("DARNER_LOW_SHADOWS") {
        // At +7 `mov esi, size` (the default the lookup is skipped to keep);
        // at +12 `mov edx, tier` and either a jump past the lookup or `mov
        // eax, edx` into it.
        const SKIP: [u8; 2] = [0xeb, 0x0b];
        const LOOK: [u8; 2] = [0x89, 0xd0];
        let tier = |t: u8, then: [u8; 2]| [0xba, t, 0, 0, 0, then[0], then[1]].to_vec();
        let esi = |px: u32| {
            let mut c = vec![0xbe];
            c.extend(px.to_le_bytes());
            c
        };
        let ws = match spec.trim().to_ascii_lowercase().as_str() {
            "512" | "micro" => Some(("512px", vec![write(&SHADOW_RES, 7, esi(512)), write(&SHADOW_RES, 12, tier(1, SKIP))])),
            "768" => Some(("768px", vec![write(&SHADOW_RES, 7, esi(768)), write(&SHADOW_RES, 12, tier(1, SKIP))])),
            "2" | "1024" | "ultra" => Some(("1024px", vec![write(&SHADOW_RES, 12, tier(1, SKIP))])),
            "1" | "1280" | "low" => Some(("1280px", vec![write(&SHADOW_RES, 12, tier(1, LOOK))])),
            "1536" | "med" => Some(("1536px", vec![write(&SHADOW_RES, 12, tier(0, LOOK))])),
            "2048" | "high" => Some(("2048px", vec![write(&SHADOW_RES, 12, tier(2, LOOK))])),
            _ => None,
        };
        if let Some((label, writes)) = ws {
            ask("DARNER_LOW_SHADOWS", label.into(), writes, Vec::new());
        }
    }
    if let Some(c) = var("DARNER_SHADOW_CASCADES").and_then(|s| s.trim().parse::<u32>().ok()).filter(|c| (1..=3).contains(c)) {
        ask("DARNER_SHADOW_CASCADES", format!("{c}"), vec![write(&SHADOW_CASCADE_COUNT, 6, c.to_le_bytes().to_vec())], Vec::new());
    }
    if var("DARNER_SHADOW_DIST").is_some_and(|s| one_of(&s, &["0", "low", "min", "off"])) {
        // vxorps xmm0, xmm0, xmm0 ; nop x4
        let zero = vec![0xc5, 0xf8, 0x57, 0xc0, 0x90, 0x90, 0x90, 0x90];
        ask("DARNER_SHADOW_DIST", "min".into(), vec![write(&SHADOW_DIST_EXT, 0, zero.clone()), write(&SHADOW_DIST_CASCADES, 0, zero)], Vec::new());
    }
    if var("DARNER_GRASS_SHADOWS").is_some_and(|s| one_of(&s, &["0", "off", "low", "false"])) {
        ask("DARNER_GRASS_SHADOWS", "off".into(), vec![write(&SHADOW_GRASS_CALL, 0, ecx(0))], Vec::new());
    }
    if var("DARNER_SHADOW_EXTRAS").is_some_and(|s| one_of(&s, &["0", "off", "false"])) {
        // mov cl, 0 / mov al, 0 ; nop x4
        ask(
            "DARNER_SHADOW_EXTRAS",
            "off".into(),
            vec![write(&SHADOW_ALPHA_PARTICLE, 0, vec![0xb1, 0, 0x90, 0x90, 0x90, 0x90]), write(&SHADOW_ALPHA_PARTICLE, 20, vec![0xb0, 0, 0x90, 0x90, 0x90, 0x90])],
            Vec::new(),
        );
    }
    if var("DARNER_LOW_VOLUMETRIC").is_some_and(|s| one_of(&s, &["1", "on", "low", "128"])) {
        ask("DARNER_LOW_VOLUMETRIC", "128px/7 mips".into(), vec![write(&VOLUMETRIC_RES, 16, vec![0x90; 3])], Vec::new());
    }
    if let Some(t) = var("DARNER_VOLUMETRIC_QUALITY").as_deref().and_then(tier) {
        ask("DARNER_VOLUMETRIC_QUALITY", format!("{t}"), vec![write(&VOL_RAYMARCH_CALL, 0, ecx(t)), write(&VOL_LIGHT_CALL, 0, ecx(t))], Vec::new());
    }
    if var("DARNER_TREE_TESS").is_some_and(|s| one_of(&s, &["0", "off", "false"])) {
        ask("DARNER_TREE_TESS", "off".into(), vec![write(&TREE_TESS_CALL, 0, vec![0xb1, 0, 0x90, 0x90, 0x90, 0x90])], Vec::new());
    }
    if let Some(t) = var("DARNER_TREE_QUALITY").as_deref().and_then(tier) {
        ask("DARNER_TREE_QUALITY", format!("{t}"), vec![write(&TREE_QUAL_1_CALL, 0, ecx(t)), write(&TREE_QUAL_2_CALL, 0, ecx(t))], Vec::new());
    }
    if var("DARNER_FOLIAGE_TIER").is_some_and(|s| one_of(&s, &["0", "low", "off"])) {
        ask("DARNER_FOLIAGE_TIER", "0".into(), vec![write(&FOLIAGE_LOD_TIER, 0, ecx(0))], Vec::new());
    }
    if var("DARNER_TESS_LOW").is_some_and(|s| one_of(&s, &["1", "on", "low", "true"])) {
        // mov ecx, 0 ; nop ; mov edx, 0 ; nop
        let mut code = ecx(0);
        code.extend([0xba, 0, 0, 0, 0, 0x90]);
        ask("DARNER_TESS_LOW", "low".into(), vec![write(&TESS_DEEPSURF_CALL, 0, code)], Vec::new());
    }
    if var("DARNER_ITER_TIER").is_some_and(|s| one_of(&s, &["0", "low", "off"])) {
        // xor ecx, ecx ; xor edx, edx ; nop x5
        ask("DARNER_ITER_TIER", "0".into(), vec![write(&SUBSYSTEM_ITER_TIER, 0, vec![0x31, 0xc9, 0x31, 0xd2, 0x90, 0x90, 0x90, 0x90, 0x90])], Vec::new());
    }
    asked
}

/// What the environment asks.
pub fn asked() -> Vec<Asked> {
    asked_with(|name| std::env::var(name).ok())
}

/// Keeps `held` (globals by their offsets, and their values) at those
/// values: looked at twice a second, put back if the title stored another.
#[cfg(windows)]
fn hold(base: usize, held: Vec<(usize, f32)>) {
    let spawned = std::thread::Builder::new().name("darner-lod".into()).spawn(move || {
        let mut said = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            for &(offset, value) in &held {
                let at = (base + offset) as *mut u32;
                // SAFETY: an aligned global in the data of the title's image,
                // which stays mapped; the title reads and writes it with plain
                // 32-bit loads and stores as well.
                let was = f32::from_bits(unsafe { at.read_volatile() });
                if was == value {
                    continue;
                }
                // SAFETY: as above.
                unsafe { at.write_volatile(value.to_bits()) };
                if said < 16 {
                    said += 1;
                    tracing::info!(global = format_args!("{offset:#x}"), was, now = value, "detail: put back to what was asked");
                }
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "detail: no thread to keep the values asked for");
    }
}

/// Writes one switch's code: every site compared first, and nothing
/// written unless all match.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
unsafe fn apply_one(base: usize, size: usize, writes: &[Write]) -> Patched {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    for w in writes {
        let site = w.site;
        if w.offset + w.code.len() > site.len || site.at.checked_add(site.len).is_none_or(|end| end > size) {
            return Patched::Failed("outside the image");
        }
        // SAFETY: the caller guarantees the image is mapped and readable.
        let bytes = unsafe { std::slice::from_raw_parts((base + site.at) as *const u8, site.len) };
        if blake3::hash(bytes).to_hex().as_str() != site.hash {
            return Patched::Differs;
        }
    }
    let mut permissions = Vec::with_capacity(writes.len() * 2);
    let mut done = Patched::Done;
    'writes: for w in writes {
        let start = base + w.site.at + w.offset;
        // One page at a time: VirtualProtect gives back only the first
        // page's previous protection.
        for at in [start, start + w.code.len() - 1] {
            let mut old = 0;
            // SAFETY: inside the image, and no code of it runs.
            if unsafe { VirtualProtect(at as *const _, 1, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
                done = Patched::Failed("Windows would not make it writable");
                break 'writes;
            }
            permissions.push((at, old));
        }
    }
    if done == Patched::Done {
        for w in writes {
            let at = base + w.site.at + w.offset;
            // SAFETY: every page of it is writable and the title has yet to run.
            unsafe {
                std::ptr::copy_nonoverlapping(w.code.as_ptr(), at as *mut u8, w.code.len());
                if FlushInstructionCache(GetCurrentProcess(), at as *const _, w.code.len()) == 0 {
                    tracing::warn!(offset = w.site.at, "detail: instruction cache flush failed");
                }
            }
        }
    }
    for (at, protection) in permissions.into_iter().rev() {
        let mut old = 0;
        // SAFETY: undone in reverse, which restores the first protection
        // when two ends share a page.
        if unsafe { VirtualProtect(at as *const _, 1, protection, &mut old) } == 0 {
            tracing::warn!(offset = at - base, "detail: page protection could not be restored");
        }
    }
    done
}

/// Applies what the switches ask for, and keeps it so ([`hold`]); a line
/// each in the log and on standard output.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize) {
    let mut held = Vec::new();
    for ask in asked() {
        // SAFETY: the caller's promise.
        let done = unsafe { apply_one(base, size, &ask.writes) };
        let what: Vec<_> = ask.writes.iter().map(|w| w.site.what).collect();
        let what = what.join(", ");
        match done {
            Patched::Done => tracing::info!(switch = ask.switch, value = %ask.value, what, "detail: patched"),
            Patched::Differs => tracing::warn!(switch = ask.switch, what, "detail: not patched, the title's bytes there are not the ones expected (another build?)"),
            Patched::Failed(why) => tracing::warn!(switch = ask.switch, what, why, "detail: not patched"),
            Patched::Withheld => tracing::warn!(switch = ask.switch, what, "detail: not patched"),
        }
        println!("detail: {}={} ({what}): {done:?}", ask.switch, ask.value);
        if done == Patched::Done {
            held.extend(ask.held);
        }
    }
    if !held.is_empty() {
        hold(base, held);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [&Site; 19] = [
        &LOD_SCALE,
        &SMALL_CULL,
        &VEHICLE_LOD_BIAS,
        &SHADOW_RES,
        &SHADOW_CASCADE_COUNT,
        &SHADOW_DIST_EXT,
        &SHADOW_DIST_CASCADES,
        &SHADOW_GRASS_CALL,
        &SHADOW_ALPHA_PARTICLE,
        &VOLUMETRIC_RES,
        &VOL_RAYMARCH_CALL,
        &VOL_LIGHT_CALL,
        &TREE_TESS_CALL,
        &TREE_QUAL_1_CALL,
        &TREE_QUAL_2_CALL,
        &FOLIAGE_LOD_TIER,
        &TESS_DEEPSURF_CALL,
        &SUBSYSTEM_ITER_TIER,
        &WORLD_LOD_DIST_SCALE,
    ];

    /// Where the `rel32` ending at `end` of `code` placed at `at` points.
    fn target(at: usize, code: &[u8], end: usize) -> usize {
        (at as i64 + end as i64 + i64::from(i32::from_le_bytes(code[end - 4..end].try_into().unwrap()))) as usize
    }

    #[test]
    fn the_sites_are_hashes_and_do_not_overlap() {
        for site in ALL {
            assert!(site.hash.len() == 64 && site.hash.bytes().all(|b| b.is_ascii_hexdigit()), "{}", site.what);
        }
        for a in ALL {
            for b in ALL {
                if !std::ptr::eq(a, b) {
                    assert!(a.at + a.len <= b.at || b.at + b.len <= a.at, "{} and {}", a.what, b.what);
                }
            }
        }
        for site in crate::frame_rate::SITES {
            for d in ALL {
                assert!(site.at + site.len <= d.at || d.at + d.len <= site.at, "{} overlaps a frame-rate site", d.what);
            }
        }
    }

    #[test]
    fn the_stores_reach_their_globals() {
        let code = lod_scale_code(0.35);
        assert_eq!(code.len(), LOD_SCALE.len);
        assert_eq!(f32::from_bits(u32::from_le_bytes(code[1..5].try_into().unwrap())), 0.35);
        assert_eq!(target(LOD_SCALE.at, &code, 11), LOD_SCALE_GLOBAL);
        for (site, global) in [(&SMALL_CULL, SMALL_CULL_GLOBAL), (&VEHICLE_LOD_BIAS, VEHICLE_LOD_BIAS_GLOBAL)] {
            let code = store_code(site, global, 2.5);
            assert_eq!(code.len(), site.len);
            // (The displacement is followed by the four bytes of value.)
            let d = i32::from_le_bytes(code[2..6].try_into().unwrap());
            assert_eq!((site.at as i64 + 10 + i64::from(d)) as usize, global);
            assert_eq!(f32::from_bits(u32::from_le_bytes(code[6..10].try_into().unwrap())), 2.5);
        }
        let code = world_dist_code(0.35);
        assert_eq!(code.len(), WORLD_LOD_DIST_SCALE.len);
        assert_eq!(target(WORLD_LOD_DIST_SCALE.at, &code, 26), WORLD_LOD_TABLE);
    }

    #[test]
    fn every_switch_fits_its_sites() {
        let all = |name: &str| -> Option<String> {
            Some(
                match name {
                    "DARNER_LOD_SCALE" => "0.1",
                    "DARNER_SMALL_CULL" => "12",
                    "DARNER_VEHICLE_LOD_BIAS" => "2.5",
                    "DARNER_WORLD_DIST_SCALE" => "0.35",
                    "DARNER_LOW_SHADOWS" => "768",
                    "DARNER_SHADOW_CASCADES" => "1",
                    "DARNER_SHADOW_DIST" => "low",
                    "DARNER_GRASS_SHADOWS" => "0",
                    "DARNER_SHADOW_EXTRAS" => "0",
                    "DARNER_LOW_VOLUMETRIC" => "1",
                    "DARNER_VOLUMETRIC_QUALITY" => "1",
                    "DARNER_TREE_QUALITY" => "1",
                    "DARNER_TREE_TESS" => "0",
                    "DARNER_FOLIAGE_TIER" => "0",
                    "DARNER_TESS_LOW" => "1",
                    "DARNER_ITER_TIER" => "0",
                    _ => return None,
                }
                .into(),
            )
        };
        let asked = asked_with(all);
        assert_eq!(asked.len(), 16);
        for ask in &asked {
            for w in &ask.writes {
                assert!(w.offset + w.code.len() <= w.site.len, "{} at {}", ask.switch, w.site.what);
            }
        }
        assert!(asked_with(|_| None).is_empty());
        assert!(asked_with(|_| Some("off".into())).iter().all(|a| !matches!(a.switch, "DARNER_LOD_SCALE" | "DARNER_SMALL_CULL")));
    }

    #[test]
    fn values_out_of_range_are_the_titles_own() {
        assert_eq!(parse("0.35", 0.05..=1.0), Some(0.35));
        assert_eq!(parse("off", 0.05..=1.0), None);
        assert_eq!(parse("0", 0.05..=1.0), None);
        assert_eq!(parse("2", 0.05..=1.0), None);
        assert_eq!(parse("nan", 0.05..=1.0), None);
    }
}
