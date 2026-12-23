use std::collections::HashSet;
use std::error::Error;
use std::fs::{self, File};
use std::io;
use std::path::Path;

use shakmaty::zobrist::Zobrist64;
use shakmaty::{EnPassantMode, Position};

use crate::puzzle::{BRACKETS, Puzzle, bracket_index, parse_position, play_uci};

const SMOKE_CANDIDATES_PER_BRACKET: usize = 20;
const DEV_TEST_CANDIDATES_PER_BRACKET: usize = 3000;
const POPULARITY_MIN: i32 = 80;
const RD_CAPS: [u32; 11] = [80, 80, 80, 80, 80, 80, 80, 80, 100, 100, 150];

pub fn build_suites(input: &Path, out_dir: &Path, seed: u64) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(out_dir)?;
    let file = File::open(input)?;
    let decoder = zstd::stream::read::Decoder::new(file)?;
    let mut reader = csv::Reader::from_reader(decoder);
    let headers = reader.headers()?.clone();
    let mut smoke: Vec<Reservoir> = (0..BRACKETS.len())
        .map(|bracket| Reservoir::new(seed, bracket))
        .collect();
    let mut dev_test: Vec<Reservoir> = (0..BRACKETS.len())
        .map(|bracket| Reservoir::new(seed ^ 0xD3A7_7E57, bracket))
        .collect();

    for record in reader.records() {
        let record = record?;
        let puzzle = Puzzle::from_record(&record).map_err(io_error)?;
        if puzzle.popularity < POPULARITY_MIN {
            continue;
        }
        let Some(bracket) = bracket_index(puzzle.rating) else {
            continue;
        };
        if puzzle.rating_deviation > RD_CAPS[bracket] {
            continue;
        }
        smoke[bracket].offer(&puzzle, SMOKE_CANDIDATES_PER_BRACKET);
        dev_test[bracket].offer(&puzzle, DEV_TEST_CANDIDATES_PER_BRACKET);
    }

    let eligible_counts: Vec<u64> = dev_test.iter().map(|reservoir| reservoir.seen).collect();
    let mut used_ids = HashSet::new();
    let mut used_hashes = HashSet::new();
    let mut smoke_puzzles = select_smoke(smoke, seed, &mut used_ids, &mut used_hashes)?;
    let (mut dev, mut test) = select_dev_test(dev_test, seed, &mut used_ids, &mut used_hashes)?;
    smoke_puzzles.sort_by(|left, right| left.id.cmp(&right.id));
    dev.sort_by(|left, right| left.id.cmp(&right.id));
    test.sort_by(|left, right| left.id.cmp(&right.id));

    write_suite(&out_dir.join("smoke_100.csv"), &smoke_puzzles, &headers)?;
    write_suite(&out_dir.join("dev_5500.csv"), &dev, &headers)?;
    write_suite(&out_dir.join("test_5500.csv"), &test, &headers)?;
    let bracket_manifest: Vec<serde_json::Value> = (0..BRACKETS.len())
        .map(|index| {
            serde_json::json!({
                "bracket": BRACKETS[index],
                "rd_cap": RD_CAPS[index],
                "eligible": eligible_counts[index],
            })
        })
        .collect();
    let manifest = serde_json::json!({
        "seed": seed,
        "input": input.file_name().and_then(|name| name.to_str()).unwrap_or("input"),
        "popularity_min": POPULARITY_MIN,
        "sampling": "deterministic reservoir; exact quotas; disjoint IDs and position hashes",
        "position_hashes": "shakmaty Zobrist64 with legal en passant; start FEN and every solution ply",
        "adaptive_rd_note": "RD caps above 80 are required by the current Lichess rating distribution",
        "brackets": bracket_manifest,
        "counts": {
            "smoke": smoke_puzzles.len(),
            "dev": dev.len(),
            "test": test.len(),
        },
    });
    fs::write(
        out_dir.join("suite_manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    println!(
        "Wrote {} smoke, {} dev, and {} test puzzles to {}",
        smoke_puzzles.len(),
        dev.len(),
        test.len(),
        out_dir.display()
    );
    Ok(())
}

fn select_smoke(
    reservoirs: Vec<Reservoir>,
    seed: u64,
    used_ids: &mut HashSet<String>,
    used_hashes: &mut HashSet<u64>,
) -> Result<Vec<Puzzle>, Box<dyn Error>> {
    let mut candidates: Vec<Puzzle> = reservoirs
        .into_iter()
        .flat_map(|reservoir| reservoir.items)
        .collect();
    candidates.sort_by_key(|puzzle| candidate_key(seed, &puzzle.id));
    let mut selected = Vec::new();
    for puzzle in candidates {
        if selected.len() == 100 {
            break;
        }
        if try_reserve(&puzzle, used_ids, used_hashes)? {
            selected.push(puzzle);
        }
    }
    if selected.len() != 100 {
        return Err(io_error(format!(
            "only {} disjoint smoke puzzles were available",
            selected.len()
        )));
    }
    Ok(selected)
}

