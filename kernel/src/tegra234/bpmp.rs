// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Client for the Tegra234's power controller (BPMP), which owns the clocks
//! and the temperature sensors.
//!
//! Two pages of memory are shared with it: we send in one and receive in
//! the other. This client uses channel 0, which holds one message each way.
//! A doorbell tells the BPMP that something changed.
//!
//! Rules, from OpenSpec `orin-thermal-fan-v1`:
//! - Every call ends within the time limit given to [`Client::new`],
//!   channel reset included.
//! - The channel is reset before the first request and after every failure
//!   that leaves it unclear what the BPMP will still send. Replies carry no
//!   request number, so a late one could pass for the next answer.
//! - A reset first withdraws our own last message. Otherwise the BPMP could
//!   still take it afterwards, and answer it. `formal/tla/BpmpChannel.tla`
//!   checks both rules, and that leaving either out goes wrong.
//! - Only the requests in [`Request`] exist, and only for the IDs
//!   [`Request::is_permitted`] lists.
//! - Never call it from an interrupt handler.
//!
//! The registers sit behind [`Channel`], so all of this is tested on a PC.
//! The protocol is written from its public description: message layouts from
//! the Linux v6.12 header `bpmp-abi.h`, the reset sequence from the comments
//! in Linux's `ivc.c` and from NVIDIA's BSD-licensed `BpmpIpc.c`.

#[cfg(feature = "orin-gpu")]
use super::gpu;
#[cfg(feature = "orin-pcie")]
use super::pcie;
use super::{
    clk_command, ping_reply, CLK_ENABLE, CLK_GET_RATE, CLK_PWM3, CLK_PWM3_HZ, CLK_SET_RATE,
    CLK_TACH0, CLK_TACH0_HZ, MRQ_CLK, MRQ_PING, MRQ_RESET, MRQ_THERMAL, RESET_MODULE, RESET_PWM3,
    RESET_TACH0, THERMAL_GET_TEMP, ZONE_TJ_MAX,
};
#[cfg(feature = "orin-rates")]
use super::{raise, rates};
#[cfg(any(feature = "orin-gpu", feature = "orin-pcie"))]
use super::{CLK_IS_ENABLED, MRQ_PG, PG_GET_STATE};

/// Offsets in channel 0, the same in both pages. Each page's owner writes
/// the first two and the message; the other side writes the read count.
pub const WRITE_COUNT: usize = 0x00;
pub const STATE: usize = 0x04;
pub const READ_COUNT: usize = 0x40;
/// A message: number (or, in a reply, the error), flags, then the data.
pub const MESSAGE: usize = 0x80;
const FLAGS: usize = MESSAGE + 4;
const DATA: usize = MESSAGE + 8;

/// Values of [`STATE`].
pub const ESTABLISHED: u32 = 0;
pub const SYNC: u32 = 1;
pub const ACK: u32 = 2;

/// Flag: send a reply.
const FLAG_REPLY: u32 = 1;

/// Which shared page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Send,
    Receive,
}

/// What the client needs from the hardware.
pub trait Channel {
    fn read(&mut self, page: Page, offset: usize) -> u32;
    fn write(&mut self, page: Page, offset: usize, value: u32);
    /// Order everything before against everything after.
    fn barrier(&mut self);
    /// Ring the BPMP's doorbell.
    fn ring(&mut self);
    /// A counter that always runs, interrupts or not.
    fn now(&mut self) -> u64;
}

/// Everything this kernel can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Answered with twice the challenge.
    Ping(u32),
    ClockEnable(u32),
    ClockRate(u32),
    SetClockRate(u32, u64),
    /// Put a hardware block into reset and take it out again.
    ResetModule(u32),
    /// Temperature of a zone in thousandths of a degree Celsius.
    Temperature(u32),
    /// Bring a power domain into a state.
    #[cfg(feature = "orin-gpu")]
    SetPower(u32, u32),
    /// The state a power domain was last brought into. Not proof of power.
    #[cfg(any(feature = "orin-gpu", feature = "orin-pcie"))]
    PowerState(u32),
    /// The rate a clock would get if asked for this one. Changes nothing.
    #[cfg(feature = "orin-gpu")]
    RoundClockRate(u32, u64),
    /// Whether this kernel or UEFI before it has a clock switched on. Not
    /// proof that it runs.
    #[cfg(any(feature = "orin-gpu", feature = "orin-pcie"))]
    ClockIsEnabled(u32),
    /// A question of the reading stage (OpenSpec `orin-llm-speed-v1`, T0).
    /// None of them changes anything.
    #[cfg(feature = "orin-rates")]
    Read(rates::Read),
}

impl Request {
    /// Whether this kernel may send it. A clock or reset number that is not
    /// ours could stop something the board depends on.
    pub const fn is_permitted(&self) -> bool {
        #[cfg(feature = "orin-gpu")]
        if self.is_for_gpu() {
            return true;
        }
        #[cfg(feature = "orin-rates")]
        if self.is_for_power_sensor() {
            return true;
        }
        #[cfg(feature = "orin-pcie")]
        if self.is_for_pcie() {
            return true;
        }
        match *self {
            Self::Ping(_) => true,
            Self::ClockEnable(clock) | Self::ClockRate(clock) => {
                matches!(clock, CLK_PWM3 | CLK_TACH0)
            }
            Self::SetClockRate(clock, rate) => {
                matches!(
                    (clock, rate),
                    (CLK_PWM3, CLK_PWM3_HZ) | (CLK_TACH0, CLK_TACH0_HZ)
                )
            }
            Self::ResetModule(reset) => matches!(reset, RESET_PWM3 | RESET_TACH0),
            Self::Temperature(zone) => zone == ZONE_TJ_MAX,
            #[cfg(any(feature = "orin-gpu", feature = "orin-pcie"))]
            _ => false,
        }
    }

    /// Whether this is one of the two questions about the PCIe port that the
    /// network chip is on. Both only ask; no change of that port exists.
    #[cfg(feature = "orin-pcie")]
    pub const fn is_for_pcie(&self) -> bool {
        match *self {
            Self::PowerState(domain) => domain == pcie::PG_DOMAIN_PORT,
            Self::ClockIsEnabled(clock) => clock == pcie::CLK_PORT,
            _ => false,
        }
    }

