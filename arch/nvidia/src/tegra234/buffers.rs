// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The 34 writes that tell the graphics engine where its own buffers are, how
//! large they are and how its units share them (step 7).
//!
//! NVIDIA's driver does them once into the registers, and once into a list in
//! memory, the patches, which FECS applies when it loads a context. So there is
//! one source for both here: [`Pairs`].
//!
//! No address is written down: each is looked up in the page tables by the
//! piece that is meant. Whether the result is right says `context_walk.rs`.

use super::floorsweep::Parts;
use super::page_tables::Tables;
use super::region::Piece;
use super::regs;

pub(super) const PAIRS: usize = 34;

/// A buffer as the engine sees it.
#[derive(Debug, Clone, Copy)]
struct Seen {
    place: u64,
    bytes: u64,
}

impl Seen {
    fn of(tables: &Tables, piece: &Piece) -> Result<Self, &'static str> {
        let mut all = tables.mappings().iter();
        let found = all.find(|mapping| mapping.address() == piece.address());
        let found = found.ok_or("the page tables do not show a buffer")?;
        Ok(Self {
            place: found.place(),
            bytes: found.length(),
        })
    }

    /// The address without its lowest bits, which must be 0. Fits a word, as
    /// the GPU's addresses here are below 4 GiB.
    fn without(self, bits: u32) -> Result<u32, &'static str> {
        let short = u32::try_from(self.place >> bits);
        let short = short.map_err(|_| "a buffer lies too high for its register")?;
        if u64::from(short) << bits != self.place {
            return Err("a buffer does not lie where its register can say it");
        }
        Ok(short)
    }

    /// Its size in units of so many bytes.
    fn count(self, unit: u32) -> Result<u32, &'static str> {
        let count = u32::try_from(self.bytes / u64::from(unit));
        count.map_err(|_| "a buffer is too large for its register")
    }
}

/// What one PES gets of the attribute buffer.
#[derive(Debug, Clone, Copy, Default)]
struct Share {
    beta: u32,
    beta_at: u32,
    alpha: u32,
    alpha_at: u32,
}

/// All values that differ from board to board, or with our memory.
#[derive(Debug, Clone, Copy, Default)]
struct Values {
    pool: u32,
    pool_blocks: u32,
    bundles: u32,
    bundles_blocks: u32,
    limits: u32,
    attributes: u32,
    attributes_units: u32,
    output: u32,
    shares: [Share; regs::PES_COUNT as usize],
    targets: u32,
    targets_blocks: u32,
}

/// Register and value, in the order in which they are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pairs([(u32, u32); PAIRS]);

impl Pairs {
    /// `tables` must show the four buffers already.
    pub fn new(
        tables: &Tables,
        parts: &Parts,
        [bundles, pool, attributes, targets]: [&Piece; 4],
    ) -> Result<Self, &'static str> {
        const BLOCK: u32 = 1 << regs::BLOCK_SHIFT;
        let bundles = Seen::of(tables, bundles)?;
        let pool = Seen::of(tables, pool)?;
        let attributes = Seen::of(tables, attributes)?;
        let targets = Seen::of(tables, targets)?;

