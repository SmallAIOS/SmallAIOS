// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the kernel may ask the Tegra234's power controller before any rate is
//! raised (OpenSpec `orin-llm-speed-v1`, stage T0, design decision 13, "Read
//! first"). Only in builds with `orin-rates`.
//!
//! Every request here asks and none changes anything: no rate, parent, state,
//! limit, trip or strap can be written down as a [`Read`]. A test goes through
//! every number and shows it.
//!
//! Every number has a row in `sources.md` of `orin-ga10b-compute-v1`, in the
//! section "Reading stage and power sensor". A test in
//! `arch/nvidia/src/tegra234` compares the two. The layouts are written from
//! the public description of the interface, the Linux v6.12 header
//! `bpmp-abi.h`; no code is taken from it.

use super::gpu::{CLK_EMC, CLK_GPC0, CLK_GPUSYS, CLK_IS_ENABLED, CLK_ROUND_RATE};
use super::{clk_command, CLK_GET_RATE, MRQ_CLK, MRQ_THERMAL, THERMAL_GET_THERMTRIP, ZONE_TJ_MAX};

crate::sourced! {
    /// "Do you know this message?" Sends nothing of the message asked about.
    MRQ_QUERY_ABI: u32 = 23;
    /// The table of memory rates.
    MRQ_EMC_DVFS_LATENCY: u32 = 31;
    /// The limits of a CPU cluster's rate number.
    MRQ_CPU_NDIV_LIMITS: u32 = 67;
    /// "Set a strap". Never sent by this image: only asked about.
    MRQ_STRAP: u32 = 68;
    /// The memory's bandwidth manager. Only its command 1 is sent.
    MRQ_BWMGR_INT: u32 = 83;
    /// State of the over-current alarms.
    MRQ_OC_STATUS: u32 = 84;
    /// More `MRQ_CLK` commands, both questions.
    CLK_GET_ALL_INFO: u32 = 14;
    CLK_GET_FMAX_AT_VMIN: u32 = 16;
    /// `MRQ_BWMGR_INT`: "does this command exist?", and the two it is asked
    /// about. Those two are never sent.
    BWMGR_QUERY_ABI: u32 = 1;
    BWMGR_CALC_AND_SET: u32 = 2;
    BWMGR_CAP_SET: u32 = 3;
    /// The I2C controller that the module's power sensor hangs on: its clock
    /// and its reset line.
    CLK_I2C2: u32 = 49;
    RESET_I2C2: u32 = 29;
    /// The one CPU cluster of the Orin NX's first four cores.
    CPU_CLUSTER: u32 = 0;
    /// Most rows of the memory table, and how many alarms a status holds.
    EMC_TABLE_ROWS: u32 = 14;
    OC_ALARMS: u32 = 24;
    /// Length of a clock's name, and how many parents its answer lists.
    CLK_NAME_BYTES: u32 = 40;
    CLK_PARENTS: u32 = 16;
    /// Flags in a clock's "all info": a change of rate or parent, and a change
    /// of state, would be refused.
    CLK_RATE_CHANGE_DENIED_BIT: u32 = 30;
    CLK_STATE_CHANGE_DENIED_BIT: u32 = 31;
    /// The three GPC rates whose rounding is asked for, in MHz.
    ROUND_FIRST_MHZ: u32 = 408;
    ROUND_SECOND_MHZ: u32 = 510;
    ROUND_THIRD_MHZ: u32 = 612;
    /// The CPU's rate registers: the block, the rate number of core 0, its
    /// width, and the two counters of core 0 of cluster 0.
    CCPLEX_BASE: u64 = 0x0e00_0000;
    CPU_N_OFFSET: u32 = 0x2000;
    CPU_N_MASK: u32 = 0x1ff;
    CPU_COUNTERS_OFFSET: u32 = 0x39000;
    CPU_CLUSTER_STRIDE: u32 = 0x10000;
    CPU_CORE_STRIDE: u32 = 8;
    CPU_CORES_IN_CLUSTER: u32 = 4;
    /// The fixed counter's rate, the fewest of its counts for a rate that can
    /// be trusted, and the step that Linux's list of rates aims at.
    CPU_REFERENCE_MHZ: u32 = 408;
    CPU_REFERENCE_COUNTS: u32 = 16000;
    CPU_STEP_MHZ: u32 = 50;
}

