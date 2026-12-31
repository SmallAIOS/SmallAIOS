#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# check-aarch64-irq-boot.sh — judge a serial log of the AArch64 kernel
# booting under QEMU: did the timer interrupt come up, and is it ticking
# at the right rate?
#
# Usage:
#   check-aarch64-irq-boot.sh tick     [--entry-el N] <log>
#   check-aarch64-irq-boot.sh no-gic   [--entry-el N] <log>
#   check-aarch64-irq-boot.sh selftest [--entry-el N] <log>
#   check-aarch64-irq-boot.sh --self-test
#
# Modes:
#   tick      A machine with a GICv3. All five bring-up steps, the ready
#             banner, and at least three heartbeats that are numbered in
#             order, agree with the hardware counter, and show at least
#             one timer interrupt for every four ticks. Where the kernel
#             watches a temperature, every heartbeat must show one, or say
#             why there is none.
#   no-gic    A machine without a GICv3. The kernel must say it is
#             skipping interrupts, still reach the ready banner, and print
#             no heartbeat.
#   selftest  A kernel built with `--features irq-selftest`. Both passes
#             of the register check and the svc check pass, and the
#             deliberate fault is reported as announced.
#
# --entry-el N also requires the "[boot] Entered at EL<N>" line, so a run
# meant to start at EL2 cannot pass by quietly starting at EL1.
#
# --self-test feeds the checker logs it must accept and logs it must
# reject. Run it before trusting the checker on a real log.
#
# Exit status: 0 the log passes, 1 it does not (the reason is printed),
# 2 usage error.

set -u

MIN_HEARTBEATS=3
# Heartbeat N is printed when the tick count reaches N * 1000, and reads
# the counter a moment later, so the two differ by the time it takes to
# notice and print. Allow that much; a tick that drifts fails.
MAX_TICK_SKEW_MS=50
# The kernel counts a tick for every period that passed, even when the
# emulator delivers an interrupt late and one interrupt covers several
# periods. So `ticks` follows the counter by construction, and the real
# interrupt rate shows in `irqs`. Require at least one interrupt for every
# this many ticks. QEMU on an idle machine delivers about nine in ten.
# On a heavily loaded one (load average 36 on 2026-12-24) it delivered
# exactly every second one for a whole run, so two is too tight a bound.
MAX_TICKS_PER_IRQ=4

fail() {
    echo "FAIL: $*"
    exit 1
}

need_line() { # <log> <fixed string> <what it means>
    grep -qF -- "$2" "$1" || fail "$3 (no line containing '$2')"
}

# Signs of failure are looked for in the whole log, including a last line
# the timeout cut short. Evidence of success (everything else) must be on
# complete lines.
forbid() { # <log> <extended regex> <what it means>
    local hit
    hit=$(grep -E -m1 -- "$2" "${UNCUT_LOG:-$1}" || true)
    [ -z "$hit" ] || fail "$3: $hit"
}