    /// Whether this is a question of the reading stage, or one of the two
    /// requests that the power sensor's bus needs: its controller's clock on,
    /// and that controller reset as Linux resets it. Neither sets a rate.
    #[cfg(feature = "orin-rates")]
    pub const fn is_for_power_sensor(&self) -> bool {
        match *self {
            Self::Read(read) => read.is_listed(),
            Self::ClockEnable(clock) => clock == rates::CLK_I2C2,
            Self::ResetModule(reset) => reset == rates::RESET_I2C2,
            _ => false,
        }
    }

    /// Whether this is one of the GPU's permitted requests. Its power and its
    /// clocks can be switched on, never off, and its reset is not among them.
    #[cfg(feature = "orin-gpu")]
    pub const fn is_for_gpu(&self) -> bool {
        match *self {
            Self::SetPower(domain, state) => {
                domain == gpu::PG_DOMAIN_GPU && state == gpu::PG_STATE_ON
            }
            Self::PowerState(domain) => domain == gpu::PG_DOMAIN_GPU,
            Self::ClockEnable(clock) => gpu::may_enable(clock),
            Self::ClockRate(clock) | Self::ClockIsEnabled(clock) => gpu::may_look_at(clock),
            Self::RoundClockRate(clock, rate) | Self::SetClockRate(clock, rate) => {
                gpu::may_set(clock, rate)
            }
            Self::Ping(_) | Self::ResetModule(_) | Self::Temperature(_) => false,
            #[cfg(feature = "orin-rates")]
            Self::Read(_) => false,
        }
    }

    /// Message number, data words, and how many of them count.
    pub(super) const fn encode(&self) -> (u32, [u32; 4], usize) {
        match *self {
            Self::Ping(challenge) => (MRQ_PING, [challenge, 0, 0, 0], 1),
            Self::ClockEnable(clock) => (MRQ_CLK, [clk_command(CLK_ENABLE, clock), 0, 0, 0], 1),
            Self::ClockRate(clock) => (MRQ_CLK, [clk_command(CLK_GET_RATE, clock), 0, 0, 0], 1),
            // The second word is unused.
            Self::SetClockRate(clock, rate) => (
                MRQ_CLK,
                [
                    clk_command(CLK_SET_RATE, clock),
                    0,
                    rate as u32,
                    (rate >> 32) as u32,
                ],
                4,
            ),
            Self::ResetModule(reset) => (MRQ_RESET, [RESET_MODULE, reset, 0, 0], 2),
            Self::Temperature(zone) => (MRQ_THERMAL, [THERMAL_GET_TEMP, zone, 0, 0], 2),
            #[cfg(feature = "orin-gpu")]
            Self::SetPower(domain, state) => (MRQ_PG, [gpu::PG_SET_STATE, domain, state, 0], 3),
            // The third word is unused.
            #[cfg(any(feature = "orin-gpu", feature = "orin-pcie"))]
            Self::PowerState(domain) => (MRQ_PG, [PG_GET_STATE, domain, 0, 0], 3),
            #[cfg(feature = "orin-gpu")]
            Self::RoundClockRate(clock, rate) => (
                MRQ_CLK,
                [
                    clk_command(gpu::CLK_ROUND_RATE, clock),
                    0,
                    rate as u32,
                    (rate >> 32) as u32,
                ],
                4,
            ),
            #[cfg(any(feature = "orin-gpu", feature = "orin-pcie"))]
            Self::ClockIsEnabled(clock) => {
                (MRQ_CLK, [clk_command(CLK_IS_ENABLED, clock), 0, 0, 0], 1)
            }
            #[cfg(feature = "orin-rates")]
            Self::Read(read) => read.encode(),
        }
    }
}

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Not on the list of permitted requests. Nothing was sent.
    NotPermitted,
    /// The BPMP did not complete the channel reset. Nothing was sent.
    ResetTimeout,
    /// No reply in time.
    Timeout,
    /// The channel's counters or state changed in a way they never should.
    ChannelBroken,
    /// The BPMP refused, with this error number.
    Refused(i32),
    /// The reply makes no sense.
    BadReply,
}

impl Error {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::NotPermitted => "not-permitted",
            Self::ResetTimeout => "reset-timeout",
            Self::Timeout => "timeout",
            Self::ChannelBroken => "channel-broken",
            Self::Refused(_) => "refused",
            Self::BadReply => "bad-reply",
        }
    }
}

/// The only user of the channel.
pub struct Client<C> {
    channel: C,
    /// Longest time for one call, in counts of [`Channel::now`].
    limit: u64,
    /// Whether the channel has been reset and has behaved since.
    established: bool,
    /// Messages sent and replies taken since the last reset. Kept here and
    /// not read back, because the BPMP can write to the shared pages.
    sent: u32,
    received: u32,
    /// What the boot has done so far, for the requests of [`raise::Change`].
    #[cfg(feature = "orin-rates")]
    changes: Changes,
}

/// What a boot remembers for [`Client::change`].
#[cfg(feature = "orin-rates")]
#[derive(Debug, Clone, Copy)]
struct Changes {
    /// Whether this kernel has asked for the GPU's power.
    gpu_power_asked: bool,
    /// Whether the last answer about the state of the GPU's power domain in
    /// this boot was "off". False while nobody has asked.
    gpu_power_seen_off: bool,
    /// Whether the strap was sent, whatever the answer was.
    strap_sent: bool,
    /// The last rate that the power controller gave the GPU's core clock on
    /// a request of a stage, or 0.
    gpc_given: u64,
}

/// Wait for the answer to the request just sent, and take it. `$data` reads
/// the data words that the caller wants, between the two barriers. A macro,
/// so that the one for two words stays, instruction for instruction, what it
/// was before the reading stage came.
macro_rules! receive {
    ($self:ident, $started:ident, $data:expr) => {{
        let expected = $self.received.wrapping_add(1);
        loop {
            // Look at the clock first: a reply that is there counts, even
            // if something held this loop up.
            let expired = $self.expired($started);
            if $self.channel.read(Page::Receive, STATE) != ESTABLISHED {
                return Err(Error::ChannelBroken);
            }
            let count = $self.channel.read(Page::Receive, WRITE_COUNT);
            if count == expected {
                break;
            }
            if count != $self.received {
                return Err(Error::ChannelBroken);
            }
            if expired {
                return Err(Error::Timeout);
            }
        }
        // The count must be read before the message it announces.
        $self.channel.barrier();
        let error = $self.channel.read(Page::Receive, MESSAGE) as i32;
        let data = $data;
        // And the message before the count that gives it back.
        $self.channel.barrier();
        $self.received = expected;
        $self.channel.write(Page::Receive, READ_COUNT, expected);
        $self.channel.barrier();
        if error != 0 {
            return Err(Error::Refused(error));
        }
        Ok(data)
    }};
}