/// Data words in the longest answer: 120 bytes.
pub const REPLY_WORDS: usize = 30;
pub type Reply = [u32; REPLY_WORDS];

/// One question. Nothing else can be asked in the reading stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    /// A clock's rate in Hz.
    Rate(u32),
    /// Whether a clock is on.
    IsEnabled(u32),
    /// A clock's flags, parent and name.
    Info(u32),
    /// A clock's highest rate at the lowest voltage.
    FmaxAtVmin(u32),
    /// The rate a clock would get if asked for this one.
    Round(u32, u64),
    /// The memory's rates and how long each change takes.
    MemoryTable,
    /// Whether this command of the memory's bandwidth manager exists.
    MemoryCommand(u32),
    /// Reference rate, dividers and the lowest and highest rate number of a
    /// CPU cluster.
    CpuLimits(u32),
    /// For each over-current alarm, whether it slows the chip and how often
    /// it fired.
    OverCurrent,
    /// The temperature at which the hardware switches off.
    CutOff(u32),
    /// Whether the firmware knows this message.
    Knows(u32),
}

/// Whether the rounding of this GPC rate is asked for.
const fn is_round_rate(hz: u64) -> bool {
    hz == ROUND_FIRST_MHZ as u64 * 1_000_000
        || hz == ROUND_SECOND_MHZ as u64 * 1_000_000
        || hz == ROUND_THIRD_MHZ as u64 * 1_000_000
}

impl Read {
    /// Every question of the reading stage, in the order in which it asks.
    pub const ALL: [Self; 22] = [
        Self::Rate(CLK_GPC0),
        Self::IsEnabled(CLK_GPC0),
        Self::Info(CLK_GPC0),
        Self::Rate(CLK_GPUSYS),
        Self::IsEnabled(CLK_GPUSYS),
        Self::Info(CLK_GPUSYS),
        Self::Rate(CLK_EMC),
        Self::IsEnabled(CLK_EMC),
        Self::Info(CLK_EMC),
        Self::IsEnabled(CLK_I2C2),
        Self::Round(CLK_GPC0, ROUND_FIRST_MHZ as u64 * 1_000_000),
        Self::Round(CLK_GPC0, ROUND_SECOND_MHZ as u64 * 1_000_000),
        Self::Round(CLK_GPC0, ROUND_THIRD_MHZ as u64 * 1_000_000),
        Self::FmaxAtVmin(CLK_GPC0),
        Self::FmaxAtVmin(CLK_EMC),
        Self::MemoryTable,
        Self::Knows(MRQ_BWMGR_INT),
        Self::MemoryCommand(BWMGR_CALC_AND_SET),
        Self::MemoryCommand(BWMGR_CAP_SET),
        Self::CpuLimits(CPU_CLUSTER),
        Self::OverCurrent,
        Self::CutOff(ZONE_TJ_MAX),
    ];

    /// Asked last, and apart: the strap message, which this image never sends.
    pub const KNOWS_STRAP: Self = Self::Knows(MRQ_STRAP);

    /// Whether this kernel may ask it.
    pub const fn is_listed(&self) -> bool {
        match *self {
            Self::Rate(clock) | Self::IsEnabled(clock) => {
                matches!(clock, CLK_GPC0 | CLK_GPUSYS | CLK_EMC | CLK_I2C2)
            }
            Self::Info(clock) => matches!(clock, CLK_GPC0 | CLK_GPUSYS | CLK_EMC),
            Self::FmaxAtVmin(clock) => matches!(clock, CLK_GPC0 | CLK_EMC),
            Self::Round(clock, hz) => clock == CLK_GPC0 && is_round_rate(hz),
            Self::MemoryTable | Self::OverCurrent => true,
            Self::MemoryCommand(command) => {
                matches!(command, BWMGR_CALC_AND_SET | BWMGR_CAP_SET)
            }
            Self::CpuLimits(cluster) => cluster == CPU_CLUSTER,
            Self::CutOff(zone) => zone == ZONE_TJ_MAX,
            Self::Knows(message) => matches!(message, MRQ_STRAP | MRQ_BWMGR_INT),
        }
    }

