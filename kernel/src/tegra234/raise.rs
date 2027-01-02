// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The few requests of the target stages that change something (OpenSpec
//! `orin-llm-speed-v1`, stages T2 to T5, design decisions 13 and 15). Only in
//! builds with `orin-rates`.
//!
//! [`super::rates::Read`] can only ask. A [`Change`] is everything else that
//! this change may ever send to the power controller, and it is short:
//!
//! - the one strap that switches two of the GPU's four units off: one
//!   message, one id, one value, and none of the three is a parameter;
//! - the memory's floor and its taking back, for the one client, unit and
//!   figure of [`Floor::CHOSEN`], which task 8.6 of that change set from a
//!   public source. A kernel for the board sends both in stage T2, and only there;
//! - the GPU's core clock at 306 MHz, and at 408 or 612 MHz only while the
//!   caller states that the GPU shows two units.
//!
//! What cannot be written down here cannot be sent: no cap for the memory, no
//! rate on the memory's clock, no other strap, no rate of the
//! full-performance stages. The CPU's rate is no message at all but one
//! register write, and [`CpuPlan`] is the only way to a value for it.
//!
//! Every number has a row in `sources.md` of `orin-ga10b-compute-v1`, in the
//! section "Target stages". A test in `arch/nvidia/src/tegra234` compares the
//! two. The layouts are written from the public description of the
//! interface, the Linux v6.12 header `bpmp-abi.h`; no code is taken from it.

use super::gpu::{CLK_GPC0, GPC_FIRST_HZ};
use super::rates::{CpuLimits, BWMGR_CALC_AND_SET, CPU_N_MASK, MRQ_BWMGR_INT, MRQ_STRAP};
use super::{clk_command, CLK_SET_RATE, MRQ_CLK};

crate::sourced! {
    /// `MRQ_STRAP`: "set a strap".
    STRAP_SET: u32 = 1;
    /// The strap that holds which TPCs of GPC 0 are switched off.
    STRAP_TPCS_OF_GPC0: u32 = 3;
    /// TPCs 2 and 3 off, 0 and 1 on: what Linux sent in its 15W mode.
    STRAP_TWO_TPCS_OFF: u32 = 0xc;
    /// The units a GPU must show before its clock goes above 306 MHz.
    GPC_UNITS_WHEN_RAISED: u32 = 2;
    /// The steps of the GPU's core clock above 306 MHz, and the last is the
    /// target.
    GPC_STEP_MHZ: u32 = 408;
    GPC_TARGET_MHZ: u32 = 612;
    /// The memory's target, as its table names it, in kHz.
    MEMORY_TARGET_KHZ: u32 = 2_133_000;
    /// The CPU's target in kHz.
    CPU_TARGET_KHZ: u32 = 1_420_800;
    /// The time Linux gives a cluster to get to a new rate number. Its two
    /// counters are not believed before it has passed.
    CPU_SETTLE_MICROSECONDS: u32 = 300;
    /// `MRQ_BWMGR_INT`, "calculate and set": the two units a floor can have.
    BWMGR_UNIT_KBPS: u32 = 0;
    BWMGR_UNIT_KHZ: u32 = 1;
    /// For whom a floor is asked: the CPU's cluster 0, the cluster that this
    /// kernel works on.
    BWMGR_CLIENT_CPU_CLUSTER0: u32 = 2;
}

pub const GPC_STEP_HZ: u64 = GPC_STEP_MHZ as u64 * 1_000_000;
pub const GPC_TARGET_HZ: u64 = GPC_TARGET_MHZ as u64 * 1_000_000;
pub const MEMORY_TARGET_HZ: u64 = MEMORY_TARGET_KHZ as u64 * 1000;
pub const CPU_TARGET_HZ: u64 = CPU_TARGET_KHZ as u64 * 1000;

/// Data words of the longest request here: 21 bytes.
pub const CHANGE_WORDS: usize = 6;

/// The memory request that holds 2133 MHz: who asks, in which unit, and the
/// figure. Linux sends its floors in kB/s; the message also allows kHz, and
/// another bare-metal kernel on this chip (SLM-OS) holds its floor that way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Floor {
    client: u32,
    unit: u32,
    figure: u32,
}