impl<C: Channel> Client<C> {
    pub const fn new(channel: C, limit: u64) -> Self {
        Self {
            channel,
            limit,
            established: false,
            sent: 0,
            received: 0,
            #[cfg(feature = "orin-rates")]
            changes: Changes {
                gpu_power_asked: false,
                gpu_power_seen_off: false,
                strap_sent: false,
                gpc_given: 0,
            },
        }
    }

    /// Check that the BPMP answers.
    pub fn ping(&mut self, challenge: u32) -> Result<(), Error> {
        let [reply, _] = self.request(Request::Ping(challenge))?;
        if reply != ping_reply(challenge) {
            // Somebody else's answer: nothing on the channel can be trusted.
            self.established = false;
            return Err(Error::BadReply);
        }
        Ok(())
    }

    /// A clock's rate in Hz.
    pub fn clock_rate(&mut self, clock: u32) -> Result<u64, Error> {
        let [low, high] = self.request(Request::ClockRate(clock))?;
        // The rate is signed; no clock runs backwards.
        if high >> 31 != 0 {
            return Err(Error::BadReply);
        }
        Ok((high as u64) << 32 | low as u64)
    }

    /// Pass on a request for the GPU, and nothing else. For the owner of the
    /// client to lend it out, one request at a time.
    #[cfg(feature = "orin-gpu")]
    pub fn request_for_gpu(&mut self, request: Request) -> Result<[u32; 2], Error> {
        if !request.is_for_gpu() {
            return Err(Error::NotPermitted);
        }
        self.request(request)
    }

    /// Pass on one of the two requests for the power sensor's bus, and nothing
    /// else.
    #[cfg(feature = "orin-rates")]
    pub fn request_for_power_sensor(&mut self, request: Request) -> Result<[u32; 2], Error> {
        if !request.is_for_power_sensor() || matches!(request, Request::Read(_)) {
            return Err(Error::NotPermitted);
        }
        self.request(request)
    }

    /// Pass on a question about the network chip's PCIe port, and nothing
    /// else. For the owner of the client to lend it out.
    #[cfg(feature = "orin-pcie")]
    pub fn request_for_pcie(&mut self, request: Request) -> Result<[u32; 2], Error> {
        if !request.is_for_pcie() {
            return Err(Error::NotPermitted);
        }
        self.request(request)
    }

    /// Temperature of a zone in thousandths of a degree Celsius.
    pub fn temperature(&mut self, zone: u32) -> Result<i32, Error> {
        let [value, _] = self.request(Request::Temperature(zone))?;
        let value = value as i32;
        if !crate::thermal::PLAUSIBLE.contains(&value) {
            return Err(Error::BadReply);
        }
        Ok(value)
    }

    /// Send one request and wait for its answer: the first two data words.
    pub fn request(&mut self, request: Request) -> Result<[u32; 2], Error> {
        if !request.is_permitted() {
            return Err(Error::NotPermitted);
        }
        // From here on the strap of the GPU's units is no longer sent: a
        // strap counts when a unit starts.
        #[cfg(feature = "orin-rates")]
        if matches!(request, Request::SetPower(..)) {
            self.changes.gpu_power_asked = true;
        }
        // The strap goes only while the power controller says that the GPU's
        // power is off: an answer of "on", or none, is not that. So what an
        // earlier answer said ends here, before anything can fail.
        #[cfg(feature = "orin-rates")]
        let asks_gpu_power = matches!(request, Request::PowerState(gpu::PG_DOMAIN_GPU));
        #[cfg(feature = "orin-rates")]
        if asks_gpu_power {
            self.changes.gpu_power_seen_off = false;
        }
        let started = self.channel.now();
        if !self.is_idle() {
            self.established = false;
            self.reset(started)?;
        }
        self.send(&request);
        let result = self.receive(started);
        if matches!(result, Err(Error::Timeout | Error::ChannelBroken)) {
            self.established = false;
        }
        #[cfg(feature = "orin-rates")]
        if asks_gpu_power {
            self.changes.gpu_power_seen_off = matches!(result, Ok([0, _]));
        }
        result
    }

    /// A question of the reading stage, with its whole answer. As
    /// [`Client::request`], which stays as it was for every other request.
    #[cfg(feature = "orin-rates")]
    pub fn read(&mut self, read: rates::Read) -> Result<rates::Reply, Error> {
        let request = Request::Read(read);
        if !request.is_permitted() {
            return Err(Error::NotPermitted);
        }
        let started = self.channel.now();
        if !self.is_idle() {
            self.established = false;
            self.reset(started)?;
        }
        self.send(&request);
        let result = self.receive_all(started);
        if matches!(result, Err(Error::Timeout | Error::ChannelBroken)) {
            self.established = false;
        }
        result
    }

    /// One of the few requests that change something for a stage (OpenSpec
    /// `orin-llm-speed-v1`, T2 to T5), with its whole answer. Beyond what
    /// [`raise::Change::is_listed`] says:
    ///
    /// - the strap is sent once in a boot, not after this kernel has asked
    ///   for the GPU's power, and only if the power controller's last answer
    ///   about that power domain in this boot was "off";
    /// - 612 MHz is asked for only when the request before it for the GPU's
    ///   core clock was given 408 MHz.
    #[cfg(feature = "orin-rates")]
    pub fn change(&mut self, change: raise::Change) -> Result<rates::Reply, Error> {
        if !change.is_listed() {
            return Err(Error::NotPermitted);
        }
        match change {
            raise::Change::TwoUnits => {
                if self.changes.gpu_power_asked
                    || self.changes.strap_sent
                    || !self.changes.gpu_power_seen_off
                {
                    return Err(Error::NotPermitted);
                }
                self.changes.strap_sent = true;
            }
            raise::Change::Gpc { hz, .. } => {
                if hz == raise::GPC_TARGET_HZ && self.changes.gpc_given != raise::GPC_STEP_HZ {
                    return Err(Error::NotPermitted);
                }
                // Not known again until the answer is here.
                self.changes.gpc_given = 0;
            }
            raise::Change::HoldMemory | raise::Change::ReleaseMemory => {}
        }
        let started = self.channel.now();
        if !self.is_idle() {
            self.established = false;
            self.reset(started)?;
        }
        let (number, data, words) = change.encode();
        self.channel.write(Page::Send, MESSAGE, number);
        self.channel.write(Page::Send, FLAGS, FLAG_REPLY);
        for (i, word) in data.iter().take(words).enumerate() {
            self.channel.write(Page::Send, DATA + 4 * i, *word);
        }
        // The message must be complete before the count says it is there.
        self.channel.barrier();
        self.sent = self.sent.wrapping_add(1);
        self.channel.write(Page::Send, WRITE_COUNT, self.sent);
        self.channel.barrier();
        self.channel.ring();
        let result = self.receive_all(started);
        if matches!(result, Err(Error::Timeout | Error::ChannelBroken)) {
            self.established = false;
        }
        if let (raise::Change::Gpc { .. }, Ok(reply)) = (change, &result) {
            self.changes.gpc_given = rates::rate(reply).unwrap_or(0);
        }
        result
    }