fn select_dev_test(
    reservoirs: Vec<Reservoir>,
    seed: u64,
    used_ids: &mut HashSet<String>,
    used_hashes: &mut HashSet<u64>,
) -> Result<(Vec<Puzzle>, Vec<Puzzle>), Box<dyn Error>> {
    let mut dev = Vec::new();
    let mut test = Vec::new();
    for (bracket, reservoir) in reservoirs.into_iter().enumerate() {
        let mut candidates = reservoir.items;
        candidates.sort_by_key(|puzzle| candidate_key(seed ^ 0xD3A7_7E57, &puzzle.id));
        let mut dev_count = 0;
        let mut test_count = 0;
        for puzzle in candidates {
            if dev_count == 500 && test_count == 500 {
                break;
            }
            if !try_reserve(&puzzle, used_ids, used_hashes)? {
                continue;
            }
            if dev_count < 500 {
                dev.push(puzzle);
                dev_count += 1;
            } else {
                test.push(puzzle);
                test_count += 1;
            }
        }
        if dev_count != 500 || test_count != 500 {
            return Err(io_error(format!(
                "bracket {} has only {dev_count} dev and {test_count} test disjoint puzzles",
                BRACKETS[bracket]
            )));
        }
    }
    Ok((dev, test))
}

fn try_reserve(
    puzzle: &Puzzle,
    used_ids: &mut HashSet<String>,
    used_hashes: &mut HashSet<u64>,
) -> Result<bool, Box<dyn Error>> {
    if used_ids.contains(&puzzle.id) {
        return Ok(false);
    }
    let hashes = match position_hashes(puzzle) {
        Ok(hashes) => hashes,
        Err(_) => return Ok(false),
    };
    if hashes.iter().any(|hash| used_hashes.contains(hash)) {
        return Ok(false);
    }
    used_ids.insert(puzzle.id.clone());
    used_hashes.extend(hashes);
    Ok(true)
}

fn position_hashes(puzzle: &Puzzle) -> Result<Vec<u64>, String> {
    let mut position = parse_position(&puzzle.fen)?;
    let mut hashes = vec![position.zobrist_hash::<Zobrist64>(EnPassantMode::Legal).0];
    for mv in &puzzle.moves {
        position = play_uci(position, mv)?;
        hashes.push(position.zobrist_hash::<Zobrist64>(EnPassantMode::Legal).0);
    }
    Ok(hashes)
}

fn write_suite(
    path: &Path,
    puzzles: &[Puzzle],
    headers: &csv::StringRecord,
) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut writer = csv::Writer::from_path(path)?;
    writer.write_record(headers)?;
    for puzzle in puzzles {
        writer.write_record(&puzzle.raw)?;
    }
    writer.flush()?;
    Ok(())
}

struct Reservoir {
    items: Vec<Puzzle>,
    seen: u64,
    rng: SplitMix64,
}

impl Reservoir {
    fn new(seed: u64, bracket: usize) -> Self {
        Self {
            items: Vec::new(),
            seen: 0,
            rng: SplitMix64::new(seed ^ (bracket as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)),
        }
    }

    fn offer(&mut self, puzzle: &Puzzle, capacity: usize) {
        self.seen = self.seen.saturating_add(1);
        if self.items.len() < capacity {
            self.items.push(puzzle.clone());
            return;
        }
        let index = self.rng.next_u64() % self.seen;
        if index < capacity as u64 {
            self.items[index as usize] = puzzle.clone();
        }
    }
}

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }
}

fn candidate_key(seed: u64, id: &str) -> u64 {
    let mut hash = 0xCBF2_9CE4_8222_3325_u64;
    for byte in id.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    SplitMix64::new(seed ^ hash).next_u64()
}

fn io_error(message: String) -> Box<dyn Error> {
    Box::new(io::Error::other(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix_is_deterministic() {
        let mut left = SplitMix64::new(42);
        let mut right = SplitMix64::new(42);
        for _ in 0..16 {
            assert_eq!(left.next_u64(), right.next_u64());
        }
    }

    #[test]
    fn candidate_keys_are_stable() {
        assert_eq!(candidate_key(42, "00sHx"), candidate_key(42, "00sHx"));
        assert_ne!(candidate_key(42, "00sHx"), candidate_key(43, "00sHx"));
    }
}