        // Beta and alpha for all the TPCs that this type of chip may have.
        let share = regs::SHARE * regs::SHARE_BYTES * regs::TPCS_OF_THE_TYPE;
        if attributes.count(1)? != 2 * share {
            return Err("the attribute buffer has another size than its shares");
        }
        let states = (bundles.count(regs::STATE_BYTES)?).min(regs::STATES_MOST);
        let output = regs::SHARE * regs::SHARE_BYTES / regs::OUTPUT_BYTES;
        // First alpha of all PES, then beta of all PES.
        let tpcs = parts.tpcs();
        let mut shares = [Share::default(); regs::PES_COUNT as usize];
        let mut alpha_at = 0;
        let mut beta_at = tpcs.iter().sum::<u32>() * regs::SHARE;
        for (share, tpcs) in shares.iter_mut().zip(tpcs) {
            let size = tpcs * regs::SHARE;
            *share = Share {
                beta: size,
                beta_at,
                alpha: size,
                alpha_at,
            };
            alpha_at += size;
            beta_at += size;
        }
        let pool_blocks = match pool.count(BLOCK)? {
            regs::POOL_FULL => 0,
            _ => return Err("the page pool has another size than the full one"),
        };
        Ok(Self(pairs(&Values {
            pool: pool.without(regs::BLOCK_SHIFT)?,
            pool_blocks,
            bundles: bundles.without(regs::BLOCK_SHIFT)?,
            bundles_blocks: bundles.count(BLOCK)?,
            limits: regs::TOKENS | states << regs::STATES_SHIFT,
            attributes: attributes.without(regs::ATTRIBUTES_SHIFT)?,
            attributes_units: attributes.count(regs::TEX_BYTES)?,
            output: regs::BATCHES_ALL | output << regs::OUTPUT_SHIFT,
            shares,
            targets: targets.without(regs::BLOCK_SHIFT)?,
            targets_blocks: targets.count(BLOCK)?,
        })))
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.0.iter().copied()
    }
}

/// Whether this register is among the 34.
pub(super) fn has(register: u32) -> bool {
    pairs(&Values::default())
        .iter()
        .any(|(r, _)| *r == register)
}

fn pairs(values: &Values) -> [(u32, u32); PAIRS] {
    use regs::{ATTRIBUTES_VALID, BUFFER_VALID, SHARE};
    let Values {
        pool,
        pool_blocks,
        bundles,
        bundles_blocks,
        limits,
        attributes,
        attributes_units,
        output,
        shares,
        targets,
        targets_blocks,
    } = *values;
    let of_pes = |pes: u32, share: Share| {
        let row = pes * regs::PES_STRIDE;
        [
            (regs::PES_BETA_SIZE + row, share.beta),
            (regs::PES_BETA_AT + row, share.beta_at),
            (regs::PES_BETA_STEADY + row, share.beta),
            (regs::PES_ALPHA_SIZE + row, share.alpha),
            (regs::PES_ALPHA_AT + row, share.alpha_at),
            (regs::PES_BETA_SIZE_GPCS + pes * 4, share.beta),
        ]
    };
    let [first, second] = shares;
    let [a, b, c, d, e, f] = of_pes(0, first);
    let [g, h, i, j, k, l] = of_pes(1, second);
    let mpc = (regs::ATTRIBUTES_MPC, attributes | ATTRIBUTES_VALID);
    [
        (regs::POOL_ADDRESS, pool),
        (regs::POOL_SIZE, pool_blocks | BUFFER_VALID),
        (regs::POOL_ADDRESS_GPCS, pool),
        (regs::POOL_SIZE_GPCS, pool_blocks),
        (regs::BUNDLES_ADDRESS, bundles),
        (regs::BUNDLES_SIZE, bundles_blocks | BUFFER_VALID),
        (regs::BUNDLES_ADDRESS_GPCS, bundles),
        (regs::BUNDLES_SIZE_GPCS, bundles_blocks | BUFFER_VALID),
        (regs::BUNDLES_LIMITS, limits),
        (regs::ATTRIBUTES_SETUP, attributes | BUFFER_VALID),
        (regs::ATTRIBUTES_PE, attributes | ATTRIBUTES_VALID),
        // NVIDIA's driver does this one in two functions.
        mpc,
        mpc,
        (regs::ATTRIBUTES_TEX, attributes),
        (regs::ATTRIBUTES_TEX_SIZE, attributes_units | BUFFER_VALID),
        (regs::BETA_SHARE, SHARE),
        (regs::ALPHA_SHARE, SHARE),
        (regs::OUTPUT_LIMITS, output),
        a,
        b,
        c,
        d,
        e,
        f,
        g,
        h,
        i,
        j,
        k,
        l,
        (regs::TARGETS_ADDRESS, targets),
        (regs::TARGETS_SIZE, targets_blocks),
        (regs::TARGETS_ADDRESS_GPCS, targets),
        (regs::TARGETS_EXTRA, 0),
    ]
}