impl Floor {
    /// The choice of task 8.6, with its rows in `sources.md`: for the CPU's
    /// cluster 0, a clock rate in kHz, and the rate that the table of this
    /// board's memory holds (read at stage T0, 2027-01-01).
    pub const CHOSEN: Option<Self> = Some(Self {
        client: BWMGR_CLIENT_CPU_CLUSTER0,
        unit: BWMGR_UNIT_KHZ,
        figure: MEMORY_TARGET_KHZ,
    });

    /// The floor that this kernel may send.
    pub const fn chosen() -> Option<Self> {
        Self::CHOSEN
    }
}

/// One request that changes something. Nothing else can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Two of the GPU's four units off, by the strap. Only before this
    /// kernel has asked for the GPU's power, only while the power
    /// controller's last answer for the GPU's power domain was "off", and
    /// once in a boot.
    TwoUnits,
    /// The memory's floor that gives 2133 MHz.
    HoldMemory,
    /// The same request with a floor of nothing.
    ReleaseMemory,
    /// The GPU's core clock. `units` is the number of units that the GPU
    /// shows, as the caller has read it from the GPU.
    Gpc { hz: u64, units: u32 },
}

/// Whether the GPU's core clock may be asked to run at this rate while the
/// GPU shows this many units. 306 MHz always: it is the way back.
pub const fn gpc_is_listed(hz: u64, units: u32) -> bool {
    hz == GPC_FIRST_HZ
        || (units == GPC_UNITS_WHEN_RAISED && (hz == GPC_STEP_HZ || hz == GPC_TARGET_HZ))
}

/// Why a rate of the GPU's core clock is not asked for. For serial.
pub const fn gpc_refusal(hz: u64, units: Option<u32>) -> Option<&'static str> {
    match units {
        _ if hz > GPC_TARGET_HZ => Some("the rate is above 612 MHz, which is never asked for"),
        _ if hz <= GPC_FIRST_HZ => None,
        None => {
            Some("the GPU has not shown how many units are on: no clock above 306 MHz is asked for")
        }
        Some(GPC_UNITS_WHEN_RAISED) if hz == GPC_STEP_HZ || hz == GPC_TARGET_HZ => None,
        Some(GPC_UNITS_WHEN_RAISED) => Some("the rate is not on the list"),
        Some(4) => Some(
            "the GPU shows four units: no clock above 306 MHz is asked for. Four units at 408 \
             MHz wait for a reading of Linux in its 25W mode, which is not recorded",
        ),
        Some(_) => Some(
            "the GPU shows another number of units than two: no clock above 306 MHz is asked for",
        ),
    }
}

impl Change {
    /// Whether this kernel may send it at all. [`super::bpmp::Client::change`]
    /// adds what depends on the boot so far.
    pub const fn is_listed(&self) -> bool {
        match *self {
            Self::TwoUnits => true,
            Self::HoldMemory | Self::ReleaseMemory => Floor::chosen().is_some(),
            Self::Gpc { hz, units } => gpc_is_listed(hz, units),
        }
    }

    /// Message number and data words.
    pub(super) const fn encode(&self) -> (u32, [u32; CHANGE_WORDS], usize) {
        match *self {
            Self::TwoUnits => (
                MRQ_STRAP,
                [STRAP_SET, STRAP_TPCS_OF_GPC0, STRAP_TWO_TPCS_OFF, 0, 0, 0],
                3,
            ),
            Self::HoldMemory | Self::ReleaseMemory => {
                // Never reached without a floor: `is_listed` says no first.
                let (client, unit, figure) = match Floor::chosen() {
                    Some(floor) => (floor.client, floor.unit, floor.figure),
                    None => (0, 0, 0),
                };
                let figure = if matches!(*self, Self::HoldMemory) {
                    figure
                } else {
                    0
                };
                // Command, client, two bandwidths that stay 0, the floor,
                // and its unit in one byte: 21 bytes. The three bytes after
                // it are written as 0.
                (
                    MRQ_BWMGR_INT,
                    [BWMGR_CALC_AND_SET, client, 0, 0, figure, unit],
                    6,
                )
            }
            // The second word is unused.
            Self::Gpc { hz, .. } => (
                MRQ_CLK,
                [
                    clk_command(CLK_SET_RATE, CLK_GPC0),
                    0,
                    hz as u32,
                    (hz >> 32) as u32,
                    0,
                    0,
                ],
                4,
            ),
        }
    }
}

/// The one write to a core's rate register that stage T3 may make, and the
/// write that takes it back. There is no other way to a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuPlan {
    before: u16,
    number: u16,
}