    fn expired(&mut self, started: u64) -> bool {
        self.channel.now().wrapping_sub(started) >= self.limit
    }

    /// Whether the channel is up, our last message was taken, and no reply
    /// waits that nobody asked for.
    fn is_idle(&mut self) -> bool {
        self.established
            && self.channel.read(Page::Receive, STATE) == ESTABLISHED
            && self.channel.read(Page::Send, READ_COUNT) == self.sent
            && self.channel.read(Page::Receive, WRITE_COUNT) == self.received
    }

    /// Agree with the BPMP that both sides start from zero.
    ///
    /// Each side asks with SYNC. A side that sees SYNC clears its own two
    /// counters and answers ACK. A side that sees the answer clears its
    /// counters, if it has not yet, and says ESTABLISHED.
    ///
    /// The ACK we see first may be an old one, given to an earlier SYNC. The
    /// BPMP then goes straight on to look for a message. So ours is taken
    /// back before we look: with both counts at zero there is none.
    fn reset(&mut self, started: u64) -> Result<(), Error> {
        let mut state = SYNC;
        self.set_state(state);
        self.channel.write(Page::Send, WRITE_COUNT, 0);
        self.channel.barrier();
        loop {
            let remote = self.channel.read(Page::Receive, STATE);
            self.channel.barrier();
            let next = match (state, remote) {
                (_, SYNC) => ACK,
                (SYNC, ACK) | (ACK, ACK | ESTABLISHED) => ESTABLISHED,
                (ESTABLISHED, ESTABLISHED)
                    if self.channel.read(Page::Receive, WRITE_COUNT) == 0
                        && self.channel.read(Page::Send, READ_COUNT) == 0 =>
                {
                    self.established = true;
                    return Ok(());
                }
                _ => state,
            };
            if next != state {
                if state != ACK || next == ACK {
                    self.channel.write(Page::Send, WRITE_COUNT, 0);
                    self.channel.write(Page::Receive, READ_COUNT, 0);
                    self.sent = 0;
                    self.received = 0;
                }
                state = next;
                self.set_state(state);
            }
            if self.expired(started) {
                return Err(Error::ResetTimeout);
            }
        }
    }

    fn set_state(&mut self, state: u32) {
        // The counters must be clear before the BPMP sees the new state.
        self.channel.barrier();
        self.channel.write(Page::Send, STATE, state);
        self.channel.barrier();
        self.channel.ring();
    }

    fn send(&mut self, request: &Request) {
        let (number, data, words) = request.encode();
        self.channel.write(Page::Send, MESSAGE, number);
        self.channel.write(Page::Send, FLAGS, FLAG_REPLY);
        for (i, word) in data.iter().take(words).enumerate() {
            self.channel.write(Page::Send, DATA + 4 * i, *word);
        }
        // The message must be complete before the count says it is there.
        self.channel.barrier();
        self.sent = self.sent.wrapping_add(1);
        self.channel.write(Page::Send, WRITE_COUNT, self.sent);
        self.channel.barrier();
        self.channel.ring();
    }

    fn receive(&mut self, started: u64) -> Result<[u32; 2], Error> {
        receive!(
            self,
            started,
            [
                self.channel.read(Page::Receive, DATA),
                self.channel.read(Page::Receive, DATA + 4),
            ]
        )
    }