check_common() { # <log> <entry el or empty>
    [ -s "$1" ] || fail "log is empty: $1"
    need_line "$1" "SmallAIOS" "boot banner missing"
    forbid "$1" 'PANIC' "kernel panicked"
    if [ -n "$2" ]; then
        need_line "$1" "[boot] Entered at EL$2" "kernel was not entered at EL$2"
    fi
    need_line "$1" "[boot] Running at EL1" "kernel is not running at EL1"
    local vbar
    vbar=$(sed -n 's/^\[boot\] Exception vectors at 0x\([0-9A-Fa-f]*\).*/\1/p' "$1" | head -1)
    [ -n "$vbar" ] || fail "exception vectors were not installed"
    # VBAR_EL1[10:0] are reserved: the address must be a multiple of 0x800.
    [ $(( 16#$vbar % 2048 )) -eq 0 ] || fail "vector table at 0x$vbar is not 2 KiB aligned"
}

check_steps() { # <log>
    local step
    for step in 1 2 3 4 5; do
        need_line "$1" "[irq]  $step/5" "interrupt bring-up stopped before step $step"
    done
}

check_tick() { # <log> <entry el or empty>
    check_common "$1" "$2"
    forbid "$1" '\[exc\] FATAL' "kernel took a fatal exception"
    forbid "$1" '\[irq\]  (FAIL|SKIP)' "interrupt bring-up did not finish"
    check_steps "$1"
    need_line "$1" " ready" "kernel did not reach the ready banner"
    awk -v min="$MIN_HEARTBEATS" -v skew="$MAX_TICK_SKEW_MS" -v per="$MAX_TICKS_PER_IRQ" '
        function field(name,    i, kv) {
            for (i = 1; i <= NF; i++) {
                split($i, kv, "=")
                if (kv[1] == name) return kv[2]
            }
            return ""
        }
        function bad(msg) { print "FAIL: " msg ": " $0; failed = 1; exit 1 }
        /^\[tick\] heartbeat / {
            beats++
            n = $3 + 0
            ticks = field("ticks"); irqs = field("irqs"); up = field("uptime_ms")
            spurious = field("spurious"); unexpected = field("unexpected")
            if (ticks == "" || irqs == "" || up == "" || spurious == "" || unexpected == "")
                bad("heartbeat line is missing a field")
            if (n != beats) bad("heartbeat " n " arrived where " beats " was expected")
            if (ticks + 0 <= last_ticks + 0) bad("tick count did not increase")
            if (ticks + 0 < n * 1000) bad("heartbeat printed before its tick count")
            d = (up + 0) - (ticks + 0); if (d < 0) d = -d
            if (d > skew) bad("tick count and counter disagree by " d " ms")
            if (irqs + 0 > ticks + 0) bad("more timer interrupts than ticks")
            if ((irqs + 0) * per < ticks + 0) bad("fewer than one interrupt per " per " ticks")
            if (spurious + 0 != 0) bad("spurious interrupts")
            if (unexpected + 0 != 0) bad("interrupts from a source nothing enabled")
            last_ticks = ticks
            # Only boards that cool themselves show these, and then always.
            temp = field("temp_c"); fan = field("fan"); work = field("work")
            if (beats == 1) watched = temp != ""
            if (watched != (temp != "") || watched != (fan != "") || watched != (work != ""))
                bad("temperature, fan and work do not appear together on every line")
            if (watched) {
                if (temp ~ /^-?[0-9]+\.[0-9]$/) {
                    if (temp + 0 < -40 || temp + 0 > 125) bad("impossible temperature")
                    if (temp + 0 >= 85 && work == "accepted") bad("work accepted on a hot chip")
                } else if (temp !~ /^unknown:[a-z-]+$/) bad("not a temperature")
                if (work !~ /^(accepted|firmware-in-charge|not-cooled|too-hot|temperature-unknown|fan-stopped|powering-off)$/)
                    bad("no such state of work")
                # New work must be refused after 3 s without a reading.
                unknown = temp ~ /^unknown/ ? unknown + 1 : 0
                if (unknown >= 6 && work == "accepted") bad("work accepted without a temperature")
                # A contained kernel has no fan, and then no temperature.
                if (fan == "not-ours") {
                    if (temp != "unknown:not-supplied" || work == "accepted") bad("contained, but with a temperature or work")
                } else if (fan != "full") bad("the fan is not at full speed")
                rotation = field("rotation"); rpm = field("rpm")
                if (rotation !~ /^(not-checked|turning|stopped)$/) bad("no such state of rotation")
                if (rotation != "not-checked" && rpm !~ /^[0-9]+$/) bad("rotation without a speed")
                if (rotation == "stopped" && work == "accepted") bad("work accepted with a stopped fan")
            }
        }
        END {
            if (failed) exit 1
            if (beats < min) {
                print "FAIL: " beats + 0 " heartbeat(s), need at least " min
                exit 1
            }
        }
    ' "$1" || exit 1
    echo "PASS: timer interrupt is live ($(grep -c '^\[tick\] heartbeat ' "$1") heartbeats, counts agree with the counter)"
}

check_no_gic() { # <log> <entry el or empty>
    check_common "$1" "$2"
    forbid "$1" '\[exc\] FATAL' "kernel took a fatal exception"
    forbid "$1" '\[irq\]  FAIL' "interrupt bring-up failed instead of being skipped"
    need_line "$1" "[irq]  SKIP reason=no-gicv3" "kernel did not report the missing GICv3"
    need_line "$1" " ready" "kernel did not reach the ready banner"
    forbid "$1" '^\[tick\] heartbeat ' "heartbeat printed although interrupts are off"
    echo "PASS: no GICv3, kernel skipped interrupts and still booted"
}

check_selftest() { # <log> <entry el or empty>
    check_common "$1" "$2"
    forbid "$1" '\[irq\]  (FAIL|SKIP)' "interrupt bring-up did not finish"
    check_steps "$1"
    forbid "$1" '^\[selftest\].*FAIL' "self-test failed"
    local pass
    for pass in 1 2; do
        grep -qE "^\[selftest\] registers, pass $pass of 2 \([0-9]+ interrupts, [0-9]+ overwrites\): PASS\$" "$1" \
            || fail "register check, pass $pass of 2, did not pass"
    done
    need_line "$1" "[selftest] svc round trip: PASS" "svc check did not pass"
    local want
    want=$(sed -n 's/^\[selftest\] brk next: expect FATAL \(.*\)$/\1/p' "$1" | head -1)
    [ -n "$want" ] || fail "self-test never reached the deliberate fault"
    [ "$(grep -c '^\[exc\] FATAL ' "$1")" -eq 1 ] || fail "expected exactly one fault report"
    local got word
    got=$(grep '^\[exc\] FATAL ' "$1")
    # Every "name=value" the kernel announced must appear in the report.
    for word in $want; do
        case " $got " in
            *" $word "*) ;;
            *) fail "fault report lacks '$word': $got" ;;
        esac
    done
    echo "PASS: registers survive interrupts, svc returns, faults are reported"
}

# ── --self-test ──────────────────────────────────────────────────────

GOOD_BOOT='  SmallAIOS 0.2.1
[boot] Running at EL1
[boot] Entered at EL1
[boot] Exception vectors at 0x40080800
[irq]  QEMU virt: expecting a GICv3
[irq]  1/5 distributor ... on
[irq]  2/5 redistributor ... awake, INTID 27 enabled
[irq]  3/5 CPU interface ... on
[irq]  4/5 virtual timer ... armed: counter 62500000 Hz, tick 1000 Hz, interval 62500
[irq]  5/5 first tick ... taken
  SmallAIOS 0.2.1 ready'
GOOD_BEATS='[tick] heartbeat 1 ticks=1000 irqs=984 uptime_ms=1001 spurious=0 unexpected=0
[tick] heartbeat 2 ticks=2000 irqs=1968 uptime_ms=2000 spurious=0 unexpected=0
[tick] heartbeat 3 ticks=3000 irqs=2966 uptime_ms=3000 spurious=0 unexpected=0'
NO_GIC_BOOT='  SmallAIOS 0.2.1
[boot] Running at EL1
[boot] Entered at EL1
[boot] Exception vectors at 0x40080800
[irq]  QEMU virt: expecting a GICv3
[irq]  SKIP reason=no-gicv3: this CPU has no GICv3 interface.
  SmallAIOS 0.2.1 ready'
GOOD_SELFTEST='[selftest] registers, pass 1 of 2 (8 interrupts, 8 overwrites): PASS
[selftest] registers, pass 2 of 2 (9 interrupts, 9 overwrites): PASS
[selftest] svc round trip: PASS
[selftest] brk next: expect FATAL slot=4 ec=0x3C esr=0xF200005A
[exc] FATAL slot=4 (el1h-sync) esr=0xF200005A ec=0x3C (brk) elr=0x400824C4 far=0x0 spsr=0x60000345 lr=0x400824B8 sp=0x4025FE40'

self_test() {
    local dir cases=0 wrong=0
    dir=$(mktemp -d) || exit 2
    # shellcheck disable=SC2064
    trap "rm -rf '$dir'" EXIT

    expect() { # <pass|fail> <name> <mode> <log text> [extra args]
        local want="$1" name="$2" mode="$3" text="$4" out status
        shift 4
        # EXPECT_CUT=1 leaves the last line without its newline.
        if [ "${EXPECT_CUT:-0}" = 1 ]; then
            printf '%s' "$text" > "$dir/log"
        else
            printf '%s\n' "$text" > "$dir/log"
        fi
        out=$("$0" "$mode" "$@" "$dir/log" 2>&1)
        status=$?
        cases=$((cases + 1))
        if { [ "$want" = pass ] && [ $status -eq 0 ]; } || { [ "$want" = fail ] && [ $status -eq 1 ]; }; then
            echo "  ok   $name"
        else
            echo "  WRONG $name: wanted $want, exit status $status: $out"
            wrong=$((wrong + 1))
        fi
    }

    echo "tick mode:"
    expect pass "good boot" tick "$GOOD_BOOT
$GOOD_BEATS"
    expect pass "good boot, entry EL checked" tick "$GOOD_BOOT
$GOOD_BEATS" --entry-el 1
    local cool=' temp_c=40.2 fan=full rotation=not-checked work=accepted'
    expect pass "with temperature" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/")"
    expect pass "temperature below zero" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/${cool/40.2/-0.5}/")"
    expect pass "temperature unknown for a while" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/; 2s/40.2/unknown:timeout/")"
    expect fail "temperature missing on one line" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "1,2s/\$/$cool/")"
    expect fail "unknown without a reason" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/; 2s/40.2/unknown/")"
    expect fail "impossible temperature" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/; 2s/40.2/200.0/")"
    expect pass "hot, no work" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/; 2s/40.2/86.0/; 2s/accepted/too-hot/")"
    expect pass "nearly hot" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/; 2s/40.2/84.9/")"
    expect fail "hot, work accepted" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/; 2s/40.2/85.0/")"
    expect fail "no such state of work" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/${cool/accepted/banana}/")"
    local blind state
    for state in accepted temperature-unknown; do
        blind=$(for i in 1 2 3 4 5 6; do
            echo "[tick] heartbeat $i ticks=${i}000 irqs=${i}000 uptime_ms=${i}000 spurious=0 unexpected=0 temp_c=unknown:timeout fan=full rotation=not-checked work=$state"
        done)
        expect "$([ $state = accepted ] && echo fail || echo pass)" "six seconds without a temperature, work=$state" tick "$GOOD_BOOT
$blind"
    done
    expect fail "fan not at full speed" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/; 2s/fan=full/fan=off/")"
    expect pass "fan turning" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/${cool/not-checked/turning rpm=5000}/")"
    expect pass "fan stopped, no work" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/; 2s/not-checked work=accepted/stopped rpm=0 work=fan-stopped/")"
    expect fail "fan stopped, work accepted" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$cool/; 2s/not-checked/stopped rpm=0/")"
    expect fail "turning, but no speed" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/${cool/not-checked/turning}/")"
    expect fail "no such state of rotation" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/${cool/not-checked/perhaps}/")"
    local contained=" temp_c=unknown:not-supplied fan=not-ours rotation=not-checked work=temperature-unknown"
    expect pass "contained" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/$contained/")"
    expect fail "contained, but accepts work" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/${contained/temperature-unknown/accepted}/")"
    expect fail "contained, but has a temperature" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed "s/\$/${contained/unknown:not-supplied/40.2}/")"
    expect fail "wrong entry EL" tick "$GOOD_BOOT
