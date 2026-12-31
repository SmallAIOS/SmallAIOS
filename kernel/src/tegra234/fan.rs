// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Starting the Orin's fan, without touching hardware directly.
//!
//! The fan hangs on PWM controller 3. Reading or writing that controller
//! while its clock is off may hang the chip, so the order below matters:
//! clock first, proof that it runs, and only then the register.

use super::bpmp::{Channel, Client, Error, Request};
use super::{CLK_PWM3, CLK_PWM3_HZ, RESET_PWM3};

/// The fan's PWM frequency. 25 kHz is above hearing and is what fans with a
/// PWM input are specified for.
const PWM_HZ: u64 = 25_000;
/// The controller divides one period into this many steps.
const STEPS: u64 = 256;

/// Full speed, as a duty for [`control`].
pub const FULL: u32 = 256;

/// Divider for the control register, from the clock rate the BPMP reports.
/// `None` if that rate cannot give between 20 and 30 kHz, or cannot be true.
pub const fn divider(clock_hz: u64) -> Option<u32> {
    // PWM3's fastest parent clock on this chip runs at 408 MHz.
    if clock_hz > 408_000_000 {
        return None;
    }
    let ideal = STEPS * PWM_HZ;
    let by = (clock_hz + ideal / 2) / ideal;
    if by == 0 {
        return None;
    }
    let actual = clock_hz / (STEPS * by);
    if actual < 20_000 || actual > 30_000 {
        return None;
    }
    Some(by as u32 - 1)
}

/// Value for the control register: enable in bit 31, duty in 256ths from bit
/// 16 (256 = always on), divider in bits 12:0. From the Linux v6.12
/// driver `pwm-tegra.c`.
pub const fn control(duty: u32, divider: u32) -> u32 {
    let duty = if duty > FULL { FULL } else { duty };
    1 << 31 | duty << 16 | divider & 0x1FFF
}

/// The fan controller's one register.
pub trait Pwm {
    fn read(&mut self) -> u32;
    fn write(&mut self, value: u32);
}

/// Why the fan is not known to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {
    /// What was asked, and how it failed. The register was not touched.
    Bpmp(&'static str, Error),
    /// The clock runs at a rate that makes no sense. Register not touched.
    Rate(u64),
    /// The register read back this value.
    ReadBack(u32),
}

/// A running fan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started {
    pub clock_hz: u64,
    pub divider: u32,
}

/// Turn the fan on at full speed.
pub fn start<C: Channel>(bpmp: &mut Client<C>, pwm: &mut impl Pwm) -> Result<Started, StartError> {
    let failed = |what| move |e| StartError::Bpmp(what, e);
    bpmp.ping(0x5A11_A105).map_err(failed("ping"))?;
    bpmp.request(Request::ClockEnable(CLK_PWM3))
        .map_err(failed("clock on"))?;
    bpmp.request(Request::ResetModule(RESET_PWM3))
        .map_err(failed("reset"))?;
    // The BPMP may refuse to set a rate that is already right. What counts
    // is the rate it reports next.
    match bpmp.request(Request::SetClockRate(CLK_PWM3, CLK_PWM3_HZ)) {
        Ok(_) | Err(Error::Refused(_)) => {}
        Err(e) => return Err(StartError::Bpmp("set clock rate", e)),
    }
    let clock_hz = bpmp
        .clock_rate(CLK_PWM3)
        .map_err(failed("read clock rate"))?;
    let divider = divider(clock_hz).ok_or(StartError::Rate(clock_hz))?;

    let wanted = control(FULL, divider);
    pwm.write(wanted);
    let actual = pwm.read();
    if actual != wanted {
        return Err(StartError::ReadBack(actual));
    }
    Ok(Started { clock_hz, divider })
}

#[cfg(test)]
mod tests {
    use super::super::bpmp::tests::{client, Mood, Sim};
    use super::*;

    #[test]
    fn divider_gives_25_khz_or_nothing() {
        assert_eq!(divider(19_200_000), Some(2)); // 25.0 kHz
        assert_eq!(divider(408_000_000), Some(63)); // 24.9 kHz
        assert_eq!(divider(6_400_000), Some(0));
        assert_eq!(divider(0), None);
        assert_eq!(divider(32_768), None);
        assert_eq!(divider(408_000_001), None);
        assert_eq!(divider(u64::MAX), None);
        for clock in (0..=408_000_000).step_by(100_003) {
            if let Some(d) = divider(clock) {
                let hz = clock / 256 / (d as u64 + 1);
                assert!((20_000..=30_000).contains(&hz) && d < 0x2000);
            } else {
                // Below this, whole dividers leave gaps.
                assert!(clock < 16_000_000, "{clock}");
            }
        }
    }

    #[test]
    fn control_register() {
        assert_eq!(control(FULL, 2), 0x8100_0002);
        assert_eq!(control(128, 0), 0x8080_0000); // what UEFI leaves
        assert_eq!(control(0, 2), 0x8000_0002);
        assert_eq!(control(u32::MAX, u32::MAX), 0x8100_1FFF);
    }

    #[derive(Default)]
    struct FakePwm {
        value: u32,
        accesses: u32,
        stuck: bool,
    }

    impl Pwm for FakePwm {
        fn read(&mut self) -> u32 {
            self.accesses += 1;
            self.value
        }
        fn write(&mut self, value: u32) {
            self.accesses += 1;
            if !self.stuck {
                self.value = value;
            }
        }
    }

    #[test]
    fn starts_at_full_speed_in_the_right_order() {
        let (mut bpmp, mut pwm) = (client(Sim::new()), FakePwm::default());
        let started = start(&mut bpmp, &mut pwm).unwrap();
        assert_eq!((started.clock_hz, started.divider), (19_200_000, 2));
        assert_eq!(pwm.value, 0x8100_0002);
        let asked: alloc::vec::Vec<_> = bpmp.sim().log.iter().map(|m| (m[0], m[2] >> 24)).collect();
        assert_eq!(asked, [(0, 0x5A), (22, 7), (20, 0), (22, 2), (22, 1)]);
    }

    #[test]
    fn the_register_is_left_alone_unless_the_clock_runs() {
        for mood in [
            Mood::Silent,
            Mood::ResetsOnly,
            Mood::Refuses(-22),
            Mood::MiscountsReplies,
        ] {
            let mut sim = Sim::new();
            sim.mood = mood;
            let mut pwm = FakePwm::default();
            assert!(matches!(
                start(&mut client(sim), &mut pwm),
                Err(StartError::Bpmp(..))
            ));
            assert_eq!(pwm.accesses, 0, "{mood:?}");
        }
        for rate in [0, 1, 2_000_000_000] {
            let mut sim = Sim::new();
            sim.rate = rate;
            let mut pwm = FakePwm::default();
            assert_eq!(
                start(&mut client(sim), &mut pwm),
                Err(StartError::Rate(rate))
            );
            assert_eq!(pwm.accesses, 0);
        }
    }

    #[test]
    fn a_register_that_does_not_read_back_is_a_failure() {
        let mut pwm = FakePwm {
            stuck: true,
            ..Default::default()
        };
        assert_eq!(
            start(&mut client(Sim::new()), &mut pwm),
            Err(StartError::ReadBack(0))
        );
    }
}
