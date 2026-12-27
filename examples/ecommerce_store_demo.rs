//! Standalone local loopback server for the content-heavy **Northridge Field &
//! Studio** e-commerce storefront, written 100% in Wodget and compiled via the
//! first-class WebAssembly actor target (`compile_wasm_linked` — `0 B app.js`,
//! `0 B ses.js`).
//!
//! Usage:
//!   cargo run --locked --example ecommerce_store_demo -- [PORT]
//!
//! All catalog, review, newsletter, and checkout data is 100% synthetic and
//! local-only.

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    env, fs,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use wodget::{
    check::Policy,
    source_files,
    wasm::{WasmBundle, WasmEmitOptions, compile_wasm_linked},
    web::{ApplicationBase, profile::Profile},
};

const STRICT_WASM_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

#[derive(Clone, Serialize, Deserialize)]
struct Product {
    sku: String,
    name: String,
    brand: String,
    category: String,
    tagline: String,
    description: String,
    price: u64,
    compare_at: u64,
    rating: f64,
    review_count: u64,
    stock: u64,
    badge: String,
    art_kind: String,
    accent: String,
    trim: String,
    weight: String,
    dimensions: String,
    materials: String,
    weather: String,
    warranty: String,
    variant_a: String,
    variant_b: String,
    variant_c: String,
    featured_rank: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Review {
    id: String,
    sku: String,
    author: String,
    rating: u64,
    title: String,
    body: String,
    date: String,
    verified: bool,
}

#[derive(Deserialize)]
struct ReviewDraft {
    sku: String,
    author: String,
    rating: f64,
    title: String,
    body: String,
}

#[derive(Deserialize)]
struct CartItemInput {
    qty: f64,
}

#[derive(Deserialize)]
struct OrderRequest {
    customer_name: String,
    email: String,
    shipping_speed: String,
    total: f64,
    items: Vec<CartItemInput>,
}

#[derive(Deserialize)]
struct NewsletterInput {
    email: String,
    interest: String,
}

struct StoreBackend {
    products: Vec<Product>,
    reviews: Vec<Review>,
    subscribers: Vec<(String, String)>,
    next_order_seq: u64,
    next_review_seq: u64,
}

struct ServerState {
    bundle: WasmBundle,
    actor_wasm: Vec<u8>,
    broker_wasm: Vec<u8>,
    backend: Mutex<StoreBackend>,
}

fn find_first_existing(candidates: &[PathBuf]) -> io::Result<(Vec<u8>, PathBuf)> {
    for path in candidates {
        if path.is_file() {
            return Ok((fs::read(path)?, path.clone()));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "missing prebuilt WASM binary; checked: {}",
            candidates
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    ))
}

fn load_runtime_binaries(repo_root: &Path) -> io::Result<(Vec<u8>, PathBuf, Vec<u8>, PathBuf)> {
    let mut actor_candidates = Vec::new();
    if let Ok(p) = env::var("WODGET_ACTOR_WASM") {
        actor_candidates.push(PathBuf::from(p));
    }
    actor_candidates.push(repo_root.join(
        "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime_core.wasm",
    ));
    actor_candidates
        .push(repo_root.join(
            "crates/actor-wasm-runtime/target/wasm32-wasip1/release/actor_wasm_runtime.wasm",
        ));

    let mut broker_candidates = Vec::new();
    if let Ok(p) = env::var("WODGET_BROKER_WASM") {
        broker_candidates.push(PathBuf::from(p));
    }
    broker_candidates.push(
        repo_root
            .join("crates/fetch-broker-wasm/target/wasm32-wasip1/release/fetch_broker_wasm.wasm"),
    );

    let (actor_bytes, actor_path) = find_first_existing(&actor_candidates)?;
    let (broker_bytes, broker_path) = find_first_existing(&broker_candidates)?;
    Ok((actor_bytes, actor_path, broker_bytes, broker_path))
}

#[allow(clippy::too_many_arguments)]
fn prod(
    sku: &str,
    name: &str,
    brand: &str,
    category: &str,
    tagline: &str,
    description: &str,
    price: u64,
    compare_at: u64,
    rating: f64,
    review_count: u64,
    stock: u64,
    badge: &str,
    art_kind: &str,
    accent: &str,
    weight: &str,
    dimensions: &str,
    materials: &str,
    weather: &str,
    warranty: &str,
    variant_a: &str,
    variant_b: &str,
    variant_c: &str,
    featured_rank: u64,
) -> Product {
    Product {
        sku: sku.to_owned(),
        name: name.to_owned(),
        brand: brand.to_owned(),
        category: category.to_owned(),
        tagline: tagline.to_owned(),
        description: description.to_owned(),
        price,
        compare_at,
        rating,
        review_count,
        stock,
        badge: badge.to_owned(),
        art_kind: art_kind.to_owned(),
        accent: accent.to_owned(),
        trim: accent.to_owned(),
        weight: weight.to_owned(),
        dimensions: dimensions.to_owned(),
        materials: materials.to_owned(),
        weather: weather.to_owned(),
        warranty: warranty.to_owned(),
        variant_a: variant_a.to_owned(),
        variant_b: variant_b.to_owned(),
        variant_c: variant_c.to_owned(),
        featured_rank,
    }
}

fn synthetic_catalog() -> Vec<Product> {
    vec![
        // --- CARRY & PACKS (7) ---
        prod(
            "NR-PK-28",
            "Ridgepack 28L Technical Daypack",
            "Northridge",
            "Carry",
            "Full-clamshell 420D sailcloth pack with suspended 16-inch laptop vault and removable aluminum stay.",
            "Built to cross cleanly between daily studio commutes and ridge-line overnight loops. The Ridgepack 28L opens flat like a technical trunk, features dual external stretch water sleeves, urethane-sealed YKK AquaGuard tracks, and a breathable molded EVA back panel engineered for all-day load transfer.",
            245,
            285,
            4.9,
            184,
            14,
            "STAFF PICK",
            "pack",
            "pine",
            "1,140 g",
            "51 × 30 × 19 cm",
            "420D Recycled Nylon Ripstop, 6061 Aluminum",
            "IPX5 Stormproof",
            "Lifetime Field Repair",
            "Pine Ripstop",
            "Obsidian Slate",
            "Canyon Rust",
            1,
        ),
        prod(
            "NR-PK-20",
            "Courier 20L Weatherproof Rolltop",
            "Northridge",
            "Carry",
            "Streamlined commuter rolltop with magnetic Fidlock buckle and side-access document sleeve.",
            "Designed for cyclists and rail commuters who refuse soggy electronics. Welded interior seams keep cloudbursts completely outside while an independent side zipper retrieves laptops and notebooks without unrolling the main collar.",
            168,
            0,
            4.8,
            129,
            22,
            "BESTSELLER",
            "pack",
            "slate",
            "860 g",
            "46 × 28 × 15 cm",
            "300D TPU-Coated Canvas, Fidlock Hardware",
            "IPX6 Heavy Rain",
            "Lifetime Field Repair",
            "Obsidian Slate",
            "Deep Navy",
            "Alpine Olive",
            4,
        ),
        prod(
            "NR-DF-60",
            "Glacier 60L Expedition Haul Duffle",
            "Northridge",
            "Carry",
            "Abrasion-proof 900D TPU basecamp duffle with stowable alpine shoulder harness and lockable storm zip.",
            "Sized for week-long field assignments and overhead expedition racks alike. Reinforced hypalon haul loops on all four faces make loading into roof boxes or floatplanes effortless, while internal mesh dividers separate wet layers from electronics.",
            295,
            330,
            4.9,
            94,
            8,
            "SAVE $35",
            "duffle",
            "rust",
            "1,580 g",
            "64 × 35 × 29 cm",
            "900D Recycled Ballistic TPU, Hypalon",
            "IPX6 Weather-Sealed",
            "Lifetime Field Repair",
            "Canyon Rust",
            "Pine Ripstop",
            "Charcoal",
            6,
        ),
        prod(
            "NR-PK-42",
            "Traverse 42L Alpine Pack",
            "Northridge",
            "Carry",
            "Multi-day technical rucksack with dual-stay suspension, floating lid, and ice-axe lash system.",
            "Engineered for three-season backcountry routes where load stability matters. A twin 7075 aluminum frame transfers up to 18 kg directly onto an articulated hip belt, while a quick-cinch top collar expands capacity by 6 liters when carrying extra rations.",
            340,
            0,
            4.8,
            67,
            5,
            "LOW STOCK",
            "pack",
            "olive",
            "1,490 g",
            "61 × 32 × 23 cm",
            "500D Cordura Dyneema Grid",
            "DWR Storm Shell",
            "Lifetime Field Repair",
            "Alpine Olive",
            "Obsidian Slate",
            "Ochre Clay",
            11,
        ),
        prod(
            "NR-DF-35",
            "Transit 35L Carry-On Weekender",
            "Northridge",
            "Carry",
            "Structured cabin-compliant duffle with pass-through luggage sleeve and dedicated shoe tunnel.",
            "Meets strict international regional carry-on sizers while swallowing four days of apparel and a compact tripod. Lay-flat garment compression wings keep linen shirts crisp without bulky packing cubes.",
            215,
            0,
            4.7,
            81,
            19,
            "",
            "duffle",
            "navy",
            "1,120 g",
            "50 × 30 × 22 cm",
            "600D Waxed Ripstop, Brass Pulls",
            "Weather-Resistant DWR",
            "Lifetime Field Repair",
            "Deep Navy",
            "Charcoal",
            "Ochre Clay",
            15,
        ),
        prod(
            "NR-PK-14",
            "Fieldwork 14L Camera Sling Pack",
            "Northridge",
            "Carry",
            "Quick-swing padded optics pack holding one full-frame body, two primes, and an 11-inch tablet.",
            "Custom-molded origami dividers adapt instantaneously from mirrorless camera rigs to 8×42 binoculars and a field recorder. Dual-side access doors let you shoot without ever setting the pack onto wet ground.",
            155,
            175,
            4.8,
            112,
            11,
            "SAVE $20",
            "pack",
            "ochre",
            "720 g",
            "39 × 24 × 14 cm",
            "420D Recycled Ripstop, Closed-Cell EVA",
            "IPX4 Splash Resistant",
            "Lifetime Field Repair",
            "Ochre Clay",
            "Obsidian Slate",
            "Pine Ripstop",
            18,
        ),
        prod(
            "NR-DF-90",
            "Basecamp 90L Gear Trunk",
            "Northridge",
            "Carry",
            "Expedition-grade laminated hauler with rigid floor plate and removable gear organizer trays.",
            "Built for overland vehicles, raft expeditions, and studio equipment transport. A rigid polycarbonate base keeps the trunk standing upright while loading lighting stands, optics cases, or climbing hardware.",
            365,
            0,
            4.9,
            43,
            3,
            "LOW STOCK",
            "duffle",
            "charcoal",
            "2,150 g",
            "76 × 40 × 34 cm",
            "1000D TPU Laminate, Polycarbonate Base",
            "IPX6 Stormproof",
            "Lifetime Field Repair",
            "Charcoal",
            "Canyon Rust",
            "Pine Ripstop",
            24,
        ),
        // --- FIELD OPTICS (6) ---
        prod(
            "NR-OP-832",
            "Horizon 8×32 ED Field Binocular",
            "Cascadia Optics",
            "Optics",
            "Featherweight magnesium-chassis roof prism with 142 m wide field of view and argon-purged sealing.",
            "Our flagship all-day binocular for woodland birding, ridge scouting, and coastal navigation. Extra-low-dispersion fluorite glass eliminates purple fringing against bright sky silhouettes, while dielectric prism coatings deliver 92% light transmission in dawn mist.",
            385,
            430,
            4.9,
            146,
            9,
            "STAFF PICK",
            "binocular",
            "pine",
            "540 g",
            "124 × 118 × 46 mm",
            "Magnesium Alloy, Japanese ED Glass",
            "IPX7 Submersible (Argon)",
            "Lifetime Collimation",
            "Matte Forest",
            "Graphite Armor",
            "Sandstone",
            2,
        ),
        prod(
            "NR-OP-1042",
            "Solstice 10×42 Pro ED Binocular",
            "Cascadia Optics",
            "Optics",
            "Long-range dielectric coated binocular with locking diopter ring and 18 mm eyeglass relief.",
            "Tuned for open basins, alpine ridges, and marine horizons where extra reach counts. A precision metal focus wheel moves from 2 meters to infinity in 1.4 buttery turns with zero backlash even in sub-freezing temperatures.",
            520,
            0,
            5.0,
            88,
            6,
            "NEW DROP",
            "binocular",
            "slate",
            "710 g",
            "146 × 128 × 52 mm",
            "Magnesium Chassis, Fluorite ED",
            "IPX7 Submersible (Argon)",
            "Lifetime Collimation",
            "Graphite Armor",
            "Matte Forest",
            "",
            7,
        ),
        prod(
            "NR-OP-MONO",
            "Kestrel 8×25 Pocket Monocular",
            "Cascadia Optics",
            "Optics",
            "Jacket-pocket ED monocular focusing down to 1.5 m for botany, architecture, and trail scouting.",
            "Slips effortlessly into a shirt pocket without sacrificing optical clarity. Twist-up aluminum eyecup, textured knurled focus barrel, and braided Dyneema wrist lanyard make single-handed observation natural.",
            145,
            0,
            4.8,
            134,
            27,
            "BESTSELLER",
            "monocular",
            "rust",
            "170 g",
            "108 × 38 × 38 mm",
            "Anodized 6061 Aluminum, ED Glass",
            "IPX7 Waterproof",
            "Lifetime Collimation",
            "Burnt Sienna",
            "Graphite Armor",
            "Matte Forest",
            9,
        ),
        prod(
            "NR-OP-842",
            "Canopy 8×42 Twilight Binocular",
            "Cascadia Optics",
            "Optics",
            "High-brightness 5.25 mm exit pupil binocular calibrated for low-light forest and dusk observation.",
            "When daylight fades under dense evergreen canopies, exit pupil size governs image brightness. Canopy 8×42 pairs oversized BAK-4 prisms with hydrophobic outer coatings that shed rain droplets cleanly.",
            445,
            490,
            4.9,
            73,
            12,
            "SAVE $45",
            "binocular",
            "olive",
            "685 g",
            "144 × 126 × 52 mm",
            "Magnesium Chassis, BAK-4 ED",
            "IPX7 Submersible (Argon)",
            "Lifetime Collimation",
            "Moss Olive",
            "Graphite Armor",
            "",
            14,
        ),
        prod(
            "NR-OP-RNG",
            "Datum 1200 Laser Rangefinder",
            "Cascadia Optics",
            "Optics",
            "6×22 OLED angle-compensated rangefinder accurate to ±0.5 m out to 1,200 meters.",
            "Displays crisp red OLED slope-adjusted horizontal distance alongside true line-of-sight range. Powered by a rechargeable USB-C cell good for 4,000 measurements per charge.",
            275,
            0,
            4.7,
            51,
            10,
            "",
            "monocular",
            "navy",
            "195 g",
            "102 × 72 × 36 mm",
            "Polymer-Armored Magnesium",
            "IPX6 Stormproof",
            "5-Year Electronics",
            "Slate Navy",
            "Charcoal",
            "",
            21,
        ),
        prod(
            "NR-OP-SP65",
            "Summit 15–45×65 Compact Spotting Scope",
            "Cascadia Optics",
            "Optics",
            "Angled dual-speed focus spotting scope with Arca-Swiss tripod foot and retractable sunshade.",
            "Engineered to pack vertically inside a 28L daypack while resolving fine detail beyond 800 meters. Dual coarse/fine focus rings lock smoothly onto distant ridgelines or wildlife without image shift.",
            680,
            740,
            4.9,
            39,
            0,
            "BACKORDERED",
            "monocular",
            "charcoal",
            "1,190 g",
            "310 × 84 × 112 mm",
            "Magnesium Body, Apochromatic ED",
            "IPX7 Submersible (Argon)",
            "Lifetime Collimation",
            "Charcoal Armor",
            "Matte Forest",
            "",
            28,
        ),
        // --- STUDIO AUDIO (6) ---
        prod(
            "NR-AU-REF",
            "Studio Ref-1 Open-Back Headphones",
            "Tonal Lab",
            "Audio",
            "Reference 45 mm open-back studio monitors with neutral midrange tuning and breathable velour pads.",
            "Designed for eight-hour editing, mastering, and focused deep-work listening without ear fatigue. Every acoustic baffle, spring-steel yoke, and detachable dual-entry cable is user-serviceable with a single Torx T8 driver.",
            340,
            0,
            4.9,
            162,
            16,
            "STAFF PICK",
            "headphone",
            "charcoal",
            "295 g",
            "205 × 178 × 94 mm",
            "Spring Steel, Bead-Blasted Aluminum, Velour",
            "Studio Indoor",
            "5-Year Acoustic Care",
            "Anodized Charcoal",
            "Warm Silver",
            "Studio Pine",
            3,
        ),
        prod(
            "NR-AU-FLD",
            "Field-C Closed Isolation Headphones",
            "Tonal Lab",
            "Audio",
            "26 dB passive isolation headphones with lambskin cushions and coiled field-recording cable.",
            "Built for location sound engineers, busy cafés, and long-haul flights where passive isolation beats battery anxiety. Hinged aluminum gimbals fold flat into a crushproof EVA travel folio.",
            265,
            295,
            4.8,
            108,
            13,
            "SAVE $30",
            "headphone",
            "navy",
            "310 g",
            "198 × 170 × 88 mm",
            "CNC Aluminum, Acoustic Lambskin",
            "Splash-Resistant",
            "5-Year Acoustic Care",
            "Midnight Navy",
            "Anodized Charcoal",
            "Canyon Rust",
            10,
        ),
        prod(
            "NR-AU-REC",
            "Chronicle 32-Bit Field Recorder",
            "Tonal Lab",
            "Audio",
            "Dual-ADC 32-bit float pocket stereo recorder with machined gain dials and twin XLR/TRS preamps.",
            "Never lose a candid interview or natural soundscape to clipped peaks again. Dual analog-to-digital converters capture 136 dB of dynamic range directly to redundant microSD slots with 14-hour USB-C battery life.",
            315,
            0,
            4.9,
            77,
            7,
            "NEW DROP",
            "recorder",
            "rust",
            "240 g",
            "134 × 68 × 26 mm",
            "Milled 6061 Aluminum Chassis",
            "IP52 Dust & Mist",
            "3-Year Workshop",
            "Terracotta Dial",
            "Stealth Black",
            "",
            8,
        ),
        prod(
            "NR-AU-DAC",
            "Cadence Desktop Headphone DAC/Amp",
            "Tonal Lab",
            "Audio",
            "Balanced Class-A USB-C headphone amplifier with stepped brass attenuator and 4.4 mm pentaconn.",
            "Drives demanding 300-ohm studio monitors effortlessly from a silent, zero-noise floor. Features physical toggle switches for input selection and low/high gain so you never hunt through software mixers.",
            230,
            0,
            4.8,
            64,
            18,
            "",
            "recorder",
            "slate",
            "410 g",
            "128 × 98 × 32 mm",
            "CNC Aluminum, Solid Brass Knob",
            "Studio Indoor",
            "5-Year Acoustic Care",
            "Slate Gray",
            "Raw Aluminum",
            "",
            16,
        ),
        prod(
            "NR-AU-TRV",
            "Nomad Wireless ANC Headphones",
            "Tonal Lab",
            "Audio",
            "55-hour adaptive noise-canceling travel headphones with tactile brass volume wheel and USB-C audio.",
            "Pairs adaptive cabin noise cancellation with lossless wired USB-C playback for zero-latency studio monitoring on the road. User-replaceable battery cell extends product lifespan past five years.",
            290,
            320,
            4.7,
            92,
            21,
            "SAVE $30",
            "headphone",
            "pine",
            "278 g",
            "194 × 168 × 84 mm",
            "Anodized Aluminum, Memory Foam",
            "IPX4 Sweat & Mist",
            "3-Year Workshop",
            "Forest Green",
            "Anodized Charcoal",
            "Sandstone",
            20,
        ),
        prod(
            "NR-AU-MIC",
            "Timberline USB-C / XLR Broadcast Mic",
            "Tonal Lab",
            "Audio",
            "Warm dynamic cardioid vocal microphone with integrated shock mount and zero-latency monitor jack.",
            "Rejects keyboard clatter and untreated room echo while giving voices clear, natural broadcast presence. Runs plug-and-play over USB-C or directly into balanced studio preamps over XLR.",
            185,
            0,
            4.8,
            119,
            25,
            "",
            "recorder",
            "olive",
            "520 g",
            "162 × 58 × 58 mm",
            "Cast Zinc Alloy, Brass Grille",
            "Studio Indoor",
            "5-Year Acoustic Care",
            "Olive Matte",
            "Charcoal",
            "",
            25,
        ),
        // --- CAMP & POWER (7) ---
        prod(
            "NR-CP-300",
            "Volta 320Wh LiFePO4 Field Power",
            "Solstice Field",
            "Camp",
            "Whisper-quiet 320Wh portable station with dual 140W USB-C PD ports and 3,500-cycle LFP cells.",
            "Keeps laptops, camera batteries, Starlink mini terminals, and camp lighting running off-grid for multi-day dispatches. Charges from 0% to 80% in 48 minutes via AC or 100W folding solar input.",
            285,
            325,
            4.9,
            138,
            12,
            "BESTSELLER",
            "power",
            "pine",
            "3,400 g",
            "228 × 148 × 154 mm",
            "Flame-Retardant ABS, Aluminum Handle",
            "IP54 Weather-Sealed",
            "5-Year Battery Warranty",
            "Forest Pine",
            "Obsidian Slate",
            "",
            5,
        ),
        prod(
            "NR-CP-LNT",
            "Ember Brass & Glass Camp Lantern",
            "Solstice Field",
            "Camp",
            "Warm 2200K–3000K stepless dimmable rechargeable lantern with 60-hour candle mode and powerbank out.",
            "Casts a rich amber glow across camp tables without harsh blue glare. A borosilicate glass globe and heavy knurled brass dimmer ring deliver heirloom tactile satisfaction outdoors or on a bedside shelf.",
            88,
            0,
            4.9,
            211,
            34,
            "STAFF PICK",
            "lantern",
            "ochre",
            "365 g",
            "162 × 92 × 92 mm",
            "Solid Brass, Borosilicate Glass, Aluminum",
            "IPX5 Rainproof",
            "Lifetime Field Repair",
            "Aged Brass",
            "Forest Pine",
            "Matte Black",
            12,
        ),
        prod(
            "NR-CP-600",
            "Volta 640Wh Expedition Power Core",
            "Solstice Field",
            "Camp",
            "600W pure sine-wave AC + dual 140W USB-C field generator with cold-weather self-heating cells.",
            "Purpose-built for winter overland rigs and remote production teams. Internal thermal management warms LiFePO4 cells safely down to −20°C before accepting solar or alternator recharge.",
            510,
            560,
            4.9,
            58,
            4,
            "LOW STOCK",
            "power",
            "slate",
            "6,100 g",
            "278 × 182 × 196 mm",
            "Reinforced Aluminum & Polymer",
            "IP54 Field-Rated",
            "5-Year Battery Warranty",
            "Obsidian Slate",
            "Forest Pine",
            "",
            19,
        ),
        prod(
            "NR-CP-SOL",
            "Helios 100W ETFE Folding Solar Array",
            "Solstice Field",
            "Camp",
            "Monocrystalline 23.4% efficiency folding solar panel with integrated kickstands and Anderson/USB-C.",
            "Laminated in hail-resistant ETFE rather than fragile glass so it packs flat behind vehicle seats. Integrated angle indicators help you align panels in under ten seconds for peak afternoon harvest.",
            220,
            0,
            4.7,
            74,
            15,
            "",
            "power",
            "olive",
            "3,150 g",
            "540 × 390 × 28 mm (folded)",
            "Monocrystalline Silicon, ETFE",
            "IP67 Waterproof",
            "3-Year Workshop",
            "Alpine Olive",
            "Charcoal",
            "",
            22,
        ),
        prod(
            "NR-CP-MNL",
            "Beacon Mini Titanium Pocket Lantern",
            "Solstice Field",
            "Camp",
            "68-gram CNC titanium tent lantern with magnetic base, red night-vision LED, and USB-C charging.",
            "Clips cleanly to tent ridgelines, hood latches, or backpack sternum straps. Switches cleanly between warm 2700K floodlight and eye-preserving deep red night mode for stargazing.",
            64,
            0,
            4.8,
            175,
            42,
            "",
            "lantern",
            "charcoal",
            "68 g",
            "64 × 38 × 38 mm",
            "Grade 5 Titanium, Polycarbonate Diffuser",
            "IPX7 Waterproof",
            "Lifetime Field Repair",
            "Bead-Blasted Ti",
            "Anodized Pine",
            "",
            26,
        ),
        prod(
            "NR-CP-PBK",
            "Relay 25,000mAh 140W Flight Powerbank",
            "Solstice Field",
            "Camp",
            "Airline-legal 90Wh aluminum powerbank with real-time wattage OLED display and pass-through charging.",
            "Recharges a 16-inch workstation at full speed in transit while displaying live per-port voltage, amperage, and remaining runtime to the minute.",
            128,
            145,
            4.8,
            154,
            29,
            "SAVE $17",
            "power",
            "rust",
            "490 g",
            "155 × 54 × 48 mm",
            "Extruded Aluminum, OLED Display",
            "IP52 Dust-Sealed",
            "3-Year Workshop",
            "Canyon Rust",
            "Obsidian Slate",
            "Forest Pine",
            27,
        ),
        prod(
            "NR-CP-STR",
            "Hearth 12m Warm Camp String Lights",
            "Solstice Field",
            "Camp",
            "Retractable reel of shatterproof 2400K Edison-glow LED bulbs powered by any USB-C pack.",
            "Turns a tarp shelter or tailgate into a welcoming basecamp in thirty seconds, then winds neatly back into a palm-sized aluminum crank reel with zero tangles.",
            58,
            0,
            4.7,
            89,
            31,
            "",
            "lantern",
            "navy",
            "210 g",
            "112 × 112 × 42 mm",
            "Braided Paracord, Aluminum Reel",
            "IPX6 Rainproof",
            "3-Year Workshop",
            "Deep Navy",
            "Ochre Clay",
            "",
            31,
        ),
        // --- DESK & STUDIO (6) ---
        prod(
            "NR-DK-LAMP",
            "Arc CRI-97 Architect Task Lamp",
            "Timberline Craft",
            "Desk",
            "Asymmetric optical-louver desk lamp with solid brass dimmer, 2700K–5000K spectrum, and zero screen glare.",
            "Engineered for illustrators, engineers, and long evening reading sessions. Balanced spring-tension joints glide effortlessly and stay locked wherever positioned, illuminating printed pages with museum-grade CRI 97+ fidelity.",
            225,
            0,
            4.9,
            131,
            17,
            "STAFF PICK",
            "lamp",
            "charcoal",
            "2,380 g",
            "540 × 180 × 490 mm",
            "Powder-Coated Aluminum, Solid Brass",
            "Studio Indoor",
            "5-Year Workshop",
            "Matte Charcoal",
            "Forest Pine",
            "Warm Putty",
            13,
        ),
        prod(
            "NR-DK-PAD",
            "Tactile-12 CNC Mechanical Macro Pad",
            "Timberline Craft",
            "Desk",
            "Twelve hot-swappable tactile keys plus a high-resolution knurled brass encoder milled from solid billet.",
            "Replaces repetitive multi-key shortcuts in CAD, audio timelines, and code editors with satisfying mechanical muscle memory. Open QMK/VIA firmware stores four instant profile layers onboard.",
            155,
            175,
            4.9,
            104,
            13,
            "SAVE $20",
            "pad",
            "pine",
            "440 g",
            "118 × 92 × 28 mm",
            "CNC 6061 Aluminum, Solid Brass Encoder",
            "Studio Indoor",
            "5-Year Workshop",
            "Forest Pine",
            "Anodized Slate",
            "Canyon Rust",
            17,
        ),
        prod(
            "NR-DK-KBD",
            "Keystone 75% Aluminum Studio Keyboard",
            "Timberline Craft",
            "Desk",
            "Gasket-mounted 75% mechanical keyboard with silent tactile switches, PBT dye-sub caps, and brass weight.",
            "Tuned for a muted, low-pitched acoustic thock that respects shared offices and live calls. Features tri-mode USB-C/wireless connectivity and an anodized aluminum chassis built to outlast five laptops.",
            260,
            0,
            4.8,
            96,
            9,
            "NEW DROP",
            "pad",
            "slate",
            "1,540 g",
            "324 × 138 × 32 mm",
            "CNC Aluminum, Internal Brass Weight",
            "Studio Indoor",
            "5-Year Workshop",
            "Anodized Slate",
            "Forest Pine",
            "Charcoal",
            23,
        ),
        prod(
            "NR-DK-BAR",
            "Lumen Asymmetric Monitor Light Bar",
            "Timberline Craft",
            "Desk",
            "Weighted clamp-free display light with wireless brass desk puck and CRI 96+ flicker-free optics.",
            "Rests securely on thin or curved monitors without pinching display bezels. The magnetic brass puck adjusts brightness and warmth smoothly without touching menus.",
            118,
            0,
            4.8,
            142,
            26,
            "",
            "lamp",
            "navy",
            "480 g",
            "450 × 24 × 24 mm",
            "Bead-Blasted Aluminum, Brass Puck",
            "Studio Indoor",
            "3-Year Workshop",
            "Midnight Navy",
            "Matte Charcoal",
            "",
            29,
        ),
        prod(
            "NR-DK-MAT",
            "Merino & Cork Acoustic Desk Mat",
            "Timberline Craft",
            "Desk",
            "4 mm German wool felt bonded to natural Portuguese cork to dampen keyboard acoustics and warm cold desks.",
            "Defines a calm visual workspace while cushioning wrists and preventing metallic instruments from sliding or scratching hardwood tabletops.",
            74,
            0,
            4.7,
            168,
            38,
            "",
            "pad",
            "ochre",
            "390 g",
            "880 × 380 × 4 mm",
            "100% Merino Felt, Natural Cork",
            "Studio Indoor",
            "3-Year Workshop",
            "Oatmeal Ochre",
            "Charcoal Heather",
            "Forest Moss",
            30,
        ),
        prod(
            "NR-DK-HUB",
            "Conduit 12-Port Thunderbolt Studio Dock",
            "Timberline Craft",
            "Desk",
            "Finned heatsink aluminum dock delivering 96W host charging, dual 4K60, 2.5GbE, and UHS-II SD reader.",
            "Unifies displays, field-recorder SD cards, studio DACs, and fast NVMe scratch drives into one single braided cable so transitioning from desk to backpack takes two seconds.",
            245,
            275,
            4.8,
            63,
            11,
            "SAVE $30",
            "pad",
            "olive",
            "560 g",
            "198 × 84 × 28 mm",
            "Extruded Finned 6061 Aluminum",
            "Studio Indoor",
            "3-Year Workshop",
            "Olive Gray",
            "Anodized Slate",
            "",
            32,
        ),
    ]
}

fn rev(
    id: &str,
    sku: &str,
    author: &str,
    rating: u64,
    title: &str,
    body: &str,
    date: &str,
) -> Review {
    Review {
        id: id.to_owned(),
        sku: sku.to_owned(),
        author: author.to_owned(),
        rating,
        title: title.to_owned(),
        body: body.to_owned(),
        date: date.to_owned(),
        verified: true,
    }
}

fn synthetic_reviews() -> Vec<Review> {
    vec![
        rev(
            "rev-101",
            "NR-PK-28",
            "Hannah Lind",
            5,
            "Carried 11 kg through pouring Olympic Peninsula rain—bone dry inside",
            "Took the Ridgepack 28L on four days of coastal rain with a 16-inch laptop, binoculars, and dry layers. The clamshell zip makes hotel and hut packing effortless, and the aluminum stay kept zero pressure on my shoulders.",
            "2026-10-14",
        ),
        rev(
            "rev-102",
            "NR-PK-28",
            "Marcus Chen",
            5,
            "Finally a pack that looks sharp in a client studio and holds up on granite",
            "The Pine Ripstop colorway looks understated in meetings, yet shrugs off trail grit with a quick wipe. Internal mesh dividers actually hold their shape without sagging.",
            "2026-10-02",
        ),
        rev(
            "rev-103",
            "NR-OP-832",
            "Dr. Miriam Okafor",
            5,
            "Edge-to-edge sharpness that punches well above its price bracket",
            "Compared the Horizon 8×32 ED side by side against European glass costing three times more during dawn warbler migration. Chromatic aberration is practically absent and the 142 m wide field feels immersive.",
            "2026-10-18",
        ),
        rev(
            "rev-104",
            "NR-OP-832",
            "Trevor Vance",
            5,
            "Light enough to forget around your neck all afternoon",
            "540 grams makes all the difference on steep switchbacks. Focus wheel has smooth hydraulic damping with zero play.",
            "2026-09-27",
        ),
        rev(
            "rev-105",
            "NR-AU-REF",
            "Nadia Kowalski",
            5,
            "Zero listening fatigue across six-hour dialogue mastering sessions",
            "Vocals and acoustic strings sit exactly where they belong without artificial bass bloat. Velour pads stay cool all afternoon and clamping pressure is spot-on out of the box.",
            "2026-10-11",
        ),
        rev(
            "rev-106",
            "NR-CP-300",
            "Samir Patel",
            5,
            "Silent fan curve and true 140W USB-C output for field workstations",
            "Ran two laptops and charged camera packs for three days off-grid in eastern Oregon. Recharged from 20% to 90% in under an hour back at camp.",
            "2026-10-06",
        ),
        rev(
            "rev-107",
            "NR-DK-LAMP",
            "Claire Beaumont",
            5,
            "True daylight color rendering on watercolor proofs with zero monitor glare",
            "The asymmetric louver really works—my matte display stays completely dark while my drafting pad is evenly illuminated. That solid brass rotary dimmer feels like an heirloom camera lens.",
            "2026-10-15",
        ),
        rev(
            "rev-108",
            "NR-CP-LNT",
            "Owen Gallagher",
            5,
            "Warmest camp light we have ever owned",
            "On lowest candle setting it ran four full nights on a single charge and never blinded anyone around the table.",
            "2026-09-29",
        ),
        rev(
            "rev-109",
            "NR-DF-60",
            "Keiko Sato",
            5,
            "Survived two roof-rack river trips without a scuff",
            "The 900D TPU cleans right off with a hose and the stowable backpack straps are genuinely comfortable carrying through terminals.",
            "2026-10-09",
        ),
        rev(
            "rev-110",
            "NR-DK-PAD",
            "David Morales",
            5,
            "That knurled brass timeline scrub wheel is worth the price alone",
            "Heavy enough never to budge on my cork mat. Mapped layer 1 to audio scrubbing and layer 2 to build/test macros in five minutes.",
            "2026-10-20",
        ),
    ]
}

fn read_http_request(stream: &mut TcpStream) -> io::Result<Option<(String, String, Vec<u8>)>> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) => {
                if buf.is_empty() {
                    return Ok(None);
                }
                break None;
            }
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break Some(pos);
                }
                if buf.len() > 65_536 {
                    return Ok(None);
                }
            }
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err),
        }
    };
    let Some(header_end) = header_end else {
        return Ok(None);
    };

    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_text.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_owned();
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/").to_owned();

    let mut content_len: usize = 0;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse::<usize>().unwrap_or(0).min(524_288);
        }
    }

    let body_start = header_end + 4;
    let mut body = buf[body_start..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);
    Ok(Some((method, path, body)))
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    extra_headers: &[(&str, &str)],
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn handle_client(mut stream: TcpStream, state: Arc<ServerState>) {
    let Ok(Some((method, path, body))) = read_http_request(&mut stream) else {
        return;
    };

    let csp_headers = [("Content-Security-Policy", STRICT_WASM_CSP)];

    let res = match (method.as_str(), path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            let html = state.bundle.index_html.as_deref().unwrap_or("");
            write_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                html.as_bytes(),
                &csp_headers,
            )
        }
        ("GET", "/dom-shell.mjs") => write_response(
            &mut stream,
            "200 OK",
            "application/javascript; charset=utf-8",
            state.bundle.dom_shell_mjs.as_bytes(),
            &[],
        ),
        ("GET", "/manifest.json") => write_response(
            &mut stream,
            "200 OK",
            "application/json; charset=utf-8",
            state.bundle.manifest_json.as_bytes(),
            &[],
        ),
        ("GET", "/app.css") => write_response(
            &mut stream,
            "200 OK",
            "text/css; charset=utf-8",
            state.bundle.app_css.as_bytes(),
            &[],
        ),
        ("GET", "/app.wir") if state.bundle.app_wir.is_some() => write_response(
            &mut stream,
            "200 OK",
            "application/octet-stream",
            state.bundle.app_wir.as_deref().unwrap_or_default(),
            &[],
        ),
        ("GET", p)
            if p.starts_with("/actor-")
                && p.ends_with(".wir")
                && state.bundle.binary_files.contains_key(&p[1..]) =>
        {
            write_response(
                &mut stream,
                "200 OK",
                "application/octet-stream",
                &state.bundle.binary_files[&p[1..]],
                &[],
            )
        }
        ("GET", "/actor_wasm_runtime.wasm") | ("GET", "/actor_wasm_runtime_core.wasm") => {
            write_response(
                &mut stream,
                "200 OK",
                "application/wasm",
                &state.actor_wasm,
                &[],
            )
        }
        ("GET", "/fetch_broker_wasm.wasm") => write_response(
            &mut stream,
            "200 OK",
            "application/wasm",
            &state.broker_wasm,
            &[],
        ),
        ("POST", "/api/catalog") => {
            let guard = state.backend.lock().expect("store lock");
            let payload = serde_json::to_vec(&json!({
                "items": guard.products,
                "total": guard.products.len(),
            }))
            .unwrap_or_else(|_| b"{}".to_vec());
            write_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &payload,
                &[],
            )
        }
        ("POST", "/api/reviews") => {
            let guard = state.backend.lock().expect("store lock");
            let payload = serde_json::to_vec(&json!({
                "items": guard.reviews,
            }))
            .unwrap_or_else(|_| b"{}".to_vec());
            write_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &payload,
                &[],
            )
        }
        ("POST", "/api/reviews/submit") => {
            let payload = match serde_json::from_slice::<ReviewDraft>(&body) {
                Ok(draft)
                    if !draft.sku.trim().is_empty()
                        && !draft.author.trim().is_empty()
                        && !draft.title.trim().is_empty()
                        && !draft.body.trim().is_empty() =>
                {
                    let mut guard = state.backend.lock().expect("store lock");
                    guard.next_review_seq += 1;
                    let rev_id = format!("rev-{}", guard.next_review_seq);
                    let clamped_rating = (draft.rating.round() as i64).clamp(1, 5) as u64;
                    let review = Review {
                        id: rev_id.clone(),
                        sku: draft.sku.clone(),
                        author: draft.author.trim().to_owned(),
                        rating: clamped_rating,
                        title: draft.title.trim().to_owned(),
                        body: draft.body.trim().to_owned(),
                        date: "2026-12-13".to_owned(),
                        verified: true,
                    };
                    guard.reviews.insert(0, review);
                    if let Some(p) = guard.products.iter_mut().find(|p| p.sku == draft.sku) {
                        p.review_count += 1;
                    }
                    serde_json::to_vec(&json!({
                        "id": rev_id,
                        "sku": draft.sku,
                        "accepted": true,
                        "message": "Review published and persisted to the local synthetic workshop log."
                    }))
                    .unwrap_or_else(|_| b"{}".to_vec())
                }
                _ => serde_json::to_vec(&json!({
                    "id": "",
                    "sku": "",
                    "accepted": false,
                    "message": "Please fill in author, headline, and review body."
                }))
                .unwrap_or_else(|_| b"{}".to_vec()),
            };
            write_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &payload,
                &[],
            )
        }
        ("POST", "/api/checkout") => {
            let payload = match serde_json::from_slice::<OrderRequest>(&body) {
                Ok(req) => {
                    let mut guard = state.backend.lock().expect("store lock");
                    guard.next_order_seq += 1;
                    let order_id = format!("ORD-2026-{}", guard.next_order_seq);
                    let item_count: u64 = req
                        .items
                        .iter()
                        .map(|i| i.qty.max(0.0).round() as u64)
                        .sum();
                    let eta = match req.shipping_speed.as_str() {
                        "overnight" => "Tomorrow by 10:30 AM (Synthetic Priority Air)",
                        "express" => "2–3 Business Days (Synthetic Express Ground)",
                        _ => "5–6 Business Days (Synthetic Standard Ground)",
                    };
                    let _ = (&req.customer_name, &req.email);
                    serde_json::to_vec(&json!({
                        "order_id": order_id,
                        "status": "Confirmed (Synthetic Local Dispatch)",
                        "estimated_delivery": eta,
                        "total": req.total.round() as u64,
                        "item_count": item_count
                    }))
                    .unwrap_or_else(|_| b"{}".to_vec())
                }
                Err(_) => serde_json::to_vec(&json!({
                    "order_id": "ORD-INVALID",
                    "status": "Rejected",
                    "estimated_delivery": "N/A",
                    "total": 0,
                    "item_count": 0
                }))
                .unwrap_or_else(|_| b"{}".to_vec()),
            };
            write_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &payload,
                &[],
            )
        }
        ("POST", "/api/newsletter") => {
            let payload = match serde_json::from_slice::<NewsletterInput>(&body) {
                Ok(input) if input.email.contains('@') => {
                    let mut guard = state.backend.lock().expect("store lock");
                    guard
                        .subscribers
                        .push((input.email.clone(), input.interest.clone()));
                    let count = guard.subscribers.len();
                    serde_json::to_vec(&json!({
                        "subscribed": true,
                        "message": format!(
                            "Subscribed {} to {} (local dispatch subscriber #{count}).",
                            input.email, input.interest
                        )
                    }))
                    .unwrap_or_else(|_| b"{}".to_vec())
                }
                _ => serde_json::to_vec(&json!({
                    "subscribed": false,
                    "message": "Please enter a valid synthetic email address."
                }))
                .unwrap_or_else(|_| b"{}".to_vec()),
            };
            write_response(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                &payload,
                &[],
            )
        }
        _ => write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            b"Not Found",
            &[],
        ),
    };
    let _ = res;
}