$GOOD_BEATS" --entry-el 2
    expect fail "no heartbeat at all" tick "$GOOD_BOOT"
    expect fail "only two heartbeats" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | head -2)"
    expect fail "bring-up stopped at step 5" tick "$(printf '%s\n' "$GOOD_BOOT" | grep -v '5/5')
[irq]  FAIL step=5 reason=not-signalled-to-cpu CNTV_CTL=0x5 ISR_EL1=0x0. Interrupts stay off."
    expect fail "no GICv3" tick "$NO_GIC_BOOT"
    expect fail "fatal exception" tick "$GOOD_BOOT
$GOOD_BEATS
[exc] FATAL slot=4 (el1h-sync) esr=0x96000010 ec=0x25 (data-abort) elr=0x40081234 far=0x0 spsr=0x345 lr=0x0 sp=0x0"
    expect fail "panic" tick "$GOOD_BOOT
$GOOD_BEATS
[SmallAIOS] PANIC: kernel/src/lib.rs:1"
    expect fail "heartbeat skipped" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed -n '1p;3p')
[tick] heartbeat 4 ticks=4000 irqs=3900 uptime_ms=4000 spurious=0 unexpected=0"
    expect fail "tick runs slow (falls behind the counter)" tick "$GOOD_BOOT
[tick] heartbeat 1 ticks=1000 irqs=1000 uptime_ms=1080 spurious=0 unexpected=0
[tick] heartbeat 2 ticks=2000 irqs=2000 uptime_ms=2160 spurious=0 unexpected=0
[tick] heartbeat 3 ticks=3000 irqs=3000 uptime_ms=3240 spurious=0 unexpected=0"
    expect fail "tick runs fast (interrupt storm)" tick "$GOOD_BOOT