impl CpuPlan {
    /// From the firmware's limits and what the register holds before the
    /// stage. The error says why nothing may be written.
    pub fn new(limits: &CpuLimits, register: u32) -> Result<Self, &'static str> {
        if register & !CPU_N_MASK != 0 {
            return Err(
                "the rate register holds more than a rate number, which a write as Linux makes \
                 it could not put back",
            );
        }
        let before = register as u16;
        if before < limits.lowest || before > limits.highest {
            return Err("the rate number that the boot left lies outside the firmware's limits");
        }
        let number = limits.number_for(CPU_TARGET_KHZ).ok_or(
            "no rate number within the firmware's limits and on a step that Linux uses gives \
             exactly 1420800 kHz",
        )?;
        Ok(Self { before, number })
    }

    /// The rate number before the stage, which is written back at its end.
    pub const fn before(&self) -> u16 {
        self.before
    }

    /// The rate number for 1420.8 MHz.
    pub const fn number(&self) -> u16 {
        self.number
    }

    /// The whole register as Linux writes it: the number and nothing above.
    pub const fn value_raised(&self) -> u32 {
        self.number as u32
    }

    pub const fn value_before(&self) -> u32 {
        self.before as u32
    }
}

#[cfg(test)]
mod tests {
    use super::super::bpmp::{tests::client, tests::Mood, tests::Sim, Error, Request};
    use super::super::gpu::PG_DOMAIN_GPU;
    use super::*;
    use alloc::{vec, vec::Vec};

    const MHZ: u64 = 1_000_000;

    /// A client that has asked for the state of the GPU's power domain and
    /// was told "off": the only one that may send the strap.
    fn client_that_saw_the_gpu_off(mut sim: Sim) -> super::super::bpmp::Client<Sim> {
        sim.gpu_power = 0;
        let mut c = client(sim);
        assert_eq!(
            c.request_for_gpu(Request::PowerState(PG_DOMAIN_GPU)),
            Ok([0, 0])
        );
        c
    }

    fn bytes(change: Change) -> (u32, Vec<u8>) {
        let (number, words, length) = change.encode();
        let all: Vec<u8> = words[..length]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        (number, all)
    }

    /// Byte layouts written out by hand from the interface description, one
    /// for each row of `sources.md`.
    #[test]
    fn changes_have_the_documented_layout() {
        // Message 68: command 1, id 3, value 0xC. Twelve bytes.
        assert_eq!(
            bytes(Change::TwoUnits),
            (68, vec![1, 0, 0, 0, 3, 0, 0, 0, 0xC, 0, 0, 0])
        );
        // Message 83: command 2, client, two bandwidths of 0, the floor, its
        // unit. 2,133,000 = 0x00208C08. Client 2 is the CPU's cluster 0.
        let floor = |figure: [u8; 4]| {
            [
                &[2, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..],
                &figure[..],
                &[1, 0, 0, 0][..],
            ]
            .concat()
        };
        assert_eq!(
            bytes(Change::HoldMemory),
            (83, floor([0x08, 0x8C, 0x20, 0x00]))
        );
        assert_eq!(bytes(Change::ReleaseMemory), (83, floor([0; 4])));
        // Message 22, command 2, clock 41. 612,000,000 = 0x247A6100.
        let gpc = Change::Gpc {
            hz: 612 * MHZ,
            units: 2,
        };
        assert_eq!(
            bytes(gpc),
            (
                22,
                vec![41, 0, 0, 2, 0, 0, 0, 0, 0x00, 0x61, 0x7A, 0x24, 0, 0, 0, 0]
            )
        );
    }

    #[test]
    fn the_same_words_arrive() {
        let mut c = client_that_saw_the_gpu_off(Sim::new());
        for change in [
            Change::TwoUnits,
            Change::HoldMemory,
            Change::ReleaseMemory,
            Change::Gpc {
                hz: 408 * MHZ,
                units: 2,
            },
        ] {
            let (number, words, length) = change.encode();
            c.change(change).unwrap();
            let arrived = *c.sim().long_log.last().unwrap();
            assert_eq!(arrived[0], number, "{change:?}");
            // What lies behind them in the page is left from the message
            // before, as with every request of this client.
            assert_eq!(arrived[2..2 + length], words[..length], "{change:?}");
        }
    }

