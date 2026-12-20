//! Minimal Argon2id implementation supporting an empty salt.
//!
//! The `argon2` crate rejects salt inputs shorter than 8 bytes, while Go's
//! `argon2.IDKey(data, nil, ...)` (and therefore SLV's seal hash) uses an empty
//! salt. Core block/compression logic is adapted from the `argon2` crate
//! (MIT/Apache-2.0) to keep byte-identical output for those parameters.

use blake2::{
    Blake2b512, Blake2bVarCore,
    digest::{
        Digest,
        block_api::{Buffer, UpdateCore, VariableOutputCore},
    },
};
use std::num::Wrapping;

const SYNC_POINTS: usize = 4;
const ADDRESSES_IN_BLOCK: usize = 128;
const VERSION: u32 = 0x13;
const MODE_ARGON2ID: u32 = 2;

const TRUNC: u64 = u32::MAX as u64;

macro_rules! permute_step {
    ($a:expr, $b:expr, $c:expr, $d:expr) => {
        $a =
            (Wrapping($a) + Wrapping($b) + (Wrapping(2) * Wrapping(($a & TRUNC) * ($b & TRUNC)))).0;
        $d = ($d ^ $a).rotate_right(32);
        $c =
            (Wrapping($c) + Wrapping($d) + (Wrapping(2) * Wrapping(($c & TRUNC) * ($d & TRUNC)))).0;
        $b = ($b ^ $c).rotate_right(24);

        $a =
            (Wrapping($a) + Wrapping($b) + (Wrapping(2) * Wrapping(($a & TRUNC) * ($b & TRUNC)))).0;
        $d = ($d ^ $a).rotate_right(16);
        $c =
            (Wrapping($c) + Wrapping($d) + (Wrapping(2) * Wrapping(($c & TRUNC) * ($d & TRUNC)))).0;
        $b = ($b ^ $c).rotate_right(63);
    };
}

macro_rules! permute {
    (
        $v0:expr, $v1:expr, $v2:expr, $v3:expr,
        $v4:expr, $v5:expr, $v6:expr, $v7:expr,
        $v8:expr, $v9:expr, $v10:expr, $v11:expr,
        $v12:expr, $v13:expr, $v14:expr, $v15:expr,
    ) => {
        permute_step!($v0, $v4, $v8, $v12);
        permute_step!($v1, $v5, $v9, $v13);
        permute_step!($v2, $v6, $v10, $v14);
        permute_step!($v3, $v7, $v11, $v15);
        permute_step!($v0, $v5, $v10, $v15);
        permute_step!($v1, $v6, $v11, $v12);
        permute_step!($v2, $v7, $v8, $v13);
        permute_step!($v3, $v4, $v9, $v14);
    };
}

#[derive(Clone)]
struct Block([u64; 128]);

impl Block {
    const SIZE: usize = 1024;

    fn new() -> Self {
        Self([0u64; 128])
    }

    fn load(&mut self, input: &[u8; Block::SIZE]) {
        for (i, chunk) in input.chunks(8).enumerate() {
            self.0[i] = u64::from_le_bytes(chunk.try_into().expect("8 bytes"));
        }
    }

    fn compress(rhs: &Self, lhs: &Self) -> Self {
        let mut r = [0u64; 128];
        for i in 0..128 {
            r[i] = rhs.0[i] ^ lhs.0[i];
        }
        let mut q = r;
        for chunk in q.as_chunks_mut::<16>().0 {
            permute!(
                chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
                chunk[8], chunk[9], chunk[10], chunk[11], chunk[12], chunk[13], chunk[14],
                chunk[15],
            );
        }
        for i in 0..8 {
            let b = i * 2;
            permute!(
                q[b],
                q[b + 1],
                q[b + 16],
                q[b + 17],
                q[b + 32],
                q[b + 33],
                q[b + 48],
                q[b + 49],
                q[b + 64],
                q[b + 65],
                q[b + 80],
                q[b + 81],
                q[b + 96],
                q[b + 97],
                q[b + 112],
                q[b + 113],
            );
        }
        for i in 0..128 {
            q[i] ^= r[i];
        }
        Block(q)
    }
}