[tick] heartbeat 1 ticks=1000 irqs=1000 uptime_ms=12 spurious=0 unexpected=0
[tick] heartbeat 2 ticks=2000 irqs=2000 uptime_ms=24 spurious=0 unexpected=0
[tick] heartbeat 3 ticks=3000 irqs=3000 uptime_ms=36 spurious=0 unexpected=0"
    expect fail "interrupts arrive at a tenth of the rate" tick "$GOOD_BOOT
[tick] heartbeat 1 ticks=1000 irqs=100 uptime_ms=1001 spurious=0 unexpected=0
[tick] heartbeat 2 ticks=2000 irqs=200 uptime_ms=2000 spurious=0 unexpected=0
[tick] heartbeat 3 ticks=3000 irqs=300 uptime_ms=3000 spurious=0 unexpected=0"
    expect fail "interrupts arrive at a fifth of the rate" tick "$GOOD_BOOT
[tick] heartbeat 1 ticks=1000 irqs=200 uptime_ms=1001 spurious=0 unexpected=0
[tick] heartbeat 2 ticks=2000 irqs=400 uptime_ms=2000 spurious=0 unexpected=0
[tick] heartbeat 3 ticks=3000 irqs=600 uptime_ms=3000 spurious=0 unexpected=0"
    expect pass "every second interrupt, as seen on a loaded host" tick "$GOOD_BOOT