    /// The one floor: what task 8.6 wrote down, and not in kB/s.
    #[test]
    fn the_floor_is_2133_mhz_for_the_cpus_first_cluster() {
        let chosen = Floor {
            client: 2,
            unit: 1,
            figure: 2_133_000,
        };
        assert_eq!(Floor::CHOSEN, Some(chosen));
        assert_eq!(Floor::chosen(), Floor::CHOSEN);
    }

    /// Every pair of rate and units: 306 MHz always, 408 and 612 MHz with two
    /// units, and nothing else. So not 510, 918 or 1173 MHz, and not 408 MHz
    /// with four units, which is the full-performance stage F2.
    #[test]
    fn a_gpc_rate_above_306_mhz_needs_two_units() {
        let mut listed = Vec::new();
        for mhz in 0..=1300u64 {
            for units in 0..=5 {
                for hz in [mhz * MHZ, mhz * MHZ + 1, mhz << 32] {
                    let change = Change::Gpc { hz, units };
                    assert_eq!(
                        change.is_listed(),
                        gpc_refusal(hz, Some(units)).is_none() && hz != 0 && hz >= 306 * MHZ,
                        "{mhz} {units}"
                    );
                    if change.is_listed() && hz != 306 * MHZ {
                        listed.push((hz / MHZ, units));
                    }
                }
            }
        }
        assert_eq!(listed, [(408, 2), (612, 2)]);
        assert!(gpc_refusal(408 * MHZ, None).is_some());
        assert!(gpc_refusal(408 * MHZ, Some(4)).unwrap().contains("25W"));
        assert!(gpc_refusal(918 * MHZ, Some(2)).unwrap().contains("612"));
        assert!(gpc_refusal(510 * MHZ, Some(2)).unwrap().contains("list"));
    }

    #[test]
    fn the_strap_goes_once_and_only_before_the_gpus_power() {
        // Once.
        let mut c = client_that_saw_the_gpu_off(Sim::new());
        assert!(c.change(Change::TwoUnits).is_ok());
        let sent = c.sim().long_log.len();
        assert_eq!(c.change(Change::TwoUnits), Err(Error::NotPermitted));
        assert_eq!(c.sim().long_log.len(), sent);
        // Not after the GPU's power was asked for, whatever the answer was.
        let mut c = client_that_saw_the_gpu_off(Sim::new());
        c.request_for_gpu(Request::SetPower(PG_DOMAIN_GPU, 1))
            .unwrap();
        let writes = c.sim().writes;
        assert_eq!(c.change(Change::TwoUnits), Err(Error::NotPermitted));
        assert_eq!(c.sim().writes, writes);
        // A refusal is an answer; it is not asked again.
        let mut sim = Sim::new();
        sim.refuse_strap = Some(-13);
        let mut c = client_that_saw_the_gpu_off(sim);
        assert_eq!(c.change(Change::TwoUnits), Err(Error::Refused(-13)));
        assert_eq!(c.change(Change::TwoUnits), Err(Error::NotPermitted));
    }

    /// The owner's yes of 2026-12-31 holds "only before the GPU's power is
    /// on". On the board the power controller has answered "on" for the
    /// GPU's domain at every start (`sources.md`, row "State on").
    #[test]
    fn the_strap_is_not_sent_while_the_gpus_power_reads_on_or_was_not_read() {
        // Not read in this boot: nobody knows.
        let mut c = client(Sim::new());
        assert_eq!(c.change(Change::TwoUnits), Err(Error::NotPermitted));
        assert!(c.sim().long_log.is_empty());
        // Read, and it is on.
        let mut c = client(Sim::new());
        assert_eq!(
            c.request_for_gpu(Request::PowerState(PG_DOMAIN_GPU)),
            Ok([1, 0])
        );
        assert_eq!(c.change(Change::TwoUnits), Err(Error::NotPermitted));
        assert!(c.sim().long_log.is_empty());
        // Read as off, and then read again as on: the last answer counts.
        let mut c = client_that_saw_the_gpu_off(Sim::new());
        c.sim().gpu_power = 1;
        let _ = c.request_for_gpu(Request::PowerState(PG_DOMAIN_GPU));
        assert_eq!(c.change(Change::TwoUnits), Err(Error::NotPermitted));
        assert!(c.sim().long_log.is_empty());
        // Read as off, and then asked again without an answer: the older
        // "off" is not the last word. Also if the question never went out,
        // because the channel had to be reset and was not.
        for broken in [false, true] {
            let mut c = client_that_saw_the_gpu_off(Sim::new());
            c.sim().mood = Mood::Silent;
            if broken {
                // A reply nobody asked for: the channel is not idle.
                c.sim().reply_unasked();
            }
            let answer = c.request_for_gpu(Request::PowerState(PG_DOMAIN_GPU));
            let wanted = if broken {
                Error::ResetTimeout
            } else {
                Error::Timeout
            };
            assert_eq!(answer, Err(wanted));
            c.sim().mood = Mood::Normal;
            assert_eq!(c.change(Change::TwoUnits), Err(Error::NotPermitted));
            assert!(c.sim().long_log.is_empty());
        }
    }