fn blake2b_variable(inputs: &[&[u8]], out_len: usize) -> Result<Vec<u8>, String> {
    if out_len > Blake2b512::output_size() {
        return Err("output too long".to_string());
    }
    let mut core = Blake2bVarCore::new(out_len).map_err(|_| "output too long".to_string())?;
    let mut buffer = Buffer::<Blake2bVarCore>::default();
    for input in inputs {
        buffer.digest_blocks(input, |blocks| core.update_blocks(blocks));
    }
    let mut full = Default::default();
    core.finalize_variable_core(&mut buffer, &mut full);
    Ok(full[..out_len].to_vec())
}

fn blake2b_long(inputs: &[&[u8]], out: &mut [u8]) -> Result<(), String> {
    if out.is_empty() {
        return Err("output too short".to_string());
    }
    let len_bytes = (out.len() as u32).to_le_bytes();
    if out.len() <= Blake2b512::output_size() {
        let mut chunks = Vec::with_capacity(inputs.len() + 1);
        chunks.push(len_bytes.as_slice());
        chunks.extend_from_slice(inputs);
        out.copy_from_slice(&blake2b_variable(&chunks, out.len())?);
        return Ok(());
    }
    let half_hash_len = Blake2b512::output_size() / 2;
    let mut digest = Blake2b512::new();
    digest.update(len_bytes);
    for input in inputs {
        digest.update(input);
    }
    let mut last_output = digest.finalize();
    out[..half_hash_len].copy_from_slice(&last_output[..half_hash_len]);
    let mut counter = 0;
    let out_len = out.len();
    for chunk in out[half_hash_len..]
        .chunks_exact_mut(half_hash_len)
        .take_while(|_| {
            counter += half_hash_len;
            out_len - counter > 64
        })
    {
        last_output = Blake2b512::digest(last_output);
        chunk.copy_from_slice(&last_output[..half_hash_len]);
    }
    let last_block_size = out.len() - counter;
    out[counter..].copy_from_slice(&blake2b_variable(&[&last_output], last_block_size)?);
    Ok(())
}

fn initial_hash(
    password: &[u8],
    salt: &[u8],
    time: u32,
    memory: u32,
    threads: u32,
    out_len: u32,
) -> [u8; 64] {
    let mut digest = Blake2b512::new();
    digest.update(threads.to_le_bytes());
    digest.update(out_len.to_le_bytes());
    digest.update(memory.to_le_bytes());
    digest.update(time.to_le_bytes());
    digest.update(VERSION.to_le_bytes());
    digest.update(MODE_ARGON2ID.to_le_bytes());
    digest.update((password.len() as u32).to_le_bytes());
    digest.update(password);
    digest.update((salt.len() as u32).to_le_bytes());
    digest.update(salt);
    digest.update(0u32.to_le_bytes());
    digest.update(0u32.to_le_bytes());
    let result = digest.finalize();
    let mut out = [0u8; 64];
    out.copy_from_slice(&result);
    out
}

fn update_address_block(address_block: &mut Block, input_block: &mut Block, zero_block: &Block) {
    input_block.0[6] += 1;
    *address_block = Block::compress(zero_block, input_block);
    *address_block = Block::compress(zero_block, address_block);
}