    /// Message number, data words, and how many of them count.
    pub(super) const fn encode(&self) -> (u32, [u32; 4], usize) {
        const fn clock(command: u32, clock: u32) -> (u32, [u32; 4], usize) {
            (MRQ_CLK, [clk_command(command, clock), 0, 0, 0], 1)
        }
        match *self {
            Self::Rate(id) => clock(CLK_GET_RATE, id),
            Self::IsEnabled(id) => clock(CLK_IS_ENABLED, id),
            Self::Info(id) => clock(CLK_GET_ALL_INFO, id),
            Self::FmaxAtVmin(id) => clock(CLK_GET_FMAX_AT_VMIN, id),
            // The second word is unused.
            Self::Round(id, hz) => (
                MRQ_CLK,
                [
                    clk_command(CLK_ROUND_RATE, id),
                    0,
                    hz as u32,
                    (hz >> 32) as u32,
                ],
                4,
            ),
            Self::MemoryTable => (MRQ_EMC_DVFS_LATENCY, [0; 4], 0),
            Self::MemoryCommand(command) => (MRQ_BWMGR_INT, [BWMGR_QUERY_ABI, command, 0, 0], 2),
            Self::CpuLimits(cluster) => (MRQ_CPU_NDIV_LIMITS, [cluster, 0, 0, 0], 1),
            Self::OverCurrent => (MRQ_OC_STATUS, [0; 4], 0),
            Self::CutOff(zone) => (MRQ_THERMAL, [THERMAL_GET_THERMTRIP, zone, 0, 0], 2),
            Self::Knows(message) => (MRQ_QUERY_ABI, [message, 0, 0, 0], 1),
        }
    }
}

/// Byte `index` of an answer.
const fn byte(reply: &Reply, index: usize) -> u8 {
    (reply[index / 4] >> (8 * (index % 4))) as u8
}

/// A rate in Hz. None if the answer is below zero: no clock runs backwards.
pub const fn rate(reply: &Reply) -> Option<u64> {
    if reply[1] >> 31 != 0 {
        return None;
    }
    Some((reply[1] as u64) << 32 | reply[0] as u64)
}

/// The power controller's number for "there is no such thing": what the
/// row "does the firmware know a message" of `sources.md` gives as -19.
pub const NOT_KNOWN: i32 = -19;

/// The answer to "do you know this message". The request's own error only
/// says whether the question was taken; whether the message is known is the
/// first word of the answer. `Err` holds a status that is neither.
pub const fn knows(reply: &Reply) -> Result<bool, i32> {
    match reply[0] as i32 {
        0 => Ok(true),
        NOT_KNOWN => Ok(false),
        other => Err(other),
    }
}

/// What "all info" says of a clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockInfo {
    pub flags: u32,
    pub parent: u32,
    pub parents: u8,
    /// As the firmware gave it; text ends at the first zero.
    pub name: [u8; CLK_NAME_BYTES as usize],
}

impl ClockInfo {
    pub const fn rate_change_denied(&self) -> bool {
        self.flags >> CLK_RATE_CHANGE_DENIED_BIT & 1 == 1
    }
    pub const fn state_change_denied(&self) -> bool {
        self.flags >> CLK_STATE_CHANGE_DENIED_BIT & 1 == 1
    }
    /// The printable start of the name.
    pub fn name(&self) -> &str {
        let length = self
            .name
            .iter()
            .position(|b| !b.is_ascii_graphic())
            .unwrap_or(self.name.len());
        core::str::from_utf8(&self.name[..length]).unwrap_or("")
    }
}

/// Flags, parent, the list of parents (skipped), their number, the name.
pub fn clock_info(reply: &Reply) -> ClockInfo {
    let after_parents = 8 + 4 * CLK_PARENTS as usize;
    let mut name = [0; CLK_NAME_BYTES as usize];
    for (i, letter) in name.iter_mut().enumerate() {
        *letter = byte(reply, after_parents + 1 + i);
    }
    ClockInfo {
        flags: reply[0],
        parent: reply[1],
        parents: byte(reply, after_parents),
        name,
    }
}

/// The memory's rates in kHz with the time each change takes in ns. None if
/// the answer claims more rows than it can hold.
pub fn memory_table(reply: &Reply) -> Option<impl Iterator<Item = (u32, u32)> + '_> {
    let rows = reply[0] as usize;
    if rows > EMC_TABLE_ROWS as usize {
        return None;
    }
    Some((0..rows).map(|row| (reply[1 + 2 * row], reply[2 + 2 * row])))
}

