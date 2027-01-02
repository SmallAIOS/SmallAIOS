// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Facts and arithmetic for the Tegra234's power controller (BPMP), and what
//! is built on them: the [`bpmp`] client, the [`fan`] start and the [`tach`] check that
//! it turns.
//!
//! No register access here, so all of it is tested on a PC. The numbers come
//! from public descriptions of the interface: the Linux v6.12 header
//! `include/soc/tegra/bpmp-abi.h`, its device tree bindings, and NVIDIA's
//! BSD-licensed UEFI (`edk2-nvidia`, r36.4.5).

pub mod bpmp;
#[cfg(feature = "orin-pcie-keep")]
pub mod empty_acpi;
pub mod fan;
#[cfg(feature = "orin-gpu")]
pub mod gpu;
#[cfg(feature = "orin-rates")]
pub mod i2c;
#[cfg(feature = "orin-rates")]
pub mod ina3221;
#[cfg(feature = "orin-page-watch")]
pub mod page_watch;
#[cfg(feature = "orin-pcie")]
pub mod pcie;
#[cfg(feature = "orin-rates")]
pub mod power;
#[cfg(feature = "orin-rates")]
pub mod raise;
#[cfg(feature = "orin-rates")]
pub mod rates;
#[cfg(feature = "orin-rates")]
pub mod stage;
pub mod tach;

/// Message types.
pub const MRQ_PING: u32 = 0;
pub const MRQ_RESET: u32 = 20;
pub const MRQ_CLK: u32 = 22;
pub const MRQ_THERMAL: u32 = 27;

/// First word of an `MRQ_THERMAL` request.
pub const THERMAL_GET_TEMP: u32 = 1;
pub const THERMAL_GET_NUM_ZONES: u32 = 3;
pub const THERMAL_GET_THERMTRIP: u32 = 4;

/// The virtual zone that reports the hottest of all sensors.
pub const ZONE_TJ_MAX: u32 = 8;

/// The clock behind the fan's PWM (`dt-bindings/clock/tegra234-clock.h`),
/// and the rate the board's firmware uses for it, measured 2026-12-27.
pub const CLK_PWM3: u32 = 107;
pub const CLK_PWM3_HZ: u64 = 19_200_000;
/// That PWM's reset line (`dt-bindings/reset/tegra234-reset.h`).
pub const RESET_PWM3: u32 = 70;
/// The clock and reset line of the block that measures the fan's speed (same
/// headers), and the rate its device tree node asks for: 38.4 MHz / 38.
pub const CLK_TACH0: u32 = 152;
pub const CLK_TACH0_HZ: u64 = 1_010_526;
pub const RESET_TACH0: u32 = 95;
/// First word of an `MRQ_RESET` request: into reset and out again.
pub const RESET_MODULE: u32 = 3;

/// `MRQ_CLK` commands.
pub const CLK_GET_RATE: u32 = 1;
pub const CLK_SET_RATE: u32 = 2;
pub const CLK_ENABLE: u32 = 7;

/// For questions about power domains and clocks (Linux v6.12 `bpmp-abi.h`:
/// `MRQ_PG`, `CMD_PG_GET_STATE`, `CMD_CLK_IS_ENABLED`).
#[cfg(any(feature = "orin-gpu", feature = "orin-pcie"))]
pub const MRQ_PG: u32 = 66;
#[cfg(any(feature = "orin-gpu", feature = "orin-pcie"))]
pub const PG_GET_STATE: u32 = 2;
#[cfg(any(feature = "orin-gpu", feature = "orin-pcie"))]
pub const CLK_IS_ENABLED: u32 = 6;
// The GPU's table of sourced numbers has the same three.
#[cfg(feature = "orin-gpu")]
const _: () = assert!(
    MRQ_PG == gpu::MRQ_PG
        && PG_GET_STATE == gpu::PG_GET_STATE
        && CLK_IS_ENABLED == gpu::CLK_IS_ENABLED
);

/// First word of an `MRQ_CLK` request.
pub const fn clk_command(command: u32, clock: u32) -> u32 {
    command << 24 | clock & 0x00FF_FFFF
}

/// What the BPMP answers to a ping.
pub const fn ping_reply(challenge: u32) -> u32 {
    challenge << 1
}

/// Offset in the HSP block of the register that says what the block holds.
pub const HSP_DIMENSIONING: usize = 0x380;
/// Which doorbell rings the BPMP.
pub const HSP_DOORBELL_BPMP: usize = 3;
/// Offset of a doorbell's enable register: who may ring it.
pub const HSP_DOORBELL_ENABLE: usize = 4;
/// The bit in that register for this CPU.
pub const HSP_ENABLE_CPU: u32 = 1 << 17;

/// Where the doorbell with this number is inside an HSP block of
/// `block_size` bytes, from the value of [`HSP_DIMENSIONING`].
///
/// The block is a row of 64 KiB areas: one for common registers, one for
/// every two shared mailboxes, one for each shared and each arbitrated
/// semaphore, then the doorbells, 0x100 bytes apart. `None` if the block
/// has no such doorbell or it would lie outside.
pub const fn hsp_doorbell_offset(
    dimensioning: u32,
    doorbell: usize,
    block_size: usize,
) -> Option<usize> {
    const AREA: usize = 0x1_0000;
    const STRIDE: usize = 0x100;
    let mailboxes = (dimensioning & 0xF) as usize;
    let shared = (dimensioning >> 4 & 0xF) as usize;
    let arbitrated = (dimensioning >> 8 & 0xF) as usize;
    let doorbells = (dimensioning >> 12 & 0xF) as usize;
    if doorbell >= doorbells {
        return None;
    }
    let offset = AREA * (1 + mailboxes / 2 + shared + arbitrated) + STRIDE * doorbell;
    if offset + STRIDE > block_size {
        return None;
    }
    Some(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HSP_SIZE: usize = 0xA_0000;

    #[test]
    fn doorbell_offset_follows_the_dimensions() {
        // 8 mailboxes, 2 shared and 2 arbitrated semaphores, 7 doorbells:
        // 1 + 4 + 2 + 2 areas come first.
        assert_eq!(hsp_doorbell_offset(0x7228, 3, HSP_SIZE), Some(0x9_0300));
        assert_eq!(hsp_doorbell_offset(0x7228, 0, HSP_SIZE), Some(0x9_0000));
        assert_eq!(
            hsp_doorbell_offset(0xFFFF_7228, 3, HSP_SIZE),
            Some(0x9_0300)
        );
    }

    #[test]
    fn refuses_a_doorbell_that_is_not_there() {
        assert_eq!(hsp_doorbell_offset(0x3228, 3, HSP_SIZE), None);
        assert_eq!(hsp_doorbell_offset(0x7238, 3, HSP_SIZE), None);
        assert_eq!(hsp_doorbell_offset(0, 3, HSP_SIZE), None);
        assert_eq!(hsp_doorbell_offset(u32::MAX, 3, HSP_SIZE), None);
    }

    #[test]
    fn request_words() {
        assert_eq!(clk_command(CLK_GET_RATE, CLK_PWM3), 0x0100_006B);
        assert_eq!(ping_reply(0x1234_5678), 0x2468_ACF0);
    }
}