[tick] heartbeat 1 ticks=1000 irqs=499 uptime_ms=1001 spurious=0 unexpected=0
[tick] heartbeat 2 ticks=2001 irqs=1009 uptime_ms=2001 spurious=0 unexpected=0
[tick] heartbeat 3 ticks=3000 irqs=1524 uptime_ms=3000 spurious=0 unexpected=0"
    expect fail "more interrupts than ticks" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed 's/irqs=984/irqs=1200/')"
    expect fail "unexpected interrupt source" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed 's/unexpected=0/unexpected=3/')"
    expect fail "spurious interrupts" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | sed 's/spurious=0/spurious=7/')"
    expect fail "misaligned vector table" tick "$(printf '%s\n' "$GOOD_BOOT" | sed 's/0x40080800/0x40080400/')
$GOOD_BEATS"
    expect fail "vectors not installed" tick "$(printf '%s\n' "$GOOD_BOOT" | grep -v 'Exception vectors')
$GOOD_BEATS"
    expect fail "never reached ready" tick "$(printf '%s\n' "$GOOD_BOOT" | grep -v ' ready')
$GOOD_BEATS"
    expect fail "empty log" tick ""

    echo "no-gic mode:"
    expect pass "skipped cleanly" no-gic "$NO_GIC_BOOT"
    expect fail "ticking machine" no-gic "$GOOD_BOOT
$GOOD_BEATS"
    expect fail "heartbeat with interrupts off" no-gic "$NO_GIC_BOOT
[tick] heartbeat 1 ticks=1000 irqs=984 uptime_ms=1001 spurious=0 unexpected=0"
    expect fail "hung before ready" no-gic "$(printf '%s\n' "$NO_GIC_BOOT" | grep -v ' ready')"
    expect fail "faulted instead of skipping" no-gic "$(printf '%s\n' "$NO_GIC_BOOT" | grep -v 'SKIP')
[exc] FATAL slot=4 (el1h-sync) esr=0x2000000 ec=0x0 (unknown-instruction) elr=0x40081234 far=0x0 spsr=0x3C5 lr=0x0 sp=0x0"

    echo "selftest mode:"
    expect pass "all checks pass" selftest "$GOOD_BOOT
$GOOD_SELFTEST"
    expect fail "a register changed in pass 1" selftest "$GOOD_BOOT
$(printf '%s\n' "$GOOD_SELFTEST" | sed '1s/: PASS/: FAIL (q16 changed)/')"
    expect fail "a register changed in pass 2" selftest "$GOOD_BOOT
$(printf '%s\n' "$GOOD_SELFTEST" | sed '2s/: PASS/: FAIL (x23 changed)/')"
    expect fail "pass 2 never ran" selftest "$GOOD_BOOT
$(printf '%s\n' "$GOOD_SELFTEST" | sed '2d')"
    expect fail "registers were not overwritten" selftest "$GOOD_BOOT
$(printf '%s\n' "$GOOD_SELFTEST" | sed '1s/: PASS/: FAIL (registers were not overwritten)/')"
    expect fail "svc returned the wrong value" selftest "$GOOD_BOOT
$(printf '%s\n' "$GOOD_SELFTEST" | sed 's/round trip: PASS/round trip: FAIL (x0=0x0)/')"
    expect fail "fault never reported" selftest "$GOOD_BOOT
$(printf '%s\n' "$GOOD_SELFTEST" | grep -v '^\[exc\]')"
    expect fail "fault reported with the wrong class" selftest "$GOOD_BOOT