/// Whether each alarm slows the chip, and how often each fired.
pub fn over_current(reply: &Reply) -> impl Iterator<Item = (bool, u32)> + '_ {
    let alarms = OC_ALARMS as usize;
    (0..alarms).map(move |alarm| (byte(reply, alarm) != 0, reply[alarms / 4 + alarm]))
}

/// A cut-off temperature in thousandths of a degree, if it can be one.
pub fn cut_off(reply: &Reply) -> Option<i32> {
    let value = reply[0] as i32;
    crate::thermal::PLAUSIBLE.contains(&value).then_some(value)
}

/// What the firmware says of a CPU cluster's rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuLimits {
    pub reference_hz: u32,
    pub post_divider: u16,
    pub input_divider: u16,
    pub highest: u16,
    pub lowest: u16,
}

/// None if the answer cannot be used to compute a rate.
pub const fn cpu_limits(reply: &Reply) -> Option<CpuLimits> {
    let limits = CpuLimits {
        reference_hz: reply[0],
        post_divider: reply[1] as u16,
        input_divider: (reply[1] >> 16) as u16,
        highest: reply[2] as u16,
        lowest: (reply[2] >> 16) as u16,
    };
    if limits.reference_hz < 1000
        || limits.post_divider == 0
        || limits.input_divider == 0
        || limits.lowest == 0
        || limits.lowest > limits.highest
        || limits.highest as u32 > CPU_N_MASK
    {
        return None;
    }
    Some(limits)
}

impl CpuLimits {
    /// The rate that a rate number gives, in kHz.
    pub const fn khz(&self, number: u16) -> u32 {
        let dividers = self.post_divider as u64 * self.input_divider as u64;
        ((self.reference_hz / 1000) as u64 * number as u64 / dividers) as u32
    }

    /// The distance between the rate numbers that Linux uses: the input
    /// divider times the reference periods in 50 MHz, rounded up.
    pub const fn step(&self) -> u16 {
        let aim = CPU_STEP_MHZ as u64 * 1_000_000;
        let periods = aim.div_ceil(self.reference_hz as u64);
        let step = self.input_divider as u64 * periods;
        if step > u16::MAX as u64 {
            u16::MAX
        } else {
            step as u16
        }
    }

    /// Whether Linux would use this rate number: the lowest plus whole steps,
    /// or the highest.
    pub const fn is_on_a_step(&self, number: u16) -> bool {
        number == self.highest
            || (number >= self.lowest
                && number < self.highest
                && (number - self.lowest).is_multiple_of(self.step()))
    }

    /// The rate number for exactly this rate, if the firmware's limits hold
    /// it and Linux would use it. None means: nothing may be written.
    pub fn number_for(&self, khz: u32) -> Option<u16> {
        (self.lowest..=self.highest)
            .find(|&number| self.is_on_a_step(number) && self.khz(number) == khz)
    }
}

/// Whether the limits that this kernel asks for, those of cluster 0, are
/// the limits of a core of this cluster. A core of another cluster has
/// limits of its own, which nobody asked for: its rate is neither computed
/// nor written.
pub const fn limits_are_for(cluster: u32) -> bool {
    cluster == CPU_CLUSTER
}

/// Which cluster and which core of it, from a core's `MPIDR_EL1`.
pub const fn core_of(mpidr: u64) -> (u32, u32) {
    ((mpidr >> 16 & 0xFF) as u32, (mpidr >> 8 & 0xFF) as u32)
}

/// Offset in the CPU's block of the register with a core's rate number. None
/// for a core that this chip does not have.
pub const fn cpu_number_offset(cluster: u32, core: u32) -> Option<u32> {
    if cluster >= 3 || core >= CPU_CORES_IN_CLUSTER {
        return None;
    }
    Some(CPU_N_OFFSET + CPU_CORE_STRIDE * (cluster * CPU_CORES_IN_CLUSTER + core))
}

/// Offset of the 64-bit register with a core's two counters: the fixed one in
/// the upper half, the core's own clock in the lower.
pub const fn cpu_counters_offset(cluster: u32, core: u32) -> Option<u32> {
    if cluster >= 3 || core >= CPU_CORES_IN_CLUSTER {
        return None;
    }
    Some(CPU_COUNTERS_OFFSET + CPU_CLUSTER_STRIDE * cluster + CPU_CORE_STRIDE * core)
}

