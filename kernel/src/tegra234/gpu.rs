// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the kernel may ask the Tegra234's power controller about the GPU
//! (OpenSpec `orin-ga10b-compute-v1`). Only in builds with GPU support.
//!
//! Every number has a row in that change's `sources.md`. A test in
//! `arch/nvidia/src/tegra234` compares the two.

/// Define constants, and list them in `SOURCED` for the comparison with
/// `sources.md`. A constant of the GPU driver is defined in no other way.
#[macro_export]
macro_rules! sourced {
    ($($(#[$doc:meta])* $name:ident: $type:ty = $value:expr;)*) => {
        $($(#[$doc])* pub const $name: $type = $value;)*
        /// Name and value of every constant above.
        pub const SOURCED: &[(&str, u64)] = &[$((stringify!($name), $name as u64)),*];
    };
}

sourced! {
    /// Message type "power domain".
    MRQ_PG: u32 = 66;
    /// First word of an `MRQ_PG` request.
    PG_SET_STATE: u32 = 1;
    PG_GET_STATE: u32 = 2;
    /// The one state this kernel may ask for.
    PG_STATE_ON: u32 = 1;
    PG_DOMAIN_GPU: u32 = 35;
    /// More `MRQ_CLK` commands.
    CLK_ROUND_RATE: u32 = 3;
    CLK_IS_ENABLED: u32 = 6;
    CLK_GPUSYS: u32 = 304;
    CLK_GPC0: u32 = 41;
    /// Only if the fuses show a second GPC.
    CLK_GPC1: u32 = 236;
    CLK_FUSE: u32 = 40;
    /// The memory's clock. May be read, never changed.
    CLK_EMC: u32 = 31;
    /// Highest rate this kernel may ask for.
    GPC_MAX_MHZ: u32 = 408;
    /// The rate a GPC clock gets before it is switched on.
    GPC_FIRST_MHZ: u32 = 306;
}

pub const GPC_MAX_HZ: u64 = GPC_MAX_MHZ as u64 * 1_000_000;
pub const GPC_FIRST_HZ: u64 = GPC_FIRST_MHZ as u64 * 1_000_000;

/// Whether a clock's state and rate may be asked for.
pub(super) const fn may_look_at(clock: u32) -> bool {
    may_enable(clock) || clock == CLK_EMC
}

/// Whether a clock may be switched on. There is no request for "off".
pub(super) const fn may_enable(clock: u32) -> bool {
    matches!(clock, CLK_GPUSYS | CLK_GPC0 | CLK_GPC1 | CLK_FUSE)
}

/// The highest rate that the GPU's own requests may ask for. A kernel with
/// the rate stages of `orin-llm-speed-v1` asks for more than the first rate
/// only through `raise::Change`, which wants to know how many units the GPU
/// shows.
#[cfg(not(feature = "orin-rates"))]
const SET_MAX_HZ: u64 = GPC_MAX_HZ;
#[cfg(feature = "orin-rates")]
const SET_MAX_HZ: u64 = GPC_FIRST_HZ;

/// Whether a clock may be set to this rate. Zero is not a rate.
pub(super) const fn may_set(clock: u32, rate: u64) -> bool {
    matches!(clock, CLK_GPC0 | CLK_GPC1) && rate != 0 && rate <= SET_MAX_HZ
}