/// Argon2id with arbitrary (including empty) salt.
#[allow(clippy::explicit_counter_loop)]
pub fn argon2id(
    password: &[u8],
    salt: &[u8],
    time: u32,
    memory_kib: u32,
    threads: u8,
    out: &mut [u8],
) -> Result<(), String> {
    if time == 0 {
        return Err("argon2: number of rounds too small".to_string());
    }
    if threads == 0 {
        return Err("argon2: parallelism degree too low".to_string());
    }
    let lanes = threads as usize;
    // Go normalizes memory to a multiple of 4*threads, with a minimum of 8*threads.
    let mut memory = memory_kib as usize / (SYNC_POINTS * lanes) * (SYNC_POINTS * lanes);
    if memory < 2 * SYNC_POINTS * lanes {
        memory = 2 * SYNC_POINTS * lanes;
    }
    let lane_length = memory / lanes;
    let segment_length = lane_length / SYNC_POINTS;
    let h0 = initial_hash(
        password,
        salt,
        time,
        memory_kib,
        u32::from(threads),
        out.len() as u32,
    );

    let mut memory_blocks = vec![Block::new(); memory];
    for l in 0..lanes {
        for i in 0..2usize {
            let inputs: [&[u8]; 3] = [&h0, &(i as u32).to_le_bytes(), &(l as u32).to_le_bytes()];
            let mut hash = [0u8; Block::SIZE];
            blake2b_long(&inputs, &mut hash)?;
            memory_blocks[l * lane_length + i].load(&hash);
        }
    }

    for pass in 0..time as usize {
        for slice in 0..SYNC_POINTS {
            let data_independent_addressing = pass == 0 && slice < SYNC_POINTS / 2; // Argon2id
            for lane in 0..lanes {
                let mut address_block = Block::new();
                let mut input_block = Block::new();
                let zero_block = Block::new();
                if data_independent_addressing {
                    input_block.0[..6].copy_from_slice(&[
                        pass as u64,
                        lane as u64,
                        slice as u64,
                        memory_blocks.len() as u64,
                        time as u64,
                        MODE_ARGON2ID as u64,
                    ]);
                }
                let first_block = if pass == 0 && slice == 0 {
                    if data_independent_addressing {
                        update_address_block(&mut address_block, &mut input_block, &zero_block);
                    }
                    2
                } else {
                    0
                };
                let mut cur_index = lane * lane_length + slice * segment_length + first_block;
                let mut prev_index = if slice == 0 && first_block == 0 {
                    cur_index + lane_length - 1
                } else {
                    cur_index - 1
                };
                for block in first_block..segment_length {
                    let rand = if data_independent_addressing {
                        let address_index = block % ADDRESSES_IN_BLOCK;
                        if address_index == 0 {
                            update_address_block(&mut address_block, &mut input_block, &zero_block);
                        }
                        address_block.0[address_index]
                    } else {
                        memory_blocks[prev_index].0[0]
                    };
                    let ref_lane = if pass == 0 && slice == 0 {
                        lane
                    } else {
                        ((rand >> 32) as usize) % lanes
                    };
                    let reference_area_size = if pass == 0 {
                        if slice == 0 {
                            block - 1
                        } else if ref_lane == lane {
                            slice * segment_length + block - 1
                        } else {
                            slice * segment_length - if block == 0 { 1 } else { 0 }
                        }
                    } else if ref_lane == lane {
                        lane_length - segment_length + block - 1
                    } else {
                        lane_length - segment_length - if block == 0 { 1 } else { 0 }
                    };
                    let mut map = rand & 0xFFFF_FFFF;
                    map = (map * map) >> 32;
                    let relative_position = reference_area_size
                        - 1
                        - ((reference_area_size as u64 * map) >> 32) as usize;
                    let start_position = if pass != 0 && slice != SYNC_POINTS - 1 {
                        (slice + 1) * segment_length
                    } else {
                        0
                    };
                    let lane_index = (start_position + relative_position) % lane_length;
                    let ref_index = ref_lane * lane_length + lane_index;
                    let result =
                        Block::compress(&memory_blocks[prev_index], &memory_blocks[ref_index]);
                    if pass == 0 {
                        memory_blocks[cur_index] = result;
                    } else {
                        for i in 0..128 {
                            memory_blocks[cur_index].0[i] ^= result.0[i];
                        }
                    }
                    prev_index = cur_index;
                    cur_index += 1;
                }
            }
        }
    }

    let mut blockhash = memory_blocks[lane_length - 1].clone();
    for lane in 1..lanes {
        let last_block = lane * lane_length + (lane_length - 1);
        for i in 0..128 {
            blockhash.0[i] ^= memory_blocks[last_block].0[i];
        }
    }
    let mut bytes = [0u8; Block::SIZE];
    for (chunk, word) in bytes.chunks_mut(8).zip(blockhash.0.iter()) {
        chunk.copy_from_slice(&word.to_le_bytes());
    }
    blake2b_long(&[&bytes], out)
}