/// Whether two looks at a core's counters are far enough apart for a rate.
pub const fn counters_are_apart(first: u64, second: u64) -> bool {
    ((second >> 32) as u32).wrapping_sub((first >> 32) as u32) >= CPU_REFERENCE_COUNTS
}

/// A core's rate in kHz from two looks at its counters. None while they are
/// not far enough apart.
pub const fn cpu_khz(first: u64, second: u64) -> Option<u32> {
    if !counters_are_apart(first, second) {
        return None;
    }
    let reference = ((second >> 32) as u32).wrapping_sub((first >> 32) as u32) as u64;
    let core = (second as u32).wrapping_sub(first as u32) as u64;
    Some((core * CPU_REFERENCE_MHZ as u64 * 1000 / reference) as u32)
}

#[cfg(test)]
mod tests {
    use super::super::bpmp::{tests::client, tests::Sim, Error, Request};
    use super::*;
    use alloc::{vec, vec::Vec};

    /// Byte layouts written out by hand from the interface description, one
    /// for each row of `sources.md`.
    #[test]
    fn questions_have_the_documented_layout() {
        // 408,000,000 = 0x18519600; 510,000,000 = 0x1E65FB80; 612,000,000 = 0x247A6100
        let round = |low: [u8; 4]| [&[41, 0, 0, 3, 0, 0, 0, 0][..], &low[..], &[0; 4][..]].concat();
        let cases: Vec<(Read, u32, Vec<u8>)> = vec![
            (Read::Rate(41), 22, vec![41, 0, 0, 1]),
            (Read::IsEnabled(41), 22, vec![41, 0, 0, 6]),
            (Read::Info(41), 22, vec![41, 0, 0, 14]),
            (Read::Rate(304), 22, vec![0x30, 1, 0, 1]),
            (Read::IsEnabled(304), 22, vec![0x30, 1, 0, 6]),
            (Read::Info(304), 22, vec![0x30, 1, 0, 14]),
            (Read::Rate(31), 22, vec![31, 0, 0, 1]),
            (Read::IsEnabled(31), 22, vec![31, 0, 0, 6]),
            (Read::Info(31), 22, vec![31, 0, 0, 14]),
            (Read::IsEnabled(49), 22, vec![49, 0, 0, 6]),
            (
                Read::Round(41, 408_000_000),
                22,
                round([0x00, 0x96, 0x51, 0x18]),
            ),
            (
                Read::Round(41, 510_000_000),
                22,
                round([0x80, 0xFB, 0x65, 0x1E]),
            ),
            (
                Read::Round(41, 612_000_000),
                22,
                round([0x00, 0x61, 0x7A, 0x24]),
            ),
            (Read::FmaxAtVmin(41), 22, vec![41, 0, 0, 16]),
            (Read::FmaxAtVmin(31), 22, vec![31, 0, 0, 16]),
            (Read::MemoryTable, 31, vec![]),
            (Read::Knows(83), 23, vec![83, 0, 0, 0]),
            (Read::MemoryCommand(2), 83, vec![1, 0, 0, 0, 2, 0, 0, 0]),
            (Read::MemoryCommand(3), 83, vec![1, 0, 0, 0, 3, 0, 0, 0]),
            (Read::CpuLimits(0), 67, vec![0, 0, 0, 0]),
            (Read::OverCurrent, 84, vec![]),
            (Read::CutOff(8), 27, vec![4, 0, 0, 0, 8, 0, 0, 0]),
            (Read::Knows(68), 23, vec![68, 0, 0, 0]),
            (Read::Rate(49), 22, vec![49, 0, 0, 1]),
        ];
        let listed: Vec<Read> = cases.iter().map(|case| case.0).collect();
        assert_eq!(listed[..22], Read::ALL);
        assert_eq!(listed[22], Read::KNOWS_STRAP);
        let mut c = client(Sim::new());
        for (read, number, bytes) in cases {
            let (n, words, len) = read.encode();
            let encoded: Vec<u8> = words[..len].iter().flat_map(|w| w.to_le_bytes()).collect();
            assert_eq!((n, &encoded), (number, &bytes), "{read:?}");
            assert!(read.is_listed() && Request::Read(read).is_permitted());
            // The same words arrive at the other end, and nothing after them.
            let _ = c.read(read);
            let arrived = *c.sim().log.last().unwrap();
            assert_eq!(arrived[0], number);
            for (i, word) in bytes.chunks(4).enumerate() {
                assert_eq!(arrived[2 + i].to_le_bytes(), word, "{read:?}");
            }
        }
    }