    #[test]
    fn six_hundred_and_twelve_comes_only_after_408_was_given() {
        let gpc = |mhz: u64| Change::Gpc {
            hz: mhz * MHZ,
            units: 2,
        };
        let mut c = client(Sim::new());
        assert_eq!(c.change(gpc(612)), Err(Error::NotPermitted));
        assert!(c.change(gpc(306)).is_ok());
        assert_eq!(c.change(gpc(612)), Err(Error::NotPermitted));
        assert!(c.change(gpc(408)).is_ok());
        assert!(c.change(gpc(612)).is_ok());
        // Back, and it begins anew.
        assert!(c.change(gpc(306)).is_ok());
        assert_eq!(c.change(gpc(612)), Err(Error::NotPermitted));
        assert_eq!(c.sim().long_log.len(), 4);
    }

    /// Whatever else the GPU's own requests may ask: no rate above 306 MHz.
    #[test]
    fn the_older_requests_set_no_rate_above_306_mhz() {
        let mut c = client(Sim::new());
        for clock in [41, 236] {
            for mhz in [307, 408, 510, 612, 918, 1173] {
                for request in [
                    Request::SetClockRate(clock, mhz * MHZ),
                    Request::RoundClockRate(clock, mhz * MHZ),
                ] {
                    assert!(!request.is_permitted(), "{request:?}");
                    assert_eq!(c.request_for_gpu(request), Err(Error::NotPermitted));
                }
            }
            assert!(Request::SetClockRate(clock, 306 * MHZ).is_permitted());
        }
        assert_eq!(c.sim().writes, 0);
    }

    const LIMITS: CpuLimits = CpuLimits {
        reference_hz: 38_400_000,
        post_divider: 1,
        input_divider: 3,
        highest: 155,
        lowest: 9,
    };

    #[test]
    fn the_cpu_gets_one_number_and_the_one_before_back() {
        let plan = CpuPlan::new(&LIMITS, 75).unwrap();
        assert_eq!((plan.before(), plan.number()), (75, 111));
        assert_eq!((plan.value_raised(), plan.value_before()), (111, 75));
        // More than a number in the register: it could not be put back.
        assert!(CpuPlan::new(&LIMITS, 75 | 1 << 9).is_err());
        assert!(CpuPlan::new(&LIMITS, 75 | 1 << 31).is_err());
        // A number before that the firmware would not take back.
        assert!(CpuPlan::new(&LIMITS, 8).is_err());
        assert!(CpuPlan::new(&LIMITS, 156).is_err());
        // The target outside the limits.
        let low = CpuLimits {
            highest: 105,
            ..LIMITS
        };
        assert!(CpuPlan::new(&low, 75).is_err());
        // Off Linux's steps: with the lowest at 10 the steps are 10, 16, ...
        // and 111 is not among them.
        let off = CpuLimits {
            lowest: 10,
            ..LIMITS
        };
        assert!(CpuPlan::new(&off, 75).is_err());
        // A reference with which no number gives 1420.8 MHz exactly.
        let odd = CpuLimits {
            reference_hz: 38_000_000,
            ..LIMITS
        };
        assert!(CpuPlan::new(&odd, 75).is_err());
    }

    #[test]
    fn the_targets_are_those_of_the_stage_file() {
        use super::super::stage;
        assert_eq!(GPC_TARGET_MHZ, stage::TARGET_GPC_MHZ);
        assert_eq!(MEMORY_TARGET_KHZ, stage::TARGET_MEMORY_MHZ * 1000);
        assert_eq!(CPU_TARGET_KHZ, stage::TARGET_CPU_KHZ);
    }
}