    /// As [`Client::receive`], with every data word of the answer.
    #[cfg(feature = "orin-rates")]
    fn receive_all(&mut self, started: u64) -> Result<rates::Reply, Error> {
        receive!(self, started, {
            let mut data = [0; rates::REPLY_WORDS];
            for (i, word) in data.iter_mut().enumerate() {
                *word = self.channel.read(Page::Receive, DATA + 4 * i);
            }
            data
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};

    const LIMIT: u64 = 1000;

    /// How the simulated BPMP behaves.
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum Mood {
        Normal,
        Silent,
        /// Answers every request with this error.
        Refuses(i32),
        /// Resets the channel but never answers a request.
        ResetsOnly,
        /// Raises its count by two.
        MiscountsReplies,
    }

    /// A BPMP that takes one step whenever `latency` time units have gone by.
    pub struct Sim {
        send: [u32; 64],
        receive: [u32; 64],
        pub mood: Mood,
        pub latency: u64,
        /// Time between taking a request and answering it.
        pub think: u64,
        pub rate: u64,
        pub tach_rate: u64,
        pub temperature: i32,
        /// Power domain 13 and clock 172.
        pub port_power: u32,
        pub port_clock: u32,
        time: u64,
        next_step: u64,
        taken: Option<(u64, [u32; 6])>,
        pub writes: usize,
        /// Messages the BPMP took, as raw words.
        pub log: Vec<[u32; 6]>,
        /// The requests of the stages that change something, with all six
        /// data words.
        #[cfg(feature = "orin-rates")]
        pub long_log: Vec<[u32; 8]>,
        /// The error with which the strap is answered.
        #[cfg(feature = "orin-rates")]
        pub refuse_strap: Option<i32>,
        /// What "state of the GPU's power domain" answers: 1 is on, as on the
        /// board at every start.
        pub gpu_power: u32,
        #[cfg(feature = "orin-rates")]
        last_long: [u32; 8],
    }

    impl Sim {
        /// A reply that nobody asked for: the channel is no longer idle.
        #[cfg(feature = "orin-rates")]
        pub fn reply_unasked(&mut self) {
            self.receive[WRITE_COUNT / 4] += 1;
        }

        pub fn new() -> Self {
            Self {
                send: [0; 64],
                receive: [0; 64],
                mood: Mood::Normal,
                latency: 3,
                think: 5,
                rate: CLK_PWM3_HZ,
                tach_rate: CLK_TACH0_HZ,
                temperature: 40_250,
                port_power: 1,
                port_clock: 1,
                time: u64::MAX - 100, // wraps during the first tests
                next_step: 0,
                taken: None,
                writes: 0,
                log: Vec::new(),
                #[cfg(feature = "orin-rates")]
                long_log: Vec::new(),
                #[cfg(feature = "orin-rates")]
                refuse_strap: None,
                gpu_power: 1,
                #[cfg(feature = "orin-rates")]
                last_long: [0; 8],
            }
        }

        fn step(&mut self) {
            let word = |o: usize| o / 4;
            if let Some((due, request)) = self.taken {
                if self.time.wrapping_sub(due) as i64 >= 0 {
                    self.taken = None;
                    self.answer(request);
                }
                return; // One thing at a time: a reset waits for this.
            }
            if self.mood == Mood::Silent {
                return;
            }
            let ours = self.receive[word(STATE)];
            let theirs = self.send[word(STATE)];
            let next = match (ours, theirs) {
                (_, SYNC) if ours != ACK => ACK,
                (SYNC, ACK) | (ACK, ACK | ESTABLISHED) => ESTABLISHED,
                _ => ours,
            };
            if next != ours {
                if ours != ACK {
                    self.receive[word(WRITE_COUNT)] = 0;
                    self.send[word(READ_COUNT)] = 0;
                }
                self.receive[word(STATE)] = next;
                return;
            }
            if ours == ESTABLISHED
                && theirs == ESTABLISHED
                && self.mood != Mood::ResetsOnly
                && self.send[word(WRITE_COUNT)] != self.send[word(READ_COUNT)]
            {
                let mut request = [0; 6];
                request.copy_from_slice(&self.send[word(MESSAGE)..word(MESSAGE) + 6]);
                self.log.push(request);
                #[cfg(feature = "orin-rates")]
                {
                    let mut long = [0; 8];
                    long.copy_from_slice(&self.send[word(MESSAGE)..word(MESSAGE) + 8]);
                    self.last_long = long;
                    let set_gpc = long[0] == 22 && long[2] == 2 << 24 | 41;
                    if long[0] == 68 || (long[0] == 83 && long[2] != 1) || set_gpc {
                        self.long_log.push(long);
                    }
                }
                self.send[word(READ_COUNT)] = self.send[word(READ_COUNT)].wrapping_add(1);
                self.taken = Some((self.time.wrapping_add(self.think), request));
            }
        }

        fn answer(&mut self, [number, flags, a, b, c, d]: [u32; 6]) {
            assert_eq!(flags, 1);
            let (mut error, mut data) = (0, [0u32; 30]);
            match (number, a >> 24, a & 0xFF_FFFF) {
                (0, ..) => data[0] = a << 1,
                #[cfg(feature = "orin-rates")]
                (20, ..) if (a, b) == (3, 29) => {}
                #[cfg(feature = "orin-rates")]
                (22, 1 | 6 | 7, 49) => data[0] = 136_000_000,
                #[cfg(feature = "orin-rates")]
                (22, 14, 41 | 304 | 31) => {
                    // Flags, parent, 16 parents, their number, the name.
                    data[0] = 1 << 30;
                    data[1] = 7;
                    let text = *b"\x02gpc0clk";
                    for (i, letter) in text.iter().enumerate() {
                        data[18 + i / 4] |= u32::from(*letter) << (8 * (i % 4));
                    }
                }
                #[cfg(feature = "orin-rates")]
                (22, 16, 41 | 31) => data[0] = 306_000_000,
                #[cfg(feature = "orin-rates")]
                (22, 3, 41) if c > 408_000_000 => data[0] = c,
                #[cfg(feature = "orin-rates")]
                (23, ..) => data[0] = if a == 68 { -19i32 as u32 } else { 0 },
                #[cfg(feature = "orin-rates")]
                (31, ..) => {
                    data[..7].copy_from_slice(&[
                        3, 204_000, 100_000, 665_600, 90_000, 2_133_000, 80_000,
                    ]);
                }
                #[cfg(feature = "orin-rates")]
                (83, 0, 1) => error = if b == 2 { 0 } else { -19 },
                // The floor: the answer is the memory's rate, which is the
                // floor's while there is one.
                #[cfg(feature = "orin-rates")]
                (83, 0, 2) => {
                    data[0] = if self.last_long[6] == 0 {
                        204_000_000
                    } else {
                        2_133_000_000
                    }
                }
                #[cfg(feature = "orin-rates")]
                (68, ..) => error = self.refuse_strap.unwrap_or(0),
                #[cfg(feature = "orin-rates")]
                (67, ..) => data[..3].copy_from_slice(&[38_400_000, 3 << 16 | 1, 9 << 16 | 155]),
                #[cfg(feature = "orin-rates")]
                (84, ..) => {
                    // Alarm 1 and alarm 23 slow the chip; alarm 1 fired 5 times.
                    data[0] = 1 << 8;
                    data[5] = 1 << 24;
                    data[7] = 5;
                    data[29] = 0x0102_0304;
                }
                #[cfg(feature = "orin-rates")]
                (27, 0, 4) => data[0] = 105_000,
                (20, ..) => assert!(matches!((a, b), (3, 70 | 95))),
                (22, 1, 107) => {
                    data[..2].copy_from_slice(&[self.rate as u32, (self.rate >> 32) as u32])
                }
                (22, 2, 107) => assert_eq!((b, c, d), (0, 19_200_000, 0)),
                (22, 7, 107 | 152) => {}
                (22, 1, 152) => data[..2]
                    .copy_from_slice(&[self.tach_rate as u32, (self.tach_rate >> 32) as u32]),
                (22, 2, 152) => assert_eq!((b, c, d), (0, 1_010_526, 0)),
                (27, 0, 1) => data[0] = self.temperature as u32,
                (66, 0, 1) => assert_eq!((b, c), (35, 1)),
                (66, 0, 2) if b == 35 => {
                    assert_eq!(c, 0);
                    data[0] = self.gpu_power;
                }
                (66, 0, 2) => {
                    assert_eq!((b, c), (13, 0));
                    data[0] = self.port_power;
                }
                (22, 6, 172) => data[0] = self.port_clock,
                (22, 7, 304 | 41 | 236 | 40) => {}
                (22, 6, 304 | 41 | 236 | 40 | 31) => data[0] = 1,
                (22, 1, 304 | 41 | 236 | 40 | 31) => data[0] = 204_000_000,
                (22, 2 | 3, 41 | 236) => {
                    assert_eq!((b, d), (0, 0));
                    data[0] = c;
                }
                _ => error = -22,
            }
            if let Mood::Refuses(e) = self.mood {
                error = e;
            }
            self.receive[MESSAGE / 4] = error as u32;
            self.receive[DATA / 4..DATA / 4 + 30].copy_from_slice(&data);
            let raise = if self.mood == Mood::MiscountsReplies {
                2
            } else {
                1
            };
            let count = &mut self.receive[WRITE_COUNT / 4];
            *count = count.wrapping_add(raise);
        }
    }

    impl Channel for Sim {
        fn read(&mut self, page: Page, offset: usize) -> u32 {
            match page {
                Page::Send => self.send[offset / 4],
                Page::Receive => self.receive[offset / 4],
            }
        }
        fn write(&mut self, page: Page, offset: usize, value: u32) {
            self.writes += 1;
            match (page, offset) {
                (Page::Send, READ_COUNT) => panic!("the BPMP's counter"),
                (Page::Send, _) => self.send[offset / 4] = value,
                (Page::Receive, READ_COUNT) => self.receive[offset / 4] = value,
                (Page::Receive, _) => panic!("the BPMP's page"),
            }
        }
        fn barrier(&mut self) {}
        fn ring(&mut self) {}
        fn now(&mut self) -> u64 {
            self.time = self.time.wrapping_add(1);
            self.next_step += 1;
            if self.next_step >= self.latency {
                self.next_step = 0;
                self.step();
            }
            self.time
        }
    }

    pub fn client(sim: Sim) -> Client<Sim> {
        Client::new(sim, LIMIT)
    }

    impl<C> Client<C> {
        pub fn sim(&mut self) -> &mut C {
            &mut self.channel
        }
    }

    /// Byte layouts written out by hand from the interface description.
    #[test]
    fn messages_have_the_documented_layout() {
        let cases: [(Request, u32, Vec<u8>); 6] = [
            (Request::Ping(0x1234_5678), 0, vec![0x78, 0x56, 0x34, 0x12]),
            (Request::ClockEnable(107), 22, vec![107, 0, 0, 7]),
            (Request::ClockRate(107), 22, vec![107, 0, 0, 1]),
            (
                Request::SetClockRate(107, 19_200_000),
                22,
                // command, unused, then a 64-bit rate: 19,200,000 = 0x0124F800
                vec![107, 0, 0, 2, 0, 0, 0, 0, 0x00, 0xF8, 0x24, 0x01, 0, 0, 0, 0],
            ),
            (Request::ResetModule(70), 20, vec![3, 0, 0, 0, 70, 0, 0, 0]),
            (Request::Temperature(8), 27, vec![1, 0, 0, 0, 8, 0, 0, 0]),
        ];
        for (request, number, bytes) in cases {
            let (n, words, len) = request.encode();
            let encoded: Vec<u8> = words[..len].iter().flat_map(|w| w.to_le_bytes()).collect();
            assert_eq!((n, encoded), (number, bytes), "{request:?}");
            assert!(request.is_permitted());
        }
    }

    #[test]
    fn answers_are_decoded() {
        let mut c = client(Sim::new());
        assert_eq!(c.ping(0x8000_0001), Ok(()));
        assert_eq!(c.clock_rate(107), Ok(19_200_000));
        assert_eq!(c.temperature(8), Ok(40_250));
        c.sim().temperature = -1500;
        assert_eq!(c.temperature(8), Ok(-1500));
        c.sim().rate = 5 << 32;
        assert_eq!(c.clock_rate(107), Ok(5 << 32));
    }

    #[test]
    fn impossible_answers_are_refused() {
        let mut c = client(Sim::new());
        for (value, good) in [
            (-40_000, true),
            (-40_001, false),
            (125_000, true),
            (125_001, false),
            (200_000, false),
        ] {
            c.sim().temperature = value;
            let expected = if good {
                Ok(value)
            } else {
                Err(Error::BadReply)
            };
            assert_eq!(c.temperature(8), expected);
        }
        c.sim().rate = u64::MAX;
        assert_eq!(c.clock_rate(107), Err(Error::BadReply));
    }

    #[test]
    fn works_from_every_starting_state() {
        for ours in [ESTABLISHED, SYNC, ACK, 7] {
            for theirs in [ESTABLISHED, SYNC, ACK] {
                for count in [0, 1, 0x2AA, u32::MAX] {
                    for unread in [0, 1] {
                        for latency in [1, 2, 7] {
                            let mut sim = Sim::new();
                            sim.latency = latency;
                            sim.send[STATE / 4] = ours;
                            sim.receive[STATE / 4] = theirs;
                            for page in [&mut sim.send, &mut sim.receive] {
                                page[WRITE_COUNT / 4] = count;
                                page[READ_COUNT / 4] = count;
                            }
                            // The BPMP clears its counters before it
                            // says ACK.
                            if theirs == ACK {
                                sim.send[READ_COUNT / 4] = 0;
                                sim.receive[WRITE_COUNT / 4] = 0;
                            }
                            // An unread reply with a wrong answer in it.
                            sim.receive[READ_COUNT / 4] = count.wrapping_sub(unread);
                            sim.receive[DATA / 4] = 0xBAD;
                            let mut c = client(sim);
                            for challenge in 1..5 {
                                assert_eq!(
                                    c.ping(challenge),
                                    Ok(()),
                                    "{ours} {theirs} {count} {unread} {latency}"
                                );
                            }
                            assert_eq!(c.sim().log.len(), 4);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_late_reply_is_never_the_next_answer() {
        // From just after the limit to well into the next calls.
        for think in (LIMIT - 40..3 * LIMIT).step_by(7) {
            let mut c = client(Sim::new());
            assert_eq!(c.ping(1), Ok(()));
            c.sim().think = think;
            let slow = c.ping(0x1000);
            assert!(matches!(slow, Ok(()) | Err(Error::Timeout)), "{slow:?}");
            c.sim().think = 5;
            let mut answered = false;
            for challenge in 2..8 {
                match c.ping(challenge) {
                    Ok(()) => answered = true,
                    // Still busy with the slow one. Never a wrong answer.
                    Err(Error::ResetTimeout | Error::Timeout) => {}
                    Err(e) => panic!("{e:?}"),
                }
            }
            assert!(answered);
        }
    }

    #[test]
    fn silence_ends_within_the_limit() {
        let mut sim = Sim::new();
        sim.mood = Mood::Silent;
        sim.send[WRITE_COUNT / 4] = 0x2AA;
        let mut c = client(sim);
        for _ in 0..3 {
            let start = c.sim().time;
            assert_eq!(c.ping(1), Err(Error::ResetTimeout));
            let took = c.sim().time.wrapping_sub(start);
            assert!((LIMIT..LIMIT + 5).contains(&took), "{took}");
        }
        // Nothing was sent, and the firmware's last message is withdrawn.
        assert_eq!(c.sim().send[WRITE_COUNT / 4], 0);
        assert_eq!(c.sim().send[MESSAGE / 4 + 1], 0);
        // It recovers by itself.
        c.sim().mood = Mood::Normal;
        assert_eq!(c.ping(2), Ok(()));
    }

    #[test]
    fn a_timeout_includes_the_reset_and_forces_a_new_one() {
        let mut sim = Sim::new();
        sim.mood = Mood::ResetsOnly;
        let mut c = client(sim);
        for _ in 0..3 {
            let start = c.sim().time;
            assert_eq!(c.ping(1), Err(Error::Timeout));
            assert!(!c.established);
            assert!(c.sim().time.wrapping_sub(start) < LIMIT + 5);
        }
        c.sim().mood = Mood::Normal;
        assert_eq!(c.ping(2), Ok(()));
    }

    #[test]
    fn an_error_reply_is_an_error_and_the_channel_stays_up() {
        let mut sim = Sim::new();
        sim.mood = Mood::Refuses(-22);
        let mut c = client(sim);
        assert_eq!(c.temperature(8), Err(Error::Refused(-22)));
        assert!(c.established);
        c.sim().mood = Mood::Normal;
        assert_eq!(c.temperature(8), Ok(40_250));
    }

    #[test]
    fn a_wrong_count_or_state_resets_the_channel() {
        let mut sim = Sim::new();
        sim.mood = Mood::MiscountsReplies;
        let mut c = client(sim);
        assert_eq!(c.ping(1), Err(Error::ChannelBroken));
        c.sim().mood = Mood::Normal;
        assert_eq!(c.ping(1), Ok(()));
        // A reply nobody asked for.
        c.sim().receive[WRITE_COUNT / 4] += 1;
        assert_eq!(c.ping(2), Ok(()));
        // The BPMP starts over.
        c.sim().receive[STATE / 4] = SYNC;
        assert_eq!(c.ping(3), Ok(()));
    }

    #[test]
    fn counters_wrap() {
        let mut c = client(Sim::new());
        assert_eq!(c.ping(1), Ok(()));
        c.sent = u32::MAX - 1;
        c.received = u32::MAX - 1;
        for page in 0..2 {
            for offset in [WRITE_COUNT, READ_COUNT] {
                let sim = c.sim();
                let page = if page == 0 {
                    &mut sim.send
                } else {
                    &mut sim.receive
                };
                page[offset / 4] = u32::MAX - 1;
            }
        }
        for challenge in 0..5 {
            assert_eq!(c.ping(challenge), Ok(()));
        }
        assert_eq!(c.sent, 3); // no reset in between
    }

    #[test]
    fn unlisted_requests_write_nothing() {
        let mut c = client(Sim::new());
        for request in [
            Request::ClockEnable(106),
            Request::ClockEnable(151),
            Request::ClockEnable(107 | 1 << 24),
            Request::ClockRate(0),
            Request::SetClockRate(107, 0),
            Request::SetClockRate(107, 408_000_000),
            Request::SetClockRate(1, CLK_PWM3_HZ),
            Request::SetClockRate(152, CLK_PWM3_HZ),
            Request::SetClockRate(107, CLK_TACH0_HZ),
            Request::ResetModule(0),
            Request::ResetModule(71),
            Request::ResetModule(96),
            Request::Temperature(0),
            Request::Temperature(9),
        ] {
            assert_eq!(c.request(request), Err(Error::NotPermitted), "{request:?}");
        }
        assert_eq!(c.sim().writes, 0);
    }

    /// Byte layouts written out by hand from the interface description.
    #[cfg(feature = "orin-gpu")]
    #[test]
    fn gpu_messages_have_the_documented_layout() {
        // 306,000,000 = 0x123D3080: 18 * 2^24 + 61 * 2^16 + 48 * 2^8 + 128
        let rate = [0, 0, 0, 0, 0x80, 0x30, 0x3D, 0x12, 0, 0, 0, 0];
        let with_rate = |head: [u8; 4]| [&head[..], &rate[..]].concat();
        let cases: [(Request, u32, Vec<u8>); 13] = [
            (
                Request::SetPower(35, 1),
                66,
                vec![1, 0, 0, 0, 35, 0, 0, 0, 1, 0, 0, 0],
            ),
            (
                Request::PowerState(35),
                66,
                vec![2, 0, 0, 0, 35, 0, 0, 0, 0, 0, 0, 0],
            ),
            (Request::ClockEnable(304), 22, vec![0x30, 1, 0, 7]),
            (Request::ClockEnable(41), 22, vec![41, 0, 0, 7]),
            (Request::ClockEnable(236), 22, vec![236, 0, 0, 7]),
            (Request::ClockEnable(40), 22, vec![40, 0, 0, 7]),
            (Request::ClockIsEnabled(304), 22, vec![0x30, 1, 0, 6]),
            (Request::ClockIsEnabled(31), 22, vec![31, 0, 0, 6]),
            (Request::ClockRate(31), 22, vec![31, 0, 0, 1]),
            (Request::ClockRate(304), 22, vec![0x30, 1, 0, 1]),
            (
                Request::RoundClockRate(41, 306_000_000),
                22,
                with_rate([41, 0, 0, 3]),
            ),
            (
                Request::SetClockRate(41, 306_000_000),
                22,
                with_rate([41, 0, 0, 2]),
            ),
            (
                Request::SetClockRate(236, 306_000_000),
                22,
                with_rate([236, 0, 0, 2]),
            ),
        ];
        let mut c = client(Sim::new());
        for (request, number, bytes) in cases {
            let (n, words, len) = request.encode();
            let encoded: Vec<u8> = words[..len].iter().flat_map(|w| w.to_le_bytes()).collect();
            assert_eq!((n, &encoded), (number, &bytes), "{request:?}");
            assert!(request.is_for_gpu() && request.is_permitted());
            // The same words arrive at the other end.
            assert!(c.request_for_gpu(request).is_ok(), "{request:?}");
            let arrived = *c.sim().log.last().unwrap();
            assert_eq!(arrived[0], number);
            for (i, word) in bytes.chunks(4).enumerate() {
                assert_eq!(arrived[2 + i].to_le_bytes(), word);
            }
        }
    }

    #[cfg(feature = "orin-gpu")]
    #[test]
    fn nothing_switches_the_gpu_off_or_makes_it_fast() {
        let mut c = client(Sim::new());
        for request in [
            Request::SetPower(35, 0),
            Request::SetPower(35, 2),
            Request::SetPower(35, u32::MAX),
            Request::SetPower(34, 1),
            Request::PowerState(34),
            Request::ResetModule(19),
            Request::ClockEnable(31),
            // Command 8, "disable", hidden in the clock number.
            Request::ClockEnable(41 | 8 << 24),
            Request::ClockRate(41 | 8 << 24),
            Request::ClockIsEnabled(42),
            Request::SetClockRate(41, 0),
            Request::SetClockRate(41, 408_000_001),
            Request::SetClockRate(236, 408_000_001),
            Request::SetClockRate(41, 918_000_000),
            Request::SetClockRate(41, 1 << 32),
            Request::SetClockRate(304, 306_000_000),
            Request::SetClockRate(40, 306_000_000),
            Request::SetClockRate(31, 204_000_000),
            Request::RoundClockRate(41, 408_000_001),
            Request::RoundClockRate(31, 204_000_000),
        ] {
            assert_eq!(c.request(request), Err(Error::NotPermitted), "{request:?}");
            assert_eq!(c.request_for_gpu(request), Err(Error::NotPermitted));
        }
        // The borrower does not get at the fan and the sensor.
        for request in [
            Request::Ping(1),
            Request::ResetModule(70),
            Request::ClockEnable(107),
            Request::SetClockRate(107, 19_200_000),
            Request::Temperature(8),
        ] {
            assert!(request.is_permitted());
            assert_eq!(c.request_for_gpu(request), Err(Error::NotPermitted));
        }
        assert_eq!(c.sim().writes, 0);
        // With the rate stages the GPU's own requests end at the first rate:
        // `raise::tests` shows that, and what goes above it.
        #[cfg(not(feature = "orin-rates"))]
        for clock in [41, 236] {
            assert!(Request::SetClockRate(clock, 408_000_000).is_permitted());
        }
    }

    /// Whatever number is put into a permitted request, its command is one of
    /// these. "Clock off" is not, and has no request of its own.
    #[cfg(feature = "orin-gpu")]
    #[test]
    fn permitted_commands_are_these() {
        let mut seen = Vec::new();
        for command in 0..=255u32 {
            for clock in 0..512 {
                let id = clock | command << 24;
                for request in [
                    Request::ClockEnable(id),
                    Request::ClockRate(id),
                    Request::ClockIsEnabled(id),
                    Request::SetClockRate(id, 306_000_000),
                    Request::RoundClockRate(id, 306_000_000),
                ] {
                    if request.is_for_gpu() {
                        let (_, words, _) = request.encode();
                        seen.push((words[0] >> 24, words[0] & 0xFF_FFFF));
                    }
                }
            }
        }
        seen.sort();
        let mut wanted = vec![(2, 41), (2, 236), (3, 41), (3, 236)];
        for clock in [31, 40, 41, 236, 304] {
            wanted.extend([(1, clock), (6, clock)]);
        }
        wanted.extend([40, 41, 236, 304].map(|clock| (7, clock)));
        wanted.sort();
        assert_eq!(seen, wanted);
    }

    /// Byte layouts written out by hand from the interface description.
    #[cfg(feature = "orin-pcie")]
    #[test]
    fn port_questions_are_permitted_and_have_the_documented_layout() {
        let cases: [(Request, u32, Vec<u8>); 2] = [
            (Request::ClockIsEnabled(172), 22, vec![172, 0, 0, 6]),
            (
                Request::PowerState(13),
                66,
                vec![2, 0, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0],
            ),
        ];
        let mut c = client(Sim::new());
        for (request, number, bytes) in cases {
            let (n, words, len) = request.encode();
            let encoded: Vec<u8> = words[..len].iter().flat_map(|w| w.to_le_bytes()).collect();
            assert_eq!((n, &encoded), (number, &bytes), "{request:?}");
            assert!(request.is_permitted() && request.is_for_pcie());
            for answer in [0, 1] {
                c.sim().port_power = answer;
                c.sim().port_clock = answer;
                assert_eq!(c.request_for_pcie(request), Ok([answer, 0]));
            }
            assert_eq!(c.sim().log.last().unwrap()[0], number);
        }
    }

    /// The same questions with any other number in them.
    #[cfg(all(feature = "orin-pcie", not(feature = "orin-gpu")))]
    #[test]
    fn no_other_clock_or_domain_may_be_asked_about() {
        let mut c = client(Sim::new());
        // All numbers there are, and a command hidden above the number.
        let numbers = (0..1024)
            .chain((0..256).flat_map(|command| [13, 172].map(|number| number | command << 24)));
        for number in numbers {
            if number != 172 {
                let request = Request::ClockIsEnabled(number);
                assert_eq!(c.request(request), Err(Error::NotPermitted), "{number}");
            }
            if number != 13 {
                let request = Request::PowerState(number);
                assert_eq!(c.request(request), Err(Error::NotPermitted), "{number}");
            }
        }
        assert_eq!(c.sim().writes, 0);
    }

    /// Every change there is a request for, with the numbers of the port: its
    /// clock, its power domain and its two resets.
    #[cfg(feature = "orin-pcie")]
    #[test]
    fn nothing_changes_the_port() {
        let mut c = client(Sim::new());
        for number in [13, 25, 26, 172] {
            let mut changes = vec![Request::ClockEnable(number), Request::ResetModule(number)];
            for rate in [0, 1, 250_000_000, CLK_PWM3_HZ, CLK_TACH0_HZ, 306_000_000] {
                changes.push(Request::SetClockRate(number, rate));
            }
            #[cfg(feature = "orin-gpu")]
            changes.extend([0, 1, 2].map(|state| Request::SetPower(number, state)));
            for request in changes {
                assert_eq!(c.request(request), Err(Error::NotPermitted), "{request:?}");
                assert_eq!(c.request_for_pcie(request), Err(Error::NotPermitted));
            }
        }
        // The borrower does not get at the fan and the sensor.
        for request in [
            Request::Ping(1),
            Request::ResetModule(70),
            Request::ClockEnable(107),
            Request::Temperature(8),
        ] {
            assert!(request.is_permitted());
            assert_eq!(c.request_for_pcie(request), Err(Error::NotPermitted));
        }
        assert_eq!(c.sim().writes, 0);
    }
}