    /// Every question that can be written down, over all message numbers,
    /// commands and clocks, and the two other requests for the sensor's bus.
    fn everything_permitted() -> Vec<(u32, [u32; 4], usize)> {
        let mut seen = Vec::new();
        let mut keep = |request: Request| {
            if request.is_for_power_sensor() {
                assert!(request.is_permitted());
                seen.push(request.encode());
            }
        };
        for command in 0..=255u32 {
            for clock in 0..512 {
                let id = clock | command << 24;
                for read in [
                    Read::Rate(id),
                    Read::IsEnabled(id),
                    Read::Info(id),
                    Read::FmaxAtVmin(id),
                ] {
                    keep(Request::Read(read));
                }
                for hz in [0, 1, 306, 407, 408, 409, 510, 612, 613, 918, 1173]
                    .into_iter()
                    .flat_map(|mhz: u64| [mhz * 1_000_000, mhz * 1_000_000 + 1, mhz << 32])
                {
                    keep(Request::Read(Read::Round(id, hz)));
                }
                keep(Request::ClockEnable(id));
                keep(Request::ClockRate(id));
                keep(Request::ClockIsEnabled(id));
                keep(Request::SetClockRate(id, 136_000_000));
                keep(Request::RoundClockRate(id, 136_000_000));
            }
        }
        for number in 0..=1024u32 {
            for read in [
                Read::MemoryCommand(number),
                Read::CpuLimits(number),
                Read::CutOff(number),
                Read::Knows(number),
            ] {
                keep(Request::Read(read));
            }
            keep(Request::ResetModule(number));
            keep(Request::Temperature(number));
            keep(Request::Ping(number));
            keep(Request::SetPower(number, 1));
            keep(Request::PowerState(number));
        }
        keep(Request::Read(Read::MemoryTable));
        keep(Request::Read(Read::OverCurrent));
        seen
    }

    #[test]
    fn nothing_that_changes_a_rate_a_state_or_a_limit_can_be_asked() {
        let seen = everything_permitted();
        // Exactly the listed questions, and the clock and the reset of the
        // sensor's bus.
        let mut wanted: Vec<_> = Read::ALL.iter().map(Read::encode).collect();
        wanted.push(Read::KNOWS_STRAP.encode());
        wanted.push(Read::Rate(CLK_I2C2).encode());
        wanted.push(Request::ClockEnable(CLK_I2C2).encode());
        wanted.push(Request::ResetModule(RESET_I2C2).encode());
        let sorted = |mut list: Vec<(u32, [u32; 4], usize)>| {
            list.sort();
            list
        };
        assert_eq!(sorted(seen.clone()), sorted(wanted));
        for (message, words, length) in seen {
            let (command, clock) = (words[0] >> 24, words[0] & 0xFF_FFFF);
            match message {
                // Clocks: get rate, round rate, is enabled, all info, highest
                // rate at the lowest voltage; "enable" for the sensor's bus
                // alone. Never set rate (2), set parent (5) or disable (8).
                22 => assert!(
                    matches!(command, 1 | 3 | 6 | 14 | 16) || (command, clock) == (7, 49),
                    "clock command {command} for {clock}"
                ),
                // Reset: only the sensor's bus, into reset and out again.
                20 => assert_eq!(words[..2], [3, 29]),
                // Thermal: the cut-off (4). Never "set a trip" (2).
                27 => assert_eq!((words[0], length), (4, 2)),
                // The bandwidth manager: only "does this command exist?".
                83 => assert_eq!(words[0], 1),
                // Questions without a command of their own. The strap (68)
                // and the power domains (66) are not among the messages.
                23 | 31 | 67 | 84 => {}
                other => panic!("message {other}"),
            }
        }
    }