fn main() -> io::Result<()> {
    let port: u16 = env::args()
        .nth(1)
        .map(|arg| arg.parse::<u16>())
        .transpose()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?
        .unwrap_or(8788);

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let entry = repo_root.join("examples/ecommerce-store/app.wodget");
    let policy_path = repo_root.join("examples/ecommerce-store/policy.json");

    let (actor_wasm, actor_path, broker_wasm, broker_path) = load_runtime_binaries(&repo_root)?;

    let policy_text = fs::read_to_string(&policy_path)?;
    let policy = Policy::from_json(&policy_text)
        .map_err(|err| io::Error::other(format!("policy parse error: {err}")))?;

    let (bundle, wasm_ms, classic_ms, classic_app_js, classic_ses_js) = thread::Builder::new()
        .name("wodget-compile".to_owned())
        .stack_size(16 * 1024 * 1024)
        .spawn(
            move || -> io::Result<(WasmBundle, f64, f64, usize, usize)> {
                let t_wasm = Instant::now();
                let linked = source_files::load(&entry, None)
                    .map_err(|err| io::Error::other(format!("module load error: {err}")))?;
                let opts = WasmEmitOptions {
                    base: ApplicationBase::default(),
                    ..WasmEmitOptions::default()
                };
                let bundle = compile_wasm_linked(&linked, &policy, Profile::Legacy, None, &opts)
                    .map_err(|err| {
                        io::Error::other(format!("WASM compile error: {}", err.diagnostic))
                    })?;
                let wasm_ms = t_wasm.elapsed().as_secs_f64() * 1000.0;

                let t_classic = Instant::now();
                let classic = linked
                    .check_profile(&policy, Profile::Legacy)
                    .map(|checked| wodget::web::emit_at(&checked, &ApplicationBase::default()))
                    .map_err(|err| io::Error::other(format!("classic compile error: {err}")))?;
                let classic_ms = t_classic.elapsed().as_secs_f64() * 1000.0;
                let classic_app_js = classic.files.get("app.js").map_or(0, String::len);
                let classic_ses_js = classic.files.get("ses.js").map_or(0, String::len);
                Ok((bundle, wasm_ms, classic_ms, classic_app_js, classic_ses_js))
            },
        )?
        .join()
        .map_err(|_| io::Error::other("compile thread panicked"))??;

    println!("Northridge Field & Studio — Content-Heavy Wodget E-Commerce Store (WASM Target)");
    println!(
        "  WASM compile:    {wasm_ms:.1} ms | wir={} B | app.css={} B | dom-shell.mjs={} B | app.js=0 B | ses.js=0 B",
        bundle.total_wir_bytes(),
        bundle.app_css.len(),
        bundle.dom_shell_mjs.len()
    );
    println!(
        "  Classic baseline:{classic_ms:.1} ms | app.js={classic_app_js} B | ses.js={classic_ses_js} B"
    );
    println!(
        "  Actor WASM:      {} ({} B)",
        actor_path.display(),
        actor_wasm.len()
    );
    println!(
        "  Broker WASM:     {} ({} B)",
        broker_path.display(),
        broker_wasm.len()
    );
    println!(
        "  Actors: {} | Broker routes: {}",
        bundle.manifest.actor_count,
        bundle.broker_plans.len()
    );

    let state = Arc::new(ServerState {
        bundle,
        actor_wasm,
        broker_wasm,
        backend: Mutex::new(StoreBackend {
            products: synthetic_catalog(),
            reviews: synthetic_reviews(),
            subscribers: Vec::new(),
            next_order_seq: 1000,
            next_review_seq: 110,
        }),
    });

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let listener = TcpListener::bind(addr)?;
    let local = listener.local_addr()?;
    println!("  Listening on:    http://{local}/");
    println!("  Press Ctrl+C to stop.");

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let st = Arc::clone(&state);
                thread::spawn(move || handle_client(stream, st));
            }
            Err(err) => {
                eprintln!("accept error: {err}");
            }
        }
    }
    Ok(())
}