$(printf '%s\n' "$GOOD_SELFTEST" | sed 's/^\(\[exc\].*\) ec=0x3C /\1 ec=0x25 /')"
    expect fail "fault reported from the wrong slot" selftest "$GOOD_BOOT
$(printf '%s\n' "$GOOD_SELFTEST" | sed 's/^\(\[exc\] FATAL\) slot=4 /\1 slot=5 /')"
    expect fail "self-test did not run (normal build)" selftest "$GOOD_BOOT
$GOOD_BEATS"
    expect fail "brk returned" selftest "$GOOD_BOOT
$GOOD_SELFTEST
[selftest] FAIL: brk returned"

    echo "raw serial output (CR LF line endings):"
    with_cr() { printf '%s\n' "$@" | sed "s/\$/$(printf '\r')/"; }
    expect pass "tick" tick "$(with_cr "$GOOD_BOOT" "$GOOD_BEATS")"
    expect pass "no-gic" no-gic "$(with_cr "$NO_GIC_BOOT")"
    expect pass "selftest" selftest "$(with_cr "$GOOD_BOOT" "$GOOD_SELFTEST")"
    expect fail "selftest, a register changed" selftest "$(with_cr "$GOOD_BOOT" "$GOOD_SELFTEST" | sed '/pass 1 of 2/s/): PASS/): FAIL (x8 changed)/')"
    expect fail "tick, only two heartbeats" tick "$(with_cr "$GOOD_BOOT" "$GOOD_BEATS" | sed '$d')"

    echo "log cut off mid-line by the timeout:"
    EXPECT_CUT=1 expect pass "tick, cut inside a fourth heartbeat" tick "$GOOD_BOOT
$GOOD_BEATS
[tick] heartbeat 4 ticks=40"
    EXPECT_CUT=1 expect fail "tick, cut inside the third heartbeat" tick "$GOOD_BOOT
$(printf '%s\n' "$GOOD_BEATS" | head -2)
[tick] heartbeat 3 ticks=3000 irqs=29"
    EXPECT_CUT=1 expect fail "tick, cut inside a fault report" tick "$GOOD_BOOT
$GOOD_BEATS
[exc] FATAL slot=4 (el1h-sy"
    EXPECT_CUT=1 expect fail "tick, cut inside a panic message" tick "$GOOD_BOOT
$GOOD_BEATS
[SmallAIOS] PANIC: kern"
    EXPECT_CUT=1 expect fail "no-gic, cut inside a heartbeat" no-gic "$NO_GIC_BOOT
[tick] heartbeat 1 ti"
    EXPECT_CUT=1 expect pass "selftest, cut after the fault report" selftest "$GOOD_BOOT
$GOOD_SELFTEST
[exc] hal"

    echo "$cases cases, $wrong wrong"
    [ "$wrong" -eq 0 ]
}

# ── main ─────────────────────────────────────────────────────────────

usage() {
    sed -n '9,13p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
}

[ $# -ge 1 ] || usage
mode="$1"
shift
if [ "$mode" = "--self-test" ]; then
    self_test
    exit $?
fi

entry_el=""
if [ "${1:-}" = "--entry-el" ]; then
    [ $# -ge 2 ] || usage
    entry_el="$2"
    shift 2
fi
[ $# -eq 1 ] || usage
[ -f "$1" ] || { echo "no such log: $1"; exit 2; }
# The kernel ends every line with CR LF and QEMU passes that through.
# Work on a copy without the carriage returns.
log=$(mktemp) || exit 2
UNCUT_LOG=$(mktemp) || { rm -f "$log"; exit 2; }
trap 'rm -f "$log" "$UNCUT_LOG"' EXIT
tr -d '\r' < "$1" > "$UNCUT_LOG"
# QEMU is stopped by a timeout, which can cut the last line short. A line
# without its newline does not count as evidence of success, so `$log`
# leaves it out. `forbid` still reads it, from `$UNCUT_LOG`.
if [ -s "$UNCUT_LOG" ] && [ -n "$(tail -c 1 "$UNCUT_LOG")" ]; then
    sed '$d' "$UNCUT_LOG" > "$log"
else
    cat "$UNCUT_LOG" > "$log"
fi

case "$mode" in
    tick) check_tick "$log" "$entry_el" ;;
    no-gic) check_no_gic "$log" "$entry_el" ;;
    selftest) check_selftest "$log" "$entry_el" ;;
    *) usage ;;
esac