    #[test]
    fn unlisted_questions_write_nothing() {
        let mut c = client(Sim::new());
        for read in [
            Read::Rate(107),
            Read::Info(49),
            Read::FmaxAtVmin(304),
            Read::Round(41, 918_000_000),
            Read::Round(41, 1_173_000_000),
            Read::Round(41, 306_000_000),
            Read::Round(31, 612_000_000),
            Read::Round(49, 408_000_000),
            Read::MemoryCommand(1),
            Read::MemoryCommand(4),
            Read::CpuLimits(1),
            Read::CutOff(0),
            Read::Knows(66),
            // A command hidden in the clock number.
            Read::Rate(41 | 2 << 24),
            Read::IsEnabled(41 | 8 << 24),
        ] {
            assert_eq!(c.read(read), Err(Error::NotPermitted), "{read:?}");
        }
        // The borrower of the sensor's bus gets the two requests and no other.
        for request in [
            Request::Read(Read::MemoryTable),
            Request::ClockEnable(41),
            Request::ResetModule(70),
            Request::SetClockRate(49, 136_000_000),
            Request::Ping(1),
        ] {
            assert_eq!(
                c.request_for_power_sensor(request),
                Err(Error::NotPermitted)
            );
        }
        assert_eq!(c.sim().writes, 0);
        assert!(c.request_for_power_sensor(Request::ClockEnable(49)).is_ok());
        assert!(c.request_for_power_sensor(Request::ResetModule(29)).is_ok());
    }

    #[test]
    fn answers_are_decoded() {
        let mut c = client(Sim::new());
        assert_eq!(rate(&c.read(Read::Rate(41)).unwrap()), Some(204_000_000));
        let table = c.read(Read::MemoryTable).unwrap();
        let rows: Vec<_> = memory_table(&table).unwrap().collect();
        assert_eq!(
            rows,
            [(204_000, 100_000), (665_600, 90_000), (2_133_000, 80_000)]
        );
        let limits = cpu_limits(&c.read(Read::CpuLimits(0)).unwrap()).unwrap();
        assert_eq!(
            limits,
            CpuLimits {
                reference_hz: 38_400_000,
                post_divider: 1,
                input_divider: 3,
                highest: 155,
                lowest: 9,
            }
        );
        let info = clock_info(&c.read(Read::Info(41)).unwrap());
        assert_eq!((info.name(), info.parent, info.parents), ("gpc0clk", 7, 2));
        assert!(info.rate_change_denied() && !info.state_change_denied());
        let alarms: Vec<_> = over_current(&c.read(Read::OverCurrent).unwrap()).collect();
        assert_eq!(alarms.len(), 24);
        assert_eq!(alarms[..3], [(false, 0), (true, 5), (false, 0)]);
        assert_eq!(alarms[23], (true, 0x0102_0304));
        assert_eq!(cut_off(&c.read(Read::CutOff(8)).unwrap()), Some(105_000));
        assert_eq!(c.read(Read::Knows(68)).unwrap()[0] as i32, -19);
        assert_eq!(c.read(Read::Knows(83)).unwrap()[0], 0);
        // The question is answered without an error either way: the word of
        // the answer says which.
        assert_eq!(knows(&c.read(Read::Knows(68)).unwrap()), Ok(false));
        assert_eq!(knows(&c.read(Read::Knows(83)).unwrap()), Ok(true));
        let mut odd = [0; REPLY_WORDS];
        odd[0] = -22i32 as u32;
        assert_eq!(knows(&odd), Err(-22));
        assert_eq!(c.read(Read::MemoryCommand(2)), Ok([0; REPLY_WORDS]));
        assert_eq!(c.read(Read::MemoryCommand(3)), Err(Error::Refused(-19)));
    }

    #[test]
    fn answers_that_cannot_be_are_refused() {
        let mut reply = [0; REPLY_WORDS];
        reply[1] = 1 << 31;
        assert_eq!(rate(&reply), None);
        reply[0] = 15;
        assert!(memory_table(&reply).is_none());
        reply[0] = 200_000;
        assert_eq!(cut_off(&reply), None);
        // Reference, dividers, highest and lowest: each one that is wrong.
        for (words, good) in [
            ([38_400_000, 3 << 16 | 1, 9 << 16 | 155], true),
            ([0, 3 << 16 | 1, 9 << 16 | 155], false),
            ([38_400_000, 3 << 16, 9 << 16 | 155], false),
            ([38_400_000, 1, 9 << 16 | 155], false),
            ([38_400_000, 3 << 16 | 1, 155], false),
            ([38_400_000, 3 << 16 | 1, 156 << 16 | 155], false),
            ([38_400_000, 3 << 16 | 1, 9 << 16 | 512], false),
        ] {
            let mut reply = [0; REPLY_WORDS];
            reply[..3].copy_from_slice(&words);
            assert_eq!(cpu_limits(&reply).is_some(), good, "{words:?}");
        }
    }

    /// Made-up limits in which a step is 12.8 MHz, as Linux's list of rates on
    /// our board suggests. What the board answers is not known before T0.
    const LIMITS: CpuLimits = CpuLimits {
        reference_hz: 38_400_000,
        post_divider: 1,
        input_divider: 3,
        highest: 155,
        lowest: 9,
    };

    #[test]
    fn a_rate_number_is_found_only_on_linuxs_steps_and_within_the_limits() {
        assert_eq!(LIMITS.step(), 6);
        assert_eq!(LIMITS.khz(111), 1_420_800);
        assert_eq!(LIMITS.number_for(1_420_800), Some(111));
        assert_eq!(LIMITS.number_for(1_497_600), Some(117));
        // The highest counts although it is on no step.
        assert!(LIMITS.is_on_a_step(155) && !LIMITS.is_on_a_step(154));
        assert_eq!(LIMITS.number_for(1_984_000), Some(155));
        // 112 gives 1433.6 MHz and is on no step; 1420.9 MHz is no number.
        assert_eq!(LIMITS.number_for(1_433_600), None);
        assert_eq!(LIMITS.number_for(1_420_900), None);
        // Outside the firmware's limits.
        let low = CpuLimits {
            highest: 105,
            ..LIMITS
        };
        assert_eq!(low.number_for(1_420_800), None);
        let high = CpuLimits {
            lowest: 117,
            ..LIMITS
        };
        assert_eq!(high.number_for(1_420_800), None);
        // Another reference: the step follows it.
        let other = CpuLimits {
            reference_hz: 19_200_000,
            input_divider: 1,
            ..LIMITS
        };
        assert_eq!(other.step(), 3);
    }

    #[test]
    fn a_cores_rate_comes_from_its_two_counters() {
        let look = |reference: u32, core: u32| (reference as u64) << 32 | core as u64;
        // 16,000 counts at 408 MHz, 55,718 of the core's: 1420.8 MHz.
        assert_eq!(cpu_khz(look(100, 7), look(16_100, 55_725)), Some(1_420_809));
        // Not far enough apart.
        assert_eq!(cpu_khz(look(100, 7), look(16_099, 55_725)), None);
        // Both counters wrap.
        let (first, second) = (look(u32::MAX - 99, u32::MAX), look(15_900, 55_717));
        assert_eq!(cpu_khz(first, second), Some(1_420_809));
        // A core that stands still.
        assert_eq!(cpu_khz(look(0, 5), look(20_000, 5)), Some(0));
    }

    #[test]
    fn registers_of_a_core_are_where_the_source_says() {
        assert_eq!(core_of(0x8000_0300), (0, 3));
        assert_eq!(core_of(0x8001_0200), (1, 2));
        assert_eq!(cpu_number_offset(0, 0), Some(0x2000));
        assert_eq!(cpu_number_offset(0, 3), Some(0x2018));
        assert_eq!(cpu_number_offset(1, 0), Some(0x2020));
        assert_eq!(cpu_counters_offset(0, 0), Some(0x39000));
        assert_eq!(cpu_counters_offset(1, 2), Some(0x49010));
        assert_eq!(cpu_number_offset(3, 0), None);
        assert_eq!(cpu_counters_offset(0, 4), None);
    }

    /// The limits are asked for cluster 0 alone. The Orin NX's second
    /// cluster has its own, and the register is chosen by the core.
    #[test]
    fn limits_of_cluster_0_are_not_used_for_a_core_of_another_cluster() {
        assert!(limits_are_for(core_of(0x8000_0000).0));
        assert!(limits_are_for(core_of(0x8000_0300).0));
        assert!(!limits_are_for(core_of(0x8001_0000).0));
        assert!(!limits_are_for(core_of(0x8002_0100).0));
        assert!(Read::CpuLimits(CPU_CLUSTER).is_listed() && !Read::CpuLimits(1).is_listed());
    }
}
